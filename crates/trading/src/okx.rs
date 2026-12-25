//! OKX V5 spot and USDT swaps.

use std::collections::HashSet;

use anyhow::{Result, bail};
use serde_json::{Map, Value};

use crate::{
    client::{Client, Row, Values, close_side, field, first, first_text, query_rows, rows, str_of, values},
    entry::{cancel_identity_matches, complete_order, normalized_position_side, positive_text, set_exit_trigger},
    types::*,
};

impl Client {
    pub(crate) async fn okx_balances(&self) -> Result<Vec<Balance>> {
        let v = self.request("GET", "/api/v5/account/balance", Values::default(), None, "").await?;
        let mut out = Vec::new();
        for account in query_rows(&v)? {
            for r in query_rows(field(account, "details"))? {
                let mut free = str_of(r, "availBal");
                if free.is_empty() {
                    free = str_of(r, "availEq");
                }
                if str_of(r, "ccy").is_empty() || !number(&free) || !number(&str_of(r, "cashBal")) {
                    bail!("Invalid exchange balance row");
                }
                out.push(Balance {
                    asset: str_of(r, "ccy"),
                    free,
                    locked: str_of(r, "frozenBal"),
                    total: str_of(r, "cashBal"),
                });
            }
        }
        Ok(out)
    }

    pub(crate) async fn okx_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let inst_type = if perpetual { "SWAP" } else { "SPOT" };
        let path = if history { "/api/v5/trade/orders-history" } else { "/api/v5/trade/orders-pending" };
        let q = values(&[("instType", inst_type), ("limit", "100"), ("instId", symbol)]);
        let v = self.request("GET", path, q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            if str_of(r, "ordId").is_empty() || str_of(r, "instId").is_empty() {
                bail!("Invalid exchange order row");
            }
            out.push(okx_order(r, false));
        }
        if !perpetual {
            return Ok(out);
        }
        let path = if history { "/api/v5/trade/orders-algo-history" } else { "/api/v5/trade/orders-algo-pending" };
        let mut q = values(&[("instType", inst_type), ("limit", "100"), ("instId", symbol)]);
        let states: &[&str] = if history { &["effective", "canceled", "order_failed"] } else { &[""] };
        let mut seen = HashSet::new();
        for kind in ["conditional", "oco"] {
            q.set("ordType", kind);
            for &state in states {
                if !state.is_empty() {
                    q.set("state", state);
                }
                let v = self.request("GET", path, q.clone(), None, "").await?;
                for r in query_rows(&v)? {
                    if str_of(r, "algoId").is_empty() || str_of(r, "instId").is_empty() {
                        bail!("Invalid exchange algo order row");
                    }
                    if seen.insert(str_of(r, "algoId")) {
                        out.push(okx_order(r, true));
                    }
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn okx_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let q = values(&[("instType", "SWAP"), ("instId", symbol)]);
        let v = self.request("GET", "/api/v5/account/positions", q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let (sym, a) = (str_of(r, "instId"), str_of(r, "pos"));
            if sym.is_empty() || !number(&a) {
                bail!("Invalid exchange position row");
            }
            if !sym.ends_with("-USDT-SWAP") || !nonzero(&a) {
                continue;
            }
            let position_side = str_of(r, "posSide");
            let mut side = position_side.as_str();
            if side == "net" {
                side = if a.starts_with('-') { "short" } else { "long" };
            }
            if side != "long" && side != "short" {
                bail!("Unsupported OKX position mode");
            }
            out.push(Position {
                side: side.into(),
                symbol: sym,
                amount: abs(&a).into(),
                entry_price: str_of(r, "avgPx"),
                mark_price: str_of(r, "markPx"),
                unrealized_pnl: str_of(r, "upl"),
                margin_mode: str_of(r, "mgnMode"),
                position_side,
                leverage: first_text(r, &["lever"]),
                liquidation_price: first_text(r, &["liqPx", "liquidationPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    pub(crate) async fn okx_place(&self, r: OrderRequest) -> Result<Order> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let margin = match r.margin_mode.as_str() {
            _ if !perpetual => "cash",
            "" => "cross",
            mode => mode,
        };
        let mut b = object(&[
            ("instId", &r.symbol),
            ("tdMode", margin),
            ("side", &r.side),
            ("ordType", &r.kind),
            ("sz", &r.amount),
            ("clOrdId", &r.client_id),
        ]);
        if r.kind == "limit" {
            b.insert("px".into(), r.price.clone().into());
        }
        if self.cfg.market == Market::Spot && r.kind == "market" {
            let unit = if r.quantity_unit == "quote" { "quote_ccy" } else { "base_ccy" };
            b.insert("tgtCcy".into(), unit.into());
        }
        if perpetual {
            let mut ps = r.position_side.clone();
            if ps.is_empty() {
                // Net/one-way accounts require posSide=net. Hedge accounts
                // reject net and need long/short derived from the order side.
                // Query the account mode instead of always defaulting to net.
                ps = "net".into();
                if self.position_mode().await.is_ok_and(|mode| mode == "hedge") {
                    ps = if r.side.eq_ignore_ascii_case("buy") { "long" } else { "short" }.into();
                }
            }
            b.insert("posSide".into(), ps.clone().into());
            if r.reduce_only {
                if ps == "net" {
                    b.insert("reduceOnly".into(), true.into());
                } else if ps == "long" && r.side != "sell" || ps == "short" && r.side != "buy" {
                    bail!("A closing hedge order must oppose the held side");
                }
            }
        }
        let (sl, tp) = (&r.attached.stop_loss, &r.attached.take_profit);
        if !sl.is_empty() || !tp.is_empty() {
            let mut attached = object(&[("attachAlgoClOrdId", &r.client_id)]);
            for (prefix, price) in [("sl", sl), ("tp", tp)] {
                if !price.is_empty() {
                    trigger(&mut attached, prefix, price);
                }
            }
            b.insert("attachAlgoOrds".into(), Value::Array(vec![attached.into()]));
        }
        let body = Some(Value::Object(b));
        let v = self.request("POST", "/api/v5/trade/order", Values::default(), body, &r.client_id).await?;
        let ack = self.acknowledged(&v, "ordId", "clOrdId", &r.client_id, false)?;
        let mut o = okx_order(ack, false);
        o.symbol = r.symbol.clone();
        o.client_id = r.client_id.clone();
        o.side = r.side.clone();
        o.kind = r.kind.clone();
        o.amount = r.amount.clone();
        o.price = r.price.clone();
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn okx_cancel(&self, o: &Order) -> Result<()> {
        let mut b = object(&[("instId", &o.symbol)]);
        let mut path = "/api/v5/trade/cancel-order";
        let body = if o.algo {
            if o.id.is_empty() {
                bail!("Algo ID is required");
            }
            b.insert("algoId".into(), o.id.clone().into());
            path = "/api/v5/trade/cancel-algos";
            Value::Array(vec![b.into()])
        } else {
            if !o.id.is_empty() {
                b.insert("ordId".into(), o.id.clone().into());
            } else {
                b.insert("clOrdId".into(), o.client_id.clone().into());
            }
            Value::Object(b)
        };
        let v = self.request("POST", path, Values::default(), Some(body), &o.client_id).await?;
        let (key, client_key) = if o.algo { ("algoId", "algoClOrdId") } else { ("ordId", "clOrdId") };
        if !cancel_identity_matches(first(&v), key, client_key, o) {
            return Err(UnknownOutcome { client_id: o.client_id.clone() }.into());
        }
        Ok(())
    }

    pub(crate) async fn okx_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let mut b = object(&[
            ("instId", &p.symbol),
            ("tdMode", &p.margin_mode),
            ("side", close_side(p)),
            ("posSide", &p.position_side),
            ("ordType", "conditional"),
            ("sz", &p.amount),
            ("algoClOrdId", id),
        ]);
        if p.position_side == "net" {
            b.insert("reduceOnly".into(), true.into());
        }
        trigger(&mut b, if kind == "take_profit" { "tp" } else { "sl" }, price);
        let body = Some(Value::Object(b));
        let v = self.request("POST", "/api/v5/trade/order-algo", Values::default(), body, id).await?;
        let ack = self.acknowledged(&v, "algoId", "algoClOrdId", id, false)?;
        let mut o = okx_order(ack, true);
        o.symbol = p.symbol.clone();
        o.client_id = id.into();
        o.side = close_side(p).into();
        o.amount = p.amount.clone();
        o.kind = kind.into();
        o.trigger_price = price.into();
        o.position_side = p.position_side.clone();
        o.reduce_only = true;
        set_exit_trigger(&mut o);
        Ok(o)
    }
}

fn object(fields: &[(&str, &str)]) -> Map<String, Value> {
    fields.iter().map(|&(k, v)| (k.to_owned(), v.into())).collect()
}

/// A market exit fired by the mark price.
fn trigger(b: &mut Map<String, Value>, prefix: &str, price: &str) {
    b.insert(format!("{prefix}TriggerPx"), price.into());
    b.insert(format!("{prefix}OrdPx"), "-1".into());
    b.insert(format!("{prefix}TriggerPxType"), "mark".into());
}

pub(crate) fn okx_order(r: &Row, algo: bool) -> Order {
    let mut o = Order {
        id: str_of(r, "ordId"),
        client_id: str_of(r, "clOrdId"),
        symbol: str_of(r, "instId"),
        side: str_of(r, "side"),
        kind: str_of(r, "ordType"),
        amount: str_of(r, "sz"),
        price: str_of(r, "px"),
        avg_price: str_of(r, "avgPx"),
        filled: str_of(r, "accFillSz"),
        status: str_of(r, "state"),
        time: first_text(r, &["cTime", "uTime"]),
        algo,
        ..Default::default()
    };
    o.position_side = normalized_position_side(&str_of(r, "posSide"));
    o.reduce_only = str_of(r, "reduceOnly") == "true";
    o.stop_loss = positive_text(&str_of(r, "slTriggerPx"));
    o.take_profit = positive_text(&str_of(r, "tpTriggerPx"));
    for child in rows(field(r, "attachAlgoOrds")) {
        let sl = positive_text(&str_of(child, "slTriggerPx"));
        if !sl.is_empty() {
            o.stop_loss = sl;
        }
        let tp = positive_text(&str_of(child, "tpTriggerPx"));
        if !tp.is_empty() {
            o.take_profit = tp;
        }
    }
    if algo {
        o.id = str_of(r, "algoId");
        o.client_id = str_of(r, "algoClOrdId");
        o.trigger_price = o.stop_loss.clone();
        if !o.trigger_price.is_empty() {
            o.kind = "stop_loss".into();
        } else {
            o.trigger_price = o.take_profit.clone();
            o.kind = "take_profit".into();
        }
        if !o.stop_loss.is_empty() && !o.take_profit.is_empty() {
            o.kind = "tpsl".into();
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use std::sync::Arc;

    use super::*;
    use crate::testutil::*;

    // OKX hedge accounts reject posSide=net. When the caller names no position
    // side, the adapter must query the account mode and derive long/short from
    // the order side (live OKX 51000 "Parameter posSide error").
    #[tokio::test]
    async fn hedge_account_derives_pos_side() {
        for (side, want) in [("buy", "long"), ("sell", "short")] {
            let sent = Arc::new(Mutex::new(String::new()));
            let got = sent.clone();
            let c = wire_client(Exchange::OKX, Market::Perpetual, move |r| match path_of(r).as_str() {
                "/api/v5/account/config" => reply(r#"{"code":"0","data":[{"posMode":"long_short_mode"}]}"#),
                "/api/v5/trade/order" => {
                    *got.lock() = body(r)["posSide"].as_str().unwrap().to_owned();
                    reply(r#"{"code":"0","data":[{"ordId":"o1","clOrdId":"c1","sCode":"0"}]}"#)
                }
                other => panic!("unexpected request {other}"),
            });
            c.place(OrderRequest {
                symbol: "BTC-USDT-SWAP".into(),
                side: side.into(),
                kind: "limit".into(),
                amount: "0.02".into(),
                price: "46000".into(),
                client_id: "c1".into(),
                ..Default::default()
            })
            .await
            .unwrap();
            assert_eq!(*sent.lock(), want, "{side}");
        }
    }

    #[tokio::test]
    async fn positions_show_the_liquidation_price() {
        let c = wire_client(Exchange::OKX, Market::Perpetual, |_| {
            reply(
                r#"{"code":"0","data":[{"instId":"BTC-USDT-SWAP","pos":"0.01","posSide":"net","avgPx":"80000","markPx":"80100","upl":"1","mgnMode":"cross","liqPx":"61000.25"}]}"#,
            )
        });
        let ps = c.positions("").await.unwrap();
        assert_eq!(ps.len(), 1, "{ps:?}");
        assert_eq!(ps[0].liquidation_price, "61000.25");
    }
}
