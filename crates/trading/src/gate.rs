//! Gate.io V4 adapter. Spot sizes are base coins; USDT perpetual sizes are
//! contract counts (each contract holds quanto_multiplier base coins), which
//! is why the lot book marks Gate perps as Contracts.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{
    binance::history_limit,
    client::{Client, Row, Values, field, first_text, obj, query_rows, str_of, values},
    entry::{complete_order, exit_kind, set_exit_trigger},
    leverage::{LeverageSetting, append_leverage},
    types::*,
};

const FUTURES: &str = "/api/v4/futures/usdt";

impl Client {
    pub(crate) async fn gate_balances(&self) -> Result<Vec<Balance>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let path = if perpetual { "/api/v4/futures/usdt/accounts" } else { "/api/v4/spot/accounts" };
        let v = self.request("GET", path, Values::default(), None, "").await?;
        if perpetual {
            let m = v.as_object().ok_or_else(|| anyhow!("Invalid Gate futures account response"))?;
            let free = first_text(m, &["available"]);
            let total = first_text(m, &["total"]);
            if !number(&free) || !number(&total) {
                bail!("Invalid Gate futures balance amount");
            }
            return Ok(vec![Balance { asset: "USDT".into(), free, total, locked: str_of(m, "locked") }]);
        }
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let mut b = Balance {
                asset: str_of(r, "currency"),
                free: str_of(r, "available"),
                locked: str_of(r, "locked"),
                total: String::new(),
            };
            if b.asset.is_empty() || !number(&b.free) || !number(&b.locked) {
                bail!("Invalid Gate spot balance row");
            }
            b.total = add(&b.free, &b.locked);
            out.push(b);
        }
        Ok(out)
    }

    pub(crate) async fn gate_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let native = gate_symbol(symbol);
        let perpetual = self.cfg.market == Market::Perpetual;
        let (base, name) = if perpetual {
            ("/api/v4/futures/usdt/orders", "contract")
        } else {
            ("/api/v4/spot/orders", "currency_pair")
        };
        let status = if history { "finished" } else { "open" };
        let mut q = values(&[("limit", history_limit(history))]);
        if !native.is_empty() {
            q.set(name, native.as_str());
        }
        q.set("status", status);
        let v = self.request("GET", base, q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            if str_of(r, "id").is_empty() {
                bail!("Invalid Gate order row");
            }
            out.push(gate_order(r, perpetual));
        }
        if !perpetual {
            return Ok(out);
        }
        // Gate stores triggered TP/SL exits in a separate price-order stream.
        // This optional endpoint is best-effort: some accounts/regions return
        // 404 for it, which must not hide the regular open orders.
        let mut q = values(&[("limit", history_limit(history))]);
        if !native.is_empty() {
            q.set("contract", native.as_str());
        }
        q.set("status", status);
        let Ok(v) = self.request("GET", &format!("{FUTURES}/price_orders"), q, None, "").await else {
            return Ok(out);
        };
        let Ok(rs) = query_rows(&v) else { return Ok(out) };
        for r in rs {
            if str_of(r, "id").is_empty() {
                continue;
            }
            let mut o = gate_order(&gate_price_order(r), true);
            o.algo = true;
            // trigger.rule 1 fires when the price rises to it, 2 when it falls.
            o.kind = exit_kind(&o.side, str_of(obj(field(r, "trigger")), "rule") == "1").into();
            set_exit_trigger(&mut o);
            out.push(o);
        }
        Ok(out)
    }

    pub(crate) async fn gate_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let v = self.request("GET", &format!("{FUTURES}/positions"), Values::default(), None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let size = str_of(r, "size");
            let contract = str_of(r, "contract");
            if contract.is_empty() || !number(&size) || !nonzero(&size) {
                continue;
            }
            let sym = contract.replace('_', "");
            if !symbol.is_empty() && gate_symbol(&sym) != gate_symbol(symbol) {
                continue;
            }
            let side = if size.starts_with('-') { "short" } else { "long" };
            out.push(Position {
                symbol: sym,
                side: side.into(),
                amount: abs(&size).into(),
                entry_price: str_of(r, "entry_price"),
                mark_price: str_of(r, "mark_price"),
                unrealized_pnl: str_of(r, "unrealised_pnl"),
                margin_mode: gate_margin(r),
                position_side: "net".into(),
                leverage: str_of(r, "leverage"),
                liquidation_price: first_text(r, &["liq_price", "liquidationPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// The public spot ticker price. Gate's spot market BUY takes `amount` as
    /// the quote currency to spend, so a base-coin quantity must be converted
    /// with this price before it is sent.
    pub(crate) async fn gate_spot_last(&self, symbol: &str) -> Result<String> {
        let q = values(&[("currency_pair", &gate_symbol(symbol))]);
        let v = self.request("GET", "/api/v4/spot/tickers", q, None, "").await?;
        let last = match query_rows(&v) {
            Ok(rs) if !rs.is_empty() => first_text(rs[0], &["last"]),
            _ => bail!("Invalid Gate spot ticker response"),
        };
        if !positive(&last) {
            bail!("Gate spot ticker has no usable last price");
        }
        Ok(last)
    }

    pub(crate) async fn gate_place(&self, r: OrderRequest) -> Result<Order> {
        let wire_id = gate_text(&r.client_id);
        let native = gate_symbol(&r.symbol);
        let mut q = Values::default();
        let (path, body) = if self.cfg.market == Market::Spot {
            // Gate V4 spot order creation reads currency_pair from the JSON
            // body, while the order pages and cancel endpoint read it from the
            // query. Sending `symbol` in the body is ignored and the venue
            // rejects the request with "Missing required parameter:
            // currency_pair".
            q = values(&[("currency_pair", &native)]);
            let kind = match r.kind.as_str() {
                "market" => "market",
                "limit" => "limit",
                _ => "",
            };
            let mut body = json!({
                "text": wire_id,
                "currency_pair": native,
                "side": r.side,
                "type": kind,
                "amount": r.amount,
            });
            // Gate spot market orders only accept ioc/fok; gtc is rejected.
            // Limit orders use gtc so unfilled size rests on the book.
            if r.kind == "limit" {
                body["time_in_force"] = "gtc".into();
                body["price"] = r.price.as_str().into();
            } else {
                body["time_in_force"] = "ioc".into();
            }
            // Gate spot market BUY reads `amount` as quote spend, while a limit
            // order reads it as a base quantity. A base-quantity market buy
            // must be converted with the ticker price; sending the base number
            // unconverted buys a price-factor less. Quote-unit and limit orders
            // pass through.
            if r.kind == "market" && r.side == "buy" && r.quantity_unit != "quote" {
                let last = self.gate_spot_last(&r.symbol).await?;
                let quote = multiply_decimal(&r.amount, &last)
                    .filter(|quote| positive(quote))
                    .ok_or_else(|| anyhow!("Invalid Gate spot quote amount"))?;
                body["amount"] = quote.into();
            }
            ("/api/v4/spot/orders", body)
        } else {
            let mut size = gate_contracts(&r.amount)
                .filter(|size| *size != 0)
                .ok_or_else(|| anyhow!("Gate perpetual size must be an integer contract count"))?;
            if r.side == "sell" {
                size = size.wrapping_neg();
            }
            let mut body = json!({
                "text": wire_id,
                "contract": native,
                "size": size,
                "price": "0",
                "tif": "ioc",
                "reduce_only": r.reduce_only,
            });
            if r.kind == "limit" {
                body["price"] = r.price.as_str().into();
                body["tif"] = "gtc".into();
            }
            // Gate does not attach preset TP/SL to the entry order (stp_act is
            // a self-trade-prevention flag, not protection, and is rejected
            // without an STP group). exchange_attaches_entry_protection
            // excludes Gate, so exits are placed after the fill by the guardian
            // instead.
            ("/api/v4/futures/usdt/orders", body)
        };
        let v = self.request("POST", path, q, Some(body), &wire_id).await?;
        let ack = self.acknowledged(&v, "id", "text", &wire_id, true)?;
        let reason = gate_cancelled(ack);
        if !reason.is_empty() {
            let message = self.redact(&reason);
            return Err(APIError { exchange: Exchange::Gate, code: reason, message }.into());
        }
        let o = Order { id: str_of(ack, "id"), client_id: r.client_id.clone(), ..Default::default() };
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn gate_cancel(&self, o: &Order) -> Result<()> {
        let native = gate_symbol(&o.symbol);
        let perpetual = self.cfg.market == Market::Perpetual;
        if o.id.is_empty() && !perpetual {
            // DELETE /spot/orders/ with an empty id cancels every open order on
            // the currency pair. Never send a blanket cancel for one client id.
            bail!("Gate spot cancel requires an order ID; refresh orders first");
        }
        let (path, q) = if !perpetual {
            (format!("/api/v4/spot/orders/{}", o.id), values(&[("currency_pair", &native)]))
        } else if o.algo {
            // Triggered TP/SL exits live in the price_orders stream and must be
            // cancelled through that endpoint, not the regular order endpoint.
            (format!("{FUTURES}/price_orders/{}", o.id), Values::default())
        } else {
            (format!("{FUTURES}/orders/{}", o.id), Values::default())
        };
        let v = self.request("DELETE", &path, q, None, &o.client_id).await?;
        if o.algo && perpetual {
            return Ok(()); // price_orders cancel returns [] with no id/text
        }
        self.acknowledged(&v, "id", "text", &gate_text(&o.client_id), o.id.is_empty())?;
        Ok(())
    }

    pub(crate) async fn gate_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let wire_id = gate_text(id);
        let contract = gate_symbol(&p.symbol);
        let mut size = gate_contracts(&p.amount)
            .filter(|size| *size > 0)
            .ok_or_else(|| anyhow!("Gate protection size must be an integer contract count"))?;
        // For a reduce-only close the size sign is the trade direction: selling
        // to close a long is negative, buying to close a short is positive. A
        // positive (buy) size on a long stop would be cancelled by reduce-only
        // on trigger, leaving the position exposed.
        if p.side == "long" {
            size = -size;
        }
        // Gate price-triggered orders use a nested {initial, trigger} structure
        // at POST /futures/{settle}/price_orders (underscore). The old flat body
        // at price-orders returned 404 and every protective order was lost.
        //
        // A signed partial close is used instead of close=true: Gate rejects
        // close=true on hedge/dual-mode accounts ("isclose in dual mode cannot
        // be true"), while a signed size works for one-way and dual-mode
        // positions. rule is 2 (price falls to) for a long stop / short
        // take-profit and 1 otherwise.
        let mut rule = if p.side == "short" { 1 } else { 2 };
        if kind == "take_profit" {
            rule = if p.side == "long" { 1 } else { 2 };
        }
        let body = json!({
            "initial": {
                "contract": contract,
                "size": size,
                "price": "0", // market order once triggered
                "tif": "ioc",
                "text": wire_id,
                "reduce_only": true,
            },
            "trigger": {
                "strategy_type": 0,
                "price_type": 0, // latest trade price
                "price": price,
                "rule": rule,
            },
        });
        let v = self.request("POST", &format!("{FUTURES}/price_orders"), Values::default(), Some(body), &wire_id).await?;
        // The create response is {"id": <order id>} and carries no text field,
        // so acknowledge on id alone (client_only=false).
        let ack = self.acknowledged(&v, "id", "text", &wire_id, false)?;
        let mut o = Order {
            id: str_of(ack, "id"),
            client_id: id.into(),
            algo: true,
            kind: kind.into(),
            trigger_price: price.into(),
            symbol: p.symbol.clone(),
            reduce_only: true,
            ..Default::default()
        };
        set_exit_trigger(&mut o);
        Ok(o)
    }

    pub(crate) async fn gate_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let v = self.request("GET", &format!("{FUTURES}/positions"), Values::default(), None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let sym = str_of(r, "contract").replace('_', "");
            if sym.is_empty() || !symbol.is_empty() && sym != symbol {
                continue;
            }
            append_leverage(&mut out, &sym, &gate_margin(r), "net", &str_of(r, "leverage"));
        }
        Ok(out)
    }

    pub(crate) async fn gate_position_mode(&self) -> Result<String> {
        let v = self.request("GET", &format!("{FUTURES}/positions"), Values::default(), None, "").await?;
        // Gate reports the position mode as "dual", and dual-mode rows can
        // carry "dual_long"/"dual_short" instead. All of them mean hedge; only
        // a plain "single" (or missing mode) is one-way.
        let hedge = query_rows(&v)?.iter().any(|r| {
            let mode = str_of(r, "mode").to_lowercase();
            mode == "dual" || mode.starts_with("dual_")
        });
        Ok(if hedge { "hedge" } else { "net" }.into())
    }
}

fn gate_margin(r: &Row) -> String {
    let mode = str_of(r, "margin_mode").to_lowercase();
    if mode == "isolated" { mode } else { "cross".into() }
}

fn gate_contracts(amount: &str) -> Option<i64> {
    amount.parse().ok()
}

/// `finish_as` when Gate acknowledged an order but ended it with nothing filled
/// (reduce_only, depth_not_enough, small, ioc, ...). A resting order (status
/// open, spot finish_as "open") and an IOC that filled part of its size before
/// the cancel are live trades, not rejections.
pub(crate) fn gate_cancelled(ack: &Row) -> String {
    let reason = str_of(ack, "finish_as");
    if matches!(reason.to_lowercase().as_str(), "" | "open" | "filled") {
        return String::new();
    }
    if str_of(ack, "status").to_lowercase() == "open" || positive(&str_of(ack, "filled_amount")) {
        return String::new();
    }
    let (size, left) = (str_of(ack, "size"), str_of(ack, "left"));
    if number(&size) && number(&left) && compare(abs(&size), abs(&left)) > 0 {
        return String::new();
    }
    reason
}

/// The wire client id: Gate V4 requires user-supplied `text` values to begin
/// with the "t-" prefix.
pub(crate) fn gate_text(id: &str) -> String {
    if id.is_empty() || id.starts_with("t-") { id.into() } else { format!("t-{id}") }
}

/// Converts BTCUSDT into Gate's BTC_USDT without doubling an already-native
/// underscore form.
pub(crate) fn gate_symbol(symbol: &str) -> String {
    if symbol.contains('_') {
        return symbol.to_uppercase();
    }
    symbol.to_uppercase().replacen("USDT", "_USDT", 1)
}

pub(crate) fn gate_order(r: &Row, contract: bool) -> Order {
    let size = first_text(r, &["size", "initial_size", "amount"]);
    let mut side = str_of(r, "side").to_lowercase();
    // Gate futures orders carry no `side`: the sign of size is the side.
    if contract && side.is_empty() && number(&size) {
        side = if size.starts_with('-') { "sell" } else { "buy" }.into();
    }
    let mut price = first_text(r, &["price", "order_price"]);
    let mut kind = str_of(r, "type").to_lowercase();
    if contract && kind.is_empty() {
        kind = if price.is_empty() || price == "0" { "market" } else { "limit" }.into();
    }
    // `filled_size` is legitimately "0" for an unfilled trigger order, so do
    // not use first_text here (it skips zero strings).
    let mut filled = str_of(r, "filled_total");
    if filled.is_empty() {
        filled = str_of(r, "filled_size");
    }
    if filled.is_empty() {
        filled = str_of(r, "filled");
    }
    if filled.is_empty() && contract && number(&size) {
        // Futures orders report the remaining quantity as `left`, not
        // `filled_total`. Derive filled from size - left.
        let left = str_of(r, "left");
        if number(&left)
            && let Some(v) = subtract_decimal(abs(&size), abs(&left))
        {
            filled = v;
        }
    }
    let fill_price = str_of(r, "fill_price");
    // Market orders are wire price "0". Showing the actual fill price is far
    // more useful than a literal zero in the order table.
    if (price.is_empty() || price == "0") && number(&fill_price) && nonzero(&fill_price) {
        price = fill_price.clone();
    } else if price == "0" {
        price.clear();
    }
    let mut status = first_text(r, &["status", "state"]).to_lowercase();
    if status == "finished" {
        let finish = str_of(r, "finish_as").to_lowercase();
        if !finish.is_empty() {
            status = finish;
        }
    }
    let client = first_text(r, &["client_order_id", "text"]);
    let mut symbol = first_text(r, &["contract", "symbol", "currency_pair"]);
    if contract {
        symbol = symbol.replace('_', "");
    }
    Order {
        id: first_text(r, &["id", "id_string"]),
        client_id: client.strip_prefix("t-").unwrap_or(&client).into(),
        symbol,
        side,
        amount: abs(&size).into(),
        price,
        avg_price: fill_price,
        filled,
        kind,
        status,
        trigger_price: str_of(r, "trigger_price"),
        time: first_text(r, &["create_time", "update_time"]),
        reduce_only: str_of(r, "reduce_only") == "true" || str_of(r, "is_reduce_only") == "true",
        ..Default::default()
    }
}

/// Flattens Gate's {initial, trigger} price-order wire shape into the flat
/// shape `gate_order` understands. Without it, the order table showed empty
/// symbol/side/size and no trigger price for TP/SL orders.
pub(crate) fn gate_price_order(r: &Row) -> Row {
    let mut flat = r.clone();
    if let Some(Value::Object(initial)) = r.get("initial") {
        flat.extend(initial.clone());
    }
    if let Some(Value::Object(trigger)) = r.get("trigger") {
        let price = str_of(trigger, "price");
        if !price.is_empty() {
            flat.insert("trigger_price".into(), price.into());
        }
    }
    flat
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};

    use super::*;
    use crate::{
        spec::base_symbol,
        testutil::{body, path_of, query, reply},
    };
    use Market::{Perpetual, Spot};

    /// A client whose venue is `answer`, keyed by "METHOD /path".
    fn routed(market: Market, answer: impl Fn(&str, &Request) -> rb_net::Result<Response> + Send + Sync + 'static) -> Client {
        let http = Stub::http(move |r| answer(&format!("{} {}", r.method, path_of(r)), r));
        let cfg = Config {
            exchange: Exchange::Gate,
            market,
            api_key: "k".into(),
            secret: "s".into(),
            ..Default::default()
        };
        Client::new(cfg, http).unwrap()
    }

    fn missing(route: &str) -> rb_net::Result<Response> {
        Err(rb_net::NetError::Io(format!("route not found: {route}")))
    }

    fn request(symbol: &str, side: &str, kind: &str, amount: &str, price: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: symbol.into(),
            side: side.into(),
            kind: kind.into(),
            amount: amount.into(),
            price: price.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn rejected<T: std::fmt::Debug>(r: Result<T>) {
        let e = r.expect_err("venue rejected the order but the call returned success");
        assert!(unknown_outcome(&e).is_none(), "definitive rejection reported as unknown: {e}");
        assert!(api_error(&e).is_some(), "{e}");
    }

    const POSITION: &str = r#"[{"contract":"BTC_USDT","size":"1","entry_price":"59000","mark_price":"60000","unrealised_pnl":"1","leverage":"5","margin_mode":"cross"}]"#;

    #[tokio::test]
    async fn full_flow() {
        let c = routed(Perpetual, |route, r| match route {
            "GET /api/v4/futures/usdt/accounts" => {
                assert!(r.get_header("SIGN").is_some_and(|s| !s.is_empty()), "missing Gate signature");
                // Gate expects a seconds timestamp; milliseconds are rejected
                // as a >60s clock skew on the real venue.
                assert_eq!(r.get_header("Timestamp").unwrap_or_default().len(), 10);
                reply(r#"{"total":"120","available":"100","locked":"20"}"#)
            }
            "GET /api/v4/futures/usdt/orders" => reply(
                r#"[{"id":"1","text":"t-ob1","contract":"BTC_USDT","side":"buy","size":"1","price":"0","status":"open","create_time":"1700000000000"}]"#,
            ),
            "GET /api/v4/futures/usdt/positions" => reply(POSITION),
            "POST /api/v4/futures/usdt/orders" => {
                reply(format!(r#"{{"id":"2","text":{}}}"#, body(r)["text"]))
            }
            "DELETE /api/v4/futures/usdt/orders/2" => reply(r#"{"id":"2","text":"t-ob2"}"#),
            "GET /api/v4/futures/usdt/price_orders" => reply("[]"),
            "POST /api/v4/futures/usdt/price_orders" => reply(r#"{"id":"3"}"#),
            "DELETE /api/v4/futures/usdt/price_orders/3" => reply("[]"),
            other => missing(other),
        });
        let bs = c.balances().await.unwrap();
        assert!(bs.len() == 1 && bs[0].free == "100", "{bs:?}");
        let os = c.orders("BTC_USDT", false).await.unwrap();
        assert!(os.len() == 1 && os[0].symbol == "BTCUSDT", "{os:?}");
        let ps = c.positions("BTC_USDT").await.unwrap();
        assert!(ps.len() == 1 && ps[0].amount == "1", "{ps:?}");
        let o = c.place(request("BTC_USDT", "buy", "market", "1", "", "ob2")).await.unwrap();
        assert_eq!(o.id, "2");
        c.cancel(&o).await.unwrap();
        c.protect(&ps[0], "55000", "65000").await.unwrap();
    }

    // Gate moved price-triggered orders to POST /futures/{settle}/price_orders
    // with a nested {initial, trigger} body. The old flat price-orders body
    // returned 404 and silently lost every protective order.
    #[tokio::test]
    async fn protect_wire_format() {
        let captured = Arc::new(Mutex::new((String::new(), Value::Null)));
        let seen = captured.clone();
        let c = routed(Perpetual, move |route, r| match route {
            "GET /api/v4/futures/usdt/positions" => reply(
                r#"[{"contract":"BTC_USDT","size":"1","mark_price":"60000","leverage":"5","margin_mode":"cross"}]"#,
            ),
            "POST /api/v4/futures/usdt/price_orders" => {
                *seen.lock() = (path_of(r), body(r));
                reply(r#"{"id":"33"}"#)
            }
            other => missing(other),
        });
        let p = Position {
            symbol: "BTCUSDT".into(),
            side: "long".into(),
            amount: "1".into(),
            mark_price: "60000".into(),
            margin_mode: "cross".into(),
            position_side: "net".into(),
            ..Default::default()
        };
        let orders = c.protect(&p, "55000", "").await.unwrap();
        assert!(orders.len() == 1 && orders[0].id == "33" && orders[0].algo, "{orders:?}");
        let (path, sent) = captured.lock().clone();
        assert_eq!(path, "/api/v4/futures/usdt/price_orders");
        let initial = &sent["initial"];
        assert_eq!(initial["contract"], "BTC_USDT");
        assert_eq!(initial["tif"], "ioc");
        assert_eq!(initial["price"], "0");
        // Closing a long is a sell, so the reduce-only stop must carry a
        // negative size. A positive size would be a buy and reduce_only would
        // cancel it on trigger, leaving the long unprotected.
        assert_eq!(initial["size"], -1);
        assert_eq!(initial["reduce_only"], true);
        assert!(initial.get("close").is_none(), "close=true is rejected on hedge accounts");
        assert!(!initial["text"].as_str().unwrap_or_default().is_empty());
        assert_eq!(sent["trigger"]["price"], "55000");
        assert_eq!(sent["trigger"]["rule"], 2);
        assert!(sent.get("trigger_price").is_none() && sent.get("trigger_type").is_none());
    }

    #[tokio::test]
    async fn order_history_fields() {
        let c = routed(Perpetual, |route, r| match route {
            "GET /api/v4/futures/usdt/orders" => {
                assert_eq!(query(r, "contract"), "", "blank symbol must not send a contract filter");
                reply(
                    r#"[{"id":36028843971581099,"contract":"BTC_USDT","size":-1,"left":0,"price":"0","fill_price":"46691.1","status":"finished","finish_as":"filled","text":"t-client1","create_time":1796974640}]"#,
                )
            }
            // A long's exits sell: the stop fires on a fall (rule 2), the
            // take-profit on a rise (rule 1).
            "GET /api/v4/futures/usdt/price_orders" => reply(
                r#"[{"id":2131281870762020864,"status":"finished","finish_as":"cancelled","trigger":{"price":"23432","rule":2},"initial":{"contract":"BTC_USDT","size":-1,"price":"0","text":"t-sl1","is_reduce_only":true},"filled_size":"0","create_time":1796972169},{"id":2131281870762020865,"status":"finished","finish_as":"cancelled","trigger":{"price":"70000","rule":1},"initial":{"contract":"BTC_USDT","size":-1,"price":"0","text":"t-tp1","is_reduce_only":true},"filled_size":"0","create_time":1796972170}]"#,
            ),
            other => missing(other),
        });
        let orders = c.orders("", true).await.unwrap();
        assert_eq!(orders.len(), 3, "{orders:?}");
        let o = &orders[0];
        assert_eq!(o.id, "36028843971581099");
        assert_eq!(
            [&o.side, &o.kind, &o.filled, &o.price, &o.status, &o.symbol],
            ["sell", "market", "1", "46691.1", "filled", "BTCUSDT"]
        );
        let sl = &orders[1];
        assert_eq!(
            [&sl.symbol, &sl.side, &sl.amount, &sl.trigger_price, &sl.kind],
            ["BTCUSDT", "sell", "1", "23432", "stop_loss"]
        );
        assert!(sl.algo && sl.reduce_only, "{sl:?}");
        assert_eq!([&sl.client_id, &sl.filled, &sl.status], ["sl1", "0", "cancelled"]);
        let tp = &orders[2];
        assert_eq!([&tp.kind, &tp.take_profit, &tp.stop_loss], ["take_profit", "70000", ""]);
    }

    #[tokio::test]
    async fn rejected_order_and_failed_close() {
        let close_wire = Arc::new(Mutex::new(false));
        let seen = close_wire.clone();
        let c = routed(Perpetual, move |route, r| match route {
            "GET /api/v4/futures/usdt/positions" => reply(POSITION),
            "POST /api/v4/futures/usdt/orders" => {
                let b = body(r);
                if b["reduce_only"] == true && b["size"] == -1 {
                    *seen.lock() = true;
                }
                Ok(Response::status(400, r#"{"label":"INSUFFICIENT_FUNDS","message":"insufficient available margin"}"#))
            }
            other => missing(other),
        });
        rejected(c.place(request("BTC_USDT", "buy", "limit", "1", "23000", "trejgate1")).await);
        let ps = c.positions("BTCUSDT").await.unwrap();
        assert_eq!(ps.len(), 1);
        rejected(c.close(&ps[0]).await);
        assert!(*close_wire.lock(), "failed close was not sent as a negative reduce-only contract size");
    }

    // Gate answers every order with an id; status and finish_as say whether it
    // lived. A resting order and an IOC that filled part of its size are
    // accepted; one cancelled with nothing filled is a rejection.
    #[tokio::test]
    async fn place_reads_finish_as() {
        for (name, market, ack, reject) in [
            ("spot limit resting", Spot, r#"{"id":"1","text":"t-c1","status":"open","finish_as":"open","amount":"0.01","left":"0.01","filled_amount":"0"}"#, false),
            ("spot no depth", Spot, r#"{"id":"1","text":"t-c1","status":"cancelled","finish_as":"depth_not_enough","amount":"0.01","left":"0.01","filled_amount":"0"}"#, true),
            ("spot ioc part filled", Spot, r#"{"id":"1","text":"t-c1","status":"closed","finish_as":"ioc","amount":"0.01","left":"0.004","filled_amount":"0.006"}"#, false),
            ("futures limit resting", Perpetual, r#"{"id":1,"text":"t-c1","status":"open","finish_as":"_new","size":2,"left":2}"#, false),
            ("futures reduce-only cancelled", Perpetual, r#"{"id":1,"text":"t-c1","status":"finished","finish_as":"reduce_only","size":-1,"left":-1}"#, true),
            ("futures ioc part filled", Perpetual, r#"{"id":1,"text":"t-c1","status":"finished","finish_as":"ioc","size":10,"left":4}"#, false),
            ("futures filled", Perpetual, r#"{"id":1,"text":"t-c1","status":"finished","finish_as":"filled","size":10,"left":0}"#, false),
        ] {
            let c = routed(market, move |route, _| match route {
                "POST /api/v4/spot/orders" | "POST /api/v4/futures/usdt/orders" => reply(ack),
                other => missing(other),
            });
            let got = c.place(request("BTC_USDT", "sell", "limit", "1", "60000", "c1")).await;
            if reject {
                rejected(got);
            } else {
                assert!(got.is_ok(), "{name}: {got:?}");
            }
        }
    }

    // Gate cannot carry TP/SL on the entry: the entry goes out bare and the
    // result is pending so the guardian places the exits after the fill.
    #[tokio::test]
    async fn entry_take_profit_is_pending() {
        let sent = Arc::new(Mutex::new(String::new()));
        let seen = sent.clone();
        let c = routed(Perpetual, move |route, r| match route {
            "GET /api/v4/futures/usdt/positions" => reply("[]"),
            "POST /api/v4/futures/usdt/orders" => {
                *seen.lock() = String::from_utf8_lossy(&r.body).into_owned();
                reply(r#"{"id":1,"text":"t-e1","status":"finished","finish_as":"filled","size":1,"left":0}"#)
            }
            other => missing(other),
        });
        let res = c.place_entry(request("BTC_USDT", "buy", "market", "1", "", "e1"), "", "70000").await.unwrap();
        assert!(res.pending, "{res:?}");
        let sent = sent.lock().clone();
        assert!(!sent.contains("stp_act") && !sent.contains("70000"), "{sent}");
    }

    // Gate spot pairs quoted in assets beyond USDT reduce to their base coin
    // and pass symbol validation in their native underscore form.
    #[test]
    fn quote_symbols() {
        let c = routed(Spot, |route, _| missing(route));
        for (symbol, want) in [
            ("BTC_USDT", "BTC"),
            ("ETH_BTC", "ETH"),
            ("ETH_GUSD", "ETH"),
            ("BTC_USD1", "BTC"),
            ("BTC_RLUSD", "BTC"),
            ("ETH_USD", "ETH"),
            ("ETH_DAI", "ETH"),
        ] {
            assert_eq!(base_symbol(symbol), want, "{symbol}");
            c.validate_symbol(symbol).unwrap();
        }
        assert!(c.validate_symbol("ETHGUSD").is_err(), "a normalized non-USDT spot symbol was accepted");
    }

    #[tokio::test]
    async fn spot_flow() {
        let c = routed(Spot, |route, r| match route {
            "GET /api/v4/spot/accounts" => reply(r#"[{"currency":"USDT","available":"100","locked":"20"}]"#),
            "GET /api/v4/spot/orders" => {
                assert_eq!(query(r, "currency_pair"), "BTC_USDT");
                reply(
                    r#"[{"id":"1","text":"t-ob1","currency_pair":"BTC_USDT","side":"buy","size":"0.01","price":"60000","status":"open","create_time":"1700000000000"}]"#,
                )
            }
            "POST /api/v4/spot/orders" => {
                assert_eq!(query(r, "currency_pair"), "BTC_USDT");
                let b = body(r);
                assert_eq!(b["currency_pair"], "BTC_USDT");
                assert!(b.get("symbol").is_none());
                reply(format!(r#"{{"id":"2","text":{}}}"#, b["text"]))
            }
            "DELETE /api/v4/spot/orders/2" => {
                assert_eq!(query(r, "currency_pair"), "BTC_USDT");
                reply(r#"{"id":"2","text":"t-ob2"}"#)
            }
            other => missing(other),
        });
        let bs = c.balances().await.unwrap();
        assert!(bs.len() == 1 && bs[0].free == "100" && bs[0].total == "120", "{bs:?}");
        let os = c.orders("BTC_USDT", false).await.unwrap();
        assert!(os.len() == 1 && os[0].symbol == "BTC_USDT", "{os:?}");
        let mut r = request("BTC_USDT", "buy", "market", "100", "", "ob2");
        r.quantity_unit = "quote".into();
        let o = c.place(r).await.unwrap();
        assert_eq!([&o.id, &o.client_id], ["2", "ob2"]);
        c.cancel(&o).await.unwrap();
        assert!(c.positions("").await.unwrap().is_empty());
        assert!(c.account_leverages("BTC_USDT").await.unwrap().is_empty());
        let by_client_id = Order { symbol: "BTC_USDT".into(), client_id: "ob2".into(), ..Default::default() };
        assert!(c.cancel(&by_client_id).await.is_err(), "a blanket spot cancel was sent");
    }

    #[tokio::test]
    async fn history_orders() {
        let c = routed(Perpetual, |route, r| match route {
            "GET /api/v4/futures/usdt/orders" => {
                assert_eq!(query(r, "status"), "finished");
                reply(
                    r#"[{"id":"h1","text":"t-ob1","contract":"BTC_USDT","size":"1","price":"59000","fill_price":"59500","status":"finished","create_time":"1700000000000"}]"#,
                )
            }
            "GET /api/v4/futures/usdt/price_orders" => reply(
                r#"[{"id":"h2","text":"t-ob2","contract":"BTC_USDT","size":"-1","trigger_price":"55000","status":"finished"}]"#,
            ),
            other => missing(other),
        });
        let os = c.orders("BTC_USDT", true).await.unwrap();
        assert_eq!(os.len(), 2, "{os:?}");
        assert!(os.iter().any(|o| o.id == "h2" && o.algo && o.trigger_price == "55000"), "{os:?}");
    }

    // Gate spot market BUY reads `amount` as quote spend; a base quantity must
    // be converted with the ticker price or it buys a price-factor less.
    #[tokio::test]
    async fn spot_base_market_buy_converts_to_quote() {
        let sent = Arc::new(Mutex::new(String::new()));
        let seen = sent.clone();
        let c = routed(Spot, move |route, r| match route {
            "GET /api/v4/spot/tickers" => reply(r#"[{"currency_pair":"BTC_USDT","last":"60000"}]"#),
            "POST /api/v4/spot/orders" => {
                *seen.lock() = String::from_utf8_lossy(&r.body).into_owned();
                reply(r#"{"id":"2","text":"t-ob1"}"#)
            }
            other => missing(other),
        });
        c.place(request("BTC_USDT", "buy", "market", "0.01", "", "ob1")).await.unwrap();
        // 0.01 BTC x 60000 = 600 USDT of quote spend.
        assert!(sent.lock().contains(r#""amount":"600.00""#), "{}", sent.lock());
    }

    #[tokio::test]
    async fn position_mode_dual_variants() {
        for (mode, want) in [("dual", "hedge"), ("dual_long", "hedge"), ("dual_short", "hedge"), ("single", "net")] {
            let c = routed(Perpetual, move |route, _| match route {
                "GET /api/v4/futures/usdt/positions" => {
                    reply(format!(r#"[{{"contract":"BTC_USDT","size":"1","mode":"{mode}"}}]"#))
                }
                other => missing(other),
            });
            assert_eq!(c.gate_position_mode().await.unwrap(), want, "{mode}");
        }
    }

    #[tokio::test]
    async fn liquidation_price() {
        let c = routed(Perpetual, |_, _| {
            reply(
                r#"[{"contract":"BTC_USDT","size":"0.01","entry_price":"80000","mark_price":"80100","unrealised_pnl":"1","liq_price":"60800.5"}]"#,
            )
        });
        let ps = c.positions("").await.unwrap();
        assert!(ps.len() == 1 && ps[0].liquidation_price == "60800.5", "{ps:?}");
    }
}
