//! Coinbase International Exchange adapter. This is a separate platform from
//! Coinbase Advanced Trade (spot): a Deribit-style JSON-RPC gateway where a
//! short-lived ES256 JWT is exchanged for a bearer token, and private calls are
//! GETs carrying query parameters. It serves perpetual contracts only.

use std::{collections::HashMap, collections::HashSet, time::Duration};

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, TimeDelta, Utc};
use rb_net::Request;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    client::{Client, Row, Values, close_side, decode_json, field, first_text, obj, rows, str_of, values},
    coinbase::{eddsa_jwt, es256_jwt},
    coinbase_key::{CoinbaseKey, parse_coinbase_key},
    entry::{complete_order, set_exit_trigger},
    kraken::decode_first,
    leverage::{LeverageSetting, append_leverage},
    types::{
        APIError, Balance, Config, Exchange, Order, OrderRequest, Position, UnknownOutcome, abs, compare, nonzero,
        number, subtract_decimal,
    },
};

const LIMIT: usize = 4 * 1024 * 1024;

/// The CDP JWT used to authenticate against the gateway. It accepts both PEM EC
/// (ES256) and base64 Ed25519 (EdDSA) keys and omits the uri claim on the auth
/// call (the gateway derives the audience from iss/sub).
pub(crate) fn coinbase_int_jwt(cfg: &Config, now: DateTime<Utc>) -> Result<String> {
    let id = &cfg.api_key;
    let exp = (now + Duration::from_secs(120)).timestamp();
    match parse_coinbase_key(&cfg.secret)? {
        // Coinbase now issues CDP Ed25519 keys for the derivatives gateway too.
        CoinbaseKey::Ed(key) => {
            let claims = json!({"aud": ["cdp_service"], "exp": exp, "iss": "cdp", "nbf": now.timestamp(), "sub": id});
            eddsa_jwt(id, &claims, &key)
        }
        CoinbaseKey::Ec(key) => {
            let claims = json!({
                "aud": "retail_rest_api_proxy", "exp": exp, "iat": now.timestamp(), "iss": "coinbase-cloud",
                "nbf": (now - Duration::from_secs(30)).timestamp(), "sub": id,
            });
            es256_jwt(id, &claims, &key)
        }
    }
}

pub(crate) fn coinbase_int_side(s: &str) -> String {
    if s.eq_ignore_ascii_case("buy") { "buy".into() } else { "sell".into() }
}

/// Whether the instrument is USDC-settled. The Deribit gateway takes linear
/// futures/perpetuals amounts in base coins and inverse contracts amounts in
/// USD, so the conversion direction differs.
pub(crate) fn coinbase_int_linear(symbol: &str) -> bool {
    let s = symbol.to_uppercase();
    s.contains("_USDC-") || s.ends_with("_USDC-PERPETUAL")
}

fn unpriced(price: &str) -> bool {
    matches!(price, "" | "0" | "0.0")
}

/// Parses a Deribit order object (snapshot / result.order).
pub(crate) fn coinbase_int_order(r: &Row) -> Order {
    let mut o = Order {
        id: first_text(r, &["order_id", "id"]),
        client_id: str_of(r, "label"),
        symbol: str_of(r, "instrument_name"),
        side: coinbase_int_side(&str_of(r, "direction")),
        kind: first_text(r, &["original_order_type", "order_type"]).to_lowercase(),
        amount: first_text(r, &["amount", "contracts"]),
        filled: str_of(r, "filled_amount"),
        price: str_of(r, "price"),
        avg_price: str_of(r, "average_price"),
        status: first_text(r, &["order_state", "status"]).to_lowercase(),
        trigger_price: first_text(r, &["trigger_price", "trigger_price_value"]),
        time: first_text(r, &["creation_timestamp", "last_update_timestamp", "timestamp"]),
        reduce_only: str_of(r, "reduce_only") == "true",
        ..Default::default()
    };
    if o.filled.is_empty() {
        o.filled = "0".into();
    }
    // Market orders carry a wire price of 0; the fill price is what a reader
    // actually wants to see in the order table.
    if unpriced(&o.price) && number(&o.avg_price) && nonzero(&o.avg_price) {
        o.price = o.avg_price.clone();
    }
    if str_of(r, "order_type").contains("stop")
        || str_of(r, "original_order_type").contains("stop")
        || !o.trigger_price.is_empty()
    {
        o.algo = true;
    }
    o
}

pub(crate) fn coinbase_int_dedupe_orders(rs: &[&Row]) -> Vec<Order> {
    let mut seen = HashSet::new();
    rs.iter()
        .map(|r| coinbase_int_order(r))
        .filter(|o| !o.id.is_empty() && seen.insert(format!("{}:{}", o.id, o.client_id)))
        .collect()
}

/// A get_trigger_order_history entry in the shape the order table uses.
/// Trigger events have no client label and carry the trigger order id rather
/// than an order id.
pub(crate) fn coinbase_int_trigger_order(r: &Row, symbol: &str) -> Option<Order> {
    let id = first_text(r, &["trigger_order_id", "order_id"]);
    if id.is_empty() {
        return None;
    }
    let sym = str_of(r, "instrument_name");
    if !symbol.is_empty() && !sym.eq_ignore_ascii_case(symbol) {
        return None;
    }
    let mut kind = str_of(r, "order_type").to_lowercase();
    let upper = id.to_uppercase();
    if upper.contains("TPTS") {
        kind = "take_market".into();
    } else if upper.contains("SLTS") {
        kind = "stop_market".into();
    } else if !kind.is_empty() {
        kind = format!("trigger_{kind}");
    }
    let mut o = Order {
        id,
        client_id: str_of(r, "label"),
        symbol: sym,
        side: coinbase_int_side(&str_of(r, "direction")),
        kind,
        amount: first_text(r, &["amount", "contracts"]),
        filled: "0".into(),
        price: first_text(r, &["trigger_price", "price"]),
        status: first_text(r, &["order_state", "status"]).to_lowercase(),
        trigger_price: first_text(r, &["trigger_price", "trigger_price_value"]),
        time: first_text(r, &["timestamp", "last_update_timestamp"]),
        algo: true,
        ..Default::default()
    };
    if unpriced(&o.price) {
        o.price = str_of(r, "price");
    }
    Some(o)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AuthReply {
    result: Option<AuthResult>,
    error: Option<Row>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AuthResult {
    access_token: Option<String>,
    expires_in: Option<i64>,
}

fn is_write(method: &str) -> bool {
    matches!(method, "buy" | "sell" | "cancel")
}

/// The orders in a result that is a list or `{"orders": [...]}`.
fn order_rows(v: &Value) -> Option<Vec<&Row>> {
    match v {
        Value::Array(_) => Some(rows(v)),
        Value::Object(m) => Some(rows(field(m, "orders"))),
        _ => None,
    }
}

impl Client {
    /// Exchanges the JWT for a bearer token, caching it until 80% of its
    /// lifetime elapses. Writes and reads share the token; a fresh JWT is
    /// minted on every refresh.
    pub(crate) async fn coinbase_int_auth(&self) -> Result<()> {
        let now = self.now();
        if self.cb_int_token.lock().as_ref().is_some_and(|(_, expires)| now < *expires) {
            return Ok(());
        }
        let token = coinbase_int_jwt(&self.cfg, now)?;
        let body = json!({"id": 1, "jsonrpc": "2.0", "method": "public/auth",
            "params": {"grant_type": "coinbase_cdp", "token": token}});
        let req = Request::post(format!("{}/public/auth", self.host), serde_json::to_vec(&body)?)
            .header("Content-Type", "application/json");
        let resp = self.send(req).await.map_err(|e| anyhow!("Coinbase International auth failed: {e}"))?;
        let rejected = |code: String, message: &str| APIError {
            exchange: Exchange::CoinbaseInt,
            code,
            message: self.redact(message),
        };
        let cut = &resp.body[..resp.body.len().min(2 * 1024 * 1024)];
        let Ok(out) = serde_json::from_slice::<AuthReply>(cut) else {
            return Err(rejected(resp.status.to_string(), &String::from_utf8_lossy(cut)).into());
        };
        if let Some(error) = out.error.filter(|e| !e.is_empty()) {
            // A numeric code reads as "", as it does in OpenBar.
            let code = error.get("code").and_then(Value::as_str).unwrap_or("").to_owned();
            let message = error.get("message").and_then(Value::as_str).unwrap_or("");
            return Err(rejected(code, message).into());
        }
        let result = out.result.unwrap_or_default();
        let (token, seconds) = (result.access_token.unwrap_or_default(), result.expires_in.unwrap_or_default());
        if token.is_empty() || seconds <= 0 {
            bail!("Coinbase International auth returned no access token");
        }
        // Refresh at 80% of the venue lifetime.
        let expires = TimeDelta::try_milliseconds(seconds.saturating_mul(800))
            .and_then(|life| now.checked_add_signed(life))
            .unwrap_or(now);
        *self.cb_int_token.lock() = Some((token, expires));
        Ok(())
    }

    /// A private JSON-RPC GET call with the gateway bearer token. The result
    /// object (or list) is returned on success.
    pub(crate) async fn coinbase_int_request(&self, method: &str, q: Values, id: &str) -> Result<Value> {
        self.coinbase_int_auth().await?;
        let mut url = format!("{}/private/{method}", self.host);
        if !q.is_empty() {
            url.push('?');
            url.push_str(&q.encode());
        }
        let token = self.cb_int_token.lock().as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
        let req = Request::get(url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json");
        let lost = |message: String| -> anyhow::Error {
            if is_write(method) { UnknownOutcome { client_id: id.into() }.into() } else { anyhow!(message) }
        };
        let resp = match self.send(req).await {
            Ok(resp) => resp,
            Err(e) => return Err(lost(format!("Coinbase International request failed: {e}"))),
        };
        let invalid = "Coinbase International response";
        if resp.body.len() > LIMIT {
            return Err(lost(format!("Invalid {invalid}")));
        }
        let mut m = match decode_first(&resp.body) {
            Some(Value::Object(m)) if !m.is_empty() => m,
            _ => return Err(lost(format!("Invalid {invalid}"))),
        };
        let rejected = |code: String, message: String| APIError {
            exchange: Exchange::CoinbaseInt,
            code,
            message: self.redact(&message),
        };
        let error = obj(field(&m, "error"));
        if !error.is_empty() {
            let code = str_of(error, "code");
            let message = first_text(error, &["message"]);
            if code == "10004" || code == "10005" {
                // rate/timeout shaped failures
                bail!("Coinbase International error {code}: {message}");
            }
            return Err(rejected(code, message).into());
        }
        if !(200..300).contains(&resp.status) {
            if resp.status >= 500 && is_write(method) {
                return Err(UnknownOutcome { client_id: id.into() }.into());
            }
            return Err(rejected(resp.status.to_string(), first_text(&m, &["message"])).into());
        }
        m.remove("result").ok_or_else(|| lost(format!("{invalid} is missing result")))
    }

    /// OpenBar's base-unit order size in the unit the gateway expects: USD for
    /// inverse contracts, base coins for USDC linear contracts. Quote-unit
    /// callers speak the venue's quote currency; an unknown price falls back to
    /// the caller's value.
    pub(crate) async fn coinbase_int_wire_amount(&self, r: &OrderRequest) -> String {
        let linear = coinbase_int_linear(&r.symbol);
        let quote = r.quantity_unit.eq_ignore_ascii_case("quote") || r.quantity_unit.eq_ignore_ascii_case("usd");
        if linear != quote {
            return r.amount.clone();
        }
        let mut px = r.price.trim().to_owned();
        if !number(&px) {
            // The ticker's prices are JSON numbers: read them as their text.
            let body = json!({"id": 1, "jsonrpc": "2.0", "method": "public/ticker",
                "params": {"instrument_name": r.symbol}});
            let req = Request::post(format!("{}/public/ticker", self.host), body.to_string())
                .header("Content-Type", "application/json");
            if let Ok(resp) = self.send(req).await
                && resp.body.len() <= 1 << 20
                && let Some(out) = decode_json(&resp.body)
            {
                px = first_text(obj(field(obj(&out), "result")), &["mark_price", "last_price", "index_price"]);
            }
        }
        if number(&px)
            && number(&r.amount)
            && let (Ok(p), Ok(a)) = (px.parse::<f64>(), r.amount.parse::<f64>())
            && p > 0.0
            && a > 0.0
        {
            return if linear { format!("{:.8}", a / p) } else { format!("{:.2}", a * p) };
        }
        r.amount.clone()
    }

    pub(crate) async fn coinbase_int_balances(&self) -> Result<Vec<Balance>> {
        let v = self.coinbase_int_request("get_account_summaries", Values::default(), "").await?;
        // result may be {"summaries":[...]} or a bare list.
        let summaries = match &v {
            Value::Array(_) => rows(&v),
            Value::Object(m) => {
                let listed = rows(field(m, "summaries"));
                if listed.is_empty() { rows(field(m, "result")) } else { listed }
            }
            _ => Vec::new(),
        };
        let mut out = Vec::new();
        for r in summaries {
            let asset = str_of(r, "currency").to_uppercase();
            let free = first_text(r, &["available_funds"]);
            let total = first_text(r, &["margin_balance", "equity", "balance"]);
            if asset.is_empty() || !number(&free) || !number(&total) {
                continue;
            }
            // Locked is informational for perpetuals: total - free.
            let locked = if compare(&total, &free) > 0 { subtract_decimal(&total, &free) } else { None };
            out.push(Balance { asset, free, locked: locked.unwrap_or_else(|| "0".into()), total });
        }
        if out.is_empty() {
            bail!("Coinbase International summaries carried no balances");
        }
        Ok(out)
    }

    pub(crate) async fn coinbase_int_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        // Deribit's gateway offers currency-wide open orders and order history;
        // the *_by_instrument variants need an instrument name and cannot be
        // used for the blank "query everything" field.
        let mut q = Values::default();
        let method = match (symbol.is_empty(), history) {
            (true, false) => "get_open_orders",
            (true, true) => {
                q.set("currency", "USDC");
                "get_order_history_by_currency"
            }
            (false, false) => "get_open_orders_by_instrument",
            (false, true) => "get_order_history_by_instrument",
        };
        if !symbol.is_empty() {
            q.set("instrument_name", symbol);
        }
        if history {
            q.set("count", "100");
            // Deribit's history omits fully unfilled orders unless asked.
            // Without this, a limit order that was placed and cancelled looks
            // like it never existed in the order page.
            q.set("include_unfilled", "true");
        }
        let v = self.coinbase_int_request(method, q, "").await?;
        let rs = order_rows(&v).ok_or_else(|| anyhow!("Invalid Coinbase International orders response"))?;
        let mut out = coinbase_int_dedupe_orders(&rs);
        // Coinbase International's Deribit-style order history can return an
        // empty list even when the account has orders placed and cancelled
        // minutes earlier (verified live with include_unfilled/include_old and
        // explicit symbols; historical=true is rejected by the gateway). Open
        // orders, trigger history and fills still work, so merge those sources
        // instead of showing an empty order page.
        if history && out.is_empty() {
            out = self.coinbase_int_recent_fallback(symbol).await;
        }
        Ok(out)
    }

    /// The three endpoints that do return recent activity when order history is
    /// empty: live open orders, trigger (TP/SL) history and filled trades.
    /// Errors are ignored per source so one unsupported endpoint never hides
    /// the others.
    pub(crate) async fn coinbase_int_recent_fallback(&self, symbol: &str) -> Vec<Order> {
        let mut out = Vec::new();
        let (method, q) = if symbol.is_empty() {
            ("get_open_orders", Values::default())
        } else {
            ("get_open_orders_by_instrument", values(&[("instrument_name", symbol)]))
        };
        if let Ok(v) = self.coinbase_int_request(method, q, "").await
            && let Some(rs) = order_rows(&v)
        {
            out.extend(coinbase_int_dedupe_orders(&rs));
        }

        let upper = symbol.to_uppercase();
        let currency = if upper.contains("_USDT-") {
            "USDT"
        } else if upper.contains("_BTC-") {
            "BTC"
        } else {
            "USDC"
        };
        let q = values(&[("currency", currency), ("count", "100")]);
        if let Ok(v) = self.coinbase_int_request("get_trigger_order_history", q, "").await {
            let entries = rows(field(obj(&v), "entries"));
            out.extend(entries.into_iter().filter_map(|r| coinbase_int_trigger_order(r, symbol)));
        }

        let (method, q) = if symbol.is_empty() {
            ("get_user_trades_by_currency", values(&[("currency", currency), ("count", "100")]))
        } else {
            ("get_user_trades_by_instrument", values(&[("instrument_name", symbol), ("count", "100")]))
        };
        if let Ok(v) = self.coinbase_int_request(method, q, "").await {
            for r in rows(field(obj(&v), "trades")) {
                let id = first_text(r, &["order_id", "id"]);
                if id.is_empty() {
                    continue;
                }
                let amount = first_text(r, &["amount", "contracts"]);
                let price = first_text(r, &["price", "average_price"]);
                let kind = str_of(r, "order_type").to_lowercase();
                out.push(Order {
                    id,
                    client_id: str_of(r, "label"),
                    symbol: str_of(r, "instrument_name"),
                    side: coinbase_int_side(&str_of(r, "direction")),
                    algo: kind.contains("stop") || kind.contains("trigger"),
                    kind,
                    amount: amount.clone(),
                    filled: amount,
                    price: price.clone(),
                    avg_price: price,
                    status: "filled".into(),
                    time: first_text(r, &["timestamp", "last_update_timestamp", "starbase_timestamp"]),
                    ..Default::default()
                });
            }
        }

        let mut deduped: Vec<Order> = Vec::with_capacity(out.len());
        let mut index = HashMap::new();
        for o in out {
            let key = format!("{}:{}", o.id, o.client_id);
            match index.get(&key) {
                Some(&i) => {
                    let old: &mut Order = &mut deduped[i];
                    if !o.time.is_empty() && (old.time.is_empty() || o.time >= old.time) {
                        *old = o;
                    }
                }
                None => {
                    index.insert(key, deduped.len());
                    deduped.push(o);
                }
            }
        }
        deduped
    }

    pub(crate) async fn coinbase_int_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let q = values(&[("instrument_name", symbol)]);
        let v = self.coinbase_int_request("get_positions", q, "").await?;
        if !v.is_array() {
            bail!("Invalid Coinbase International positions response");
        }
        let mut out = Vec::new();
        for r in rows(&v) {
            let sym = str_of(r, "instrument_name");
            // Deribit-gateway positions report short sizes as negative (the
            // direction field is the authoritative side). Keep the magnitude:
            // a negative amount makes close/protect reject the position as an
            // invalid decimal, leaving shorts unclosable and unprotected.
            let size = first_text(r, &["size_currency", "size"]);
            let size = abs(&size);
            if sym.is_empty() || !number(size) || !nonzero(size) {
                continue;
            }
            if !symbol.is_empty() && !sym.eq_ignore_ascii_case(symbol) {
                continue;
            }
            let side = if str_of(r, "direction").eq_ignore_ascii_case("sell") { "short" } else { "long" };
            out.push(Position {
                symbol: sym,
                side: side.into(),
                amount: size.into(),
                entry_price: str_of(r, "average_price"),
                mark_price: str_of(r, "mark_price"),
                unrealized_pnl: str_of(r, "floating_profit_loss"),
                leverage: str_of(r, "leverage"),
                position_side: "net".into(),
                liquidation_price: first_text(
                    r,
                    &["estimated_liquidation_price", "liquidation_price", "liquidationPrice"],
                ),
                ..Default::default()
            });
        }
        Ok(out)
    }

    pub(crate) async fn coinbase_int_place(&self, r: OrderRequest) -> Result<Order> {
        let mut q = Values::default();
        q.set("instrument_name", r.symbol.clone());
        q.set("amount", self.coinbase_int_wire_amount(&r).await);
        q.set("label", r.client_id.clone());
        if r.reduce_only {
            q.set("reduce_only", "true");
        }
        if r.kind == "limit" {
            q.set("type", "limit");
            q.set("price", r.price.clone());
        } else {
            q.set("type", "market");
        }
        // Deribit's gateway distinguishes a stop from a take: a sell stop fires
        // below the last price while a sell take fires above it. Sending
        // stop_market for a take-profit trigger above the mark is rejected with
        // 10034 trigger_price_too_high.
        for (price, kind) in [(&r.attached.stop_loss, "stop_market"), (&r.attached.take_profit, "take_market")] {
            if !price.is_empty() {
                q.set("type", kind);
                q.set("trigger_price", price.clone());
                q.set("trigger", "last_price");
            }
        }
        let method = if r.side == "buy" { "buy" } else { "sell" };
        let v = self.coinbase_int_request(method, q, &r.client_id).await?;
        let unknown = || UnknownOutcome { client_id: r.client_id.clone() };
        let order = obj(field(obj(&v), "order"));
        if order.is_empty() {
            return Err(unknown().into());
        }
        let o = coinbase_int_order(order);
        if !o.client_id.is_empty() && o.client_id != r.client_id {
            return Err(unknown().into());
        }
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn coinbase_int_cancel(&self, o: &Order) -> Result<()> {
        let mut id = o.id.clone();
        if id.is_empty() {
            // Resolve by label before cancelling; the gateway cancels by order_id.
            let mut q = Values::default();
            q.set("label", o.client_id.clone());
            let v = self.coinbase_int_request("get_order_state_by_label", q, &o.client_id).await?;
            id = first_text(obj(&v), &["order_id", "id"]);
        }
        if id.is_empty() {
            bail!("Coinbase International order id is required to cancel");
        }
        let mut q = Values::default();
        q.set("order_id", id.clone());
        let v = self.coinbase_int_request("cancel", q, &o.client_id).await?;
        // The gateway returns the cancelled order as the JSON-RPC result
        // directly. Accept a wrapped "order" object as well for gateway
        // variants.
        let named = |r: &Row| !r.is_empty() && first_text(r, &["order_id", "id"]) == id;
        let order = obj(&v);
        if !named(order) && !named(obj(field(order, "order"))) {
            bail!("Coinbase International cancel was not acknowledged");
        }
        Ok(())
    }

    pub(crate) async fn coinbase_int_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let side = close_side(p);
        let request = OrderRequest {
            symbol: p.symbol.clone(),
            amount: p.amount.clone(),
            price: price.into(),
            ..Default::default()
        };
        let mut q = Values::default();
        q.set("instrument_name", p.symbol.clone());
        q.set("amount", self.coinbase_int_wire_amount(&request).await);
        q.set("label", id);
        q.set("type", if kind == "take_profit" { "take_market" } else { "stop_market" });
        q.set("trigger_price", price);
        q.set("trigger", "last_price");
        q.set("reduce_only", "true");
        let method = if side == "buy" { "buy" } else { "sell" };
        let v = self.coinbase_int_request(method, q, id).await?;
        let order = obj(field(obj(&v), "order"));
        if order.is_empty() {
            return Err(UnknownOutcome { client_id: id.into() }.into());
        }
        let mut o = coinbase_int_order(order);
        o.client_id = id.into();
        o.symbol = p.symbol.clone();
        o.side = side.into();
        o.kind = kind.into();
        o.trigger_price = price.into();
        o.algo = true;
        o.reduce_only = true;
        set_exit_trigger(&mut o);
        Ok(o)
    }

    pub(crate) async fn coinbase_int_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let q = values(&[("instrument_name", symbol)]);
        let v = self.coinbase_int_request("get_leverage", q, "").await?;
        let mut out = Vec::new();
        // get_leverage returns {"leverage": n} or a list of per-instrument rows.
        if let Some(m) = v.as_object() {
            let mut sym = first_text(m, &["instrument_name"]).to_uppercase();
            if sym.is_empty() {
                sym = symbol.to_uppercase();
            }
            append_leverage(&mut out, &sym, "cross", "net", &str_of(m, "leverage"));
            return Ok(out);
        }
        for row in rows(&v) {
            let sym = first_text(row, &["instrument_name"]).to_uppercase();
            if sym.is_empty() || !symbol.is_empty() && sym != symbol.to_uppercase() {
                continue;
            }
            append_leverage(&mut out, &sym, "cross", "net", &str_of(row, "leverage"));
        }
        Ok(out)
    }

    pub(crate) async fn coinbase_int_position_mode(&self) -> Result<String> {
        // The Deribit gateway is one-way only; no account setting is exposed.
        Ok("net".into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    };

    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use chrono::TimeZone;
    use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier as _};
    use parking_lot::Mutex;

    use super::*;
    use crate::{
        coinbase_key::{parse_ec_key, pem_decode_block},
        kraken::testing::*,
        testutil::{body, has_query, query},
        types::{Market, api_error, unknown_outcome},
    };

    const AUTH: &str = r#"{"jsonrpc":"2.0","result":{"access_token":"gateway-token","expires_in":900}}"#;

    fn cfg() -> Config {
        config(Exchange::CoinbaseInt, Market::Perpetual, "key-name", TEST_PEM_KEY)
    }

    /// A gateway that authenticates and answers `route` for private calls.
    fn gateway(route: impl Fn(&str, &Request) -> Option<(u16, String)> + Send + Sync + 'static) -> Client {
        routed(cfg(), move |key, r| match key {
            "POST /api/v2/public/auth" => ok(AUTH),
            _ => key.strip_prefix("GET /api/v2/private/").and_then(|method| route(method, r)),
        })
    }

    fn rpc(result: &str) -> Option<(u16, String)> {
        ok(format!(r#"{{"jsonrpc":"2.0","result":{result}}}"#))
    }

    fn request(side: &str, kind: &str, price: &str, amount: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "BTC-USD-PERP".into(),
            side: side.into(),
            kind: kind.into(),
            price: price.into(),
            amount: amount.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    const LONG: &str = r#"[{"instrument_name":"BTC-USD-PERP","direction":"buy","size":"0.5","size_currency":"0.5","average_price":"60000","mark_price":"61000","floating_profit_loss":"500","leverage":5}]"#;

    #[tokio::test]
    async fn auth_and_full_flow() {
        let auth_calls = Arc::new(AtomicUsize::new(0));
        let seen = auth_calls.clone();
        let c = routed(cfg(), move |key, r| match key {
            "POST /api/v2/public/auth" => {
                seen.fetch_add(1, SeqCst);
                let m = body(r);
                assert_eq!(m["method"], "public/auth");
                assert_eq!(m["params"]["grant_type"], "coinbase_cdp");
                assert!(m["params"]["token"].as_str().unwrap().starts_with("ey"));
                ok(AUTH)
            }
            "GET /api/v2/private/get_account_summaries" => {
                assert_eq!(r.get_header("Authorization"), Some("Bearer gateway-token"));
                rpc(r#"{"summaries":[{"currency":"USD","available_funds":"1000","margin_balance":"1100"},{"currency":"BTC","available_funds":"0.5","equity":"0.5"}]}"#)
            }
            "GET /api/v2/private/get_positions" => rpc(LONG),
            "GET /api/v2/private/get_open_orders_by_instrument" => rpc(r#"[{"order_id":"o1","label":"ob1","instrument_name":"BTC-USD-PERP","direction":"buy","order_type":"limit","amount":"0.1","filled_amount":"0","price":"60000","order_state":"open","creation_timestamp":1700000000000}]"#),
            "GET /api/v2/private/get_order_history_by_instrument" => rpc(r#"[{"order_id":"o1","label":"ob1","instrument_name":"BTC-USD-PERP","direction":"buy","order_type":"limit","amount":"0.1","filled_amount":"0.1","price":"60000","order_state":"filled","creation_timestamp":1700000000000}]"#),
            "GET /api/v2/private/get_leverage" => rpc(r#"{"instrument_name":"BTC-USD-PERP","leverage":5}"#),
            "GET /api/v2/private/buy" => {
                assert_eq!(query(r, "instrument_name"), "BTC-USD-PERP");
                let label = query(r, "label");
                assert!(!label.is_empty());
                rpc(&format!(r#"{{"order":{{"order_id":"o2","label":"{label}","instrument_name":"BTC-USD-PERP","direction":"buy","order_type":"market","amount":"0.1","filled_amount":"0","order_state":"open","creation_timestamp":1700000000000}},"trades":[]}}"#))
            }
            "GET /api/v2/private/sell" => {
                let label = query(r, "label");
                rpc(&format!(r#"{{"order":{{"order_id":"o3","label":"{label}","instrument_name":"BTC-USD-PERP","direction":"sell","order_type":"stop_market","amount":"0.1","filled_amount":"0","trigger_price":"55000","order_state":"open","creation_timestamp":1700000000000}},"trades":[]}}"#))
            }
            "GET /api/v2/private/cancel" => {
                assert_eq!(query(r, "order_id"), "o2");
                rpc(r#"{"order_id":"o2","order_state":"cancelled"}"#)
            }
            _ => None,
        });

        assert_eq!(c.balances().await.unwrap().len(), 2);
        let ps = c.positions("BTC-USD-PERP").await.unwrap();
        assert!(ps.len() == 1 && ps[0].side == "long" && ps[0].leverage == "5", "{ps:?}");
        let open = c.orders("BTC-USD-PERP", false).await.unwrap();
        assert!(open.len() == 1 && open[0].id == "o1", "{open:?}");
        let history = c.orders("BTC-USD-PERP", true).await.unwrap();
        assert!(history.len() == 1 && history[0].filled == "0.1", "{history:?}");
        let lv = c.account_leverages("BTC-USD-PERP").await.unwrap();
        assert!(lv.len() == 1 && lv[0].value == 5.0, "{lv:?}");
        let o = c.place(request("buy", "market", "", "0.1", "ob2")).await.unwrap();
        assert_eq!(o.id, "o2");
        c.cancel(&o).await.unwrap();
        let exits = c.protect(&ps[0], "55000", "").await.unwrap();
        assert!(exits.len() == 1 && exits[0].algo && exits[0].trigger_price == "55000", "{exits:?}");
        assert_eq!(auth_calls.load(SeqCst), 1, "the token is cached");
    }

    #[tokio::test]
    async fn token_refresh() {
        let auth_calls = Arc::new(AtomicUsize::new(0));
        let seen = auth_calls.clone();
        let c = routed(cfg(), move |key, _| match key {
            "POST /api/v2/public/auth" => {
                let n = seen.fetch_add(1, SeqCst) + 1;
                ok(format!(r#"{{"jsonrpc":"2.0","result":{{"access_token":"token-{n}","expires_in":900}}}}"#))
            }
            _ => rpc("[]"),
        });
        c.positions("").await.unwrap();
        c.positions("").await.unwrap();
        assert_eq!(auth_calls.load(SeqCst), 1);
        c.cb_int_token.lock().as_mut().unwrap().1 = c.now() - TimeDelta::seconds(1);
        c.positions("").await.unwrap();
        assert_eq!(auth_calls.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn auth_failures_send_nothing_private() {
        for (status, reply, want) in [
            (401, r#"{"error":{"code":13009,"message":"unauthorized"}}"#, "unauthorized"),
            (502, "<html>bad gateway</html>", "[502]"),
            (200, r#"{"result":{"access_token":"","expires_in":900}}"#, "no access token"),
        ] {
            let (c, calls) = answering(cfg(), status, reply);
            let e = c.place(request("buy", "limit", "23000", "0.1", "a1")).await.unwrap_err();
            assert!(e.to_string().contains(want), "{e}");
            assert!(unknown_outcome(&e).is_none());
            assert_eq!(calls.load(SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn write_error_classification() {
        for (status, reply, unknown) in [
            (200, "not json", true),
            (200, "{}", true),
            (200, r#"{"jsonrpc":"2.0"}"#, true),
            (200, r#"{"result":{}}"#, true),
            (200, r#"{"result":{"order":{"order_id":"x","label":"someone-else"}}}"#, true),
            (503, r#"{"message":"busy"}"#, true),
            (400, r#"{"message":"bad"}"#, false),
            (200, r#"{"error":{"code":10004,"message":"slow down"}}"#, false),
            (500, r#"{"error":{"code":11044,"message":"not_open_order"}}"#, false),
        ] {
            let c = gateway(move |_, _| Some((status, reply.into())));
            let e = c.place(request("buy", "limit", "23000", "0.1", "w1")).await.unwrap_err();
            assert_eq!(unknown_outcome(&e).is_some(), unknown, "{status} {reply}: {e}");
        }
        let c = gateway(|_, _| None);
        let e = c.place(request("buy", "limit", "23000", "0.1", "w2")).await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap().client_id, "w2");
        let o = Order { id: "o1".into(), symbol: "BTC-USD-PERP".into(), ..Default::default() };
        assert!(unknown_outcome(&c.cancel(&o).await.unwrap_err()).is_some());
        assert!(unknown_outcome(&c.positions("").await.unwrap_err()).is_none());
    }

    #[tokio::test]
    async fn an_unacknowledged_cancel_is_an_error() {
        let c = gateway(|_, _| rpc(r#"{"order_id":"other"}"#));
        let o = Order { id: "o1".into(), symbol: "BTC-USD-PERP".into(), ..Default::default() };
        assert!(c.cancel(&o).await.unwrap_err().to_string().contains("not acknowledged"));
    }

    #[tokio::test]
    async fn wire_amount() {
        let c = routed(cfg(), |_, _| None);
        let amount = |symbol: &str, amount: &str, price: &str, unit: &str| OrderRequest {
            symbol: symbol.into(),
            amount: amount.into(),
            price: price.into(),
            quantity_unit: unit.into(),
            ..Default::default()
        };
        for (r, want) in [
            (amount("BTC-PERPETUAL", "0.0002", "50000", ""), "10.00"),
            (amount("BTC-PERPETUAL", "10", "", "quote"), "10"),
            (amount("BTC_USDC-PERPETUAL", "0.0002", "50000", ""), "0.0002"),
            (amount("BTC_USDC-PERPETUAL", "10", "50000", "quote"), "0.00020000"),
            // No price to be had: the caller's value.
            (amount("BTC-PERPETUAL", "0.0002", "", ""), "0.0002"),
        ] {
            assert_eq!(c.coinbase_int_wire_amount(&r).await, want, "{r:?}");
        }
    }

    #[tokio::test]
    async fn a_market_order_converts_at_the_ticker_mark() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        let c = routed(cfg(), move |key, r| match key {
            "POST /api/v2/public/auth" => ok(AUTH),
            "POST /api/v2/public/ticker" => rpc(r#"{"mark_price":50000.0,"last_price":49000}"#),
            "GET /api/v2/private/buy" => {
                seen.lock().push(query(r, "amount"));
                rpc(r#"{"order":{"order_id":"m1","label":"m1"}}"#)
            }
            _ => None,
        });
        c.place(request("buy", "market", "", "0.0002", "m1")).await.unwrap();
        let mut linear = request("buy", "market", "", "10", "m1");
        linear.symbol = "BTC_USDC-PERPETUAL".into();
        linear.quantity_unit = "quote".into();
        c.place(linear).await.unwrap();
        assert_eq!(*sent.lock(), ["10.00", "0.00020000"]);
    }

    #[tokio::test]
    async fn blank_symbol_order_queries() {
        let asked = Arc::new(Mutex::new((String::new(), String::new())));
        let seen = asked.clone();
        let c = gateway(move |method, r| match method {
            "get_open_orders" => rpc(r#"[{"order_id":"o-open","label":"ob1","instrument_name":"BTC_USDC-PERPETUAL","direction":"buy","order_type":"limit","amount":"0.0001","filled_amount":"0","price":"30000","order_state":"open","creation_timestamp":1700000000000}]"#),
            "get_order_history_by_currency" => {
                *seen.lock() = (query(r, "include_unfilled"), query(r, "currency"));
                rpc(r#"[{"order_id":"o-cancel","label":"ob2","instrument_name":"BTC_USDC-PERPETUAL","direction":"buy","order_type":"market","amount":"0.0001","filled_amount":"0","price":"0","average_price":"46600","order_state":"cancelled","creation_timestamp":1700000000000}]"#)
            }
            _ => None,
        });
        let open = c.orders("", false).await.unwrap();
        assert!(open.len() == 1 && open[0].id == "o-open", "{open:?}");
        let history = c.orders("", true).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(*asked.lock(), ("true".into(), "USDC".into()));
        let o = &history[0];
        assert_eq!(
            (o.id.as_str(), o.status.as_str(), o.price.as_str(), o.symbol.as_str()),
            ("o-cancel", "cancelled", "46600", "BTC_USDC-PERPETUAL")
        );
    }

    #[tokio::test]
    async fn take_profit_uses_take_market() {
        let sent = Arc::new(Mutex::new((String::new(), String::new())));
        let seen = sent.clone();
        let c = gateway(move |method, r| match method {
            "get_positions" => rpc(r#"[{"instrument_name":"BTC-USD-PERP","direction":"buy","size":"0.0012","size_currency":"0.0012","average_price":"46776.333","mark_price":"46866.59","leverage":5}]"#),
            "sell" => {
                *seen.lock() = (query(r, "type"), query(r, "trigger_price"));
                let label = query(r, "label");
                rpc(&format!(r#"{{"order":{{"order_id":"tp1","label":"{label}","instrument_name":"BTC-USD-PERP","direction":"sell","order_type":"take_market","amount":"0.0012","filled_amount":"0","trigger_price":"46968","order_state":"untriggered"}}}}"#))
            }
            _ => None,
        });
        let p = Position {
            symbol: "BTC-USD-PERP".into(),
            side: "long".into(),
            amount: "0.0012".into(),
            position_side: "net".into(),
            ..Default::default()
        };
        let exits = c.protect(&p, "", "46968").await.unwrap();
        assert_eq!(exits.len(), 1);
        assert_eq!(*sent.lock(), ("take_market".into(), "46968".into()));
        assert!(!exits[0].client_id.is_empty() && exits[0].symbol == "BTC-USD-PERP", "{exits:?}");
        assert_eq!(exits[0].take_profit, "46968");
    }

    #[tokio::test]
    async fn history_fallback_sources() {
        let include = Arc::new(Mutex::new(String::new()));
        let seen = include.clone();
        let c = gateway(move |method, r| match method {
            "get_order_history_by_currency" | "get_order_history_by_instrument" => {
                *seen.lock() = query(r, "include_unfilled");
                rpc("[]")
            }
            "get_open_orders" | "get_open_orders_by_instrument" => rpc(r#"[{"order_id":"o-open","label":"ob1","instrument_name":"BTC_USDC-PERPETUAL","direction":"buy","order_type":"limit","amount":"0.0001","filled_amount":"0","price":"30000","order_state":"open","creation_timestamp":1700000000000}]"#),
            "get_trigger_order_history" => rpc(r#"{"entries":[
                {"trigger_order_id":"USDC-TPTS-1","instrument_name":"BTC_USDC-PERPETUAL","direction":"sell","order_type":"market","amount":"0.0012","order_state":"cancelled","trigger_price":"93164.4","timestamp":1700000001000},
                {"trigger_order_id":"USDC-SLTS-2","instrument_name":"BTC_USDC-PERPETUAL","direction":"sell","order_type":"market","amount":"0.0012","order_state":"cancelled","trigger_price":"23292","timestamp":1700000002000},
                {"trigger_order_id":"USDC-TPTS-3","instrument_name":"ETH_USDC-PERPETUAL","direction":"sell","order_type":"market","amount":"0.5","order_state":"cancelled","trigger_price":"3000","timestamp":1700000003000}
            ]}"#),
            "get_user_trades_by_currency" | "get_user_trades_by_instrument" => rpc(r#"{"trades":[{"order_id":"o-fill","label":"ob3","instrument_name":"BTC_USDC-PERPETUAL","direction":"buy","order_type":"market","amount":"0.001","price":"46600","timestamp":1700000004000}]}"#),
            _ => None,
        });

        let history = c.orders("", true).await.unwrap();
        assert_eq!(history.len(), 5, "open + 3 triggers + 1 fill: {history:?}");
        assert_eq!(*include.lock(), "true");
        let by_id = |id: &str| history.iter().find(|o| o.id == id).unwrap();
        let tp = by_id("USDC-TPTS-1");
        assert!(tp.kind == "take_market" && tp.status == "cancelled" && tp.trigger_price == "93164.4" && tp.algo);
        let sl = by_id("USDC-SLTS-2");
        assert!(sl.kind == "stop_market" && sl.price == "23292", "{sl:?}");
        let fill = by_id("o-fill");
        assert!(fill.status == "filled" && fill.filled == "0.001" && fill.price == "46600", "{fill:?}");
        assert_eq!(by_id("o-open").status, "open");

        let scoped = c.orders("BTC_USDC-PERPETUAL", true).await.unwrap();
        assert_eq!(scoped.len(), 4, "{scoped:?}");
        assert!(scoped.iter().all(|o| o.symbol.eq_ignore_ascii_case("BTC_USDC-PERPETUAL")));
    }

    // A short reports a negative size_currency. The amount must be its positive
    // magnitude or close/protect reject it and the short stays open.
    #[tokio::test]
    async fn short_position_amount_is_positive() {
        let closed = Arc::new(Mutex::new(String::new()));
        let seen = closed.clone();
        let c = gateway(move |method, r| match method {
            "get_positions" => rpc(r#"[{"instrument_name":"BTC-USD-PERP","direction":"sell","size_currency":"-0.0015","size":"-0.0015","average_price":"60000","mark_price":"61000","floating_profit_loss":"15","leverage":5}]"#),
            "buy" => {
                *seen.lock() = query(r, "amount");
                let label = query(r, "label");
                rpc(&format!(r#"{{"order":{{"order_id":"c1","label":"{label}","instrument_name":"BTC-USD-PERP","direction":"buy","order_type":"market","amount":"0.0015","filled_amount":"0","order_state":"open","creation_timestamp":1700000000000}},"trades":[]}}"#))
            }
            _ => None,
        });
        let ps = c.positions("BTC-USD-PERP").await.unwrap();
        assert!(ps.len() == 1 && ps[0].side == "short" && ps[0].amount == "0.0015", "{ps:?}");
        c.close(&ps[0]).await.unwrap();
        // No ticker here, so the reviewed base amount goes as it is.
        assert_eq!(*closed.lock(), "0.0015");
    }

    #[tokio::test]
    async fn rejected_order_and_failed_close() {
        let close_wire = Arc::new(Mutex::new(false));
        let seen = close_wire.clone();
        let c = gateway(move |method, r| match method {
            "get_positions" => rpc(LONG),
            "buy" | "sell" => {
                if query(r, "reduce_only") == "true" {
                    *seen.lock() = true;
                }
                ok(r#"{"jsonrpc":"2.0","error":{"code":10031,"message":"insufficient_funds"}}"#)
            }
            _ => None,
        });
        let definitive = |e: anyhow::Error| {
            assert!(unknown_outcome(&e).is_none(), "{e}");
            assert_eq!(api_error(&e).unwrap().code, "10031");
        };
        definitive(c.place(request("buy", "limit", "23000", "0.1", "rejci1")).await.unwrap_err());
        let ps = c.positions("BTC-USD-PERP").await.unwrap();
        definitive(c.close(&ps[0]).await.unwrap_err());
        assert!(*close_wire.lock(), "failed close was not sent as reduce_only");
    }

    #[tokio::test]
    async fn protected_entry_stays_an_entry() {
        let sent = Arc::new(Mutex::new((String::new(), false)));
        let seen = sent.clone();
        let c = gateway(move |method, r| match method {
            "get_positions" => rpc("[]"),
            "buy" => {
                *seen.lock() = (query(r, "type"), has_query(r, "trigger_price"));
                rpc(r#"{"order":{"order_id":"o2","label":"rejci2","instrument_name":"BTC-USD-PERP","direction":"buy","order_type":"market","amount":"0.1","filled_amount":"0","order_state":"open","creation_timestamp":1700000000000},"trades":[]}"#)
            }
            _ => None,
        });
        let result = c.place_entry(request("buy", "market", "", "0.1", "rejci2"), "50000", "70000").await.unwrap();
        assert!(result.pending, "exits are placed after the fill");
        assert_eq!(*sent.lock(), ("market".into(), false));
    }

    fn parts(token: &str) -> (Vec<String>, Value, Value) {
        let parts: Vec<String> = token.split('.').map(str::to_owned).collect();
        assert_eq!(parts.len(), 3);
        let decode = |s: &str| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap();
        let (header, claims) = (decode(&parts[0]), decode(&parts[1]));
        (parts, header, claims)
    }

    // The gateway auth JWT carries the CDP claims and deliberately omits the
    // Advanced Trade uri claim.
    #[test]
    fn jwt_claims() {
        let when = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
        let (parts, header, claims) = parts(&coinbase_int_jwt(&cfg(), when).unwrap());
        assert_eq!((&header["alg"], &header["kid"]), (&json!("ES256"), &json!("key-name")));
        assert_eq!(claims["sub"], "key-name");
        assert_eq!(claims["iss"], "coinbase-cloud");
        assert_eq!(claims["aud"], "retail_rest_api_proxy");
        assert!(claims.get("uri").is_none());
        let key = parse_ec_key(&pem_decode_block(TEST_PEM_KEY.as_bytes()).0.unwrap()).unwrap();
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(&parts[2]).unwrap()).unwrap();
        let signed = format!("{}.{}", parts[0], parts[1]);
        VerifyingKey::from(&key).verify(signed.as_bytes(), &signature).expect("ES256 signature");
    }

    #[test]
    fn ed25519_jwt_claims() {
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let secret = base64::engine::general_purpose::STANDARD
            .encode([[9u8; 32], key.verifying_key().to_bytes()].concat());
        let cfg = config(Exchange::CoinbaseInt, Market::Perpetual, "key-name", &secret);
        let when = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
        let (parts, header, claims) = parts(&coinbase_int_jwt(&cfg, when).unwrap());
        assert_eq!((&header["alg"], &header["kid"]), (&json!("EdDSA"), &json!("key-name")));
        assert!(!header["nonce"].as_str().unwrap().is_empty());
        assert_eq!(claims["sub"], "key-name");
        assert_eq!(claims["iss"], "cdp");
        assert_eq!(claims["aud"], json!(["cdp_service"]));
        assert!(claims.get("uri").is_none());
        let signature = ed25519_dalek::Signature::from_slice(&URL_SAFE_NO_PAD.decode(&parts[2]).unwrap()).unwrap();
        let signed = format!("{}.{}", parts[0], parts[1]);
        key.verifying_key().verify_strict(signed.as_bytes(), &signature).expect("Ed25519 signature");
    }
}
