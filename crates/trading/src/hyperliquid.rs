//! Hyperliquid adapter. Public queries use POST /info (no auth). Private writes
//! use signed L1 actions at POST /exchange, using the wallet address in the API
//! key and the private key in the secret.

use std::{collections::HashMap, sync::Arc};

use anyhow::{Result, anyhow, bail};
use rb_net::Request;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    client::{Client, Row, decode_json, field, first_text, obj, query_rows, str_of},
    entry::{complete_order, set_exit_trigger},
    hyperliquid_sign::*,
    leverage::{LeverageSetting, append_leverage, leverage_value},
    types::*,
};

pub(crate) const HL_MARKET_BUFFER: f64 = 0.001; // 0.1% beyond the touching quote
pub(crate) const HL_MARKET_SLIPPAGE: f64 = 0.01; // 1% cap for the mid-price fallback

#[derive(Debug, Clone, Default)]
pub(crate) struct HlUniverse {
    pub asset: i64,
    pub name: String,
    pub decimals: i64,
}

/// One tradable spot pair. The exchange endpoint takes 10000 + the pair's
/// index in spotMeta.universe as its asset id; sizes are rounded to the base
/// token's szDecimals.
#[derive(Debug, Clone, Default)]
pub(crate) struct HlSpotPair {
    /// wire coin, e.g. PURR/USDC
    pub name: String,
    pub base: String,
    pub quote: String,
    pub asset: i64,
    pub sz_decimals: i64,
}

fn int_of(v: &Value) -> i64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0),
        Value::Number(n) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

fn without_prefix(symbol: &str) -> &str {
    symbol.strip_prefix("HYPERLIQUID:").unwrap_or(symbol)
}

impl Client {
    pub(crate) async fn hl_info(&self, req: Value) -> Result<Value> {
        let kind = str_of(obj(&req), "type");
        let request = Request::post(format!("{}/info", self.host), serde_json::to_vec(&req)?)
            .header("Content-Type", "application/json");
        let Ok(resp) = self.send(request).await else {
            return Err(UnknownOutcome { client_id: kind }.into());
        };
        if resp.body.len() > 8 * 1024 * 1024 {
            bail!("Invalid Hyperliquid response");
        }
        if !(200..300).contains(&resp.status) {
            return Err(APIError {
                exchange: Exchange::Hyperliquid,
                code: resp.status.to_string(),
                message: self.redact(&resp.text()),
            }
            .into());
        }
        decode_json(&resp.body).ok_or_else(|| anyhow!("Invalid Hyperliquid response JSON"))
    }

    pub(crate) async fn hl_meta(&self) -> Result<Vec<HlUniverse>> {
        let v = self.hl_info(json!({"type": "meta"})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid metadata"))?;
        let rows = query_rows(field(m, "universe"))?;
        Ok(rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| HlUniverse {
                asset: i as i64,
                name: str_of(r, "name"),
                decimals: leverage_value(&str_of(r, "szDecimals")) as i64,
            })
            .collect())
    }

    /// Every tradable spot pair, cached on the client.
    pub(crate) async fn hl_spot_meta(&self) -> Result<Arc<HashMap<String, HlSpotPair>>> {
        let cached = self.hl_spot_pairs.lock().clone();
        if let Some(pairs) = cached {
            return Ok(pairs);
        }
        let v = self.hl_info(json!({"type": "spotMeta"})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid spot metadata"))?;
        let list = |key: &str| field(m, key).as_array().map(Vec::as_slice).unwrap_or_default();
        let mut tokens = HashMap::new();
        for row in list("tokens") {
            let t = obj(row);
            tokens.insert(int_of(field(t, "index")), (str_of(t, "name"), int_of(field(t, "szDecimals"))));
        }
        let mut pairs = HashMap::new();
        for row in list("universe") {
            let p = obj(row);
            let name = str_of(p, "name");
            let Some((wire_base, wire_quote)) = name.split_once('/') else { continue };
            let ids: Vec<i64> = field(p, "tokens").as_array().map(|a| a.iter().map(int_of).collect()).unwrap_or_default();
            let mut base = wire_base.to_owned();
            let mut quote = String::new();
            let mut sz_decimals = 0;
            if ids.len() > 1 {
                // Most spot pairs (HYPE, @107, ...) are named by token index in
                // universe; the tokens array carries the real symbol. Use the
                // base token's name when it is a concrete symbol so users can
                // trade HYPEUSDC even though the wire coin is "@107/USDC".
                if let Some((token, sz)) = tokens.get(&ids[0]) {
                    sz_decimals = *sz;
                    if !token.is_empty() && !token.starts_with('@') {
                        base.clone_from(token);
                    }
                }
                if let Some((token, _)) = tokens.get(&ids[1]) {
                    quote.clone_from(token);
                }
            }
            if quote.is_empty() {
                quote = wire_quote.to_owned();
            }
            let asset = 10000 + int_of(field(p, "index"));
            let pair = HlSpotPair { name: name.clone(), base, quote, asset, sz_decimals };
            pairs.insert(name.replace('/', ""), pair.clone());
            pairs.insert(format!("{}{}", pair.base, pair.quote), pair.clone());
            pairs.insert(name, pair);
        }
        if pairs.is_empty() {
            bail!("Hyperliquid spot metadata listed no pairs");
        }
        let pairs = Arc::new(pairs);
        *self.hl_spot_pairs.lock() = Some(pairs.clone());
        Ok(pairs)
    }

    /// The venue's coin spelling for an OpenBar symbol.
    pub(crate) async fn hl_wire_coin(&self, symbol: &str) -> String {
        if self.cfg.market != Market::Spot {
            return hl_coin(symbol);
        }
        let s = without_prefix(symbol).to_uppercase();
        if let Ok(pairs) = self.hl_spot_meta().await {
            if let Some(p) = pairs.get(&s) {
                return p.name.clone();
            }
            if s.contains('/') {
                return s;
            }
            if let Some(base) = s.strip_suffix("USDC").filter(|base| !base.is_empty()) {
                return format!("{base}/USDC");
            }
        }
        s
    }

    /// The exchange asset id and base-coin decimals of a spot pair.
    pub(crate) async fn hl_spot_asset(&self, symbol: &str) -> Result<HlSpotPair> {
        let pairs = self.hl_spot_meta().await?;
        let s = without_prefix(symbol).to_uppercase();
        pairs.get(&s).cloned().ok_or_else(|| anyhow!("Hyperliquid does not list spot pair {symbol}"))
    }

    /// The address whose balances, orders and fills the venue keeps. An API
    /// wallet only signs; the exchange attributes its actions to the master
    /// account. Querying the wallet's own address answers empty, which made a
    /// funded account look worthless. userRole names that master.
    pub(crate) async fn hl_account_user(&self) -> Result<String> {
        let cached = self.hl_account.lock().clone();
        if !cached.is_empty() {
            return Ok(cached);
        }
        // The key's own address is the safe default if userRole is unavailable.
        // Nothing is cached until the answer is in, so that a concurrent read
        // cannot take the default for the answer.
        let mut account = self.cfg.api_key.clone();
        if let Ok(v) = self.hl_info(json!({"type": "userRole", "user": self.cfg.api_key})).await {
            let m = obj(&v);
            if str_of(m, "role").eq_ignore_ascii_case("agent") {
                let master = str_of(obj(field(m, "data")), "user");
                if !master.is_empty() {
                    account = master;
                }
            }
        }
        self.hl_account.lock().clone_from(&account);
        Ok(account)
    }

    /// Whether the account pools spot collateral for perps. Unified and
    /// portfolio-margin accounts keep all balances in the spot state, and their
    /// clearinghouseState's withdrawable is 0 even with funds available.
    pub(crate) async fn hl_unified(&self, user: &str) -> bool {
        let Ok(v) = self.hl_info(json!({"type": "userAbstraction", "user": user})).await else { return false };
        matches!(v.as_str(), Some("unifiedAccount" | "portfolioMargin" | "dexAbstraction"))
    }

    /// The first level of the l2Book snapshot, a little beyond it. levels[0] is
    /// bids and levels[1] is asks; both are sorted best-first by the venue.
    pub(crate) async fn hl_book_price(&self, symbol: &str, buy: bool) -> Result<String> {
        let coin = self.hl_wire_coin(symbol).await;
        let v = self.hl_info(json!({"type": "l2Book", "coin": coin})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid order book response"))?;
        let levels = field(m, "levels")
            .as_array()
            .filter(|l| l.len() >= 2)
            .ok_or_else(|| anyhow!("Invalid Hyperliquid order book levels"))?;
        let side = levels[usize::from(buy)]
            .as_array()
            .filter(|r| !r.is_empty())
            .ok_or_else(|| anyhow!("Hyperliquid order book side is empty"))?;
        let mut price = match str_of(obj(&side[0]), "px").parse::<f64>() {
            Ok(f) if f > 0.0 || f.is_nan() => f, // NaN is refused by the wire rounding
            _ => bail!("Invalid Hyperliquid order book price"),
        };
        price *= if buy { 1.0 + HL_MARKET_BUFFER } else { 1.0 - HL_MARKET_BUFFER };
        Ok(format!("{price:.6}"))
    }

    pub(crate) async fn hl_mid(&self, symbol: &str) -> Result<String> {
        let v = self.hl_info(json!({"type": "allMids"})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid mid-price response"))?;
        let coin = self.hl_wire_coin(symbol).await;
        let price = str_of(m, &coin);
        if !positive(&price) {
            bail!("Hyperliquid mid price is unavailable for {coin}");
        }
        Ok(price)
    }

    pub(crate) async fn hl_exchange<A: Serialize + Sync>(&self, action: &A, nonce: i64, client_id: &str) -> Result<Row> {
        #[derive(Serialize)]
        struct Envelope<'a, A> {
            action: &'a A,
            nonce: i64,
            signature: HlSignature,
        }
        let key = hl_private_key(&self.cfg.secret)?;
        let signature = hl_sign_action(&key, action, nonce, !self.cfg.demo)?;
        let body = serde_json::to_vec(&Envelope { action, nonce, signature })?;
        let request = Request::post(format!("{}/exchange", self.host), body).header("Content-Type", "application/json");
        let unknown = || anyhow::Error::from(UnknownOutcome { client_id: client_id.to_owned() });
        let resp = self.send(request).await.map_err(|_| unknown())?;
        // Not Go's: a server's failure may come after the action was taken.
        if resp.status >= 500 || resp.body.len() > 4 * 1024 * 1024 {
            return Err(unknown());
        }
        let out = match decode_json(&resp.body) {
            Some(Value::Object(m)) => m,
            Some(Value::Null) => Row::new(),
            _ => return Err(unknown()),
        };
        let refused = |code: String, message: String| {
            anyhow::Error::from(APIError { exchange: Exchange::Hyperliquid, code, message: self.redact(&message) })
        };
        if !(200..300).contains(&resp.status) || str_of(&out, "status").eq_ignore_ascii_case("err") {
            return Err(refused(resp.status.to_string(), first_text(&out, &["message", "response"])));
        }
        // Not Go's: only "ok" says it was taken; `{}` or `null` says nothing.
        if !str_of(&out, "status").eq_ignore_ascii_case("ok") {
            return Err(unknown());
        }
        // The envelope can be "ok" while an individual order is rejected.
        // Surface that as an explicit APIError so callers never report a
        // rejected order as placed. This is the same check for place, cancel
        // and protective orders.
        if let Err(e) = hl_order_status(&out) {
            return Err(refused("order_rejected".into(), e.to_string()));
        }
        Ok(out)
    }

    pub(crate) async fn hl_balances(&self) -> Result<Vec<Balance>> {
        let user = self.hl_account_user().await?;
        if self.cfg.market == Market::Spot || self.hl_unified(&user).await {
            return self.hl_spot_balances(&user).await;
        }
        let v = self.hl_info(json!({"type": "clearinghouseState", "user": user})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid account response"))?;
        let free = first_text(m, &["withdrawable"]);
        let total = str_of(obj(field(m, "marginSummary")), "accountValue");
        if !number(&free) || !number(&total) {
            bail!("Invalid Hyperliquid balance amount");
        }
        let locked = add(&total, &format!("-{free}"));
        Ok(vec![Balance { asset: "USDC".into(), free, total, locked }])
    }

    /// spotClearinghouseState. Unified accounts keep their perp collateral here
    /// too; spot accounts read it unconditionally.
    pub(crate) async fn hl_spot_balances(&self, user: &str) -> Result<Vec<Balance>> {
        let v = self.hl_info(json!({"type": "spotClearinghouseState", "user": user})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid spot account response"))?;
        let mut out = Vec::new();
        for r in query_rows(field(m, "balances"))? {
            let coin = str_of(r, "coin").to_uppercase();
            let total = str_of(r, "total");
            let hold = str_of(r, "hold");
            if coin.is_empty() || !number(&total) {
                continue;
            }
            let mut free = String::new();
            if self.cfg.market != Market::Spot {
                // Perp collateral can include spot coins held by the
                // clearinghouse; the risk engine's post-maintenance amount is
                // the usable margin.
                let token = str_of(r, "token");
                let available = field(m, "tokenToAvailableAfterMaintenance").as_array().into_iter().flatten();
                free = available
                    .filter_map(|row| match row.as_array().map(Vec::as_slice) {
                        Some([id, amount]) => Some((scalar(id), scalar(amount))),
                        _ => None,
                    })
                    .find(|(id, amount)| *id == token && number(amount))
                    .map(|(_, amount)| amount)
                    .unwrap_or_default();
            }
            if free.is_empty() {
                // A spot BUY may only spend coins that are not held as
                // collateral. tokenToAvailableAfterMaintenance is larger for
                // unified accounts but the exchange still rejects spot orders
                // against held coins.
                free = match subtract_decimal(&total, &hold) {
                    Some(d) if positive(&d) => d,
                    Some(_) => "0".into(),
                    None => total.clone(),
                };
            }
            out.push(Balance { asset: coin, free, locked: hold, total });
        }
        Ok(out)
    }

    pub(crate) async fn hl_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        // frontendOpenOrders carries isTrigger/triggerPx/orderType for resting
        // TP/SL orders; plain openOrders omits them, so stops read back as
        // ordinary limit orders and ReplaceProtection could not find them.
        let kind = if history { "userFills" } else { "frontendOpenOrders" };
        let user = self.hl_account_user().await?;
        let v = self.hl_info(json!({"type": kind, "user": user})).await?;
        let native = symbol.to_uppercase();
        let native = without_prefix(&native);
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let coin = str_of(r, "coin");
            if !symbol.is_empty()
                && native != hl_native_symbol(&coin)
                && hl_coin(symbol).to_lowercase() != coin.to_lowercase()
            {
                continue;
            }
            out.push(hl_order_from_info(r, history));
        }
        Ok(out)
    }

    pub(crate) async fn hl_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let user = self.hl_account_user().await?;
        let v = self.hl_info(json!({"type": "clearinghouseState", "user": user})).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Hyperliquid account response"))?;
        let rows = query_rows(field(m, "assetPositions"))?;
        // clearinghouseState has an entry price but no mark price; allMids
        // supplies the current one that protection orders are measured from.
        let mids = self.hl_info(json!({"type": "allMids"})).await.unwrap_or_default();
        let mids = obj(&mids);
        let mut out = Vec::new();
        for r in rows {
            let p = obj(field(r, "position"));
            let coin = str_of(p, "coin");
            if coin.is_empty() || !symbol.is_empty() && hl_coin(symbol) != coin {
                continue;
            }
            let size = str_of(p, "szi");
            if !number(&size) || !nonzero(&size) {
                continue;
            }
            let lev = obj(field(p, "leverage"));
            let mut mark = first_text(p, &["markPx"]);
            if mark.is_empty() {
                mark = str_of(mids, &coin);
            }
            out.push(Position {
                symbol: format!("{coin}USDT"),
                side: if size.starts_with('-') { "short" } else { "long" }.into(),
                amount: abs(&size).into(),
                entry_price: str_of(p, "entryPx"),
                mark_price: mark,
                unrealized_pnl: str_of(p, "unrealizedPnl"),
                margin_mode: str_of(lev, "type").to_lowercase(),
                position_side: "net".into(),
                leverage: str_of(lev, "value"),
                liquidation_price: first_text(p, &["liquidatedPx", "liquidationPx", "liquidationPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// The wire asset id and base-coin size decimals for either market. Spot
    /// asset ids are 10000 + spotMeta index.
    pub(crate) async fn hl_asset_for(&self, symbol: &str) -> Result<(i64, i64)> {
        if self.cfg.market == Market::Spot {
            let p = self.hl_spot_asset(symbol).await?;
            return Ok((p.asset, p.sz_decimals));
        }
        let coins = self.hl_meta().await?;
        let asset = hl_asset(&coins, symbol)
            .ok_or_else(|| anyhow!("Hyperliquid does not list {}", hl_coin(symbol)))?;
        Ok((asset, coins.iter().find(|c| c.asset == asset).map_or(0, |c| c.decimals)))
    }

    pub(crate) async fn hl_place(&self, r: OrderRequest) -> Result<Order> {
        let (asset, sz_decimals) = self.hl_asset_for(&r.symbol).await?;
        let buy = r.side == "buy";
        let mut price = r.price.clone();
        let mut tif = "Gtc";
        if r.kind == "market" {
            // There is no native market order: an IOC limit emulates one,
            // priced a small buffer beyond the top of the book.
            price = match self.hl_book_price(&r.symbol, buy).await {
                Ok(p) => p,
                Err(e) => {
                    // The public book endpoint can be briefly unavailable.
                    // Fall back to the mid price rather than dropping an exit
                    // signal.
                    let Ok(mid) = self.hl_mid(&r.symbol).await else { return Err(e) };
                    let mut m = match mid.parse::<f64>() {
                        Ok(m) if m > 0.0 => m,
                        _ => bail!("Invalid Hyperliquid mid price"),
                    };
                    m *= if buy { 1.0 + HL_MARKET_SLIPPAGE } else { 1.0 - HL_MARKET_SLIPPAGE };
                    format!("{m:.6}")
                }
            };
            tif = "Ioc";
        }
        let spot = self.cfg.market == Market::Spot;
        let price = if spot {
            hl_spot_wire_price(&price, sz_decimals)?
        } else {
            hl_wire_price(&price, sz_decimals)?
        };
        let mut amount = r.amount.clone();
        if spot && buy && r.quantity_unit == "quote" {
            amount = match divide_decimal(&amount, &price, 12) {
                Some(converted) if positive(&converted) => converted,
                _ => bail!("Invalid Hyperliquid spot quote amount"),
            };
        }
        let size = hl_wire_size(&amount, sz_decimals)?;
        let action = HlOrderAction {
            kind: "order".into(),
            grouping: "na".into(),
            orders: vec![HlOrderWire {
                asset,
                is_buy: buy,
                price,
                size,
                reduce_only: r.reduce_only,
                order_type: HlOrderType { limit: Some(HlOrderTypeLimit { tif: tif.into() }), trigger: None },
                cloid: hl_cloid(&r.client_id),
            }],
        };
        self.hl_exchange(&action, self.now().timestamp_millis(), &r.client_id).await?;
        Ok(complete_order(Order { client_id: r.client_id.clone(), ..Default::default() }, &r))
    }

    pub(crate) async fn hl_cancel(&self, o: &Order) -> Result<()> {
        let (asset, _) = self.hl_asset_for(&o.symbol).await?;
        let action = if let Some(cloid) = hl_cloid(&o.client_id) {
            // Hyperliquid expects by-cloid cancels inside the `cancels` array
            // with {asset, cloid} items (ccxt reference). A separate `byCloid`
            // key is rejected as an unknown field.
            HlCancelAction {
                kind: "cancelByCloid".into(),
                cancels: vec![HlCancelEntry::ByCloid(HlCancelByCloid { asset, cloid })],
            }
        } else {
            let order_id = o.id.parse().map_err(|_| anyhow!("Hyperliquid order ID is invalid"))?;
            HlCancelAction { kind: "cancel".into(), cancels: vec![HlCancelEntry::ByOrder(HlCancel { asset, order_id })] }
        };
        self.hl_exchange(&action, self.now().timestamp_millis(), &o.client_id).await?;
        Ok(())
    }

    pub(crate) async fn hl_protect(&self, p: &Position, trigger: &str, kind: &str, id: &str) -> Result<Order> {
        if self.cfg.market == Market::Spot {
            bail!("Hyperliquid spot has no position protection");
        }
        let (asset, sz_decimals) = self.hl_asset_for(&p.symbol).await?;
        let price = hl_wire_price(trigger, sz_decimals)?;
        let size = hl_wire_float(&p.amount)?;
        let tpsl = if kind == "take_profit" { "tp" } else { "sl" };
        let action = HlOrderAction {
            kind: "order".into(),
            grouping: "positionTpsl".into(),
            // A trigger order still carries a wire limit price. Sending "0" is
            // rejected as an invalid price; the rounded trigger price is valid
            // and is only the post-trigger bound of the market order.
            orders: vec![HlOrderWire {
                asset,
                is_buy: p.side == "short",
                price: price.clone(),
                size,
                reduce_only: true,
                order_type: HlOrderType {
                    limit: None,
                    trigger: Some(HlOrderTypeTrigger { is_market: true, trigger_px: price, tpsl: tpsl.into() }),
                },
                cloid: hl_cloid(id),
            }],
        };
        self.hl_exchange(&action, self.now().timestamp_millis(), id).await?;
        let mut o = Order {
            client_id: id.into(),
            algo: true,
            kind: kind.into(),
            trigger_price: trigger.into(),
            symbol: p.symbol.clone(),
            reduce_only: true,
            ..Default::default()
        };
        set_exit_trigger(&mut o);
        Ok(o)
    }

    pub(crate) async fn hl_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let mut out = Vec::new();
        for p in self.hl_positions(symbol).await? {
            append_leverage(&mut out, &p.symbol, &p.margin_mode, "net", &p.leverage);
        }
        Ok(out)
    }
}

/// A bare JSON value as text, as `str_of` reads a member.
fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn hl_coin(symbol: &str) -> String {
    let s = symbol.to_uppercase();
    s.strip_suffix("USDT").map(str::to_owned).unwrap_or(s)
}

/// Maps a venue coin back to the exchange-native symbol the trading layer
/// validates: PURR/USDC -> PURRUSDC, BTC -> BTCUSDT.
pub(crate) fn hl_native_symbol(coin: &str) -> String {
    if coin.contains('/') {
        coin.to_uppercase().replace('/', "")
    } else {
        coin.to_uppercase() + "USDT"
    }
}

pub(crate) fn hl_asset(coins: &[HlUniverse], symbol: &str) -> Option<i64> {
    let coin = hl_coin(symbol);
    coins.iter().find(|c| c.name == coin).map(|c| c.asset)
}

/// Maps OpenBar's client ID ("ob" + 24 hex) onto Hyperliquid's 16-byte cloid
/// (0x + 32 hex). It must be deterministic so a later cancel derives the same
/// cloid as the original order; "" has none.
pub(crate) fn hl_cloid(id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let lower = id.to_lowercase();
    if lower.len() == 34 && lower.strip_prefix("0x").is_some_and(|h| hex::decode(h).is_ok()) {
        return Some(lower);
    }
    if let Ok(b) = hex::decode(lower.strip_prefix("ob").unwrap_or(&lower))
        && b.len() == 16
    {
        return Some(format!("0x{}", hex::encode(b)));
    }
    // Deterministic 16-byte digest of the client ID.
    Some(format!("0x{}", hex::encode(&keccak256(&[id.as_bytes()])[..16])))
}

/// Inspects the per-action result nested at response.data.statuses[]. The
/// envelope "status" is "ok" even when an individual order was rejected. A
/// status row may be an object (resting/filled/error) or a plain string
/// ("success", "waiting", or an error message), depending on the action type.
pub(crate) fn hl_order_status(o: &Row) -> Result<()> {
    let data = obj(field(obj(field(o, "response")), "data"));
    // Some actions carry no per-order statuses.
    for raw in field(data, "statuses").as_array().into_iter().flatten() {
        match raw {
            Value::String(msg) => {
                // waitingForTrigger is the venue's success state for a TP/SL
                // order that is armed but has not fired yet.
                if !matches!(msg.to_lowercase().as_str(), "success" | "waiting" | "ok" | "waitingfortrigger" | "triggered")
                {
                    bail!("{msg}");
                }
            }
            Value::Object(m) => {
                let msg = str_of(m, "error");
                if !msg.is_empty() {
                    bail!("{msg}");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn hl_order_from_info(r: &Row, history: bool) -> Order {
    let mut o = Order {
        id: str_of(r, "oid"),
        client_id: str_of(r, "cloid"),
        symbol: hl_native_symbol(&str_of(r, "coin")),
        side: str_of(r, "side").to_lowercase(),
        kind: str_of(r, "orderType").to_lowercase(),
        amount: str_of(r, "sz"),
        price: first_text(r, &["limitPx", "px"]),
        filled: str_of(r, "filledSz"),
        status: str_of(r, "status"),
        time: str_of(r, "timestamp"),
        reduce_only: str_of(r, "reduceOnly") == "true",
        trigger_price: str_of(r, "triggerPx"),
        ..Default::default()
    };
    // openOrders uses "b"/"s"; userFills uses "B"/"A".
    match o.side.as_str() {
        "b" => o.side = "buy".into(),
        "s" | "a" => o.side = "sell".into(),
        _ => {}
    }
    if o.time.is_empty() {
        o.time = str_of(r, "time");
    }
    if o.kind.is_empty() {
        // openOrders rows carry only coin/limitPx/sz/origSz/side/oid: every
        // resting order is a limit.
        o.kind = if history { "market" } else { "limit" }.into();
    }
    if history {
        o.status = "filled".into();
        o.avg_price = str_of(r, "px");
        o.filled.clone_from(&o.amount);
        return o;
    }
    if o.status.is_empty() {
        o.status = "open".into();
    }
    if o.filled.is_empty() {
        o.filled = "0".into();
        let original = str_of(r, "origSz");
        if number(&original)
            && number(&o.amount)
            && let Some(filled) = subtract_decimal(&original, &o.amount)
            && positive(&filled)
        {
            o.filled = filled;
        }
    }
    // frontendOpenOrders marks resting TP/SL with isTrigger and triggerPx.
    // Without this, a protective order read back as a plain limit and
    // ReplaceProtection could not match it, leaving a second stop on the venue.
    // Ordinary limits carry triggerPx:"0.0", which is not a trigger.
    if !positive(&o.trigger_price) {
        o.trigger_price.clear();
    }
    if str_of(r, "isTrigger") == "true" || positive(&o.trigger_price) {
        o.algo = true;
        // frontendOpenOrders spells the kind out: "Stop Market", "Take Profit
        // Limit", ...
        o.kind = if o.kind.contains("take profit") { "take_profit" } else { "stop_loss" }.into();
        set_exit_trigger(&mut o);
    }
    o
}

#[cfg(test)]
mod tests;
