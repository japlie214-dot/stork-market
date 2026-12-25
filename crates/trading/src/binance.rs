//! Binance spot and USDT-M futures.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow, bail};
use futures_util::{StreamExt, stream};

use crate::{
    client::{Client, Row, Values, close_side, first_text, obj, object_rows, query_rows, str_of, values},
    entry::{cancel_identity_matches, complete_order, normalized_position_side, set_exit_trigger},
    types::*,
};

impl Client {
    pub(crate) async fn binance_balances(&self) -> Result<Vec<Balance>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let path = if perpetual { "/fapi/v2/balance" } else { "/api/v3/account" };
        let v = self.request("GET", path, Values::default(), None, "").await?;
        let rs = if self.cfg.market == Market::Spot { object_rows(&v, "balances")? } else { query_rows(&v)? };
        let mut out = Vec::with_capacity(rs.len());
        for r in rs {
            let mut b = Balance {
                asset: str_of(r, "asset"),
                free: str_of(r, "free"),
                locked: str_of(r, "locked"),
                ..Default::default()
            };
            if b.asset.is_empty() {
                bail!("Exchange balance is missing its asset");
            }
            if perpetual {
                b.free = str_of(r, "availableBalance");
                b.total = str_of(r, "balance");
                if !number(&b.free) || !number(&b.total) {
                    bail!("Invalid exchange balance amount");
                }
                b.locked = add(&b.total, &format!("-{}", b.free));
            } else {
                if !number(&b.free) || !number(&b.locked) {
                    bail!("Invalid exchange balance amount");
                }
                b.total = add(&b.free, &b.locked);
            }
            out.push(b);
        }
        Ok(out)
    }

    /// Reads one order endpoint. allOrders and allAlgoOrders require a symbol;
    /// the open variants accept a blank one for every market.
    pub(crate) async fn binance_fetch_orders(
        &self,
        base: &str,
        name: &str,
        symbol: &str,
        algo: bool,
    ) -> Result<Vec<Order>> {
        let mut q = values(&[("limit", history_limit(name.starts_with("all")))]);
        if !symbol.is_empty() {
            q.set("symbol", symbol);
        }
        let v = self.request("GET", &format!("{base}{name}"), q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            if algo {
                if str_of(r, "algoId").is_empty() || str_of(r, "symbol").is_empty() {
                    bail!("Invalid exchange algo order row");
                }
            } else if str_of(r, "orderId").is_empty() || str_of(r, "symbol").is_empty() {
                bail!("Invalid exchange order row");
            }
            out.push(binance_order(r, algo));
        }
        Ok(out)
    }

    /// The markets worth asking allOrders for when the order page's symbol
    /// filter is blank. Binance has no account-wide allOrders, so we ask for
    /// the markets with open orders, positions or balances instead of walking
    /// the entire exchangeInfo list.
    pub(crate) async fn binance_recent_symbols(&self, open: &[Order]) -> Vec<String> {
        let mut latest: HashMap<String, String> = HashMap::new();
        for o in open {
            if !o.symbol.is_empty() {
                latest.insert(o.symbol.clone(), o.time.clone());
            }
        }
        // myTrades and userTrades need a symbol too (-1102 without one), so the
        // markets come from what the account holds: positions on futures,
        // non-zero balances on spot.
        if self.cfg.market == Market::Perpetual {
            if let Ok(ps) = self.binance_positions("").await {
                for p in ps {
                    if !p.symbol.is_empty() {
                        latest.entry(p.symbol).or_default();
                    }
                }
            }
        } else if let Ok(bs) = self.binance_balances().await {
            for b in bs {
                if b.asset.is_empty() || !number(&b.total) || !nonzero(&b.total) {
                    continue;
                }
                if matches!(b.asset.as_str(), "USDT" | "USDC" | "BUSD") {
                    continue;
                }
                for quote in ["USDT", "USDC"] {
                    latest.entry(format!("{}{quote}", b.asset)).or_default();
                }
            }
        }
        let mut list: Vec<(String, String)> = latest.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list.into_iter().take(16).map(|(symbol, _)| symbol).collect()
    }

    /// Both histories of one market; a failed read leaves that market out.
    async fn binance_market_history(&self, base: &str, symbol: &str) -> Vec<Order> {
        let mut got = self.binance_fetch_orders(base, "allOrders", symbol, false).await.unwrap_or_default();
        if self.cfg.market == Market::Perpetual {
            got.extend(self.binance_fetch_orders(base, "allAlgoOrders", symbol, true).await.unwrap_or_default());
        }
        got
    }

    pub(crate) async fn binance_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let base = if perpetual { "/fapi/v1/" } else { "/api/v3/" };
        let one_market = history && !symbol.is_empty();
        let name = if one_market { "allOrders" } else { "openOrders" };
        let mut out = self.binance_fetch_orders(base, name, symbol, false).await?;
        if perpetual {
            let name = if one_market { "allAlgoOrders" } else { "openAlgoOrders" };
            out.extend(self.binance_fetch_orders(base, name, symbol, true).await?);
        }
        if history && symbol.is_empty() {
            // A blank filter used to degrade to open orders only, so cancelled
            // and filled orders looked like "no orders". Ask allOrders for the
            // markets this account traded recently and merge them in.
            let symbols = self.binance_recent_symbols(&out).await;
            // A blank filter can touch a dozen markets. Fetch them a few at a
            // time: one request per symbol in a row makes the order page wait
            // for the whole round trip of every market.
            let jobs: Vec<_> = symbols.iter().map(|s| self.binance_market_history(base, s)).collect();
            let fetched: Vec<Vec<Order>> = stream::iter(jobs).buffered(6).collect().await;
            out.extend(fetched.into_iter().flatten());
            let mut seen = HashSet::new();
            out.retain(|o| {
                let key = format!("{}|{}", o.id, o.client_id);
                key != "|" && seen.insert(key)
            });
            out.sort_by(|a, b| b.time.cmp(&a.time));
        }
        Ok(out)
    }

    pub(crate) async fn binance_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        let q = values(&[("symbol", symbol)]);
        let v = self.request("GET", "/fapi/v2/positionRisk", q, None, "").await?;
        let mut out = Vec::new();
        for r in query_rows(&v)? {
            let a = str_of(r, "positionAmt");
            if str_of(r, "symbol").is_empty() || !number(&a) {
                bail!("Invalid exchange position row");
            }
            if !nonzero(&a) {
                continue;
            }
            let side = if a.starts_with('-') { "short" } else { "long" };
            let position_side = normalized_position_side(&str_of(r, "positionSide"));
            if !matches!(position_side.as_str(), "long" | "short" | "net") {
                bail!("Unsupported Binance position mode");
            }
            out.push(Position {
                symbol: str_of(r, "symbol"),
                side: side.into(),
                amount: abs(&a).into(),
                entry_price: str_of(r, "entryPrice"),
                mark_price: str_of(r, "markPrice"),
                unrealized_pnl: str_of(r, "unRealizedProfit"),
                margin_mode: str_of(r, "marginType"),
                position_side,
                leverage: first_text(r, &["leverage"]),
                liquidation_price: str_of(r, "liquidationPrice"),
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// Whether the account uses hedge (long/short) mode. Binance rejects BOTH
    /// with "position side does not match user's setting" on a hedge account,
    /// and rejects LONG/SHORT on a one-way account.
    pub(crate) async fn binance_dual_side(&self) -> Result<bool> {
        let v = self.request("GET", "/fapi/v1/positionSide/dual", Values::default(), None, "").await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Binance position mode response"))?;
        Ok(str_of(m, "dualSidePosition") == "true")
    }

    /// The positionSide Binance expects for this order. A hedge account needs
    /// long/short derived from the trade direction: an entry follows buy/sell,
    /// a reduce-only close is the opposite side of the holding.
    pub(crate) async fn binance_order_side(&self, r: &OrderRequest) -> String {
        let ps = r.position_side.to_lowercase();
        let side = match self.binance_dual_side().await {
            // Keep the prior behaviour if the account-mode query is unavailable.
            Err(_) if ps.is_empty() || ps == "net" => "both",
            Err(_) => return ps,
            Ok(false) => "both",
            Ok(true) if ps == "long" || ps == "short" => return ps,
            Ok(true) if (r.side == "buy") != r.reduce_only => "long",
            Ok(true) => "short",
        };
        side.into()
    }

    pub(crate) async fn binance_place(&self, r: OrderRequest) -> Result<Order> {
        let perpetual = self.cfg.market == Market::Perpetual;
        if perpetual && !r.margin_mode.is_empty() {
            let q = values(&[("symbol", &r.symbol)]);
            let v = self.request("GET", "/fapi/v1/symbolConfig", q, None, "").await?;
            let mut matched = false;
            for row in query_rows(&v)? {
                if str_of(row, "symbol") != r.symbol {
                    continue;
                }
                matched = true;
                let mut mode = str_of(row, "marginType").to_lowercase();
                if mode == "crossed" {
                    mode = "cross".into();
                }
                if mode != r.margin_mode {
                    bail!(
                        "Requested margin mode differs from Binance symbol settings; change it at the exchange and refresh"
                    );
                }
            }
            if !matched {
                bail!("Binance symbol configuration was not returned");
            }
        }
        let path = if perpetual { "/fapi/v1/order" } else { "/api/v3/order" };
        let mut q = values(&[
            ("symbol", &r.symbol),
            ("side", &r.side.to_uppercase()),
            ("type", &r.kind.to_uppercase()),
            ("newClientOrderId", &r.client_id),
            ("newOrderRespType", "RESULT"),
        ]);
        let qty = if r.quantity_unit == "quote" { "quoteOrderQty" } else { "quantity" };
        q.set(qty, r.amount.as_str());
        if r.kind == "limit" {
            q.set("price", r.price.as_str());
            q.set("timeInForce", "GTC");
        }
        if perpetual {
            let ps = self.binance_order_side(&r).await;
            q.set("positionSide", ps.to_uppercase());
            if r.reduce_only {
                if ps == "both" {
                    q.set("reduceOnly", "true");
                } else if ps == "long" && r.side != "sell" || ps == "short" && r.side != "buy" {
                    bail!("A closing hedge order must oppose the held side");
                }
            }
        }
        let v = self.request("POST", path, q, None, &r.client_id).await?;
        let ack = self.acknowledged(&v, "orderId", "clientOrderId", &r.client_id, false)?;
        let mut o = binance_order(ack, false);
        if o.client_id.is_empty() {
            o.client_id = r.client_id.clone();
        }
        if o.symbol.is_empty() {
            o.symbol = r.symbol.clone();
        }
        Ok(complete_order(o, &r))
    }

    pub(crate) async fn binance_cancel(&self, o: &Order) -> Result<()> {
        let perpetual = self.cfg.market == Market::Perpetual;
        let mut path = if perpetual { "/fapi/v1/order" } else { "/api/v3/order" };
        let mut q = values(&[("symbol", &o.symbol)]);
        if o.algo {
            if !perpetual {
                bail!("Unsupported spot algo cancellation");
            }
            path = "/fapi/v1/algoOrder";
            if !o.id.is_empty() {
                q.set("algoId", o.id.as_str());
            } else {
                q.set("clientAlgoId", o.client_id.as_str());
            }
        } else if !o.id.is_empty() {
            q.set("orderId", o.id.as_str());
        } else {
            q.set("origClientOrderId", o.client_id.as_str());
        }
        let v = self.request("DELETE", path, q, None, &o.client_id).await?;
        let (key, client_key) =
            if o.algo { ("algoId", "clientAlgoId") } else { ("orderId", "origClientOrderId") };
        if !cancel_identity_matches(obj(&v), key, client_key, o) {
            return Err(UnknownOutcome { client_id: o.client_id.clone() }.into());
        }
        Ok(())
    }

    pub(crate) async fn binance_protect(&self, p: &Position, price: &str, kind: &str, id: &str) -> Result<Order> {
        let order_type = if kind == "take_profit" { "TAKE_PROFIT_MARKET" } else { "STOP_MARKET" };
        let ps = if p.position_side == "net" { "both" } else { p.position_side.as_str() };
        let mut q = values(&[
            ("symbol", &p.symbol),
            ("algoType", "CONDITIONAL"),
            ("type", order_type),
            ("side", &close_side(p).to_uppercase()),
            ("positionSide", &ps.to_uppercase()),
            ("triggerPrice", price),
            ("workingType", "MARK_PRICE"),
            ("quantity", &p.amount),
            ("clientAlgoId", id),
        ]);
        if ps == "both" {
            q.set("reduceOnly", "true");
        }
        let v = self.request("POST", "/fapi/v1/algoOrder", q, None, id).await?;
        let ack = self.acknowledged(&v, "algoId", "clientAlgoId", id, false)?;
        let mut o = binance_order(ack, true);
        o.symbol = p.symbol.clone();
        o.client_id = id.into();
        o.side = close_side(p).into();
        o.trigger_price = price.into();
        o.kind = kind.into();
        o.amount = p.amount.clone();
        o.position_side = p.position_side.clone();
        o.reduce_only = true;
        set_exit_trigger(&mut o);
        Ok(o)
    }
}

pub(crate) fn binance_order(r: &Row, algo: bool) -> Order {
    let mut o = Order {
        id: str_of(r, "orderId"),
        client_id: str_of(r, "clientOrderId"),
        symbol: str_of(r, "symbol"),
        side: str_of(r, "side").to_lowercase(),
        kind: str_of(r, "type").to_lowercase(),
        amount: str_of(r, "origQty"),
        price: str_of(r, "price"),
        avg_price: str_of(r, "avgPrice"),
        filled: str_of(r, "executedQty"),
        status: str_of(r, "status").to_lowercase(),
        time: first_text(r, &["time", "updateTime", "createTime"]),
        algo,
        ..Default::default()
    };
    o.position_side = normalized_position_side(&str_of(r, "positionSide"));
    o.reduce_only = str_of(r, "reduceOnly") == "true" || str_of(r, "closePosition") == "true";
    if algo {
        o.id = str_of(r, "algoId");
        o.client_id = str_of(r, "clientAlgoId");
        o.kind = str_of(r, "orderType").to_lowercase();
        o.amount = str_of(r, "quantity");
        o.status = str_of(r, "algoStatus").to_lowercase();
        o.trigger_price = str_of(r, "triggerPrice");
        set_exit_trigger(&mut o);
    }
    o
}

pub(crate) fn history_limit(history: bool) -> &'static str {
    if history { "100" } else { "" }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use std::sync::Arc;

    use super::*;
    use crate::testutil::*;

    // Binance has no account-wide order history, so with a blank symbol filter
    // the adapter derives candidate markets from open positions, and filled or
    // cancelled orders still show up.
    #[tokio::test]
    async fn blank_symbol_history_comes_from_positions() {
        let queried = Arc::new(Mutex::new(HashSet::new()));
        let seen = queried.clone();
        let c = wire_client(Exchange::Binance, Market::Perpetual, move |r| {
            match path_of(r).as_str() {
                "/fapi/v1/openOrders" | "/fapi/v1/openAlgoOrders" | "/fapi/v1/allAlgoOrders" => reply("[]"),
                "/fapi/v2/positionRisk" => reply(
                    r#"[{"symbol":"BTCUSDT","positionAmt":"0.01","entryPrice":"30000","markPrice":"31000","unRealizedProfit":"100","marginType":"cross","positionSide":"BOTH","leverage":"5"}]"#,
                ),
                "/fapi/v1/allOrders" => {
                    let symbol = query(r, "symbol");
                    seen.lock().insert(symbol.clone());
                    reply(if symbol == "BTCUSDT" {
                        r#"[{"orderId":"2","clientOrderId":"ob-old","symbol":"BTCUSDT","side":"BUY","type":"LIMIT","origQty":"0.003","price":"23205","executedQty":"0","status":"CANCELED","time":1796979926000}]"#
                    } else {
                        "[]"
                    })
                }
                other => panic!("unexpected request {other}"),
            }
        });
        let orders = c.orders("", true).await.unwrap();
        assert!(queried.lock().contains("BTCUSDT"), "{:?}", queried.lock());
        assert_eq!(orders.len(), 1, "{orders:?}");
        assert_eq!(orders[0].status, "canceled");
    }

    #[tokio::test]
    async fn positions_show_the_liquidation_price() {
        let c = wire_client(Exchange::Binance, Market::Perpetual, |_| {
            reply(
                r#"[{"symbol":"BTCUSDT","positionAmt":"0.01","positionSide":"LONG","entryPrice":"80000","markPrice":"80100","unRealizedProfit":"1","marginType":"cross","liquidationPrice":"61234.5"}]"#,
            )
        });
        let ps = c.positions("").await.unwrap();
        assert_eq!(ps.len(), 1, "{ps:?}");
        assert_eq!(ps[0].liquidation_price, "61234.5");
    }
}
