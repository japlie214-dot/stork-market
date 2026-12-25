//! Bitget unified trading account adapter (v3 API).

use std::collections::HashSet;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::{
    client::{Client, Row, Values, close_side, first_text, obj, object_rows, query_rows, str_of, values},
    entry::{complete_order, normalized_position_side, positive_text, set_exit_trigger},
    types::*,
};

impl Client {
    pub(crate) async fn uta_category(&self) -> &'static str {
        if self.cfg.market == Market::Spot { "SPOT" } else { "USDT-FUTURES" }
    }

    pub(crate) async fn uta_balances(&self) -> Result<Vec<Balance>> {
        let v = self.request("GET", "/api/v3/account/assets", Values::default(), None, "").await?;
        let mut out = Vec::new();
        for r in object_rows(&v, "assets")? {
            let b = Balance {
                asset: str_of(r, "coin"),
                free: str_of(r, "available"),
                locked: str_of(r, "locked"),
                total: str_of(r, "balance"),
            };
            if b.asset.is_empty() || !uta_number(&b.free) || !uta_number(&b.locked) || !uta_number(&b.total) {
                bail!("Invalid Bitget unified balance row");
            }
            out.push(b);
        }
        Ok(out)
    }

    pub(crate) async fn uta_order_pages(&self, path: &str, mut q: Values, history: bool) -> Result<Vec<Order>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let v = self.request("GET", path, q.clone(), None, "").await?;
            let list = object_rows(&v, "list")?;
            let page = list.len();
            for r in list {
                let o = uta_order(r, "")?;
                if o.symbol == q.get("symbol") || q.get("symbol").is_empty() {
                    out.push(o);
                }
            }
            let cursor = str_of(obj(&v), "cursor");
            if history || page < 100 || cursor.is_empty() {
                return Ok(out);
            }
            if !seen.insert(cursor.clone()) {
                bail!("Bitget unified order cursor repeated");
            }
            q.set("cursor", cursor);
        }
    }

    pub(crate) async fn uta_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let path = if history { "/api/v3/trade/history-orders" } else { "/api/v3/trade/unfilled-orders" };
        let category = self.uta_category().await;
        let q = values(&[("category", category), ("limit", "100"), ("symbol", symbol)]);
        let mut out = self.uta_order_pages(path, q, history).await?;
        let path = if history {
            "/api/v3/trade/history-strategy-orders"
        } else {
            "/api/v3/trade/unfilled-strategy-orders"
        };
        for strategy in ["tpsl", "trigger"] {
            let mut q = values(&[("category", category), ("type", strategy)]);
            if history {
                q.set("limit", "100");
            }
            let v = self.request("GET", path, q, None, "").await?;
            // History pages are {"list": [...]}; pending ones a bare list.
            let list = if history { object_rows(&v, "list")? } else { query_rows(&v)? };
            for r in list {
                let o = uta_order(r, strategy)?;
                if symbol.is_empty() || o.symbol == symbol {
                    out.push(o);
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn uta_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let q = values(&[("category", "USDT-FUTURES"), ("symbol", symbol)]);
        let v = self.request("GET", "/api/v3/position/current-position", q, None, "").await?;
        let mut out = Vec::new();
        for r in object_rows(&v, "list")? {
            let sym = str_of(r, "symbol").to_uppercase();
            let amount = str_of(r, "total");
            if sym.is_empty() || !uta_number(&amount) || amount.starts_with('-') {
                bail!("Invalid Bitget unified position row");
            }
            if !symbol.is_empty() && sym != symbol {
                continue;
            }
            if !nonzero(&amount) {
                continue;
            }
            if !sym.ends_with("USDT") {
                bail!("Unsupported Bitget unified settlement currency");
            }
            let side = str_of(r, "posSide");
            if side != "long" && side != "short" {
                bail!("Unsupported Bitget unified position side");
            }
            let position_side = match str_of(r, "holdMode").as_str() {
                "one_way_mode" => "net".to_owned(),
                "hedge_mode" => side.clone(),
                _ => bail!("Unsupported Bitget unified holding mode"),
            };
            let mode = match str_of(r, "marginMode").as_str() {
                "crossed" => "cross",
                "isolated" => "isolated",
                _ => bail!("Unsupported Bitget unified margin mode"),
            };
            out.push(Position {
                symbol: sym,
                side,
                amount,
                entry_price: str_of(r, "avgPrice"),
                mark_price: str_of(r, "markPrice"),
                unrealized_pnl: str_of(r, "unrealisedPnl"),
                margin_mode: mode.into(),
                position_side,
                liquidation_price: first_text(r, &["liqPrice", "liquidationPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    pub(crate) async fn uta_place(&self, r: OrderRequest) -> Result<Order> {
        let mut b = json!({
            "category": self.uta_category().await,
            "symbol": r.symbol,
            "side": r.side,
            "orderType": r.kind,
            "qty": r.amount,
            "clientOid": r.client_id,
        });
        if r.kind == "limit" {
            b["price"] = r.price.as_str().into();
            b["timeInForce"] = "gtc".into();
        }
        if self.cfg.market == Market::Spot {
            b["autoBorrow"] = "no".into();
        } else {
            b["marginMode"] = uta_margin(&r.margin_mode).into();
            let ps = r.position_side.as_str();
            if ps == "long" || ps == "short" {
                b["posSide"] = ps.into();
                if r.reduce_only && (ps == "long" && r.side != "sell" || ps == "short" && r.side != "buy") {
                    bail!("A closing hedge order must oppose the held side");
                }
            } else if r.reduce_only {
                b["reduceOnly"] = "yes".into();
            }
        }
        if !r.attached.stop_loss.is_empty() {
            b["stopLoss"] = r.attached.stop_loss.as_str().into();
            b["slTriggerBy"] = "mark".into();
            b["slOrderType"] = "market".into();
        }
        if !r.attached.take_profit.is_empty() {
            b["takeProfit"] = r.attached.take_profit.as_str().into();
            b["tpTriggerBy"] = "mark".into();
            b["tpOrderType"] = "market".into();
        }
        let v = self.request("POST", "/api/v3/trade/place-order", Values::default(), Some(b), &r.client_id).await?;
        let ack = self.acknowledged(&v, "orderId", "clientOid", &r.client_id, r.reduce_only)?;
        let o = Order { id: str_of(ack, "orderId"), client_id: r.client_id.clone(), ..Default::default() };
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn uta_cancel(&self, o: &Order) -> Result<()> {
        let mut path = "/api/v3/trade/cancel-order";
        let mut b = if o.id.is_empty() { json!({ "clientOid": o.client_id }) } else { json!({ "orderId": o.id }) };
        if o.algo {
            path = "/api/v3/trade/cancel-strategy-order";
        } else {
            b["category"] = self.uta_category().await.into();
        }
        let v = self.request("POST", path, Values::default(), Some(b), &o.client_id).await?;
        if o.algo && v == Value::Null {
            return Ok(());
        }
        let r = obj(&v);
        let confirmed = if o.id.is_empty() {
            str_of(r, "clientOid") == o.client_id
        } else {
            str_of(r, "orderId") == o.id
        };
        if confirmed {
            return Ok(());
        }
        Err(UnknownOutcome { client_id: o.client_id.clone() }.into())
    }

    pub(crate) async fn uta_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let mut b = json!({
            "category": "USDT-FUTURES",
            "symbol": p.symbol,
            "type": "tpsl",
            "side": close_side(p),
            "tpslMode": "partial",
            "qty": p.amount,
            "marginMode": uta_margin(&p.margin_mode),
            "clientOid": id,
        });
        if p.position_side == "net" {
            b["reduceOnly"] = "yes".into();
        } else {
            b["posSide"] = p.position_side.as_str().into();
        }
        let (price_key, by_key, type_key) = if kind == "stop_loss" {
            ("stopLoss", "slTriggerBy", "slOrderType")
        } else {
            ("takeProfit", "tpTriggerBy", "tpOrderType")
        };
        b[price_key] = price.into();
        b[by_key] = "mark".into();
        b[type_key] = "market".into();
        let path = "/api/v3/trade/place-strategy-order";
        let v = self.request("POST", path, Values::default(), Some(b), id).await?;
        let ack = self.acknowledged(&v, "orderId", "clientOid", id, false)?;
        let mut o = Order {
            id: str_of(ack, "orderId"),
            client_id: id.into(),
            symbol: p.symbol.clone(),
            side: close_side(p).into(),
            kind: kind.into(),
            amount: p.amount.clone(),
            trigger_price: price.into(),
            algo: true,
            position_side: p.position_side.clone(),
            reduce_only: true,
            ..Default::default()
        };
        set_exit_trigger(&mut o);
        Ok(o)
    }
}

pub(crate) fn uta_number(s: &str) -> bool {
    number(s)
}

pub(crate) fn uta_order(r: &Row, strategy: &str) -> Result<Order> {
    let mut o = Order {
        id: str_of(r, "orderId"),
        client_id: str_of(r, "clientOid"),
        symbol: str_of(r, "symbol").to_uppercase(),
        side: str_of(r, "side").to_lowercase(),
        kind: str_of(r, "orderType"),
        amount: str_of(r, "qty"),
        price: str_of(r, "price"),
        avg_price: first_text(r, &["avgPrice", "priceAvg"]),
        filled: str_of(r, "cumExecQty"),
        status: str_of(r, "orderStatus"),
        algo: !strategy.is_empty(),
        position_side: normalized_position_side(&str_of(r, "posSide")),
        reduce_only: str_of(r, "reduceOnly") == "yes",
        stop_loss: positive_text(&str_of(r, "stopLoss")),
        take_profit: positive_text(&str_of(r, "takeProfit")),
        ..Default::default()
    };
    if o.id.is_empty() || o.symbol.is_empty() {
        bail!("Invalid Bitget unified order row");
    }
    if !strategy.is_empty() {
        o.status = str_of(r, "status");
        o.kind = strategy.into();
        let (sl, tp) = (str_of(r, "stopLoss"), str_of(r, "takeProfit"));
        match (sl.is_empty(), tp.is_empty()) {
            (false, false) => o.trigger_price = format!("SL {sl} / TP {tp}"),
            (false, true) => {
                o.kind = "stop_loss".into();
                o.trigger_price = sl;
            }
            (true, false) => {
                o.kind = "take_profit".into();
                o.trigger_price = tp;
            }
            (true, true) => o.trigger_price = str_of(r, "triggerPrice"),
        }
    } else {
        if str_of(r, "category") == "SPOT" && o.kind == "market" && o.side == "buy" && !str_of(r, "amount").is_empty()
        {
            o.amount = str_of(r, "amount");
        }
        if !uta_number(&o.amount) {
            bail!("Invalid Bitget unified order quantity");
        }
    }
    Ok(o)
}

pub(crate) fn uta_margin(mode: &str) -> String {
    if mode == "isolated" { "isolated" } else { "crossed" }.into()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    };

    use rb_net::{Request, Response, Stub};

    use super::*;
    use crate::testutil::{body, path_of, query, reply};
    use Market::{Perpetual, Spot};

    fn client(market: Market, answer: impl Fn(&Request) -> rb_net::Result<Response> + Send + Sync + 'static) -> Client {
        let cfg = Config {
            exchange: Exchange::Bitget,
            market,
            account_mode: "unified".into(),
            api_key: "test-key".into(),
            secret: "test-secret".into(),
            passphrase: "test-pass".into(),
            demo: true,
            ..Default::default()
        };
        Client::new(cfg, Stub::http(answer)).unwrap()
    }

    fn ok(data: &str) -> rb_net::Result<Response> {
        reply(format!(r#"{{"code":"00000","msg":"success","data":{data}}}"#))
    }

    fn text<'a>(v: &'a Value, key: &str) -> &'a str {
        v[key].as_str().unwrap_or_default()
    }

    fn position(symbol: &str, side: &str, position_side: &str, margin: &str, amount: &str) -> Position {
        Position {
            symbol: symbol.into(),
            side: side.into(),
            position_side: position_side.into(),
            margin_mode: margin.into(),
            amount: amount.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn balance_and_position_wire_shapes() {
        let c = client(Perpetual, |r| {
            assert!(r.get_header("ACCESS-SIGN").is_some_and(|s| !s.is_empty()), "unsigned UTA request");
            assert_eq!(r.get_header("paptrading"), Some("1"), "live UTA request");
            match path_of(r).as_str() {
                "/api/v3/account/assets" => ok(
                    r#"{"accountEquity":"105","assets":[{"coin":"USDT","available":"80","locked":"20","balance":"100","equity":"105"}]}"#,
                ),
                "/api/v3/position/current-position" => {
                    assert_eq!(query(r, "category"), "USDT-FUTURES");
                    ok(
                        r#"{"list":[{"category":"USDT-FUTURES","symbol":"BTCUSDT","posSide":"short","holdMode":"one_way_mode","marginMode":"crossed","total":"0.02","avgPrice":"100000","markPrice":"99000","unrealisedPnl":"20"}]}"#,
                    )
                }
                other => panic!("unexpected endpoint {other}"),
            }
        });
        let bs = c.balances().await.unwrap();
        let want = Balance { asset: "USDT".into(), free: "80".into(), locked: "20".into(), total: "100".into() };
        assert_eq!(bs, vec![want]);
        let ps = c.positions("BTCUSDT").await.unwrap();
        assert_eq!(ps.len(), 1);
        let p = &ps[0];
        assert_eq!(
            [&p.position_side, &p.side, &p.amount, &p.margin_mode, &p.unrealized_pnl],
            ["net", "short", "0.02", "cross", "20"]
        );
    }

    #[tokio::test]
    async fn queries_regular_and_protective_orders() {
        for history in [false, true] {
            let c = client(Perpetual, move |r| match path_of(r).as_str() {
                "/api/v3/trade/unfilled-orders" | "/api/v3/trade/history-orders" => {
                    assert_eq!(query(r, "symbol"), "BTCUSDT", "missing regular symbol filter");
                    ok(
                        r#"{"list":[{"orderId":"normal1","symbol":"BTCUSDT","side":"buy","orderType":"limit","qty":"0.01","price":"90000","cumExecQty":"0","orderStatus":"live"}],"cursor":""}"#,
                    )
                }
                "/api/v3/trade/unfilled-strategy-orders" | "/api/v3/trade/history-strategy-orders" => {
                    let mut data = r#"[{"orderId":"algo1","symbol":"BTCUSDT","qty":"0.01","side":"sell","status":"pending","stopLoss":"80000"},{"orderId":"other","symbol":"ETHUSDT","qty":"1","status":"pending","stopLoss":"1000"}]"#.to_owned();
                    if query(r, "type") != "tpsl" {
                        data = "[]".into();
                    }
                    if history {
                        data = format!(r#"{{"list":{data},"cursor":""}}"#);
                    }
                    ok(&data)
                }
                other => panic!("unexpected endpoint {other}"),
            });
            let orders = c.orders("BTCUSDT", history).await.unwrap();
            assert_eq!(orders.len(), 2, "{orders:?}");
            assert_eq!([&orders[0].id, &orders[1].id], ["normal1", "algo1"]);
            assert!(orders[1].algo && orders[1].trigger_price == "80000", "{orders:?}");
        }
    }

    #[tokio::test]
    async fn place_quote_buy_and_hedge_close() {
        let base = |side: &str, kind: &str, amount: &str| OrderRequest {
            symbol: "BTCUSDT".into(),
            side: side.into(),
            kind: kind.into(),
            amount: amount.into(),
            ..Default::default()
        };
        let quote_buy = OrderRequest { quantity_unit: "quote".into(), ..base("buy", "market", "100") };
        let close = |r: OrderRequest, position_side: &str, margin: &str| OrderRequest {
            position_side: position_side.into(),
            margin_mode: margin.into(),
            reduce_only: true,
            ..r
        };
        let limit = OrderRequest { price: "100000".into(), ..base("buy", "limit", "0.01") };
        for (market, request, side, pos, reduce, qty) in [
            (Spot, quote_buy, "buy", "", "", "100"),
            (Perpetual, close(base("sell", "market", "0.01"), "long", "cross"), "sell", "long", "", "0.01"),
            (Perpetual, close(limit, "short", "isolated"), "buy", "short", "", "0.01"),
            (Perpetual, close(base("buy", "market", "0.01"), "net", ""), "buy", "", "yes", "0.01"),
        ] {
            let is_limit = request.kind == "limit";
            let c = client(market, move |r| {
                assert_eq!(path_of(r), "/api/v3/trade/place-order");
                let b = body(r);
                assert_eq!(
                    [text(&b, "side"), text(&b, "posSide"), text(&b, "reduceOnly"), text(&b, "qty")],
                    [side, pos, reduce, qty],
                    "{b}"
                );
                assert_eq!(text(&b, "tradeSide"), "");
                if market == Spot {
                    assert_eq!(text(&b, "autoBorrow"), "no", "spot order may borrow");
                }
                if is_limit {
                    assert_eq!([text(&b, "price"), text(&b, "timeInForce")], ["100000", "gtc"]);
                }
                ok(&format!(r#"{{"orderId":"order1","clientOid":{}}}"#, b["clientOid"]))
            });
            assert_eq!(c.place(request).await.unwrap().id, "order1");
        }
    }

    #[tokio::test]
    async fn cancel_normal_and_strategy() {
        for algo in [false, true] {
            let c = client(Perpetual, move |r| {
                let b = body(r);
                assert_eq!(text(&b, "orderId"), "order1");
                if algo {
                    assert_eq!(path_of(r), "/api/v3/trade/cancel-strategy-order");
                    return ok("null");
                }
                assert_eq!(path_of(r), "/api/v3/trade/cancel-order");
                assert_eq!(text(&b, "category"), "USDT-FUTURES");
                ok(r#"{"orderId":"order1"}"#)
            });
            let o = Order { id: "order1".into(), symbol: "BTCUSDT".into(), algo, ..Default::default() };
            c.cancel(&o).await.unwrap();
        }
    }

    #[tokio::test]
    async fn protection_is_fixed_size_and_reports_partial_failure() {
        let posts = Arc::new(AtomicUsize::new(0));
        let seen = posts.clone();
        let c = client(Perpetual, move |r| {
            if path_of(r) == "/api/v3/position/current-position" {
                return ok(
                    r#"{"list":[{"category":"USDT-FUTURES","symbol":"BTCUSDT","posSide":"long","holdMode":"one_way_mode","marginMode":"crossed","total":"2","avgPrice":"100000","markPrice":"100000","unrealisedPnl":"0"}]}"#,
                );
            }
            assert_eq!(path_of(r), "/api/v3/trade/place-strategy-order");
            let b = body(r);
            assert_eq!(
                [text(&b, "tpslMode"), text(&b, "qty"), text(&b, "reduceOnly"), text(&b, "side"), text(&b, "posSide")],
                ["partial", "1", "yes", "sell", ""],
                "unsafe protection {b}"
            );
            if seen.fetch_add(1, SeqCst) == 0 {
                assert_eq!(
                    [text(&b, "stopLoss"), text(&b, "slTriggerBy"), text(&b, "slOrderType")],
                    ["90000", "mark", "market"]
                );
                return ok(&format!(r#"{{"orderId":"sl1","clientOid":{}}}"#, b["clientOid"]));
            }
            assert_eq!([text(&b, "takeProfit"), text(&b, "tpTriggerBy")], ["110000", "mark"]);
            reply(r#"{"code":"40017","msg":"price rejected","data":null}"#)
        });
        let p = position("BTCUSDT", "long", "net", "cross", "1");
        let err = c.protect(&p, "90000", "110000").await.unwrap_err();
        let partial = err.downcast_ref::<PartialError>().expect("a partial failure");
        assert_eq!(partial.succeeded.len(), 1);
        assert_eq!(partial.succeeded[0].id, "sl1");
        assert_eq!(posts.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn malformed_queries_and_write_acknowledgments() {
        for data in ["{}", r#"{"list":[null]}"#, r#"{"list":[{}]}"#] {
            let c = client(Perpetual, move |_| ok(data));
            assert!(c.positions("BTCUSDT").await.is_err(), "accepted malformed positions {data}");
        }
        for data in ["{}", "[]", r#"{"clientOid":"someoneelse"}"#] {
            let c = client(Spot, move |_| ok(data));
            let r = OrderRequest {
                symbol: "BTCUSDT".into(),
                side: "sell".into(),
                kind: "market".into(),
                amount: "1".into(),
                ..Default::default()
            };
            let err = c.place(r).await.unwrap_err();
            assert!(unknown_outcome(&err).is_some(), "missing unknown outcome {data}: {err}");
        }
    }

    #[tokio::test]
    async fn close_caps_reviewed_size_and_preserves_hedge_direction() {
        for (side, action, mode) in
            [("long", "sell", "hedge_mode"), ("short", "buy", "hedge_mode"), ("short", "buy", "one_way_mode")]
        {
            let posts = Arc::new(AtomicUsize::new(0));
            let seen = posts.clone();
            let c = client(Perpetual, move |r| {
                if path_of(r) == "/api/v3/position/current-position" {
                    return ok(&format!(
                        r#"{{"list":[{{"symbol":"BTCUSDT","posSide":"{side}","holdMode":"{mode}","marginMode":"isolated","total":"2","avgPrice":"100000","markPrice":"100000"}}]}}"#
                    ));
                }
                seen.fetch_add(1, SeqCst);
                let b = body(r);
                assert_eq!(
                    [text(&b, "qty"), text(&b, "side"), text(&b, "marginMode")],
                    ["1", action, "isolated"],
                    "incorrect close {b}"
                );
                if mode == "hedge_mode" {
                    assert_eq!([text(&b, "posSide"), text(&b, "reduceOnly")], [side, ""], "{b}");
                } else {
                    assert_eq!([text(&b, "posSide"), text(&b, "reduceOnly")], ["", "yes"], "{b}");
                }
                ok(&format!(r#"{{"orderId":null,"clientOid":{}}}"#, b["clientOid"]))
            });
            let ps = if mode == "one_way_mode" { "net" } else { side };
            let o = c.close(&position("BTCUSDT", side, ps, "isolated", "1")).await.unwrap();
            assert!(!o.client_id.is_empty());
            assert_eq!(posts.load(SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn hedge_protection_short_uses_buy_to_close() {
        let c = client(Perpetual, |r| {
            if path_of(r) == "/api/v3/position/current-position" {
                return ok(
                    r#"{"list":[{"symbol":"BTCUSDT","posSide":"short","holdMode":"hedge_mode","marginMode":"isolated","total":"0.02","avgPrice":"100000","markPrice":"100000"}]}"#,
                );
            }
            let b = body(r);
            assert_eq!(
                [text(&b, "side"), text(&b, "posSide"), text(&b, "qty"), text(&b, "tpslMode")],
                ["buy", "short", "0.02", "partial"],
                "unsafe hedge protection {b}"
            );
            assert_eq!([text(&b, "reduceOnly"), text(&b, "stopLoss")], ["", "110000"]);
            ok(&format!(r#"{{"orderId":"sl1","clientOid":{}}}"#, b["clientOid"]))
        });
        let p = position("BTCUSDT", "short", "short", "isolated", "0.02");
        let os = c.protect(&p, "110000", "").await.unwrap();
        assert!(os.len() == 1 && os[0].side == "buy", "{os:?}");
    }

    #[tokio::test]
    async fn cancel_rejects_another_order_acknowledgment() {
        let c = client(Spot, |_| ok(r#"{"orderId":"someoneelse"}"#));
        let o = Order { id: "wanted".into(), symbol: "BTCUSDT".into(), ..Default::default() };
        let err = c.cancel(&o).await.unwrap_err();
        assert!(unknown_outcome(&err).is_some(), "accepted unrelated cancel ack: {err}");
    }
}
