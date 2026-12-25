//! Bitget classic account adapter (v2 API).

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{
    client::{Client, Row, Values, close_side, field, first_text, obj, query_rows, rows, str_of, values},
    entry::{
        cancel_identity_matches, complete_order, is_protection_type, normalized_position_side, positive_text,
        set_exit_trigger,
    },
    types::*,
};

impl Client {
    pub(crate) async fn bitget_balances(&self) -> Result<Vec<Balance>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let (path, q) = if perpetual {
            ("/api/v2/mix/account/accounts", values(&[("productType", "USDT-FUTURES")]))
        } else {
            ("/api/v2/spot/account/assets", values(&[("assetType", "all")]))
        };
        let v = self.request("GET", path, q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let (frozen, locked) = (str_of(r, "frozen"), str_of(r, "locked"));
            let mut b = Balance {
                asset: str_of(r, "coin"),
                free: str_of(r, "available"),
                locked: add(&frozen, &locked),
                total: String::new(),
            };
            if !perpetual && (!number(&frozen) || !number(&locked)) {
                bail!("Invalid exchange balance amount");
            }
            b.total = add(&b.free, &b.locked);
            if perpetual {
                b.asset = str_of(r, "marginCoin");
                b.total = str_of(r, "accountEquity");
                b.locked = locked;
            }
            if b.asset.is_empty() || !number(&b.free) || !number(&b.total) {
                bail!("Invalid exchange balance row");
            }
            out.push(b);
        }
        Ok(out)
    }

    pub(crate) async fn bitget_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let mut q = values(&[("limit", "100"), ("symbol", symbol)]);
        let (base, name) = if perpetual {
            q.set("productType", "USDT-FUTURES");
            ("/api/v2/mix/order/", if history { "orders-history" } else { "orders-pending" })
        } else {
            ("/api/v2/spot/trade/", if history { "history-orders" } else { "unfilled-orders" })
        };
        let v = self.request("GET", &format!("{base}{name}"), q.clone(), None, "").await?;
        let list = if perpetual { bitget_order_rows(&v)? } else { query_rows(&v)? };
        let mut out = Vec::new();
        for r in list {
            if str_of(r, "orderId").is_empty() || str_of(r, "symbol").is_empty() {
                bail!("Invalid exchange order row");
            }
            out.push(bitget_order(r, false));
        }
        if perpetual {
            let name = if history { "orders-plan-history" } else { "orders-plan-pending" };
            for plan in ["profit_loss", "normal_plan"] {
                q.set("planType", plan);
                let v = self.request("GET", &format!("{base}{name}"), q.clone(), None, "").await?;
                for r in bitget_order_rows(&v)? {
                    if str_of(r, "orderId").is_empty() || str_of(r, "symbol").is_empty() {
                        bail!("Invalid exchange algo order row");
                    }
                    out.push(bitget_order(r, true));
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn bitget_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let q = values(&[("productType", "USDT-FUTURES"), ("marginCoin", "USDT")]);
        let v = self.request("GET", "/api/v2/mix/position/all-position", q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let total = str_of(r, "total");
            if str_of(r, "symbol").is_empty() || !number(&total) {
                bail!("Invalid exchange position row");
            }
            let sym = str_of(r, "symbol").to_uppercase();
            if !symbol.is_empty() && sym != symbol {
                continue;
            }
            if !nonzero(&total) {
                continue;
            }
            let side = str_of(r, "holdSide");
            if side != "long" && side != "short" {
                bail!("Unsupported Bitget position side");
            }
            let position_side = match str_of(r, "posMode").as_str() {
                "one_way_mode" => "net".to_owned(),
                "hedge_mode" => side.clone(),
                _ => bail!("Unsupported Bitget position mode"),
            };
            let mut mode = str_of(r, "marginMode");
            if mode == "crossed" {
                mode = "cross".into();
            }
            out.push(Position {
                symbol: sym,
                side,
                amount: abs(&total).into(),
                entry_price: str_of(r, "openPriceAvg"),
                mark_price: str_of(r, "markPrice"),
                unrealized_pnl: str_of(r, "unrealizedPL"),
                margin_mode: mode,
                position_side,
                leverage: first_text(r, &["leverage"]),
                liquidation_price: first_text(r, &["liquidationPrice", "liqPrice"]),
                ..Default::default()
            });
        }
        Ok(out)
    }

    pub(crate) async fn bitget_place(&self, r: OrderRequest) -> Result<Order> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let mut path = "/api/v2/spot/trade/place-order";
        let mut b = json!({
            "symbol": r.symbol,
            "side": r.side,
            "orderType": r.kind,
            "size": r.amount,
            "clientOid": r.client_id,
        });
        if r.kind == "limit" {
            b["price"] = r.price.as_str().into();
            b["force"] = "gtc".into();
        }
        if perpetual {
            path = "/api/v2/mix/order/place-order";
            b["productType"] = "USDT-FUTURES".into();
            b["marginCoin"] = "USDT".into();
            b["marginMode"] = match r.margin_mode.as_str() {
                "" | "cross" => "crossed",
                other => other,
            }
            .into();
            let ps = r.position_side.as_str();
            let opposes = ps == "long" && r.side != "sell" || ps == "short" && r.side != "buy";
            let differs = ps == "long" && r.side != "buy" || ps == "short" && r.side != "sell";
            if ps == "long" || ps == "short" {
                b["tradeSide"] = "open".into();
                if r.reduce_only {
                    if opposes {
                        bail!("A closing hedge order must oppose the held side");
                    }
                    b["tradeSide"] = "close".into();
                    b["side"] = if ps == "short" { "sell" } else { "buy" }.into();
                } else if differs {
                    bail!("Bitget hedge opening side must match the selected position side");
                }
            } else {
                // One-way accounts also require tradeSide on Bitget v2; sending
                // only reduceOnly is rejected with 40774 (unilateral position
                // type).
                b["tradeSide"] = if r.reduce_only { "close" } else { "open" }.into();
            }
        }
        // Bitget preset TP/SL takes only the trigger prices. The optional
        // execute-price fields must be >0 when present (error 40808:
        // exeTakeProfitPrice gt 0), so leaving them out is what makes the
        // triggered order execute at market, as Bitget's own examples do.
        if !r.attached.stop_loss.is_empty() {
            b["presetStopLossPrice"] = r.attached.stop_loss.as_str().into();
        }
        if !r.attached.take_profit.is_empty() {
            b["presetStopSurplusPrice"] = r.attached.take_profit.as_str().into();
        }
        let v = self.request("POST", path, Values::default(), Some(b), &r.client_id).await?;
        let ack = self.acknowledged(&v, "orderId", "clientOid", &r.client_id, perpetual && r.reduce_only)?;
        let mut o = bitget_order(ack, false);
        o.symbol = r.symbol.clone();
        o.client_id = r.client_id.clone();
        o.side = r.side.clone();
        o.kind = r.kind.clone();
        o.amount = r.amount.clone();
        o.price = r.price.clone();
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn bitget_cancel(&self, o: &Order) -> Result<()> {
        let mut path = "/api/v2/spot/trade/cancel-order";
        let (id_key, id) =
            if o.id.is_empty() { ("clientOid", o.client_id.as_str()) } else { ("orderId", o.id.as_str()) };
        let mut b = json!({ "symbol": o.symbol });
        b[id_key] = id.into();
        let perpetual = self.cfg.market == Market::Perpetual;
        if perpetual {
            path = "/api/v2/mix/order/cancel-order";
            b["productType"] = "USDT-FUTURES".into();
            b["marginCoin"] = "USDT".into();
        }
        if o.algo {
            if !perpetual {
                return Err(anyhow!("Unsupported spot algo cancellation"));
            }
            path = "/api/v2/mix/order/cancel-plan-order";
            let mut entry = Row::new();
            entry.insert(id_key.into(), id.into());
            if let Some(m) = b.as_object_mut() {
                m.remove("orderId");
                m.remove("clientOid");
            }
            b["orderIdList"] = Value::Array(vec![Value::Object(entry)]);
            if !o.kind.is_empty() {
                b["planType"] = o.kind.as_str().into();
            }
        }
        let v = self.request("POST", path, Values::default(), Some(b), &o.client_id).await?;
        let v = obj(&v);
        if let Some(failed) = rows(field(v, "failureList")).first() {
            let message = self.redact(&str_of(failed, "errorMsg"));
            return Err(APIError { exchange: Exchange::Bitget, code: "cancel_failed".into(), message }.into());
        }
        let confirmed = if o.algo {
            let succeeded = rows(field(v, "successList"));
            succeeded.len() == 1 && cancel_identity_matches(succeeded[0], "orderId", "clientOid", o)
        } else {
            cancel_identity_matches(v, "orderId", "clientOid", o)
        };
        if !confirmed {
            return Err(UnknownOutcome { client_id: o.client_id.clone() }.into());
        }
        Ok(())
    }

    pub(crate) async fn bitget_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let plan = if kind == "take_profit" { "profit_plan" } else { "loss_plan" };
        let mut hold = p.side.as_str();
        if p.position_side == "net" {
            hold = if p.side == "short" { "sell" } else { "buy" };
        }
        let b = json!({
            "symbol": p.symbol,
            "productType": "USDT-FUTURES",
            "marginCoin": "USDT",
            "planType": plan,
            "triggerPrice": price,
            "triggerType": "mark_price",
            "executePrice": "0",
            "holdSide": hold,
            "size": p.amount,
            "clientOid": id,
        });
        let path = "/api/v2/mix/order/place-tpsl-order";
        let v = self.request("POST", path, Values::default(), Some(b), id).await?;
        let ack = self.acknowledged(&v, "orderId", "clientOid", id, false)?;
        let mut o = bitget_order(ack, true);
        o.symbol = p.symbol.clone();
        o.client_id = id.into();
        o.side = close_side(p).into();
        o.amount = p.amount.clone();
        o.kind = plan.into();
        o.trigger_price = price.into();
        o.position_side = p.position_side.clone();
        o.reduce_only = true;
        set_exit_trigger(&mut o);
        Ok(o)
    }
}

pub(crate) fn bitget_order(r: &Row, algo: bool) -> Order {
    let reduce = str_of(r, "reduceOnly");
    let mut o = Order {
        id: str_of(r, "orderId"),
        client_id: str_of(r, "clientOid"),
        symbol: str_of(r, "symbol").to_uppercase(),
        side: str_of(r, "side"),
        kind: str_of(r, "orderType"),
        amount: str_of(r, "size"),
        price: str_of(r, "price"),
        avg_price: str_of(r, "priceAvg"),
        filled: str_of(r, "baseVolume"),
        status: str_of(r, "status"),
        time: first_text(r, &["createTime", "uTime", "cTime"]),
        algo,
        position_side: normalized_position_side(&str_of(r, "posSide")),
        reduce_only: reduce.eq_ignore_ascii_case("yes")
            || reduce.eq_ignore_ascii_case("true")
            || str_of(r, "tradeSide") == "close",
        stop_loss: positive_text(&str_of(r, "presetStopLossPrice")),
        take_profit: positive_text(&str_of(r, "presetStopSurplusPrice")),
        ..Default::default()
    };
    if o.price.is_empty() {
        o.price = str_of(r, "priceAvg");
    }
    if o.status.is_empty() {
        o.status = str_of(r, "state");
    }
    if algo {
        o.kind = str_of(r, "planType");
        o.trigger_price = str_of(r, "triggerPrice");
        if o.status.is_empty() {
            o.status = str_of(r, "planStatus");
        }
        if is_protection_type(&o.kind) {
            o.reduce_only = true;
            if str_of(r, "posMode") == "one_way_mode" {
                o.position_side = "net".into();
            }
            if o.position_side == "long" {
                o.side = "sell".into();
            }
            if o.position_side == "short" {
                o.side = "buy".into();
            }
            let held = match str_of(r, "holdSide").as_str() {
                "long" => Some(("sell", "long")),
                "short" => Some(("buy", "short")),
                "buy" => Some(("sell", "net")),
                "sell" => Some(("buy", "net")),
                _ => None,
            };
            if let Some((side, position_side)) = held {
                o.side = side.into();
                o.position_side = position_side.into();
            }
            set_exit_trigger(&mut o);
        }
    }
    o
}

/// The `entrustedList` of a mix order page, which Bitget sends as null when it
/// is empty.
pub(crate) fn bitget_order_rows(v: &Value) -> Result<Vec<&Row>> {
    let m = v.as_object().ok_or_else(|| anyhow!("Expected a Bitget order response object"))?;
    match m.get("entrustedList") {
        None => bail!("Bitget order response is missing entrustedList"),
        Some(Value::Null) => Ok(Vec::new()),
        Some(list) => query_rows(list),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        testutil::{envelope, reply, wire_client},
        types::{Exchange, Market},
    };

    #[tokio::test]
    async fn liquidation_price() {
        let c = wire_client(Exchange::Bitget, Market::Perpetual, |_| {
            reply(envelope(
                Exchange::Bitget,
                r#"[{"symbol":"BTCUSDT","total":"0.01","holdSide":"long","posMode":"one_way_mode","openPriceAvg":"80000","markPrice":"80100","unrealizedPL":"1","liquidationPrice":"60900.5"}]"#,
            ))
        });
        let ps = c.positions("").await.unwrap();
        assert!(ps.len() == 1 && ps[0].liquidation_price == "60900.5", "{ps:?}");
    }
}
