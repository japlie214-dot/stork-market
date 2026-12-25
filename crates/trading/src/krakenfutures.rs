//! Kraken Derivatives (Futures) adapter. It is a separate platform from the
//! Kraken Pro spot API: different host, base64-encoded secret and a
//! form-urlencoded body signed with HMAC-SHA512. Only perpetual contracts are
//! served here; spot accounts stay on the Kraken adapter.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use rb_net::{Request, Response};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    client::{Client, Row, Values, close_side, field, first_text, obj, rows, str_of, values},
    entry::{complete_order, set_exit_trigger},
    kraken::{decode_first, go_base64, hmac_sha512},
    leverage::{LeverageSetting, append_leverage},
    types::{
        APIError, Balance, Exchange, Order, OrderRequest, Position, UnknownOutcome, nonzero, number, positive,
        subtract_decimal,
    },
};

const LIMIT: usize = 4 * 1024 * 1024;

/// The brief back-off between read-only retries.
pub(crate) fn kraken_futures_retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(u64::from(attempt) * 150)
}

pub(crate) fn parse_kraken_futures_response(resp: &Response, method: &str, id: &str) -> Result<Value> {
    let write = method != "GET";
    let unknown = || UnknownOutcome { client_id: id.into() };
    let m = match decode_first(&resp.body) {
        Some(Value::Object(m)) if resp.body.len() <= LIMIT && !m.is_empty() => m,
        _ if write => return Err(unknown().into()),
        _ => bail!("Invalid Kraken Futures response"),
    };
    let rejected = |code: String, message: String| APIError { exchange: Exchange::KrakenFutures, code, message };
    let result = str_of(&m, "result").to_lowercase();
    if !result.is_empty() && result != "success" {
        // A 5xx or a missing/ambiguous result on a write may have reached the
        // venue; an explicit error with a message is a definitive rejection.
        if write && resp.status >= 500 && first_text(&m, &["error"]).is_empty() {
            return Err(unknown().into());
        }
        return Err(rejected(result, first_text(&m, &["error"])).into());
    }
    if !(200..300).contains(&resp.status) {
        if write && resp.status >= 500 {
            return Err(unknown().into());
        }
        return Err(rejected(resp.status.to_string(), first_text(&m, &["error", "message"])).into());
    }
    Ok(Value::Object(m))
}

/// The rows of the first of `keys` that holds a list.
pub(crate) fn kraken_futures_rows<'a>(m: &'a Row, keys: &[&str]) -> Vec<&'a Row> {
    keys.iter().map(|k| field(m, k)).find(|v| v.is_array()).map(rows).unwrap_or_default()
}

pub(crate) fn kraken_futures_side(s: &str) -> String {
    if s.eq_ignore_ascii_case("buy") { "buy".into() } else { "sell".into() }
}

pub(crate) fn kraken_futures_direction(side: &str) -> String {
    if side == "buy" { "buy".into() } else { "sell".into() }
}

pub(crate) fn kraken_futures_same_amount(a: &str, b: &str) -> bool {
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() < 1e-12,
        _ => a == b,
    }
}

pub(crate) fn kraken_futures_order_type(t: &str) -> String {
    match t.to_lowercase().as_str() {
        "lmt" | "limit" | "post" | "ioc" => "limit",
        // openorders reports resting stop-losses as "stop" (and older wire
        // shapes as "stp"/"trigger") and take-profits as "take_profit".
        // Mapping both to "stop" made a take-profit look like a stop-loss, so
        // replace_protection and the protective-order UI could not distinguish
        // them.
        "stp" | "stop" | "trigger" => "stop_loss",
        "take_profit" => "take_profit",
        _ => "market",
    }
    .into()
}

/// Parses the wire shapes returned by sendStatus, openOrders and the order
/// history.
pub(crate) fn kraken_futures_order(r: &Row) -> Order {
    let mut o = Order {
        id: first_text(r, &["order_id", "orderId", "uid"]),
        client_id: first_text(r, &["cliOrdId", "clientId"]),
        symbol: first_text(r, &["symbol", "tradeable"]),
        side: kraken_futures_side(&first_text(r, &["side", "direction"])),
        kind: kraken_futures_order_type(&first_text(r, &["orderType", "type"])),
        // Live v3/openorders reports the resting size as unfilledSize; older
        // wire shapes (and history events) use quantity or size. Without this
        // key the open-orders page shows an empty quantity column.
        amount: first_text(r, &["quantity", "size", "origSize", "unfilledSize", "amount"]),
        filled: first_text(r, &["filled", "filledSize"]),
        price: first_text(r, &["limitPrice", "price"]),
        trigger_price: first_text(r, &["stopPrice", "triggerPrice"]),
        status: str_of(r, "status").to_lowercase(),
        time: first_text(r, &["timestamp", "receivedTime", "fillTime", "lastUpdateTimestamp"]),
        reduce_only: str_of(r, "reduceOnly") == "true",
        ..Default::default()
    };
    if o.filled.is_empty() {
        o.filled = "0".into();
    }
    if !o.trigger_price.is_empty() {
        o.algo = true;
    }
    o
}

/// Digs the order body out of an execution event, where Kraken nests it as
/// orderPriorExecution / order.
pub(crate) fn flatten_kraken_futures_order(r: &Row) -> Row {
    for ev in rows(field(r, "orderEvents")) {
        for key in ["order", "orderPriorExecution", "makerOrder", "takerOrder"] {
            let nested = obj(field(ev, key));
            if nested.is_empty() {
                continue;
            }
            let mut out = nested.clone();
            let trigger = obj(field(ev, "orderTrigger"));
            if !trigger.is_empty() {
                out.insert("stopPrice".into(), field(trigger, "triggerPrice").clone());
                out.insert("triggerPrice".into(), field(trigger, "triggerPrice").clone());
            }
            let id = first_text(r, &["order_id", "orderId"]);
            if !id.is_empty() {
                out.insert("order_id".into(), Value::String(id));
            }
            let status = str_of(r, "status");
            if !status.is_empty() {
                out.insert("status".into(), Value::String(status));
            }
            return out;
        }
    }
    r.clone()
}

/// A string or number member as text.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

impl Client {
    /// Signs a private Kraken Futures call. The signature preimage is
    /// SHA256(postData + "/api/" + endpoint), HMAC-SHA512 keyed by the
    /// base64-decoded secret, then base64 encoded. GET parameters travel in the
    /// query string; POST parameters are form-encoded in the body. Only reads
    /// are retried.
    pub(crate) async fn kraken_futures_request(
        &self,
        method: &str,
        endpoint: &str,
        q: Values,
        body: Values,
        id: &str,
    ) -> Result<Value> {
        let Some(secret) = go_base64(&self.cfg.secret) else {
            bail!("Kraken Futures secret must be base64 encoded")
        };
        let read = method == "GET";
        let post_data = if read { q.encode() } else { body.encode() };
        let attempts = if read { 3 } else { 1 };
        let mut network_error = None;
        for attempt in 0..attempts {
            let digest = Sha256::digest(format!("{post_data}/api/{endpoint}").as_bytes());
            let auth = STANDARD.encode(hmac_sha512(&secret, &digest));
            let mut req = Request::new(method, format!("{}/{endpoint}", self.host))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Accept", "application/json")
                .header("APIKey", self.cfg.api_key.clone())
                .header("Authent", auth);
            if !read {
                req.body = post_data.clone().into_bytes();
            } else if !post_data.is_empty() {
                req.url.push('?');
                req.url.push_str(&post_data);
            }
            let more = attempt + 1 < attempts;
            match self.send(req).await {
                Err(_) if !read => return Err(UnknownOutcome { client_id: id.into() }.into()),
                Err(e) => network_error = Some(e.to_string()),
                Ok(resp) => match parse_kraken_futures_response(&resp, method, id) {
                    Ok(v) => return Ok(v),
                    // Retry read-only calls on transport-shaped failures (an
                    // APIError means the venue answered).
                    Err(e) if read && more && !e.is::<APIError>() && !e.is::<UnknownOutcome>() => {
                        network_error = Some(e.to_string());
                    }
                    Err(e) => return Err(e),
                },
            }
            if more {
                tokio::time::sleep(kraken_futures_retry_delay(attempt + 1)).await;
            }
        }
        match network_error {
            Some(e) => bail!(
                "Kraken Futures request failed: {}; check connection, proxy and API permissions",
                self.redact(&e)
            ),
            None => bail!("Kraken Futures request failed"),
        }
    }

    async fn kraken_futures_get(&self, endpoint: &str) -> Result<Value> {
        self.kraken_futures_request("GET", endpoint, Values::default(), Values::default(), "").await
    }

    /// Checks a sendStatus/cancelStatus against the status that means the venue
    /// actually performed the operation. Kraken Futures wraps rejections in
    /// result:"success", so the envelope alone is not enough: an invalidPrice
    /// protection or a filled cancel must surface as an error rather than a
    /// silent no-op that leaves a stale or unprotected position. A missing
    /// status says nothing either way, so the outcome is unknown.
    pub(crate) fn kraken_futures_status_err(&self, status: &Row, client_id: &str, accepted: &[&str]) -> Result<()> {
        let st = str_of(status, "status").to_lowercase();
        if st.is_empty() {
            return Err(UnknownOutcome { client_id: client_id.into() }.into());
        }
        if accepted.contains(&st.as_str()) {
            return Ok(());
        }
        let message = self.redact(&first_text(status, &["reason", "message", "error"]));
        Err(APIError { exchange: Exchange::KrakenFutures, code: st, message }.into())
    }

    pub(crate) async fn kraken_futures_balances(&self) -> Result<Vec<Balance>> {
        let v = self.kraken_futures_get("v3/accounts").await?;
        let accounts = obj(field(obj(&v), "accounts"));
        let mut out: Vec<Balance> = Vec::new();
        // The cash account holds the settled balances (usd/usdt/...).
        for (asset, raw) in obj(field(obj(field(accounts, "cash")), "balances")) {
            let val = text(raw);
            if !number(&val) || !nonzero(&val) {
                continue;
            }
            out.push(Balance { asset: asset.to_uppercase(), free: val.clone(), locked: "0".into(), total: val });
        }
        // Margin accounts report available funds in auxiliary.af; the currency
        // is the margining asset. Merge into a cash row of the same asset if
        // there is one, otherwise append a separate row.
        let mut by_asset: HashMap<String, usize> =
            out.iter().enumerate().map(|(i, b)| (b.asset.clone(), i)).collect();
        // The multi-collateral ("flex") wallet holds USD/USDT/USDC collateral:
        // `available` is usable as margin, `quantity` is the wallet holding.
        for (asset, raw) in obj(field(obj(field(accounts, "flex")), "currencies")) {
            let cur = obj(raw);
            let free = str_of(cur, "available");
            let mut total = first_text(cur, &["quantity", "value"]);
            if !number(&free) || !nonzero(&free) {
                continue;
            }
            if !number(&total) || !nonzero(&total) {
                total = free.clone();
            }
            let locked = subtract_decimal(&total, &free).filter(|d| positive(d)).unwrap_or_else(|| "0".into());
            let asset = asset.to_uppercase();
            if let Some(&i) = by_asset.get(&asset) {
                out[i].free = free;
                out[i].locked = locked;
                out[i].total = total;
                continue;
            }
            by_asset.insert(asset.clone(), out.len());
            out.push(Balance { asset, free, locked, total });
        }
        for (name, raw) in accounts {
            let account = obj(raw);
            if name.eq_ignore_ascii_case("cash") || str_of(account, "type") != "marginAccount" {
                continue;
            }
            let af = str_of(obj(field(account, "auxiliary")), "af");
            let asset = str_of(account, "currency").to_uppercase();
            if asset.is_empty() || !number(&af) || !nonzero(&af) {
                continue;
            }
            let mut total = text(field(obj(field(account, "balances")), &asset.to_lowercase()));
            if total.is_empty() {
                total = af.clone();
            }
            if let Some(&i) = by_asset.get(&asset) {
                out[i].free = af;
                out[i].total = total;
                continue;
            }
            by_asset.insert(asset.clone(), out.len());
            out.push(Balance { asset, free: af, locked: "0".into(), total });
        }
        if out.is_empty() {
            bail!("Kraken Futures accounts carried no balances");
        }
        Ok(out)
    }

    /// The account's order-event history. The old v3/orders/status endpoint
    /// needs explicit order IDs and answers an empty list without them; the
    /// history API returns every placed, filled and cancelled order.
    pub(crate) async fn kraken_futures_history(&self, symbol: &str) -> Result<Vec<Order>> {
        let Some(secret) = go_base64(&self.cfg.secret) else {
            bail!("Kraken Futures secret must be base64 encoded")
        };
        let path = "/api/history/v3/orders";
        let post_data = values(&[("sort", "desc"), ("count", "100"), ("tradeable", symbol)]).encode();
        let digest = Sha256::digest(format!("{post_data}{path}").as_bytes());
        let auth = STANDARD.encode(hmac_sha512(&secret, &digest));
        let base = self.host.strip_suffix("/derivatives/api").unwrap_or(&self.host);
        let req = Request::get(format!("{base}{path}?{post_data}"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .header("APIKey", self.cfg.api_key.clone())
            .header("Authent", auth);
        let resp = self.send(req).await.map_err(|e| anyhow!("Kraken Futures history request failed: {e}"))?;
        let v = parse_kraken_futures_response(&resp, "GET", "")?;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for raw in rows(field(obj(&v), "elements")) {
            for (name, value) in obj(field(raw, "event")) {
                let body = obj(field(obj(value), "order"));
                if body.is_empty() {
                    continue;
                }
                let id = first_text(body, &["uid", "order_id", "orderId"]);
                if id.is_empty() || !seen.insert(id) {
                    continue; // newest event first: keep only the latest per order
                }
                let mut o = kraken_futures_order(body);
                let name = name.to_lowercase();
                o.status = if name.contains("cancel") {
                    "canceled"
                } else if name.contains("reject") {
                    "rejected"
                } else if nonzero(&o.filled)
                    && (o.amount.is_empty() || !nonzero(&o.amount) || kraken_futures_same_amount(&o.filled, &o.amount))
                {
                    "filled"
                } else {
                    "placed"
                }
                .into();
                if !nonzero(&o.amount) {
                    o.amount = o.filled.clone(); // market orders carry the fill as their quantity
                }
                if !symbol.is_empty() && !o.symbol.is_empty() && o.symbol != symbol {
                    continue;
                }
                out.push(o);
            }
        }
        Ok(out)
    }

    pub(crate) async fn kraken_futures_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        if history {
            return self.kraken_futures_history(symbol).await;
        }
        // Kraken Futures order endpoints are account-wide and do NOT accept a
        // symbol query parameter (sending one yields authenticationError).
        // Filter the returned rows client-side instead, as ccxt does.
        let v = self.kraken_futures_get("v3/openorders").await?;
        Ok(kraken_futures_rows(obj(&v), &["openOrders"])
            .into_iter()
            .filter(|r| !first_text(r, &["order_id", "orderId", "uid"]).is_empty())
            .map(|r| kraken_futures_order(&flatten_kraken_futures_order(r)))
            .filter(|o| !o.id.is_empty() && (symbol.is_empty() || o.symbol.is_empty() || o.symbol == symbol))
            .collect())
    }

    pub(crate) async fn kraken_futures_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let v = self.kraken_futures_get("v3/openpositions").await?;
        // openpositions has no markPrice field. Read the current mark from the
        // public tickers endpoint so protection can validate trigger prices.
        let mut marks = HashMap::new();
        if let Ok(tickers) = self.kraken_futures_get("v3/tickers").await {
            for row in rows(field(obj(&tickers), "tickers")) {
                let sym = str_of(row, "symbol");
                let px = first_text(row, &["markPrice", "last"]);
                if !sym.is_empty() && positive(&px) {
                    marks.insert(sym.to_uppercase(), px);
                }
            }
        }
        let mut out = Vec::new();
        for r in kraken_futures_rows(obj(&v), &["openPositions"]) {
            let sym = first_text(r, &["symbol", "tradeable"]);
            let size = first_text(r, &["size", "quantity"]);
            if sym.is_empty() || !number(&size) || !nonzero(&size) {
                continue;
            }
            if !symbol.is_empty() && !sym.eq_ignore_ascii_case(symbol) {
                continue;
            }
            let mut mark = first_text(r, &["markPrice"]);
            if !positive(&mark) {
                mark = marks.get(&sym.to_uppercase()).cloned().unwrap_or_default();
            }
            out.push(Position {
                symbol: sym,
                side: str_of(r, "side").to_lowercase(),
                amount: size,
                entry_price: first_text(r, &["price", "avgPrice"]),
                mark_price: mark,
                unrealized_pnl: first_text(r, &["unrealizedPnl", "unrealisedPnl"]),
                leverage: str_of(r, "leverage"),
                position_side: "net".into(),
                liquidation_price: first_text(r, &["estLiqPx", "liquidationPrice", "liqPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// Sends one order; anything but an explicit "placed" is an error.
    async fn kraken_futures_send_order(&self, body: Values, id: &str) -> Result<Order> {
        let v = self.kraken_futures_request("POST", "v3/sendorder", Values::default(), body, id).await?;
        let send = obj(field(obj(&v), "sendStatus"));
        self.kraken_futures_status_err(send, id, &["placed"])?;
        Ok(kraken_futures_order(&flatten_kraken_futures_order(send)))
    }

    pub(crate) async fn kraken_futures_place(&self, r: OrderRequest) -> Result<Order> {
        let mut body = Values::default();
        body.set("symbol", r.symbol.clone());
        body.set("side", kraken_futures_direction(&r.side));
        body.set("size", r.amount.clone());
        body.set("cliOrdId", r.client_id.clone());
        if r.kind == "limit" {
            body.set("orderType", "lmt");
            body.set("limitPrice", r.price.clone());
        } else {
            body.set("orderType", "mkt");
        }
        if r.reduce_only {
            body.set("reduceOnly", "true");
        }
        for (price, kind) in [(&r.attached.stop_loss, "stp"), (&r.attached.take_profit, "take_profit")] {
            if !price.is_empty() {
                body.set("orderType", kind);
                body.set("stopPrice", price.clone());
                body.set("triggerSignal", "last");
            }
        }
        let mut o = self.kraken_futures_send_order(body, &r.client_id).await?;
        if !o.client_id.is_empty() && o.client_id != r.client_id {
            return Err(UnknownOutcome { client_id: r.client_id.clone() }.into());
        }
        o.client_id = r.client_id.clone();
        if o.symbol.is_empty() {
            o.symbol = r.symbol.clone();
        }
        if o.side.is_empty() {
            o.side = r.side.clone();
        }
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn kraken_futures_cancel(&self, o: &Order) -> Result<()> {
        let mut body = Values::default();
        if o.id.is_empty() {
            body.set("cliOrdId", o.client_id.clone());
        } else {
            body.set("order_id", o.id.clone());
        }
        let v = self.kraken_futures_request("POST", "v3/cancelorder", Values::default(), body, &o.client_id).await?;
        // "filled" means the order completed and cannot be cancelled: the user
        // would otherwise believe a live position was flattened when it was not.
        let status = obj(field(obj(&v), "cancelStatus"));
        self.kraken_futures_status_err(status, &o.client_id, &["cancelled", "canceled"])
    }

    pub(crate) async fn kraken_futures_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let side = close_side(p);
        let mut body = Values::default();
        body.set("symbol", p.symbol.clone());
        body.set("side", kraken_futures_direction(side));
        body.set("size", p.amount.clone());
        body.set("cliOrdId", id);
        body.set("orderType", if kind == "take_profit" { "take_profit" } else { "stp" });
        body.set("stopPrice", price);
        body.set("triggerSignal", "last");
        body.set("reduceOnly", "true");
        let mut o = self.kraken_futures_send_order(body, id).await?;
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

    pub(crate) async fn kraken_futures_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let v = self.kraken_futures_get("v3/leveragepreferences").await?;
        let mut out = Vec::new();
        for r in rows(field(obj(&v), "leveragePreferences")) {
            let sym = first_text(r, &["symbol", "instrument"]).to_uppercase();
            if sym.is_empty() || !symbol.is_empty() && sym != symbol.to_uppercase() {
                continue;
            }
            append_leverage(&mut out, &sym, "cross", "net", &first_text(r, &["leverage", "maxLeverage"]));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, atomic::Ordering::SeqCst};

    use parking_lot::Mutex;

    use super::*;
    use crate::{
        Client,
        kraken::testing::*,
        testutil::has_query,
        types::{Config, Market, api_error, unknown_outcome},
    };

    const SECRET: &str = "dGVzdC1zZWNyZXQ="; // base64("test-secret")

    fn cfg() -> Config {
        config(Exchange::KrakenFutures, Market::Perpetual, "api-key", SECRET)
    }

    fn request(side: &str, kind: &str, price: &str, amount: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "PF_XBTUSD".into(),
            side: side.into(),
            kind: kind.into(),
            price: price.into(),
            amount: amount.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn sent_body(r: &Request) -> String {
        String::from_utf8(r.body.clone()).unwrap()
    }

    fn position() -> Position {
        Position { symbol: "PF_XBTUSD".into(), side: "long".into(), amount: "1".into(), ..Default::default() }
    }

    const POSITIONS: &str = r#"{"result":"success","openPositions":[{"symbol":"PF_XBTUSD","side":"long","size":"1","price":"60000","markPrice":"61000","unrealizedPnl":"1000","leverage":"5"}]}"#;

    #[tokio::test]
    async fn signature_preimage() {
        let secret = STANDARD.encode("kraken-futures-test-secret-0123456789");
        let captured = Arc::new(Mutex::new((String::new(), String::new(), String::new())));
        let seen = captured.clone();
        let c = routed(config(Exchange::KrakenFutures, Market::Perpetual, "api-key", &secret), move |key, r| {
            assert_eq!(key, "POST /derivatives/api/v3/sendorder");
            let header = |n: &str| r.get_header(n).unwrap_or_default().to_owned();
            *seen.lock() = (header("Authent"), header("APIKey"), sent_body(r));
            ok(r#"{"result":"success","sendStatus":{"order_id":"oid-1","status":"placed","orderEvents":[{"order":{"orderId":"oid-1","cliOrdId":"ob1","type":"lmt","symbol":"PF_XBTUSD","side":"buy","quantity":"1","filled":"0","limitPrice":"60000","reduceOnly":false}}]}}"#)
        });
        c.place(request("buy", "limit", "60000", "1", "ob1")).await.unwrap();
        let (auth, key, body) = captured.lock().clone();
        assert_eq!(key, "api-key");
        let digest = Sha256::digest(format!("{body}/api/v3/sendorder").as_bytes());
        let expected = hmac_sha512(b"kraken-futures-test-secret-0123456789", &digest);
        assert_eq!(auth, STANDARD.encode(expected), "body {body:?}");
        assert_eq!(body, "cliOrdId=ob1&limitPrice=60000&orderType=lmt&side=buy&size=1&symbol=PF_XBTUSD");
    }

    #[tokio::test]
    async fn full_flow() {
        let c = routed(cfg(), |key, r| match key {
            "GET /derivatives/api/v3/accounts" => ok(r#"{"result":"success","accounts":{"cash":{"type":"cashAccount","balances":{"usd":"0","usdt":"0"}},"flex":{"type":"multiCollateralMarginAccount","availableMargin":"40.8786","currencies":{"USD":{"available":"20","quantity":"20","value":"20"},"USDT":{"available":"20","quantity":"20","value":"19.98"},"USDC":{"available":"1","quantity":"1"}}},"pf_xbtusd":{"type":"marginAccount","currency":"xbt","auxiliary":{"af":"0.5"},"balances":{"xbt":"0.5"}}}}"#),
            "GET /derivatives/api/v3/openpositions" => ok(POSITIONS),
            "GET /derivatives/api/v3/openorders" => {
                assert!(!has_query(r, "symbol"), "openorders must not send a symbol");
                ok(r#"{"result":"success","openOrders":[{"order_id":"o1","cliOrdId":"ob1","symbol":"PF_XBTUSD","direction":"Buy","quantity":"1","filled":"0","limitPrice":"60000","orderType":"lmt","status":"placed","timestamp":"1700000000000","reduceOnly":false}]}"#)
            }
            "GET /api/history/v3/orders" => {
                assert_eq!(crate::testutil::query(r, "sort"), "desc");
                assert!(!crate::testutil::query(r, "count").is_empty());
                assert!(!r.get_header("Authent").unwrap_or_default().is_empty());
                ok(r#"{"elements":[{"uid":"ev1","timestamp":1700000000000,"event":{"OrderPlaced":{"order":{"uid":"o1","clientId":"ob1","tradeable":"PF_XBTUSD","direction":"Buy","quantity":"1","filled":"1","limitPrice":"60000","orderType":"lmt","reduceOnly":false,"timestamp":"1700000000000"}}}}]}"#)
            }
            "GET /derivatives/api/v3/leveragepreferences" => {
                ok(r#"{"result":"success","leveragePreferences":[{"symbol":"PF_XBTUSD","leverage":5}]}"#)
            }
            "POST /derivatives/api/v3/sendorder" => {
                let body = sent_body(r);
                assert!(body.contains("orderType=mkt") || body.contains("orderType=stp"), "{body}");
                ok(r#"{"result":"success","sendStatus":{"order_id":"oid-2","status":"placed","orderEvents":[{"order":{"orderId":"oid-2","type":"mkt","symbol":"PF_XBTUSD","side":"buy","quantity":"1","filled":"0"}}]}}"#)
            }
            "POST /derivatives/api/v3/cancelorder" => {
                ok(r#"{"result":"success","cancelStatus":{"order_id":"o1","status":"cancelled"}}"#)
            }
            _ => None,
        });

        let bs = c.balances().await.unwrap();
        let find = |asset: &str| bs.iter().find(|b| b.asset == asset).unwrap_or_else(|| panic!("no {asset}: {bs:?}"));
        for asset in ["USD", "USDT"] {
            assert!(find(asset).free == "20" && find(asset).total == "20", "{bs:?}");
        }
        assert_eq!(find("XBT").free, "0.5");
        let ps = c.positions("PF_XBTUSD").await.unwrap();
        assert!(ps.len() == 1 && ps[0].side == "long" && ps[0].amount == "1", "{ps:?}");
        let open = c.orders("PF_XBTUSD", false).await.unwrap();
        assert!(open.len() == 1 && open[0].id == "o1", "{open:?}");
        let history = c.orders("PF_XBTUSD", true).await.unwrap();
        assert!(history.len() == 1 && history[0].filled == "1" && history[0].status == "filled", "{history:?}");
        let o = c.place(request("buy", "market", "", "1", "ob2")).await.unwrap();
        assert_eq!(o.id, "oid-2");
        c.cancel(&o).await.unwrap();
        let lv = c.account_leverages("PF_XBTUSD").await.unwrap();
        assert!(lv.len() == 1 && lv[0].value == 5.0, "{lv:?}");
        let exits = c.protect(&ps[0], "55000", "").await.unwrap();
        assert!(exits.len() == 1 && exits[0].algo && exits[0].stop_loss == "55000", "{exits:?}");
    }

    #[tokio::test]
    async fn error_classification() {
        let (c, _) = answering(cfg(), 200, r#"{"result":"error","error":"insufficient funds"}"#);
        let e = c.place(request("buy", "market", "", "1", "ob1")).await.unwrap_err();
        assert_eq!(api_error(&e).expect("definitive rejection").code, "error");
        for (status, reply, unknown) in [
            (500, r#"{"result":"error"}"#, true),
            (500, r#"{"result":"error","error":"apiLimitExceeded"}"#, false),
            (502, "<html></html>", true),
            (200, "{}", true),
            (503, r#"{"message":"busy"}"#, true),
            (401, r#"{"message":"no"}"#, false),
        ] {
            let (c, calls) = answering(cfg(), status, reply);
            let e = c.place(request("buy", "market", "", "1", "ob1")).await.unwrap_err();
            assert_eq!(unknown_outcome(&e).is_some(), unknown, "{status} {reply}: {e}");
            assert_eq!(calls.load(SeqCst), 1, "a write is sent once");
        }
        let c = routed(cfg(), |_, _| None);
        let e = c.place(request("buy", "market", "", "1", "ob7")).await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap().client_id, "ob7");
    }

    #[tokio::test(start_paused = true)]
    async fn reads_retry_but_not_rejections() {
        let (c, calls) = answering(cfg(), 200, "garbage");
        assert!(c.balances().await.is_err());
        assert_eq!(calls.load(SeqCst), 3);
        let (c, calls) = answering(cfg(), 200, r#"{"result":"error","error":"authenticationError"}"#);
        assert!(api_error(&c.balances().await.unwrap_err()).is_some());
        assert_eq!(calls.load(SeqCst), 1);
        let c: Client = routed(cfg(), |_, _| None);
        let e = c.balances().await.unwrap_err().to_string();
        assert!(e.contains("Kraken Futures request failed: route not found"), "{e}");
    }

    #[test]
    fn order_type_parsing() {
        for (input, want) in [
            ("lmt", "limit"),
            ("stop", "stop_loss"),
            ("stp", "stop_loss"),
            ("trigger", "stop_loss"),
            ("take_profit", "take_profit"),
        ] {
            assert_eq!(kraken_futures_order_type(input), want, "{input}");
        }
    }

    // A protective order rejected with invalidPrice must not be reported as
    // placed.
    #[tokio::test]
    async fn protect_reject() {
        let (c, _) = answering(cfg(), 200, r#"{"result":"success","sendStatus":{"order_id":"o1","status":"invalidPrice","reason":"Invalid price"}}"#);
        let e = c.kraken_futures_protect(&position(), "55000", "stop_loss", "sl1").await.unwrap_err();
        assert_eq!(api_error(&e).unwrap().code, "invalidprice");
    }

    // A cancel answered with "filled" means the order completed.
    #[tokio::test]
    async fn cancel_filled_is_error() {
        let (c, _) = answering(cfg(), 200, r#"{"result":"success","cancelStatus":{"order_id":"o1","status":"filled"}}"#);
        let o = Order { id: "o1".into(), ..Default::default() };
        assert!(c.kraken_futures_cancel(&o).await.is_err());
    }

    #[tokio::test]
    async fn send_without_status_is_unknown() {
        let (c, _) = answering(cfg(), 200, r#"{"result":"success","sendStatus":{"order_id":"o1"}}"#);
        let e = c.place(request("buy", "market", "", "1", "e1")).await.unwrap_err();
        assert!(unknown_outcome(&e).is_some(), "Place = {e}");
        let e = c.kraken_futures_protect(&position(), "55000", "stop_loss", "sl1").await.unwrap_err();
        assert!(unknown_outcome(&e).is_some(), "Protect = {e}");
    }

    #[tokio::test]
    async fn open_order_uses_unfilled_size() {
        let v = crate::client::decode_json(br#"{"order_id":"a36f7147","cliOrdId":"ob27e95086f2b74fa691a30c31","symbol":"PF_XBTUSD","direction":"buy","orderType":"lmt","unfilledSize":0.0001,"filledSize":0,"limitPrice":36888,"status":"untouched"}"#).unwrap();
        let o = kraken_futures_order(obj(&v));
        assert_eq!(
            (o.amount.as_str(), o.filled.as_str(), o.price.as_str(), o.status.as_str()),
            ("0.0001", "0", "36888", "untouched")
        );
    }

    #[tokio::test]
    async fn rejected_order_and_failed_close() {
        let close_wire = Arc::new(Mutex::new(false));
        let seen = close_wire.clone();
        let c = routed(cfg(), move |key, r| match key {
            "GET /derivatives/api/v3/openpositions" => ok(POSITIONS),
            "POST /derivatives/api/v3/sendorder" => {
                let body = sent_body(r);
                if body.contains("reduceOnly=true") && body.contains("side=sell") {
                    *seen.lock() = true;
                }
                ok(r#"{"result":"success","sendStatus":{"order_id":"","status":"insufficientAvailableFunds","reason":"Insufficient available funds"}}"#)
            }
            _ => None,
        });
        let definitive = |e: anyhow::Error| {
            assert!(unknown_outcome(&e).is_none(), "{e}");
            assert!(api_error(&e).unwrap().message.contains("Insufficient available funds"), "{e}");
        };
        definitive(c.place(request("buy", "limit", "23000", "1", "rejkf1")).await.unwrap_err());
        definitive(c.place(request("sell", "market", "", "1", "ob1")).await.unwrap_err());
        let ps = c.positions("PF_XBTUSD").await.unwrap();
        definitive(c.close(&ps[0]).await.unwrap_err());
        assert!(*close_wire.lock(), "failed close was not sent as a reduce-only sell");
    }

    // Preset exits on the entry would rewrite it into orderType=stp.
    #[tokio::test]
    async fn protected_entry_stays_an_entry() {
        let sent = Arc::new(Mutex::new(String::new()));
        let seen = sent.clone();
        let c = routed(cfg(), move |key, r| match key {
            "GET /derivatives/api/v3/openpositions" => ok(r#"{"result":"success","openPositions":[]}"#),
            "POST /derivatives/api/v3/sendorder" => {
                *seen.lock() = sent_body(r);
                ok(r#"{"result":"success","sendStatus":{"order_id":"oid-1","status":"placed","orderEvents":[{"order":{"orderId":"oid-1","type":"mkt","symbol":"PF_XBTUSD","side":"buy","quantity":"1","filled":"0"}}]}}"#)
            }
            _ => None,
        });
        let result = c.place_entry(request("buy", "market", "", "1", "ob1"), "50000", "70000").await.unwrap();
        assert!(result.pending, "exits are placed after the fill");
        let body = sent.lock();
        assert!(!body.contains("orderType=stp") && !body.contains("stopPrice=") && !body.contains("take_profit"));
        assert!(body.contains("orderType=mkt"), "{body}");
    }
}
