//! China's futures from Shinnytech (TqSdk), with a free 快期 account
//! (tqsdk.go): a login for a token, the name service for the market data's
//! address, then one WebSocket for every chart and quote, speaking DIFF, which
//! sends the changes to one JSON document.
//! <https://doc.shinnytech.com/diff/latest/>
//!
//! PORT-GAP: Go pings the socket every 20 seconds and waits for the pong;
//! rb_net's `ping` only sends, so a network that dies in silence is noticed
//! when a write fails, not within 30 seconds.

use std::{
    any::Any,
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_net::{Http, Request, Ws, WsMsg};
use serde_json::{Map, Value, json};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, interval_at, timeout},
};

use crate::{
    binance::{Symbol, Ticker},
    cnfutures::{cn_future_of, tq_symbol},
    feed::*,
    interval::{Grouping, parse_interval},
    listed::SHANGHAI,
    market::{Bar, query},
};

pub const ERR_TQ_LOGIN: &str = "看国内期货要一个免费的快期账号，在「设置 › 数据源」里填上";
pub const ERR_TQ_REFUSED: &str = "快期账号或密码不对，到「设置 › 数据源」里改一下";

/// The errors the app shows in the user's language (Go's `ErrTqLogin` and
/// `ErrTqRefused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TqError {
    #[error("{ERR_TQ_LOGIN}")]
    Login,
    #[error("{ERR_TQ_REFUSED}")]
    Refused,
}

// The login and the name service, as tqsdk-python (Apache-2.0) asks them, as
// its own client.
const AUTH_URL: &str = "https://auth.shinnytech.com/auth/realms/shinnytech/protocol/openid-connect/token";
const NAME_SERVICE: &str = "https://api.shinnytech.com/ns?stock=true&backtest=false";
const CLIENT_ID: &str = "shinny_tq";
const CLIENT_SECRET: &str = "be30b9f4-6862-488a-99ad-21bde0400081";

const CHANGED: &str = "tqsdk: the account changed";
const PEEK: &str = r#"{"aid":"peek_message"}"#;
const WRITE_WAIT: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(20);
const KLINES_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Account {
    user: String,
    pass: String,
    conn: Option<Arc<Conn>>,
    charts: u64, // the charts asked for, for their ids
}

#[derive(Default)]
struct Shared {
    account: Mutex<Account>,
    dialing: tokio::sync::Mutex<()>, // one login at a time
}

/// One connection shared by the charts; clones share it.
#[derive(Clone, Default)]
pub struct TqSdk {
    pub http: Http,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for TqSdk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TqSdk").field("http", &self.http).finish_non_exhaustive()
    }
}

impl TqSdk {
    pub fn new(http: Http) -> Self {
        Self { http, shared: Arc::default() }
    }

    /// The 快期 account to log in with; a change drops the connection, whose
    /// charts and quotes then reconnect with it.
    pub fn set_login(&self, user: &str, pass: &str) {
        let mut a = self.shared.account.lock();
        if user == a.user && pass == a.pass {
            return;
        }
        a.user = user.into();
        a.pass = pass.into();
        if let Some(c) = a.conn.take() {
            c.state.close(CHANGED.into());
        }
    }

    /// Whether a 快期 account is set: without one TqSdk has no bars at all,
    /// with one bars of any length, seconds' among them.
    pub fn has_login(&self) -> bool {
        let a = self.shared.account.lock();
        !a.user.trim().is_empty() && !a.pass.is_empty()
    }

    /// The connection, logging in when there is none.
    async fn open(&self) -> anyhow::Result<Arc<Conn>> {
        let _dialing = self.shared.dialing.lock().await;
        let (conn, user, pass) = {
            let a = self.shared.account.lock();
            (a.conn.clone(), a.user.clone(), a.pass.clone())
        };
        if let Some(c) = conn.filter(|c| c.state.alive()) {
            return Ok(c);
        }
        if user.trim().is_empty() || pass.is_empty() {
            return Err(TqError::Login.into());
        }
        let c = Arc::new(dial(&self.http, &user, &pass).await?);
        let mut a = self.shared.account.lock();
        if a.user != user || a.pass != pass {
            // SetLogin while logging in
            c.state.close(CHANGED.into());
            anyhow::bail!(CHANGED);
        }
        a.conn = Some(c.clone());
        Ok(c)
    }

    fn chart_id(&self) -> String {
        let mut a = self.shared.account.lock();
        a.charts += 1;
        format!("openbar{}", a.charts)
    }
}

async fn ask(http: &Http, req: Request, login: bool) -> anyhow::Result<Value> {
    let url = req.url.clone();
    let res = http.send(req.header("Accept", "application/json")).await.map_err(|e| anyhow::Error::new(e).context("tqsdk"))?;
    match res.status {
        // the login's: 403 invalid_grant, "Invalid user credentials"
        401 | 403 if login => Err(TqError::Refused.into()),
        200 => Ok(serde_json::from_slice(&res.body)?),
        code => Err(anyhow::anyhow!("tqsdk: {} {url}", crate::market::status_line(code))),
    }
}

async fn dial(http: &Http, user: &str, pass: &str) -> anyhow::Result<Conn> {
    let form = query(&[("client_id", CLIENT_ID), ("client_secret", CLIENT_SECRET), ("grant_type", "password"), ("username", user), ("password", pass)]);
    let req = Request::post(AUTH_URL, form).header("Content-Type", "application/x-www-form-urlencoded");
    let token = ask(http, req, true).await?;
    let token = token["access_token"].as_str().unwrap_or_default();
    let mut req = Request::get(NAME_SERVICE);
    if !token.is_empty() {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let ns = ask(http, req, token.is_empty()).await?;
    let url = ns["mdurl"].as_str().unwrap_or_default();
    anyhow::ensure!(!url.is_empty(), "tqsdk: the name service gave no market data address");
    // Shinnytech refuses a client that does not offer compression.
    let req = Request::get(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("Sec-WebSocket-Extensions", "permessage-deflate");
    let ws = http.ws(req).await.map_err(|e| anyhow::Error::new(e).context("tqsdk"))?;
    let no_focus = url.contains("/nfmd/") || url.contains("free-api");
    let state = Arc::new(State::default());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(ws, state.clone(), rx));
    let c = Conn { state, tx, no_focus };
    c.send_text(PEEK.into());
    Ok(c)
}

#[derive(Default)]
struct Doc {
    data: Map<String, Value>,
    err: Option<String>, // why it closed; None while open
    quotes: BTreeMap<String, i64>, // the quotes subscribed to, by how many ask for each
}

/// The document the changes have made so far; `moved` counts its changes, and
/// closing is one.
#[derive(Default)]
struct State {
    doc: Mutex<Doc>,
    moved: watch::Sender<u64>,
}

impl State {
    fn alive(&self) -> bool {
        self.doc.lock().err.is_none()
    }

    fn close(&self, err: String) {
        let mut d = self.doc.lock();
        if d.err.is_none() {
            d.err = Some(err);
            self.moved.send_modify(|n| *n += 1);
        }
    }

    /// `see` of the document, unless the connection has closed.
    fn look<T>(&self, see: impl FnOnce(&Map<String, Value>) -> T) -> anyhow::Result<T> {
        let d = self.doc.lock();
        match &d.err {
            Some(e) => Err(anyhow::anyhow!("{e}")),
            None => Ok(see(&d.data)),
        }
    }
}

/// The market data's connection. Its socket is the task [`run`]'s, which ends
/// when the last handle on this goes.
struct Conn {
    state: Arc<State>,
    tx: mpsc::UnboundedSender<String>,
    no_focus: bool, // free-api's nfmd closes the socket if set_chart sends focus_datetime
}

impl Conn {
    fn send_text(&self, s: String) {
        // The task gone means the connection closed, which its readers see.
        let _ = self.tx.send(s);
    }

    fn send(&self, v: Value) {
        self.send_text(v.to_string());
    }

    /// Adds `ids` to the quotes the connection follows, until the returned
    /// guard takes them off: DIFF follows the last list sent.
    fn subscribe(self: &Arc<Self>, ids: Vec<String>) -> Subscribed {
        self.change(&ids, 1);
        Subscribed { conn: self.clone(), ids }
    }

    fn change(&self, ids: &[String], by: i64) {
        // Under the lock, so that two changes are sent in the order made.
        let mut d = self.state.doc.lock();
        for id in ids {
            let n = d.quotes.entry(id.clone()).or_default();
            *n += by;
            if *n <= 0 {
                d.quotes.remove(id);
            }
        }
        let list: Vec<&str> = d.quotes.keys().map(String::as_str).collect();
        self.send(json!({"aid": "subscribe_quote", "ins_list": list.join(",")}));
    }
}

struct Subscribed {
    conn: Arc<Conn>,
    ids: Vec<String>,
}

impl Drop for Subscribed {
    fn drop(&mut self) {
        self.conn.change(&self.ids, -1);
    }
}

/// A chart on the connection, taken off it when dropped.
struct Chart {
    conn: Arc<Conn>,
    id: String,
    dur: i64,
    width: usize,
}

impl Drop for Chart {
    fn drop(&mut self) {
        self.conn.send(json!({"aid": "set_chart", "chart_id": self.id, "ins_list": "", "duration": self.dur, "view_width": self.width}));
    }
}

async fn write(ws: &mut Ws, text: String) -> Result<(), String> {
    match timeout(WRITE_WAIT, ws.send(WsMsg::Text(text))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("tqsdk: {e}")),
        Err(_) => Err("tqsdk: timed out".into()),
    }
}

/// Sends what the callers ask to, merges each rtn_data into the document and
/// asks for the next.
async fn run(mut ws: Ws, state: Arc<State>, mut rx: mpsc::UnboundedReceiver<String>) {
    let mut moved = state.moved.subscribe();
    let mut ping = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let err = loop {
        if !state.alive() {
            return;
        }
        let step = tokio::select! {
            out = rx.recv() => match out {
                Some(text) => write(&mut ws, text).await,
                None => return,
            },
            msg = ws.recv() => match msg {
                Ok(msg) => {
                    let text = match &msg {
                        WsMsg::Text(s) => s.as_bytes(),
                        WsMsg::Binary(b) => b,
                    };
                    if merge(&state, text) { write(&mut ws, PEEK.into()).await } else { Ok(()) }
                }
                Err(e) => Err(format!("tqsdk: {e}")),
            },
            _ = ping.tick() => match timeout(WRITE_WAIT, ws.ping()).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(format!("tqsdk: {e}")),
                Err(_) => Err("tqsdk: timed out".into()),
            },
            _ = moved.changed() => Ok(()), // closed from outside
        };
        if let Err(e) = step {
            break e;
        }
    };
    state.close(err);
}

/// Merges an rtn_data message into the document; false for any other.
fn merge(state: &State, text: &[u8]) -> bool {
    let Ok(Value::Object(mut msg)) = serde_json::from_slice(text) else {
        return false;
    };
    if msg.get("aid").and_then(Value::as_str) != Some("rtn_data") {
        return false;
    }
    let diffs = match msg.remove("data") {
        Some(Value::Array(a)) => a,
        None | Some(Value::Null) => Vec::new(),
        Some(_) => return false,
    };
    if !diffs.iter().all(|d| d.is_object() || d.is_null()) {
        return false;
    }
    let mut doc = state.doc.lock();
    if doc.err.is_some() {
        return false;
    }
    for d in diffs {
        if let Value::Object(d) = d {
            merge_diff(&mut doc.data, d);
        }
    }
    state.moved.send_modify(|n| *n += 1);
    true
}

/// Applies a DIFF change: objects merge into objects, null deletes, anything
/// else replaces.
fn merge_diff(to: &mut Map<String, Value>, diff: Map<String, Value>) {
    for (k, v) in diff {
        match v {
            Value::Null => {
                to.remove(&k);
            }
            Value::Object(v) => {
                let sub = to.entry(k).or_insert(Value::Null);
                if !sub.is_object() {
                    *sub = Value::Object(Map::new());
                }
                if let Value::Object(sub) = sub {
                    merge_diff(sub, v);
                }
            }
            v => {
                to.insert(k, v);
            }
        }
    }
}

/// The object at `path`; `None` where there is none.
fn at<'a>(m: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Map<String, Value>> {
    path.iter().try_fold(m, |m, k| m.get(*k)?.as_object())
}

/// A number of the document; NaN for the "-" DIFF sends for none.
fn num(m: Option<&Map<String, Value>>, key: &str) -> f64 {
    m.and_then(|m| m.get(key)).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// A chart's bars, from left to right, as the document has them; `None` while
/// it does not have them all.
fn chart_bars(data: &Map<String, Value>, chart: &str, sym: &str, dur: i64) -> Option<Vec<Bar>> {
    let ch = at(data, &["charts", chart]);
    let is_true = |m: Option<&Map<String, Value>>, k: &str| m.and_then(|m| m.get(k)).and_then(Value::as_bool) == Some(true);
    if !is_true(ch, "ready") || is_true(ch, "more_data") || is_true(Some(data), "mdhis_more_data") {
        return None;
    }
    let (left, right) = (num(ch, "left_id"), num(ch, "right_id"));
    if !(right >= 0.0 && right >= left) {
        return Some(Vec::new()); // nothing on the chart
    }
    let rows = at(data, &["klines", sym, &dur.to_string(), "data"]);
    let mut bars = Vec::new();
    for id in (left as i64).max(0)..=right as i64 {
        let b = bar(rows?.get(&id.to_string())?.as_object()?);
        if b.t > 0 {
            bars.push(b);
        }
    }
    Some(bars)
}

fn bar(r: &Map<String, Value>) -> Bar {
    let n = |k| num(Some(r), k);
    let b = Bar { t: (n("datetime") / 1e6) as i64, o: n("open"), h: n("high"), l: n("low"), c: n("close"), v: n("volume"), buy: 0.0 };
    if b.o.is_nan() || b.c.is_nan() { Bar::default() } else { b }
}

/// How bars longer than a day are made: of days, by the trading day each is,
/// as TqSdk has no bars longer than 28 days and its weeks would not begin on
/// Mondays.
fn grouping(interval: &str) -> anyhow::Result<Option<Grouping>> {
    let Some(iv) = parse_interval(interval) else {
        anyhow::bail!("tqsdk: no bars of {interval:?}");
    };
    let days = match iv.unit {
        'd' => 1,
        'w' => 5,
        'M' => 22,
        _ => 0,
    };
    if days == 0 || iv.key() == "1d" {
        return Ok(None);
    }
    let mut g = Grouping::new(iv, "1d", iv.n as usize * days, SHANGHAI);
    g.shift = 12 * 3_600_000;
    g.weekdays = true;
    Ok(Some(g))
}

fn symbol_of(symbol: &str) -> anyhow::Result<String> {
    tq_symbol(symbol).ok_or_else(|| anyhow::anyhow!("tqsdk: no market {symbol:?}"))
}

/// A bar size's length in ns, as DIFF names its series.
fn duration_ns(interval: &str) -> i64 {
    parse_interval(interval).map_or(0, |iv| iv.ms() * 1_000_000)
}

#[async_trait]
impl Feed for TqSdk {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let sym = symbol_of(symbol)?;
        if let Some(g) = grouping(interval)? {
            return g.klines(self, symbol, end, limit, 5000).await;
        }
        let dur = duration_ns(interval);
        let limit = limit.clamp(1, 10_000);
        let c = self.open().await?;
        let id = self.chart_id();
        let width = if end > 0 && c.no_focus { 10_000 } else { limit };
        let mut req = json!({"aid": "set_chart", "chart_id": id, "ins_list": sym, "duration": dur, "view_width": width});
        if end > 0 && !c.no_focus {
            // the bar at end+1 ms or after just off the chart's right
            req["focus_datetime"] = json!((end + 1) * 1_000_000);
            req["focus_position"] = json!(limit);
        }
        let mut moved = c.state.moved.subscribe();
        c.send(req);
        let chart = Chart { conn: c.clone(), id, dur, width };
        let read = async {
            loop {
                moved.borrow_and_update();
                if let Some(bars) = c.state.look(|data| chart_bars(data, &chart.id, &sym, dur))? {
                    return anyhow::Ok(bars);
                }
                moved.changed().await?;
            }
        };
        let mut bars = timeout(KLINES_WAIT, read)
            .await
            .map_err(|_| anyhow::Error::new(rb_net::NetError::Timeout))
            .and_then(|r| r)
            .map_err(|e| e.context(format!("tqsdk {symbol}")))?;
        if end > 0 {
            bars.retain(|b| b.t <= end);
            bars.drain(..bars.len().saturating_sub(limit));
        }
        Ok(bars)
    }

    /// Follows the newest bar until the connection ends, and the one before,
    /// closed, where its last change came with the new one.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let sym = symbol_of(symbol)?;
        if let Some(g) = grouping(interval)? {
            return g.stream(self, symbol, f).await;
        }
        let dur = duration_ns(interval);
        let c = self.open().await?;
        let id = self.chart_id();
        let mut moved = c.state.moved.subscribe();
        c.send(json!({"aid": "set_chart", "chart_id": id, "ins_list": sym, "duration": dur, "view_width": 2}));
        let chart = Chart { conn: c.clone(), id, dur, width: 2 };
        let mut last = Bar::default();
        loop {
            moved.borrow_and_update();
            if let Some(bars) = c.state.look(|data| chart_bars(data, &chart.id, &sym, dur))? {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
                for (i, &b) in bars.iter().enumerate() {
                    if b.t < last.t || b == last {
                        continue;
                    }
                    if i + 1 < bars.len() {
                        f(b, true, now);
                    } else {
                        f(b, false, now);
                        last = b;
                    }
                }
            }
            moved.changed().await?;
        }
    }

    /// The markets of `names` as OpenBar lists them, with no connection needed.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        names
            .iter()
            .map(|n| {
                let i = cn_future_of(n).ok_or_else(|| anyhow::anyhow!("tqsdk: no market {n:?}"))?;
                Ok(Symbol { name: i.id, base: i.code, tick: i.tick, desc: i.name, ..Default::default() })
            })
            .collect()
    }

    /// Passes on the last price of each of `symbols` as it changes, the change
    /// counted from the settlement the day before, as China's futures count it.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let mut by_tq = BTreeMap::new();
        for s in symbols {
            by_tq.insert(symbol_of(s)?, s.clone());
        }
        let c = self.open().await?;
        let mut moved = c.state.moved.subscribe();
        let _subscribed = c.subscribe(by_tq.keys().cloned().collect());
        let mut sent: BTreeMap<&str, Ticker> = BTreeMap::new();
        loop {
            moved.borrow_and_update();
            let quotes: Vec<(&str, f64, f64)> = c.state.look(|data| {
                by_tq
                    .iter()
                    .map(|(sym, id)| {
                        let q = at(data, &["quotes", sym]);
                        let mut open = num(q, "pre_settlement");
                        if open.is_nan() || open == 0.0 {
                            open = num(q, "pre_close");
                        }
                        (id.as_str(), num(q, "last_price"), open)
                    })
                    .collect()
            })?;
            for (id, last, open) in quotes {
                if last.is_nan() || open.is_nan() {
                    continue;
                }
                let t = Ticker { symbol: id.into(), last, open, quote_volume: 0.0 };
                if sent.get(id) != Some(&t) {
                    sent.insert(id, t.clone());
                    f(t);
                }
            }
            moved.changed().await?;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
#[path = "tqsdk_tests.rs"]
mod tests;
