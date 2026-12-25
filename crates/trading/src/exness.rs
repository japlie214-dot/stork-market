//! Exness through its Trader API 1.0.2: a CFD account whose positions each
//! have their own ID (hedging), sized in lots. Writes are acknowledged with
//! HTTP 202 and an operation ID, then finish asynchronously.

use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Result, anyhow, bail};
use async_trait::async_trait;
use rb_lang::t;
use rb_net::{Http, NetError, Request, Response, Streaming, Transport, Ws};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    client::{Client, close_side, path_escape, values},
    leverage::{LeverageSetting, append_leverage},
    types::*,
};

/// How often, and how long, a write's operation status is asked for before it
/// is left pending.
pub(crate) const EXNESS_POLL: Duration = Duration::from_millis(250);
pub(crate) const EXNESS_WAIT: Duration = Duration::from_secs(3);

/// The account's own codes: XAUUSD, XAUUSDm.
pub(crate) fn exness_symbol(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._#-".contains(&b))
}

/// `cfg`'s Exness credentials, for trading and for the market data.
pub fn exness_credentials(cfg: &Config) -> rb_exness::Credentials {
    rb_exness::Credentials {
        gateway: cfg.gateway.clone(),
        account_id: cfg.account_id.clone(),
        api_key: cfg.api_key.clone(),
        secret: cfg.secret.clone(),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessOrder {
    pub order_id: String,
    pub position_id: String,
    pub order_type: String,
    pub state: String,
    pub direction: String,
    pub instrument: String,
    pub price: String,
    pub stop_loss_price: Option<String>,
    pub take_profit_price: Option<String>,
    pub volume: String,
    pub create_time: String,
    pub update_time: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessPosition {
    pub position_id: String,
    pub direction: String,
    pub instrument: String,
    pub volume: String,
    pub open_price: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessAccountState {
    pub balance: String,
    pub equity: String,
    pub used_margin: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessSnapshot {
    pub orders: Vec<ExnessOrder>,
    pub positions: Vec<ExnessPosition>,
    pub account_state: ExnessAccountState,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessSettings {
    pub currency: String,
    pub leverage: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExnessAccount {
    pub settings: ExnessSettings,
}

/// The exchange client's rules (20 s, a redirect is a failed exchange) for the
/// requests `rb_exness` sends itself.
struct Guard(Http);

#[async_trait]
impl Transport for Guard {
    async fn send(&self, mut req: Request) -> rb_net::Result<Response> {
        req.timeout.get_or_insert(Duration::from_secs(20));
        req.no_redirect = true;
        let res = self.0.send(req).await?;
        if (300..400).contains(&res.status) {
            return Err(NetError::Io("Exchange redirects are disabled".into()));
        }
        Ok(res)
    }
    async fn stream(&self, mut req: Request) -> rb_net::Result<Streaming> {
        req.no_redirect = true;
        self.0.stream(req).await
    }
    async fn ws(&self, req: Request) -> rb_net::Result<Ws> {
        self.0.ws(req).await
    }
}

/// Go's `json.Unmarshal` into a struct: a null is the zero value.
fn parse_go<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    fn zero_nulls(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|_, v| !v.is_null());
                m.values_mut().for_each(zero_nulls);
            }
            Value::Array(a) => {
                for v in a {
                    if v.is_null() {
                        *v = json!({});
                    }
                    zero_nulls(v);
                }
            }
            _ => {}
        }
    }
    let mut v: Value = serde_json::from_slice(body).ok()?;
    if v.is_null() {
        v = json!({});
    }
    // serde would fill a struct from an array by position.
    if !v.is_object() {
        return None;
    }
    zero_nulls(&mut v);
    serde_json::from_value(v).ok()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Ack {
    operation_id: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Operation {
    status: String,
    error_code: i64,
    error_message: String,
    description: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct History {
    items: Vec<HistoryItem>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HistoryItem {
    order: ExnessOrder,
}

impl Client {
    fn exness(&self) -> rb_exness::Client {
        let clock = self.now.clone();
        let mut api = rb_exness::Client::new(Http::new(Guard(self.http.clone())), exness_credentials(&self.cfg));
        api.now = Some(Arc::new(move || clock().timestamp_millis()));
        api
    }

    pub(crate) async fn exness_snapshot(&self) -> Result<ExnessSnapshot> {
        let api = self.exness();
        let body = api.request("GET", &api.account("/v1/trading", "/snapshot"), None, "").await?;
        parse_go(&body).ok_or_else(|| anyhow!(t("Exness 返回的交易快照无法解析")))
    }

    pub(crate) async fn exness_account(&self) -> Result<ExnessAccount> {
        let api = self.exness();
        let body = api.request("GET", &api.account("/v1/configuration", "/account"), None, "").await?;
        parse_go(&body).ok_or_else(|| anyhow!(t("Exness 返回的账户信息无法解析")))
    }

    /// The account in its currency: equity, free and used margin on its row,
    /// and the balance of realized results on a second.
    pub(crate) async fn exness_balances(&self) -> Result<Vec<Balance>> {
        let currency = self.exness_account().await?.settings.currency;
        let st = self.exness_snapshot().await?.account_state;
        let free = subtract_decimal(&st.equity, &st.used_margin).unwrap_or_else(|| st.equity.clone());
        Ok(vec![
            Balance { asset: currency.clone(), total: st.equity, free, locked: st.used_margin },
            Balance {
                asset: format!("{currency} balance"),
                total: st.balance.clone(),
                free: st.balance,
                locked: "0".into(),
            },
        ])
    }

    pub(crate) async fn exness_positions(&self, symbol: &str) -> Result<Vec<Position>> {
        Ok(exness_open_positions(&self.exness_snapshot().await?, symbol))
    }

    /// The open pending and sltp orders, or the closed ones of the last week;
    /// an sltp order takes its market and side from its position.
    pub(crate) async fn exness_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        if history {
            return self.exness_history(symbol).await;
        }
        let s = self.exness_snapshot().await?;
        let by_id: HashMap<String, ExnessPosition> =
            s.positions.into_iter().map(|p| (p.position_id.clone(), p)).collect();
        let mut out = Vec::new();
        for mut o in s.orders {
            if o.order_type == "sltp" {
                let p = by_id.get(&o.position_id).cloned().unwrap_or_default();
                o.instrument = p.instrument;
                o.volume = p.volume;
                o.direction = match p.direction.as_str() {
                    "buy" => "sell",
                    "sell" => "buy",
                    _ => "",
                }
                .into();
            }
            if !symbol.is_empty() && o.instrument != symbol {
                continue;
            }
            out.push(exness_order_of(&o, &by_id));
        }
        Ok(out)
    }

    pub(crate) async fn exness_history(&self, symbol: &str) -> Result<Vec<Order>> {
        let api = self.exness();
        let from = (self.now() - chrono::Duration::days(7)).format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
        let q = values(&[("from", &from), ("limit", "200"), ("instrument", symbol)]);
        let path = api.account("/v1/history", &format!("/orders?{}", q.encode()));
        let body = api.request("GET", &path, None, "").await?;
        let got: History = parse_go(&body).ok_or_else(|| anyhow!(t("Exness 返回的历史订单无法解析")))?;
        let none = HashMap::new();
        Ok(got.items.iter().map(|it| exness_order_of(&it.order, &none)).collect())
    }

    /// Sends a write with `idem` as its idempotency key, then follows its
    /// operation until it is done or `EXNESS_WAIT` passes ("confirmed" or
    /// "pending"): a rejection comes back as its public error, a write that may
    /// have reached Exness without an answer as [`UnknownOutcome`].
    pub(crate) async fn exness_write(&self, method: &str, path: &str, body: Option<Value>, idem: &str) -> Result<String> {
        let api = self.exness();
        let raw = match api.request(method, path, body.as_ref(), idem).await {
            Ok(raw) => raw,
            Err(e) if e.downcast_ref::<NetError>().is_some() => {
                return Err(UnknownOutcome { client_id: idem.into() }.into());
            }
            // Not Go's: a server's failure may come after the write was taken.
            Err(e) if e.downcast_ref::<rb_exness::Error>().is_some_and(|e| e.status >= 500) => {
                return Err(UnknownOutcome { client_id: idem.into() }.into());
            }
            Err(e) => return Err(e),
        };
        let id = parse_go::<Ack>(&raw).unwrap_or_default().operation_id;
        if id.is_empty() {
            return Ok("pending".into()); // accepted, its outcome shows in the next refresh
        }
        let deadline = self.now() + EXNESS_WAIT;
        let operation = api.account("/v1/trading", &format!("/operations/{}", path_escape(&id)));
        loop {
            if let Ok(body) = api.request("GET", &operation, None, "").await
                && let Some(op) = parse_go::<Operation>(&body)
            {
                match op.status.as_str() {
                    "confirmed" => return Ok("confirmed".into()),
                    "rejected" | "failed" => {
                        let error = rb_exness::Error {
                            status: 0,
                            code: op.error_code,
                            name: op.error_message,
                            description: op.description,
                        };
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
            if self.now() >= deadline {
                return Ok("pending".into());
            }
            tokio::time::sleep(EXNESS_POLL).await;
        }
    }

    pub(crate) async fn exness_place(&self, r: OrderRequest) -> Result<Order> {
        let api = self.exness();
        let mut body = json!({ "instrument": r.symbol, "side": r.side, "volume": r.amount });
        let Attached { stop_loss, take_profit } = &r.attached;
        if !stop_loss.is_empty() {
            body["stop_loss_price"] = stop_loss.as_str().into();
        }
        if !take_profit.is_empty() {
            body["take_profit_price"] = take_profit.as_str().into();
        }
        let mut path = api.account("/v1/trading", "/positions");
        if r.kind != "market" {
            body["type"] = r.kind.as_str().into();
            body["price"] = r.price.as_str().into();
            path = api.account("/v1/trading", "/orders");
        }
        let status = self.exness_write("POST", &path, Some(body), &r.client_id).await?;
        Ok(Order {
            client_id: r.client_id,
            symbol: r.symbol,
            side: r.side,
            kind: r.kind,
            amount: r.amount,
            price: r.price,
            status,
            stop_loss: r.attached.stop_loss,
            take_profit: r.attached.take_profit,
            ..Default::default()
        })
    }

    pub(crate) async fn exness_cancel(&self, o: &Order) -> Result<()> {
        if o.id.is_empty() {
            bail!(t("撤销 Exness 订单需要订单号"));
        }
        let path = self.exness().account("/v1/trading", &format!("/orders/{}", path_escape(&o.id)));
        self.exness_write("DELETE", &path, None, &rb_exness::idempotency_key()).await?;
        Ok(())
    }

    /// The open position `p` names: by its ID, else the one of its market and
    /// side.
    pub(crate) async fn exness_find(&self, p: &Position) -> Result<(Position, ExnessSnapshot)> {
        let s = self.exness_snapshot().await?;
        let found = exness_open_positions(&s, "").into_iter().find(|q| {
            !p.id.is_empty() && q.id == p.id || p.id.is_empty() && q.symbol == p.symbol && q.side == p.side
        });
        match found {
            Some(q) => Ok((q, s)),
            None => bail!("Position is no longer open; refresh the account"),
        }
    }

    /// Closes `p`, partly when its amount is less than the position's.
    pub(crate) async fn exness_close(&self, p: &Position) -> Result<Order> {
        let (open, _) = self.exness_find(p).await?;
        let mut path = format!("/positions/{}", path_escape(&open.id));
        let mut amount = open.amount.clone();
        if positive(&p.amount) && compare(&p.amount, &open.amount) < 0 {
            amount = p.amount.clone();
            path.push('?');
            path.push_str(&values(&[("volume", &p.amount)]).encode());
        }
        let path = self.exness().account("/v1/trading", &path);
        let status = self.exness_write("DELETE", &path, None, &rb_exness::idempotency_key()).await?;
        Ok(Order {
            side: close_side(&open).into(),
            symbol: open.symbol,
            kind: "market".into(),
            amount,
            status,
            reduce_only: true,
            position_side: open.position_side,
            ..Default::default()
        })
    }

    /// Sets `p`'s stop loss and take profit: the position's sltp order changed
    /// in place when it has one, else a new one.
    pub(crate) async fn exness_protect(&self, p: &Position, stop_loss: &str, take_profit: &str) -> Result<Vec<Order>> {
        if stop_loss.is_empty() && take_profit.is_empty() {
            bail!("Enter a stop loss or take profit");
        }
        for v in [stop_loss, take_profit] {
            if !v.is_empty() && !positive(v) {
                bail!("Trigger prices must be positive decimals");
            }
        }
        let (open, s) = self.exness_find(p).await?;
        let api = self.exness();
        let mut body = json!({});
        if !stop_loss.is_empty() {
            body["stop_loss_price"] = stop_loss.into();
        }
        if !take_profit.is_empty() {
            body["take_profit_price"] = take_profit.into();
        }
        let mut method = "POST";
        let mut path = api.account("/v1/trading", "/orders");
        let mut id = String::new();
        for o in &s.orders {
            if o.order_type == "sltp"
                && o.position_id == open.id
                && !matches!(o.state.as_str(), "cancelled" | "rejected" | "filled")
            {
                id = o.order_id.clone();
                method = "PATCH";
                path = api.account("/v1/trading", &format!("/orders/{}", path_escape(&id)));
            }
        }
        if method == "POST" {
            body["type"] = "sltp".into();
            body["position_id"] = open.id.as_str().into();
        }
        let status = self.exness_write(method, &path, Some(body), &rb_exness::idempotency_key()).await?;
        Ok(vec![Order {
            id,
            side: close_side(&open).into(),
            symbol: open.symbol,
            kind: "tpsl".into(),
            amount: open.amount,
            status,
            stop_loss: stop_loss.into(),
            take_profit: take_profit.into(),
            algo: true,
            reduce_only: true,
            position_side: open.position_side,
            ..Default::default()
        }])
    }

    pub(crate) async fn exness_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let leverage = self.exness_account().await?.settings.leverage;
        let value = leverage.split_once(':').map_or(leverage.as_str(), |(_, after)| after); // "1:2000"
        let mut out = Vec::new();
        append_leverage(&mut out, if symbol.is_empty() { "*" } else { symbol }, "cross", "net", value);
        Ok(out)
    }
}

pub(crate) fn exness_side(direction: &str) -> &'static str {
    if direction == "sell" { "short" } else { "long" }
}

pub(crate) fn exness_open_positions(s: &ExnessSnapshot, symbol: &str) -> Vec<Position> {
    s.positions
        .iter()
        .filter(|p| p.state != "closed" && (symbol.is_empty() || p.instrument == symbol))
        .map(|p| {
            let side = exness_side(&p.direction);
            Position {
                id: p.position_id.clone(),
                symbol: p.instrument.clone(),
                side: side.into(),
                amount: p.volume.clone(),
                entry_price: p.open_price.clone(),
                margin_mode: "cross".into(),
                position_side: side.into(),
                ..Default::default()
            }
        })
        .collect()
}

pub(crate) fn exness_order_of(o: &ExnessOrder, positions: &HashMap<String, ExnessPosition>) -> Order {
    let mut out = Order {
        id: o.order_id.clone(),
        symbol: o.instrument.clone(),
        side: o.direction.clone(),
        kind: o.order_type.clone(),
        amount: o.volume.clone(),
        price: o.price.clone(),
        status: o.state.clone(),
        time: first_non_empty(&[&o.update_time, &o.create_time]).into(),
        stop_loss: o.stop_loss_price.clone().unwrap_or_default(),
        take_profit: o.take_profit_price.clone().unwrap_or_default(),
        ..Default::default()
    };
    if o.order_type == "sltp" {
        out.kind = "tpsl".into();
        out.algo = true;
        out.reduce_only = true;
        let direction = positions.get(&o.position_id).map_or("", |p| p.direction.as_str());
        out.position_side = exness_side(direction).into();
    }
    if o.state == "filled" {
        out.filled = o.volume.clone();
        out.avg_price = o.price.clone();
    }
    out
}

pub(crate) fn first_non_empty<'a>(xs: &[&'a str]) -> &'a str {
    xs.iter().copied().find(|s| !s.is_empty()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use rb_exness::exnesstest::{self, Server};

    use super::*;
    use crate::{load_configs, save_configs};

    const SNAPSHOT: &str = r#"{
 "orders": [
  {"order_id":"1001","order_type":"limit","state":"placed","direction":"buy","instrument":"XAUUSD","price":"2300.00","volume":"0.10","create_time":"2026-12-14T11:46:30+00:00"},
  {"order_id":"1002","order_type":"sltp","state":"placed","position_id":"2001","stop_loss_price":"2290.00","take_profit_price":null,"create_time":"2026-12-14T11:46:30+00:00"}
 ],
 "positions": [
  {"position_id":"2001","direction":"buy","instrument":"XAUUSD","initial_volume":"0.30","volume":"0.30","open_price":"2310.50","state":"open","create_time":"2026-12-14T11:46:30+00:00"},
  {"position_id":"2002","direction":"sell","instrument":"EURUSD","volume":"1.00","open_price":"1.08000","state":"open","create_time":"2026-12-14T11:46:30+00:00"}
 ],
 "account_state": {"balance":"10000.00","equity":"10125.40","used_margin":"700.00"}
}"#;

    const ACCOUNT: &str = "/v1/trading/accounts/123456";

    fn config(srv: &Server) -> Config {
        let creds = srv.creds();
        Config {
            exchange: Exchange::Exness,
            market: Market::Perpetual,
            gateway: creds.gateway,
            account_id: creds.account_id,
            api_key: creds.api_key,
            secret: creds.secret,
            ..Default::default()
        }
    }

    fn client() -> (Server, Client) {
        let srv = Server::new();
        let c = Client::new(config(&srv), srv.http()).unwrap();
        srv.route(&format!("GET {ACCOUNT}/snapshot"), |_| Response::ok(SNAPSHOT));
        srv.route(
            "GET /v1/configuration/accounts/123456/account",
            exnesstest::json(
                200,
                json!({"account_id": "123456", "settings": {"currency": "USD", "leverage": "1:500", "account_status": "active", "trade_mode": "enabled", "execution_mode": "market"}}),
            ),
        );
        (srv, c)
    }

    /// Answers a write with HTTP 202 and the operation it became; `status`
    /// tells how that operation ends.
    fn ack(srv: &Server, route: &str, op: &str, status: Value) {
        srv.route(route, exnesstest::json(202, json!({"operation_id": op, "status": "accepted"})));
        srv.route(&format!("GET {ACCOUNT}/operations/{op}"), exnesstest::json(200, status));
    }

    fn request(side: &str, kind: &str, amount: &str, price: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "XAUUSD".into(),
            side: side.into(),
            kind: kind.into(),
            amount: amount.into(),
            price: price.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn position(id: &str, symbol: &str, side: &str, amount: &str) -> Position {
        Position { id: id.into(), symbol: symbol.into(), side: side.into(), amount: amount.into(), ..Default::default() }
    }

    // The account reads as its equity, free and used margin and balance; the
    // positions with their own IDs; the pending and sltp orders, an sltp order
    // taking its market and closing side from its position.
    #[tokio::test]
    async fn account_reads() {
        let (_srv, c) = client();
        let bal = c.balances().await.unwrap();
        assert_eq!(bal.len(), 2);
        assert_eq!(
            bal[0],
            Balance { asset: "USD".into(), total: "10125.40".into(), free: "9425.40".into(), locked: "700.00".into() }
        );
        assert_eq!(bal[1].total, "10000.00");
        let ps = c.positions("XAUUSD").await.unwrap();
        let want = Position {
            entry_price: "2310.50".into(),
            margin_mode: "cross".into(),
            position_side: "long".into(),
            ..position("2001", "XAUUSD", "long", "0.30")
        };
        assert_eq!(ps, vec![want]);
        let orders = c.orders("XAUUSD", false).await.unwrap();
        assert_eq!(orders.len(), 2, "{orders:?}");
        let o = &orders[0];
        assert_eq!([&o.id, &o.kind, &o.price, &o.amount], ["1001", "limit", "2300.00", "0.10"]);
        assert!(!o.algo);
        let o = &orders[1];
        assert_eq!(
            [&o.id, &o.kind, &o.side, &o.stop_loss, &o.take_profit, &o.symbol, &o.position_side],
            ["1002", "tpsl", "sell", "2290.00", "", "XAUUSD", "long"]
        );
        assert!(o.algo);
        assert_eq!(c.position_mode().await.unwrap(), "hedge");
        let lev = c.account_leverages("XAUUSD").await.unwrap();
        assert!(lev.len() == 1 && lev[0].value == 500.0, "{lev:?}");
    }

    // A market entry opens a position with its SL/TP, sent with the order's
    // client ID as its idempotency key; the 202 ACK is followed to its
    // operation's confirmed status. A limit and a stop order go to orders.
    #[tokio::test]
    async fn entries_and_pending_orders() {
        let (srv, c) = client();
        let confirmed = |op: &str| json!({"operation_id": op, "status": "confirmed"});
        ack(&srv, &format!("POST {ACCOUNT}/positions"), "789", confirmed("789"));
        ack(&srv, &format!("POST {ACCOUNT}/orders"), "790", confirmed("790"));
        let res = c.place_entry(request("buy", "market", "0.10", "", "obentry01"), "2290.5", "2350").await.unwrap();
        assert!(!res.pending && res.order.status == "confirmed", "{res:?}");
        for kind in ["limit", "stop"] {
            let o = c.place(request("sell", kind, "0.20", "2400.10", "")).await.unwrap();
            assert!(o.status == "confirmed" && !o.client_id.is_empty(), "{kind}: {o:?}");
        }
        let writes: Vec<_> = srv.requests().into_iter().filter(|r| r.method == "POST").collect();
        assert_eq!(writes.len(), 3, "{writes:?}");
        let b: Vec<Value> = writes.iter().map(|r| serde_json::from_slice(&r.body).unwrap()).collect();
        assert_eq!(
            b[0],
            json!({"instrument": "XAUUSD", "side": "buy", "volume": "0.10", "stop_loss_price": "2290.5", "take_profit_price": "2350"})
        );
        assert_eq!(writes[0].idem, "obentry01");
        assert_eq!([&b[1]["type"], &b[1]["price"], &b[1]["volume"]], ["limit", "2400.10", "0.20"]);
        assert_eq!(b[2]["type"], "stop");
        assert!(!writes[1].idem.is_empty() && writes[1].idem != writes[2].idem);
    }

    // Cancel deletes the order; Close deletes the position by its ID, with the
    // volume when it is a partial close; Protect changes the position's sltp
    // order in place, or makes one for a position without.
    #[tokio::test]
    async fn cancel_close_protect() {
        let (srv, c) = client();
        let ok = json!({"status": "confirmed"});
        ack(&srv, &format!("DELETE {ACCOUNT}/orders/1001"), "1", ok.clone());
        ack(&srv, &format!("DELETE {ACCOUNT}/positions/2001"), "2", ok.clone());
        ack(&srv, &format!("PATCH {ACCOUNT}/orders/1002"), "3", ok.clone());
        ack(&srv, &format!("POST {ACCOUNT}/orders"), "4", ok);
        let o = Order { id: "1001".into(), symbol: "XAUUSD".into(), ..Default::default() };
        c.cancel(&o).await.unwrap();
        let o = c.close(&position("2001", "XAUUSD", "long", "0.10")).await.unwrap();
        assert_eq!([&o.side, &o.amount], ["sell", "0.10"]);
        c.protect(&position("2001", "XAUUSD", "long", ""), "2295", "2360").await.unwrap();
        c.protect(&position("", "EURUSD", "short", ""), "1.09", "").await.unwrap();
        let writes: Vec<_> = srv.requests().into_iter().filter(|r| r.method != "GET").collect();
        let got: Vec<String> = writes.iter().map(|r| format!("{} {}?{}", r.method, r.path, r.query)).collect();
        assert_eq!(
            got,
            [
                format!("DELETE {ACCOUNT}/orders/1001?"),
                format!("DELETE {ACCOUNT}/positions/2001?volume=0.10"),
                format!("PATCH {ACCOUNT}/orders/1002?"),
                format!("POST {ACCOUNT}/orders?"),
            ]
        );
        assert_eq!(
            String::from_utf8_lossy(&writes[2].body),
            r#"{"stop_loss_price":"2295","take_profit_price":"2360"}"#
        );
        let new: Value = serde_json::from_slice(&writes[3].body).unwrap();
        assert_eq!([&new["position_id"], &new["type"]], ["2002", "sltp"]);
    }

    // A write refused before its ACK, and one rejected after it, both come back
    // as Exness's public error, saying what it means.
    #[tokio::test]
    async fn errors() {
        let (srv, c) = client();
        srv.route(
            &format!("POST {ACCOUNT}/positions"),
            exnesstest::json(429, json!({"code": 3015, "error_message": "REQUEST_RATE_LIMIT"})),
        );
        ack(
            &srv,
            &format!("POST {ACCOUNT}/orders"),
            "791",
            json!({"operation_id": "791", "status": "rejected", "error_code": 5005, "error_message": "TRADING_RULE_INVALID_PRICE_LEVELS"}),
        );
        let err = c.place(request("buy", "market", "0.1", "", "")).await.unwrap_err();
        let e = err.downcast_ref::<rb_exness::Error>().expect("Exness's error");
        assert!(e.code == 3015 && e.status == 429, "{err}");
        assert!(err.to_string().contains("请求太频繁"), "{err}");
        let err = c.place(request("buy", "limit", "0.1", "1", "")).await.unwrap_err();
        assert_eq!(err.downcast_ref::<rb_exness::Error>().map(|e| e.code), Some(5005), "{err}");
        assert!(err.to_string().contains("离现价太近"), "{err}");
        let bad = Config {
            gateway: "https://gw.example".into(),
            account_id: "12a".into(),
            api_key: "k".into(),
            secret: "0".repeat(128),
            ..config(&srv)
        };
        let err = bad.validate().unwrap_err();
        assert!(err.to_string().contains("账户 ID"), "{err}");
    }

    // The account's Gateway and number stay in accounts.json, its API key and
    // signing key in the credential store, never in the file.
    #[test]
    fn credentials_in_vault() {
        let srv = Server::new();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trading").join("accounts.json");
        let vault = rb_secret::Memory::new();
        let cfg = Config { id: "account-exness".into(), ..config(&srv) };
        save_configs(&file, std::slice::from_ref(&cfg), Some(&vault)).unwrap();
        let data = std::fs::read_to_string(&file).unwrap();
        assert!(!data.contains(&cfg.secret) && !data.contains(&cfg.api_key), "{data}");
        assert!(data.contains(&cfg.gateway) && data.contains(r#""AccountID": "123456""#), "{data}");
        assert_eq!(load_configs(&file, Some(&vault)).unwrap(), vec![cfg]);
    }

    /// Not Go's: Go calls a server's failure a rejection.
    #[tokio::test]
    async fn a_servers_failure_leaves_a_write_in_doubt() {
        for (status, doubt) in [(500, true), (503, true), (400, false)] {
            let (srv, c) = client();
            srv.route(&format!("POST {ACCOUNT}/positions"), exnesstest::json(status, json!({"error": {"code": 1, "message": "no"}})));
            let e = c.exness_write("POST", &format!("{ACCOUNT}/positions"), Some(json!({})), "order-1").await.unwrap_err();
            assert_eq!(crate::types::unknown_outcome(&e).is_some(), doubt, "{status}: {e}");
        }
    }
}
