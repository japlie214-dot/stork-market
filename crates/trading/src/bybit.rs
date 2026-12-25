//! Bybit V5. It follows the same safety rules as the other venues: client
//! order IDs (orderLinkId) are used for acknowledgement checks, and unknown
//! write outcomes are reconciled by ID before a caller retries.

use std::collections::HashSet;

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value};

use crate::{
    binance::history_limit,
    client::{Client, Row, Values, close_side, field, first_text, obj, query_rows, str_of, values},
    entry::{complete_order, exit_kind, set_exit_trigger},
    leverage::{LeverageSetting, append_leverage},
    types::*,
};

impl Client {
    pub(crate) async fn bybit_balances(&self) -> Result<Vec<Balance>> {
        let spot = self.cfg.market == Market::Spot;
        let account = if spot { "SPOT" } else { "UNIFIED" };
        let path = "/v5/account/wallet-balance";
        let mut result = self.request("GET", path, values(&[("accountType", account)]), None, "").await;
        if spot && result.as_ref().is_err_and(|e| e.to_string().to_lowercase().contains("unified")) {
            // Unified trading accounts hold spot coins too but reject
            // accountType=SPOT with 10001. Retry once with UNIFIED instead of
            // failing every spot query.
            result = self.request("GET", path, values(&[("accountType", "UNIFIED")]), None, "").await;
        }
        let v = result?;
        let mut out = Vec::new();
        for r in bybit_rows(&v)? {
            // The V5 wallet-balance response nests per-coin rows under
            // result.list[].coin[]. Older/test fixtures used a flat row.
            // Support both shapes so a real UNIFIED account parses correctly.
            let mut coins: Vec<&Row> = match query_rows(field(r, "coin")) {
                Ok(rows) => rows.into_iter().filter(|c| !str_of(c, "coin").is_empty()).collect(),
                Err(_) => Vec::new(),
            };
            if coins.is_empty() {
                coins.push(r);
            }
            for c in coins {
                let mut b = Balance {
                    asset: str_of(c, "coin"),
                    // UNIFIED accounts may leave availableToWithdraw blank
                    // while reporting walletBalance / equity.
                    // `bybit_free_balance` subtracts reserved margin so the
                    // free amount is not overstated.
                    free: bybit_free_balance(c),
                    locked: str_of(c, "locked"),
                    total: first_text(c, &["equity", "walletBalance"]),
                };
                if b.asset.is_empty() || !number(&b.free) || !number(&b.total) {
                    bail!("Invalid Bybit balance row");
                }
                if b.locked.is_empty() {
                    b.locked = "0".into();
                }
                out.push(b);
            }
        }
        Ok(out)
    }

    pub(crate) async fn bybit_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let base = if history { "/v5/order/history" } else { "/v5/order/realtime" };
        let perpetual = self.cfg.market == Market::Perpetual;
        let mut q = values(&[("category", bybit_category(self)), ("limit", history_limit(history))]);
        if !symbol.is_empty() {
            q.set("symbol", symbol);
        } else if perpetual {
            // Bybit linear order pages need symbol or settleCoin.
            q.set("settleCoin", "USDT");
        }
        let v = self.request("GET", base, q.clone(), None, "").await?;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for r in bybit_rows(&v)? {
            if str_of(r, "orderId").is_empty() || str_of(r, "symbol").is_empty() {
                bail!("Invalid Bybit order row");
            }
            let o = bybit_order(r);
            if seen.insert(format!("{}:{}", o.id, o.client_id)) {
                out.push(o);
            }
        }
        // Bybit keeps conditional exits in a separate order stream.
        if perpetual {
            q.set("stopOrder", "true");
            let v = self.request("GET", base, q, None, "").await?;
            for r in bybit_rows(&v)? {
                if str_of(r, "orderId").is_empty() {
                    continue;
                }
                let o = bybit_order(r);
                if seen.insert(format!("{}:{}", o.id, o.client_id)) {
                    out.push(o);
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn bybit_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let mut q = values(&[("category", "linear"), ("symbol", symbol)]);
        if symbol.is_empty() {
            // Bybit requires one of symbol / settleCoin on linear positions.
            q.set("settleCoin", "USDT");
        }
        let v = self.request("GET", "/v5/position/list", q, None, "").await?;
        let mut out = Vec::new();
        for r in bybit_rows(&v)? {
            let size = str_of(r, "size");
            if str_of(r, "symbol").is_empty() || !number(&size) || !nonzero(&size) {
                continue;
            }
            let side = if str_of(r, "side").eq_ignore_ascii_case("sell") { "short" } else { "long" };
            let mut mode = str_of(r, "marginMode").to_lowercase();
            if mode != "cross" && mode != "isolated" {
                mode = "cross".into();
            }
            out.push(Position {
                symbol: str_of(r, "symbol"),
                side: side.into(),
                amount: size,
                entry_price: str_of(r, "avgPrice"),
                mark_price: str_of(r, "markPrice"),
                unrealized_pnl: str_of(r, "unrealisedPnl"),
                margin_mode: mode,
                position_side: bybit_position_side(&str_of(r, "positionIdx")),
                leverage: str_of(r, "leverage"),
                liquidation_price: first_text(r, &["liqPrice", "liquidationPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    pub(crate) async fn bybit_place(&self, r: OrderRequest) -> Result<Order> {
        let order_type = match r.kind.as_str() {
            "market" => "Market",
            "limit" => "Limit",
            _ => "",
        };
        let mut body = object(&[
            ("category", bybit_category(self)),
            ("symbol", &r.symbol),
            ("side", &bybit_side(&r.side)),
            ("orderType", order_type),
            ("qty", &r.amount),
            ("orderLinkId", &r.client_id),
            ("timeInForce", "GTC"),
        ]);
        body.insert("reduceOnly".into(), r.reduce_only.into());
        if r.kind == "limit" {
            body.insert("price".into(), r.price.clone().into());
        }
        if self.cfg.market == Market::Spot && r.kind == "market" {
            // Bybit spot market orders default to marketUnit=quoteCoin (the
            // qty is the quote spend). A qty expressed in base coins must say
            // so, otherwise the order spends the base number in quote currency
            // and the filled size is off by a price factor.
            let unit = if r.quantity_unit == "quote" { "quoteCoin" } else { "baseCoin" };
            body.insert("marketUnit".into(), unit.into());
        }
        if self.cfg.market == Market::Perpetual {
            // One-way accounts reject a non-zero positionIdx; hedge accounts
            // require one. Query the mode instead of always sending long/short.
            let mut idx = "0".to_owned();
            if self.bybit_position_mode(&r.symbol).await.is_ok_and(|mode| mode == "hedge") {
                let held = Position { position_side: r.position_side.clone(), ..Default::default() };
                idx = bybit_position_idx(&held, &r.side);
            }
            body.insert("positionIdx".into(), idx.into());
            for (key, value) in [
                ("marginMode", &r.margin_mode),
                ("stopLoss", &r.attached.stop_loss),
                ("takeProfit", &r.attached.take_profit),
            ] {
                if !value.is_empty() {
                    body.insert(key.into(), value.clone().into());
                }
            }
        }
        let body = Some(Value::Object(body));
        let v = self.request("POST", "/v5/order/create", Values::default(), body, &r.client_id).await?;
        let ack = self.acknowledged(&v, "orderId", "orderLinkId", &r.client_id, true)?;
        let o = Order { id: str_of(ack, "orderId"), client_id: r.client_id.clone(), ..Default::default() };
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn bybit_cancel(&self, o: &Order) -> Result<()> {
        let mut body = object(&[("category", bybit_category(self)), ("symbol", &o.symbol)]);
        if !o.id.is_empty() {
            body.insert("orderId".into(), o.id.clone().into());
        } else {
            body.insert("orderLinkId".into(), o.client_id.clone().into());
        }
        let body = Some(Value::Object(body));
        let v = self.request("POST", "/v5/order/cancel", Values::default(), body, &o.client_id).await?;
        self.acknowledged(&v, "orderId", "orderLinkId", &o.client_id, o.id.is_empty())?;
        Ok(())
    }

    pub(crate) async fn bybit_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let mut trigger_direction = if p.side == "short" { "1" } else { "2" };
        if (kind == "stop_loss" && p.side == "short") || (kind == "take_profit" && p.side == "long") {
            trigger_direction = "1";
        }
        if (kind == "stop_loss" && p.side == "long") || (kind == "take_profit" && p.side == "short") {
            trigger_direction = "2";
        }
        let side = close_side(p);
        // One-way accounts reject a non-zero positionIdx; hedge accounts
        // require one. Match `bybit_place` by querying the account mode instead
        // of always deriving long/short from the position side.
        let mut idx = "0".to_owned();
        if self.bybit_position_mode(&p.symbol).await.is_ok_and(|mode| mode == "hedge") {
            idx = bybit_position_idx(p, side);
        }
        let mut body = object(&[
            ("category", "linear"),
            ("symbol", &p.symbol),
            ("side", &bybit_side(side)),
            ("orderType", "Market"),
            ("qty", &p.amount),
            ("triggerPrice", price),
            ("triggerDirection", trigger_direction),
            ("timeInForce", "GTC"),
            ("orderLinkId", id),
            ("positionIdx", &idx),
        ]);
        body.insert("reduceOnly".into(), true.into());
        body.insert("closeOnTrigger".into(), true.into());
        let body = Some(Value::Object(body));
        let v = self.request("POST", "/v5/order/create", Values::default(), body, id).await?;
        let ack = self.acknowledged(&v, "orderId", "orderLinkId", id, true)?;
        let mut o = Order {
            id: str_of(ack, "orderId"),
            client_id: id.into(),
            algo: true,
            kind: kind.into(),
            trigger_price: price.into(),
            symbol: p.symbol.clone(),
            side: side.into(),
            reduce_only: true,
            ..Default::default()
        };
        set_exit_trigger(&mut o);
        Ok(o)
    }

    /// The leverage the account has set, off position/list: asked for a symbol,
    /// Bybit returns its rows even when flat. Go reads the instrument's largest
    /// (leverageFilter.maxLeverage) instead, which sizes a share of the funds
    /// several times too large. Not told: left out, and sizing takes 1x.
    pub(crate) async fn bybit_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let mut q = values(&[("category", "linear"), ("symbol", symbol)]);
        if symbol.is_empty() {
            q.set("settleCoin", "USDT");
        }
        let v = self.request("GET", "/v5/position/list", q, None, "").await?;
        let mut out: Vec<LeverageSetting> = Vec::new();
        for row in bybit_rows(&v)? {
            let sym = str_of(row, "symbol").to_uppercase();
            if !symbol.is_empty() && sym != symbol.to_uppercase() {
                continue;
            }
            let side = match str_of(row, "positionIdx").as_str() {
                "1" => "long",
                "2" => "short",
                _ => "net",
            };
            append_leverage(&mut out, &sym, "", side, &str_of(row, "leverage"));
        }
        // Callers take a symbol's first: with the two sides set apart, the
        // smaller never sizes beyond what was asked.
        out.sort_by(|a, b| a.symbol.cmp(&b.symbol).then(a.value.total_cmp(&b.value)));
        Ok(out)
    }

    /// Reads the mode off position/list; /v5/account/info has no position mode.
    /// Asked for a symbol, Bybit returns its rows even when flat: idx 0 in
    /// one-way mode, idx 1 and 2 in hedge mode. Asked by settleCoin alone it
    /// lists only open positions, so a flat account reads as one-way.
    pub(crate) async fn bybit_position_mode(&self, symbol: &str) -> Result<String> {
        let q = if symbol.is_empty() {
            values(&[("category", "linear"), ("settleCoin", "USDT")])
        } else {
            values(&[("category", "linear"), ("symbol", symbol)])
        };
        let v = self.request("GET", "/v5/position/list", q, None, "").await?;
        let hedged = bybit_rows(&v)?.iter().any(|r| matches!(str_of(r, "positionIdx").as_str(), "1" | "2"));
        Ok(if hedged { "hedge" } else { "net" }.into())
    }
}

fn object(fields: &[(&str, &str)]) -> Map<String, Value> {
    fields.iter().map(|&(k, v)| (k.to_owned(), v.into())).collect()
}

pub(crate) fn bybit_rows(v: &Value) -> Result<Vec<&Row>> {
    let m = v.as_object().ok_or_else(|| anyhow!("Invalid Bybit response object"))?;
    match m.get("list") {
        Some(list) => query_rows(list),
        None => Ok(Vec::new()),
    }
}

pub(crate) fn bybit_category(c: &Client) -> &'static str {
    if c.cfg.market == Market::Spot { "spot" } else { "linear" }
}

pub(crate) fn bybit_side(side: &str) -> String {
    if side.eq_ignore_ascii_case("buy") { "Buy" } else { "Sell" }.into()
}

pub(crate) fn bybit_side_back(side: &str) -> String {
    side.to_lowercase()
}

pub(crate) fn bybit_position_side(idx: &str) -> String {
    match idx {
        "1" => "long",
        "2" => "short",
        _ => "net",
    }
    .into()
}

pub(crate) fn bybit_position_idx(p: &Position, side: &str) -> String {
    let idx = match p.position_side.as_str() {
        "long" => "1",
        "short" => "2",
        _ if side.eq_ignore_ascii_case("buy") => "1",
        _ => "2",
    };
    idx.into()
}

/// The spendable balance of a unified account. Its coin rows leave
/// availableToWithdraw empty and may omit availableBalance entirely;
/// walletBalance/equity alone would overstate the amount usable for spot orders
/// because open orders and positions reserve margin.
pub(crate) fn bybit_free_balance(row: &Row) -> String {
    let v = first_text(row, &["availableToWithdraw", "availableBalance", "free"]);
    if !v.is_empty() && number(&v) {
        return v;
    }
    let mut free = first_text(row, &["walletBalance", "equity"]);
    if free.is_empty() || !number(&free) {
        return String::new();
    }
    for key in ["totalOrderIM", "totalPositionIM"] {
        let reserved = str_of(row, key);
        if number(&reserved)
            && let Some(rest) = subtract_decimal(&free, &reserved)
        {
            free = rest;
        }
    }
    free
}

pub(crate) fn bybit_order(r: &Row) -> Order {
    let mut o = Order {
        id: first_text(r, &["orderId"]),
        client_id: str_of(r, "orderLinkId"),
        symbol: str_of(r, "symbol"),
        side: bybit_side_back(&str_of(r, "side")),
        kind: str_of(r, "orderType").to_lowercase(),
        amount: first_text(r, &["qty"]),
        price: str_of(r, "price"),
        avg_price: str_of(r, "avgPrice"),
        filled: str_of(r, "cumExecQty"),
        status: str_of(r, "orderStatus").to_lowercase(),
        trigger_price: str_of(r, "triggerPrice"),
        time: first_text(r, &["createTime", "updatedTime"]),
        reduce_only: str_of(r, "reduceOnly") == "true",
        ..Default::default()
    };
    // Exits attached with tpslMode read back as StopLoss/TakeProfit. Protect's
    // trigger-price orders read back as Stop for both kinds; which way the
    // trigger fires (triggerDirection 1 rise, 2 fall) tells them apart.
    let protective = match str_of(r, "stopOrderType").to_lowercase().as_str() {
        "stoploss" => {
            o.kind = "stop_loss".into();
            true
        }
        "takeprofit" => {
            o.kind = "take_profit".into();
            true
        }
        "stop" => {
            if o.reduce_only {
                o.kind = exit_kind(&o.side, str_of(r, "triggerDirection") == "1").into();
            }
            o.reduce_only
        }
        _ => false,
    };
    if protective {
        o.algo = true;
        if o.amount.is_empty() {
            o.amount = str_of(r, "qty");
        }
        set_exit_trigger(&mut o);
    }
    if o.filled.is_empty() {
        o.filled = "0".into();
    }
    o
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{TimeZone, Utc};
    use parking_lot::Mutex;
    use rb_net::{Request, Stub};
    use serde_json::json;

    use super::*;
    use crate::{entry::is_protection_type, testutil::*};

    fn client(
        market: Market,
        answer: impl Fn(&Request) -> rb_net::Result<rb_net::Response> + Send + Sync + 'static,
    ) -> Client {
        wire_client(Exchange::Bybit, market, answer)
    }

    fn order(side: &str, kind: &str, amount: &str, price: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "BTCUSDT".into(),
            side: side.into(),
            kind: kind.into(),
            amount: amount.into(),
            price: price.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn text(v: &Value, key: &str) -> String {
        v[key].as_str().unwrap_or_default().to_owned()
    }

    /// A live-host account with its own clock endpoint, the local clock fixed
    /// at 1700000000.
    fn clocked(answer: impl Fn(&Request) -> rb_net::Result<rb_net::Response> + Send + Sync + 'static) -> Client {
        let cfg = Config {
            exchange: Exchange::Bybit,
            market: Market::Perpetual,
            api_key: "k".into(),
            secret: "s".into(),
            ..Default::default()
        };
        let mut c = Client::new(cfg, Stub::http(answer)).unwrap();
        c.now = Arc::new(|| Utc.timestamp_opt(1_700_000_000, 0).unwrap());
        c
    }

    // Bybit rejects a signed request when the local clock is outside
    // recvWindow. The adapter must learn the venue's clock from
    // /v5/market/time, apply the offset to the signed timestamp, and retry once
    // after a 10002 rejection.
    #[tokio::test]
    async fn clock_offset_and_timestamp_retry() {
        let stamps = Arc::new(Mutex::new(Vec::new()));
        let seen = stamps.clone();
        let c = clocked(move |r| match path_of(r).as_str() {
            "/v5/market/time" => reply(r#"{"retCode":0,"result":{"time":"1700000008000"}}"#),
            "/v5/position/list" => {
                let mut seen = seen.lock();
                seen.push(r.get_header("X-BAPI-TIMESTAMP").unwrap_or_default().to_owned());
                reply(if seen.len() == 1 {
                    r#"{"retCode":10002,"retMsg":"server timestamp out of range"}"#
                } else {
                    r#"{"retCode":0,"result":{"list":[]}}"#
                })
            }
            other => panic!("unexpected request {other}"),
        });
        c.positions("").await.unwrap();
        assert_eq!(*stamps.lock(), ["1700000008000", "1700000008000"]);
    }

    // Binance keeps the same clock discipline with error -1021. The venue
    // rejected the timestamp before accepting the cancel, so resending is safe.
    #[tokio::test]
    async fn binance_clock_offset_and_timestamp_retry() {
        let stamps = Arc::new(Mutex::new(Vec::new()));
        let seen = stamps.clone();
        let cfg = Config {
            exchange: Exchange::Binance,
            market: Market::Spot,
            api_key: "k".into(),
            secret: "s".into(),
            ..Default::default()
        };
        let http = Stub::http(move |r| match path_of(r).as_str() {
            "/api/v3/time" => reply(r#"{"serverTime":1700000008000}"#),
            "/api/v3/order" => {
                let mut seen = seen.lock();
                seen.push(query(r, "timestamp"));
                if seen.len() == 1 {
                    Ok(rb_net::Response::status(
                        400,
                        r#"{"code":-1021,"msg":"Timestamp for this request is outside of the recvWindow."}"#,
                    ))
                } else {
                    reply(r#"{"orderId":1,"symbol":"BTCUSDT","status":"CANCELED"}"#)
                }
            }
            other => panic!("unexpected request {other}"),
        });
        let mut c = Client::new(cfg, http).unwrap();
        c.now = Arc::new(|| Utc.timestamp_opt(1_700_000_000, 0).unwrap());
        c.cancel(&Order { id: "1".into(), symbol: "BTCUSDT".into(), ..Default::default() }).await.unwrap();
        assert_eq!(*stamps.lock(), ["1700000008000", "1700000008000"]);
    }

    #[tokio::test]
    async fn get_signature_preimage() {
        let captured = Arc::new(Mutex::new(String::new()));
        let got = captured.clone();
        let c = clocked(move |r| match path_of(r).as_str() {
            "/v5/market/time" => Err(rb_net::NetError::Io("no time route".into())),
            _ => {
                *got.lock() = r.get_header("X-BAPI-SIGN").unwrap_or_default().to_owned();
                reply(r#"{"retCode":0,"result":{"list":[]}}"#)
            }
        });
        c.balances().await.unwrap();
        // HMAC_SHA256(secret, timestamp + apiKey + recvWindow + queryString):
        // the path is NOT in the preimage.
        let want = hex::encode(crate::client::mac("s", "1700000000000k5000accountType=UNIFIED"));
        assert_eq!(*captured.lock(), want);
    }

    #[tokio::test]
    async fn full_flow() {
        let c = client(Market::Perpetual, |r| match path_of(r).as_str() {
            "/v5/account/wallet-balance" => {
                assert!(r.get_header("X-BAPI-SIGN").is_some_and(|s| !s.is_empty()));
                reply(
                    r#"{"retCode":0,"result":{"list":[{"accountType":"UNIFIED","coin":[{"coin":"USDT","availableToWithdraw":"100","walletBalance":"120","locked":"20"}]}]}}"#,
                )
            }
            "/v5/order/realtime" => reply(
                r#"{"retCode":0,"result":{"list":[{"orderId":"1","orderLinkId":"ob1","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.01","price":"60000","orderStatus":"New","createTime":"1700000000000"}]}}"#,
            ),
            "/v5/position/list" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"Buy","size":"0.01","avgPrice":"59000","markPrice":"60000","unrealisedPnl":"10","leverage":"5","marginMode":"cross","positionIdx":0}]}}"#,
            ),
            "/v5/order/create" | "/v5/order/cancel" => {
                // a cancel by order ID carries no orderLinkId to echo
                let id = text(&body(r), "orderLinkId");
                reply(format!(r#"{{"retCode":0,"result":{{"orderId":"2","orderLinkId":"{id}"}}}}"#))
            }
            other => panic!("unexpected request {other}"),
        });
        let bs = c.balances().await.unwrap();
        assert_eq!((bs.len(), bs[0].free.as_str()), (1, "100"));
        let os = c.orders("BTCUSDT", false).await.unwrap();
        assert_eq!((os.len(), os[0].id.as_str()), (1, "1"));
        let ps = c.positions("BTCUSDT").await.unwrap();
        assert_eq!((ps.len(), ps[0].side.as_str(), ps[0].mark_price.as_str()), (1, "long", "60000"));
        let o = c.place(order("buy", "market", "0.01", "", "ob2")).await.unwrap();
        assert_eq!((o.id.as_str(), o.client_id.as_str()), ("2", "ob2"));
        c.cancel(&o).await.unwrap();
        c.protect(&ps[0], "55000", "65000").await.unwrap();
    }

    // A hedge-mode account with no open position must still open: Bybit rejects
    // positionIdx=0 for hedge accounts. Asked by symbol, position/list returns
    // the idx 1 and 2 rows even when flat; asked by settleCoin alone, it lists
    // only positions larger than zero.
    #[tokio::test]
    async fn hedge_without_position_still_uses_idx() {
        let idx = Arc::new(Mutex::new(String::new()));
        let got = idx.clone();
        let c = client(Market::Perpetual, move |r| match path_of(r).as_str() {
            "/v5/position/list" if query(r, "symbol") != "BTCUSDT" => reply(r#"{"retCode":0,"result":{"list":[]}}"#),
            "/v5/position/list" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"Buy","size":"0","positionIdx":1},{"symbol":"BTCUSDT","side":"Sell","size":"0","positionIdx":2}]}}"#,
            ),
            "/v5/order/create" => {
                *got.lock() = text(&body(r), "positionIdx");
                reply(r#"{"retCode":0,"result":{"orderId":"o1","orderLinkId":"cid"}}"#)
            }
            other => panic!("unexpected request {other}"),
        });
        c.place(order("buy", "market", "0.01", "", "cid")).await.unwrap();
        assert_eq!(*idx.lock(), "1");
    }

    // Bybit reads attached stops as stopOrderType StopLoss/TakeProfit and
    // trigger conditions as Stop; all must be recognised as protective orders
    // with a canonical type so replace_protection can find and replace them.
    // Protect places both exits as Stop orders; triggerDirection (1 rise,
    // 2 fall) and the close side tell a take-profit from a stop-loss.
    #[test]
    fn protection_types() {
        for (wire, side, direction, want) in [
            ("StopLoss", "Sell", 2, "stop_loss"),
            ("TakeProfit", "Sell", 1, "take_profit"),
            ("Stop", "Sell", 2, "stop_loss"),
            ("Stop", "Sell", 1, "take_profit"),
            ("Stop", "Buy", 1, "stop_loss"),
            ("Stop", "Buy", 2, "take_profit"),
        ] {
            let row = json!({
                "orderId": "o1", "symbol": "BTCUSDT", "side": side, "reduceOnly": true, "qty": "0.01",
                "stopOrderType": wire, "triggerPrice": "55000", "triggerDirection": direction,
            });
            let o = bybit_order(obj(&row));
            assert!(o.algo && o.kind == want, "{side} {wire} {direction}: {o:?}");
            assert!(is_protection_type(&o.kind));
        }
    }

    #[tokio::test]
    async fn one_way_protect_position_idx() {
        let idx = Arc::new(Mutex::new(String::new()));
        let got = idx.clone();
        let c = client(Market::Perpetual, move |r| match path_of(r).as_str() {
            "/v5/position/list" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"Buy","size":"0.01","positionIdx":0,"markPrice":"60000","marginMode":"cross","leverage":"5"}]}}"#,
            ),
            "/v5/order/create" => {
                *got.lock() = text(&body(r), "positionIdx");
                reply(r#"{"retCode":0,"result":{"orderId":"p1","orderLinkId":"sl1"}}"#)
            }
            other => panic!("unexpected request {other}"),
        });
        let p = Position {
            symbol: "BTCUSDT".into(),
            side: "long".into(),
            amount: "0.01".into(),
            mark_price: "60000".into(),
            position_side: "net".into(),
            margin_mode: "cross".into(),
            ..Default::default()
        };
        c.protect_with_client_ids(&p, "55000", "", "sl1", "").await.unwrap();
        assert_eq!(*idx.lock(), "0");
    }

    #[tokio::test]
    async fn rejected_order_and_failed_close() {
        let close_wire = Arc::new(Mutex::new(false));
        let sent = close_wire.clone();
        let c = client(Market::Perpetual, move |r| match path_of(r).as_str() {
            "/v5/position/list" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"Buy","size":"0.01","avgPrice":"59000","markPrice":"60000","unrealisedPnl":"10","leverage":"5","marginMode":"cross","positionIdx":0}]}}"#,
            ),
            "/v5/order/create" => {
                let b = body(r);
                if b["reduceOnly"] == true && b["side"] == "Sell" {
                    *sent.lock() = true;
                }
                reply(r#"{"retCode":170123,"retMsg":"insufficient balance","result":{}}"#)
            }
            other => panic!("unexpected request {other}"),
        });
        // A definitive venue refusal is an error, never an ambiguous write.
        let rejected = |e: anyhow::Error| {
            assert!(unknown_outcome(&e).is_none(), "{e}");
            assert_eq!(api_error(&e).map(|e| e.code.as_str()), Some("170123"), "{e}");
        };
        rejected(c.place(order("buy", "limit", "0.01", "23000", "rejbybit1")).await.unwrap_err());
        let ps = c.positions("BTCUSDT").await.unwrap();
        assert_eq!(ps.len(), 1);
        rejected(c.close(&ps[0]).await.unwrap_err());
        assert!(*close_wire.lock(), "failed close was not sent as a reduce-only sell");
    }

    // Bybit spot market orders default to quote spend. A base-quantity buy must
    // explicitly set marketUnit=baseCoin or the filled size is off by a price.
    #[tokio::test]
    async fn spot_base_market_buy_uses_base_coin() {
        let unit = Arc::new(Mutex::new(String::new()));
        let got = unit.clone();
        let c = client(Market::Spot, move |r| {
            let b = body(r);
            *got.lock() = text(&b, "marketUnit");
            let id = text(&b, "orderLinkId");
            reply(format!(r#"{{"retCode":0,"result":{{"orderId":"2","orderLinkId":"{id}"}}}}"#))
        });
        c.place(order("buy", "market", "0.01", "", "ob1")).await.unwrap();
        assert_eq!(*unit.lock(), "baseCoin");
        let quote = OrderRequest { quantity_unit: "quote".into(), ..order("buy", "market", "100", "", "ob2") };
        c.place(quote).await.unwrap();
        assert_eq!(*unit.lock(), "quoteCoin");
    }

    // Real UNIFIED accounts leave availableToWithdraw blank and nest coins
    // under list[].coin[] (found during a live account smoke test).
    #[tokio::test]
    async fn unified_balance_real_shape() {
        let c = client(Market::Perpetual, |_| {
            reply(
                r#"{"retCode":0,"result":{"list":[{"accountType":"UNIFIED","coin":[{"coin":"USDT","availableToWithdraw":"","equity":"102.0566","walletBalance":"102.0566","locked":"0"}]}]}}"#,
            )
        });
        let bs = c.balances().await.unwrap();
        assert_eq!((bs.len(), bs[0].asset.as_str(), bs[0].free.as_str()), (1, "USDT", "102.0566"));
    }

    #[tokio::test]
    async fn unified_balance_subtracts_reserved_margin() {
        let c = client(Market::Spot, |_| {
            reply(
                r#"{"retCode":0,"result":{"list":[{"accountType":"UNIFIED","totalAvailableBalance":"20.84909321","coin":[{"coin":"USDT","availableToWithdraw":"","walletBalance":"102.00731486","equity":"102.13625486","totalOrderIM":"76.5678592","totalPositionIM":"4.70365389","locked":"0"}]}]}}"#,
            )
        });
        let bs = c.balances().await.unwrap();
        assert_eq!((bs.len(), bs[0].free.as_str()), (1, "20.73580177"));
    }

    #[tokio::test]
    async fn spot_falls_back_to_unified_wallet() {
        let accounts = Arc::new(Mutex::new(Vec::new()));
        let asked = accounts.clone();
        let c = client(Market::Spot, move |r| {
            let mut asked = asked.lock();
            asked.push(query(r, "accountType"));
            reply(if asked.len() == 1 {
                r#"{"retCode":10001,"retMsg":"accountType only support UNIFIED."}"#
            } else {
                r#"{"retCode":0,"result":{"list":[{"accountType":"UNIFIED","coin":[{"coin":"USDT","availableToWithdraw":"42","walletBalance":"42","locked":"0"}]}]}}"#
            })
        });
        let bs = c.balances().await.unwrap();
        assert_eq!(*accounts.lock(), ["SPOT", "UNIFIED"]);
        assert_eq!((bs.len(), bs[0].asset.as_str(), bs[0].free.as_str()), (1, "USDT", "42"));
    }

    #[tokio::test]
    async fn spot_flow() {
        let c = client(Market::Spot, |r| match path_of(r).as_str() {
            "/v5/account/wallet-balance" => {
                assert_eq!(query(r, "accountType"), "SPOT");
                reply(
                    r#"{"retCode":0,"result":{"list":[{"accountType":"UNIFIED","coin":[{"coin":"BTC","availableToWithdraw":"0.5","walletBalance":"0.6","locked":"0.1"}]}]}}"#,
                )
            }
            "/v5/order/realtime" => {
                assert_eq!(query(r, "category"), "spot");
                reply(
                    r#"{"retCode":0,"result":{"list":[{"orderId":"1","orderLinkId":"ob1","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.01","price":"60000","orderStatus":"New","createTime":"1700000000000"}]}}"#,
                )
            }
            "/v5/order/create" => {
                let b = body(r);
                assert_eq!((text(&b, "category"), text(&b, "marketUnit")), ("spot".into(), "quoteCoin".into()));
                let id = text(&b, "orderLinkId");
                reply(format!(r#"{{"retCode":0,"result":{{"orderId":"2","orderLinkId":"{id}"}}}}"#))
            }
            "/v5/order/cancel" => {
                assert_eq!(text(&body(r), "category"), "spot");
                reply(r#"{"retCode":0,"result":{"orderId":"2","orderLinkId":"ob2"}}"#)
            }
            other => panic!("unexpected request {other}"),
        });
        let bs = c.balances().await.unwrap();
        assert_eq!((bs.len(), bs[0].asset.as_str(), bs[0].free.as_str()), (1, "BTC", "0.5"));
        let os = c.orders("BTCUSDT", false).await.unwrap();
        assert_eq!((os.len(), os[0].id.as_str()), (1, "1"));
        let quote = OrderRequest { quantity_unit: "quote".into(), ..order("buy", "market", "100", "", "ob2") };
        let o = c.place(quote).await.unwrap();
        assert_eq!((o.id.as_str(), o.client_id.as_str()), ("2", "ob2"));
        c.cancel(&o).await.unwrap();
        assert!(c.positions("").await.unwrap().is_empty());
        assert!(c.account_leverages("BTCUSDT").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn history_orders() {
        let calls = Arc::new(Mutex::new(0));
        let count = calls.clone();
        let c = client(Market::Perpetual, move |r| {
            *count.lock() += 1;
            assert_eq!(path_of(r), "/v5/order/history");
            assert_eq!(query(r, "category"), "linear");
            reply(if query(r, "stopOrder") == "true" {
                r#"{"retCode":0,"result":{"list":[]}}"#
            } else {
                r#"{"retCode":0,"result":{"list":[{"orderId":"h1","orderLinkId":"ob1","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.01","price":"59000","orderStatus":"Filled","avgPrice":"59500","cumExecQty":"0.01","createTime":"1700000000000"}]}}"#
            })
        });
        let os = c.orders("BTCUSDT", true).await.unwrap();
        assert_eq!(os.len(), 1, "{os:?}");
        assert_eq!((os[0].id.as_str(), os[0].avg_price.as_str(), os[0].filled.as_str()), ("h1", "59500", "0.01"));
        assert!(*calls.lock() >= 2, "expected real and conditional order streams");
    }

    // /v5/account/info has no position mode; position/list does.
    #[tokio::test]
    async fn position_mode_and_leverage() {
        let idx = Arc::new(Mutex::new(String::new()));
        let got = idx.clone();
        let c = client(Market::Perpetual, move |r| match path_of(r).as_str() {
            "/v5/position/list" if query(r, "symbol") == "BTCUSDT" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"","size":"0","positionIdx":1,"leverage":"20"},{"symbol":"BTCUSDT","side":"","size":"0","positionIdx":2,"leverage":"10"}]}}"#,
            ),
            "/v5/position/list" => reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"ETHUSDT","side":"Buy","size":"1","positionIdx":1}]}}"#,
            ),
            "/v5/order/create" => {
                *got.lock() = text(&body(r), "positionIdx");
                reply(r#"{"retCode":0,"result":{"orderId":"o1","orderLinkId":"c1"}}"#)
            }
            other => panic!("unexpected request {other}"),
        });
        assert_eq!(c.position_mode().await.unwrap(), "hedge");
        let lv = c.account_leverages("BTCUSDT").await.unwrap();
        // Go's test expects 100, the instrument's largest: the fault itself.
        assert_eq!((lv.len(), lv[0].value, lv[1].value), (2, 10.0, 20.0));
        c.place(order("buy", "limit", "0.001", "20000", "c1")).await.unwrap();
        assert_eq!(*idx.lock(), "1");
    }

    #[tokio::test]
    async fn positions_show_the_liquidation_price() {
        let c = client(Market::Perpetual, |_| {
            reply(
                r#"{"retCode":0,"result":{"list":[{"symbol":"BTCUSDT","side":"Buy","size":"0.01","avgPrice":"80000","markPrice":"80100","unrealisedPnl":"1","liqPrice":"61100.5","positionIdx":0}]}}"#,
            )
        });
        let ps = c.positions("").await.unwrap();
        assert_eq!(ps.len(), 1, "{ps:?}");
        assert_eq!(ps[0].liquidation_price, "61100.5");
    }
}
