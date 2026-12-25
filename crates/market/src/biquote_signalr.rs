//! biquote's SignalR hub, behind Biquote's stream and watch (biquote_signalr.go).
//!
//! biquote's ticks come over SignalR, its JSON protocol on a WebSocket: the
//! negotiate hands out a token, a handshake opens the record stream, and the
//! records that follow are one JSON object each, separated by 0x1e. The hub
//! pushes ReceiveTick; Subscribe and SubscribeCandles ask for it. The REST API
//! stays as the floor, asked only while the socket is down: biquote's terms,
//! and its own documentation, ask not to be polled.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

use anyhow::{anyhow, bail};
use rb_net::{Http, Request, WsMsg};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    sync::mpsc,
    time::{Instant, interval_at, timeout, timeout_at},
};

use crate::{
    biquote::{BIQUOTE_REST, Biquote, BiquoteTick, biquote_code},
    feed::*,
    interval::{grouping_of, parse_interval},
    market::{Bar, query, status_line},
    spot::spot_day,
};

/// How old a pushed tick may be and still be the open bar's close: a closed
/// market's last quote is pushed again every few seconds, hours after it was
/// made, and it would price the open bar away from the feed's own.
const BIQUOTE_FRESH_MS: i64 = 2 * 60 * 1000;

/// SignalR's record separator.
const BQ_RECORD: u8 = 0x1e;
/// How often the socket is told we are here.
const BQ_PING: Duration = Duration::from_secs(15);
/// Nothing heard for this long: the socket is dead.
const BQ_SILENT: Duration = Duration::from_secs(45);
const BQ_HANDSHAKE: Duration = Duration::from_secs(10);

/// What the hub's session and its owner share: the subscriptions, the ticks it
/// pushes, and whether the subscriptions are in.
struct HubInner {
    http: Http,
    base: String,
    codes: Vec<String>,
    interval: String,
    up: AtomicBool,
    invocations: AtomicI64,
    ticks: mpsc::Sender<BiquoteTick>,
}

/// biquote's tick hub: the socket, the subscriptions, and the ticks it pushes,
/// reconnected for as long as the hub lives. Dropping it ends the socket.
pub(crate) struct BqHub {
    task: tokio::task::JoinHandle<()>,
    inner: Arc<HubInner>,
    pub ticks: mpsc::Receiver<BiquoteTick>,
}

impl Drop for BqHub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl BqHub {
    /// Whether the subscriptions are in: what the REST floor is asked by.
    pub(crate) fn up(&self) -> bool {
        self.inner.up.load(Ordering::SeqCst)
    }
}

/// Connects to biquote's hub, subscribing to the markets' codes, and to their
/// candles of `interval` where it is not "". It returns at once: the socket is
/// opened, and reopened, on its own.
pub(crate) fn hub(b: &Biquote, codes: Vec<String>, interval: &str) -> BqHub {
    let (tx, rx) = mpsc::channel(64);
    let inner = Arc::new(HubInner {
        http: b.http.clone(),
        base: b.base().to_owned(),
        codes,
        interval: interval.to_owned(),
        up: AtomicBool::new(false),
        invocations: AtomicI64::new(0),
        ticks: tx,
    });
    let task = tokio::spawn(run(inner.clone()));
    BqHub { task, inner, ticks: rx }
}

/// Keeps a session up: one connection after another, backing off while the hub
/// does not answer.
async fn run(h: Arc<HubInner>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let connected = session(&h).await;
        h.up.store(false, Ordering::SeqCst);
        let mut wait = backoff;
        if connected {
            wait = Duration::from_secs(1);
            backoff = Duration::from_secs(1);
        } else if backoff < Duration::from_secs(10) {
            backoff = (backoff * 2).min(Duration::from_secs(10));
        }
        tokio::time::sleep(wait).await;
    }
}

/// One socket's life: the handshake, the subscriptions, and the records until it
/// fails. It reports whether the socket was ever connected.
async fn session(h: &HubInner) -> bool {
    let Ok(mut conn) = dial(h).await else { return false };
    if write(&mut conn, json!({"protocol": "json", "version": 1})).await.is_err() {
        return false;
    }
    // The hub answers the handshake with an empty object, and takes nothing else
    // until it has.
    let answer = timeout(BQ_HANDSHAKE, conn.recv()).await;
    let Ok(Ok(msg)) = answer else { return false };
    if !String::from_utf8_lossy(msg_bytes(&msg)).contains("{}") {
        return false;
    }

    // A new socket holds no subscription: each one asks again.
    if !h.interval.is_empty() && invoke(h, &mut conn, "SubscribeCandles", vec![json!(h.codes), json!(h.interval)]).await.is_err() {
        return false;
    }
    if invoke(h, &mut conn, "Subscribe", vec![json!(h.codes)]).await.is_err() {
        return false;
    }
    h.up.store(true, Ordering::SeqCst);
    keep(h, &mut conn).await;
    h.up.store(false, Ordering::SeqCst);
    true
}

/// The socket's read loop, with its keepalive: a ping every `BQ_PING`, and the
/// socket ended once nothing has been heard for `BQ_SILENT`.
async fn keep(h: &HubInner, conn: &mut rb_net::Ws) {
    let mut next_ping = Instant::now() + BQ_PING;
    let mut heard = Instant::now();
    loop {
        match timeout_at(next_ping, conn.recv()).await {
            Ok(Ok(msg)) => {
                heard = Instant::now();
                for rec in msg_bytes(&msg).split(|&b| b == BQ_RECORD) {
                    if !rec.iter().all(u8::is_ascii_whitespace) {
                        receive(h, rec);
                    }
                }
            }
            Ok(Err(_)) => return,
            Err(_) => {
                if heard.elapsed() > BQ_SILENT {
                    return;
                }
                if write(conn, json!({"type": 6})).await.is_err() {
                    return;
                }
                next_ping += BQ_PING;
            }
        }
    }
}

fn msg_bytes(msg: &WsMsg) -> &[u8] {
    match msg {
        WsMsg::Text(s) => s.as_bytes(),
        WsMsg::Binary(b) => b.as_slice(),
    }
}

/// Takes one record: the hub's tick, its ping, or what it says and we have no
/// use for.
fn receive(h: &HubInner, rec: &[u8]) {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Record {
        #[serde(rename = "type")]
        kind: i64,
        target: String,
        arguments: Vec<Value>,
    }
    let Ok(m) = serde_json::from_slice::<Record>(rec) else { return };
    if m.kind != 1 || m.target != "ReceiveTick" {
        return;
    }
    let Some(first) = m.arguments.into_iter().next() else { return };
    let Ok(t) = serde_json::from_value::<BiquoteTick>(first) else { return };
    // A stalled reader drops a tick; the next one is just as good.
    let _ = h.ticks.try_send(t);
}

/// Asks the hub for something: its method, and the arguments it takes.
async fn invoke(h: &HubInner, conn: &mut rb_net::Ws, target: &str, args: Vec<Value>) -> anyhow::Result<()> {
    let id = h.invocations.fetch_add(1, Ordering::SeqCst) + 1;
    write(conn, json!({"type": 1, "invocationId": id.to_string(), "target": target, "arguments": args})).await
}

/// Sends one record: the value as JSON, and the separator after it.
async fn write(conn: &mut rb_net::Ws, v: Value) -> anyhow::Result<()> {
    let mut data = v.to_string().into_bytes();
    data.push(BQ_RECORD);
    let text = String::from_utf8(data)?;
    timeout(BQ_HANDSHAKE, conn.send(WsMsg::Text(text))).await.map_err(|_| anyhow!("biquote hub: write timed out"))??;
    Ok(())
}

/// Negotiates a connection and opens its socket.
async fn dial(h: &HubInner) -> anyhow::Result<rb_net::Ws> {
    let token = negotiate(h).await?;
    let ws_base = if let Some(rest) = h.base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = h.base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        h.base.clone()
    };
    let url = format!("{ws_base}/hubs/tick?{}", query(&[("id", &token)]));
    timeout(BQ_HANDSHAKE, h.http.ws(Request::get(url))).await.map_err(|_| anyhow!("biquote hub: timed out"))?.map_err(|e| anyhow!("biquote hub: {e}"))
}

/// Asks for a connection's token: negotiateVersion 1's, or the plain connection
/// id an older hub hands out.
async fn negotiate(h: &HubInner) -> anyhow::Result<String> {
    let req = Request::post(format!("{}/hubs/tick/negotiate?negotiateVersion=1", h.base), Vec::new());
    let res = h.http.send(req).await.map_err(|e| anyhow!("biquote hub: {e}"))?;
    if res.status != 200 {
        let head = &res.body[..res.body.len().min(200)];
        bail!("biquote hub: {}: {}", status_line(res.status), String::from_utf8_lossy(head));
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Negotiated {
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(rename = "connectionToken")]
        connection_token: String,
    }
    let r: Negotiated = serde_json::from_slice(&res.body).map_err(|e| anyhow!("biquote hub: {e}"))?;
    if !r.connection_token.is_empty() {
        return Ok(r.connection_token);
    }
    if !r.connection_id.is_empty() {
        return Ok(r.connection_id);
    }
    bail!("biquote hub: no connection was handed out")
}

/// Follows the markets' mid prices: the hub's ticks, and the REST API's answer
/// as a floor while the socket is down. Runs until the hub's owner drops it.
pub(crate) async fn watch(b: &Biquote, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
    let codes = symbols.iter().map(|s| biquote_code(s)).collect::<anyhow::Result<Vec<_>>>()?;
    let mut h = hub(b, codes, "");
    // Priced at once, not in five seconds.
    if let Ok(ticks) = b.quotes(symbols).await {
        for t in ticks {
            f(t);
        }
    }
    let every = b.every_or(BIQUOTE_REST);
    let mut rest = interval_at(Instant::now() + every, every);
    loop {
        tokio::select! {
            Some(t) = h.ticks.recv() => f(t.ticker()),
            _ = rest.tick() => {
                if h.up() {
                    continue; // the hub carries the prices: no poll while it does
                }
                if let Ok(ticks) = b.quotes(symbols).await {
                    for t in ticks {
                        f(t);
                    }
                }
            }
        }
    }
}

/// Follows the newest bar of `interval` from the hub's ticks: each tick is the
/// open bar's close, its high and its low, and the first tick of a new window
/// closes the bar before it, as biquote's own candles close.
pub(crate) async fn stream(b: &Biquote, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
    if let Some(g) = spot_day(symbol)
        && interval == "1d"
    {
        // The day's hours from 18:00 in New York.
        return g.stream(b, symbol, f).await;
    }
    let (g, ok) = grouping_of(interval, &crate::biquote::BIQUOTE_LENGTHS, chrono_tz::UTC)?;
    if ok {
        // Its base's ticks, grouped.
        return g.stream(b, symbol, f).await;
    }
    let code = biquote_code(symbol)?;
    let iv = parse_interval(interval).ok_or_else(|| anyhow!("biquote: no bars of {}", rb_lang::go::quote(interval)))?;
    // The open bar so far.
    let seed = b.ohlc(&code, interval, 0, 1).await.map_err(|e| anyhow!("biquote stream: {e}"))?;
    let mut cur = Bar::default();
    if let Some(&last) = seed.last() {
        cur = last;
        f(cur, false, chrono::Utc::now().timestamp_millis()); // the bar as it stands, before any tick
    }
    let mut h = hub(b, vec![code.clone()], "");
    // The feed's own bar, a floor under a dropped socket.
    let every = b.every_or(BIQUOTE_REST);
    let mut rest = interval_at(Instant::now() + every, every);
    loop {
        tokio::select! {
            _ = rest.tick() => {
                if h.up() {
                    continue; // the ticks carry the bar: no poll while they come
                }
                let Ok(bars) = b.ohlc(&code, interval, 0, 1).await else { continue };
                let Some(&nb) = bars.last() else { continue };
                if nb.t < cur.t {
                    continue; // the feed's open bar closes before the ticks' one: stale
                }
                let now = chrono::Utc::now().timestamp_millis();
                if nb.t > cur.t && cur.t != 0 {
                    f(cur, true, now);
                }
                cur = nb; // biquote's open bar is the whole of the ticks, ours is a part
                f(cur, false, now);
            }
            Some(t) = h.ticks.recv() => {
                let p = t.price();
                if t.symbol != code || p <= 0.0 {
                    continue;
                }
                let mut at = t.at();
                if at == 0 {
                    at = chrono::Utc::now().timestamp_millis();
                }
                if chrono::Utc::now().timestamp_millis() - at > BIQUOTE_FRESH_MS {
                    continue; // a dead quote pushed again
                }
                let k = iv.bucket(at, chrono_tz::UTC, false);
                if k > cur.t {
                    // a new window
                    if cur.t != 0 {
                        f(cur, true, at);
                    }
                    cur = Bar { t: k, o: p, h: p, l: p, c: p, ..Default::default() };
                } else if k < cur.t {
                    continue; // older than the open bar: it was priced already
                }
                cur.c = p;
                if p > cur.h || cur.h == 0.0 {
                    cur.h = p;
                }
                if p < cur.l || cur.l == 0.0 {
                    cur.l = p;
                }
                cur.v += 1.0; // a tick is one of the count a bar's volume is on this feed
                f(cur, false, at);
            }
        }
    }
}




#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use chrono::{DateTime, SecondsFormat, Utc};
    use parking_lot::Mutex;
    use rb_net::{NetError, Request, Response, Stub, Ws, ws_pair};
    use serde_json::{Value, json};

    use super::*;

    /// biquote's API and hub together: an ohlc of one open bar, a latest tick, and
    /// a hub pushing `pushes` once a client subscribes. The hub speaks SignalR's
    /// JSON protocol as biquote's does. `asks` counts the REST requests answered,
    /// which is what a poll while the hub is up would show.
    fn hub_server(open: Bar, pushes: Vec<Value>) -> (Biquote, Arc<AtomicUsize>) {
        let asks = Arc::new(AtomicUsize::new(0));
        let counted = asks.clone();
        let rest = move |r: &Request| -> rb_net::Result<Response> {
            let u = url::Url::parse(&r.url).unwrap();
            Ok(match u.path() {
                "/api/XAUUSD/ohlc" => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    let time = DateTime::<Utc>::from_timestamp_millis(open.t).unwrap().to_rfc3339_opts(SecondsFormat::Secs, true);
                    let bar = json!({"openTime": time, "open": open.o, "high": open.h, "low": open.l, "close": open.c, "tickVolume": open.v, "isOpen": true});
                    Response::ok(json!({"symbol": "XAUUSD", "bars": [bar]}).to_string())
                }
                "/api/latest" => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    Response::ok(r#"{"XAUUSD":{"symbol":"XAUUSD","mid":3649.5,"dayDiffPercent":1}}"#)
                }
                "/hubs/tick/negotiate" if r.method != "POST" => Response::status(405, "the negotiate is a POST"),
                "/hubs/tick/negotiate" => Response::ok(
                    r#"{"negotiateVersion":1,"connectionId":"c1","connectionToken":"t1","availableTransports":[{"transport":"WebSockets","transferFormats":["Text"]}]}"#,
                ),
                _ => Response::status(404, ""),
            })
        };
        let accept = move |r: &Request| -> rb_net::Result<Ws> {
            if !r.url.contains("/hubs/tick?") || !r.url.contains("id=") {
                return Err(NetError::Io("no connection id".into()));
            }
            let (ws, mut peer) = ws_pair();
            let pushes = pushes.clone();
            tokio::spawn(async move {
                // The handshake: the first record must say the protocol, and gets
                // an empty object back.
                let Some(WsMsg::Text(first)) = peer.rx.recv().await else { return };
                if !first.contains("\"protocol\"") {
                    return;
                }
                let _ = peer.tx.send(WsMsg::Text("{}\u{1e}".into()));
                while let Some(msg) = peer.rx.recv().await {
                    let WsMsg::Text(text) = msg else { continue };
                    for rec in text.split('\u{1e}').filter(|r| !r.trim().is_empty()) {
                        let Ok(v) = serde_json::from_str::<Value>(rec) else { continue };
                        if v["type"] != 1 || v["target"] != "Subscribe" {
                            continue; // the client's ping, or SubscribeCandles
                        }
                        let (tx, pushes) = (peer.tx.clone(), pushes.clone());
                        tokio::spawn(async move {
                            for p in pushes {
                                let msg = format!("{{\"type\":1,\"target\":\"ReceiveTick\",\"arguments\":[{p}]}}\u{1e}");
                                if tx.send(WsMsg::Text(msg)).is_err() {
                                    return;
                                }
                                tokio::time::sleep(Duration::from_millis(5)).await;
                            }
                        });
                    }
                }
            });
            Ok(ws)
        };
        let http = Http::new(Stub::new(rest).with_ws(accept));
        (Biquote { http, base: "https://biquote.test".into(), every: Duration::ZERO }, asks)
    }

    /// A tick of XAUUSD at `at`, priced mid.
    fn tick_now(at: DateTime<Utc>, mid: f64) -> Value {
        json!({"symbol": "XAUUSD", "mid": mid, "dayDiffPercent": 2, "timestamp": at.to_rfc3339_opts(SecondsFormat::Nanos, true)})
    }

    fn minute_now() -> DateTime<Utc> {
        DateTime::from_timestamp(Utc::now().timestamp() / 60 * 60, 0).unwrap()
    }

    /// The watchlist is priced by the hub's ticks, the REST answer only a floor.
    #[tokio::test]
    async fn biquote_hub_watch() {
        let now = Utc::now();
        let (mut b, _) = hub_server(Bar::default(), vec![tick_now(now, 3652.5), tick_now(now, 3653.5)]);
        b.every = Duration::from_secs(3600); // the floor never comes
        let lasts: Mutex<Vec<f64>> = Mutex::new(Vec::new());
        let _ = tokio::time::timeout(Duration::from_secs(3), b.watch(&["Biquote:XAUUSD".into()], &mut |t| lasts.lock().push(t.last))).await;
        let lasts = lasts.into_inner();
        assert!(lasts.len() >= 3 && lasts[lasts.len() - 2] == 3652.5 && lasts[lasts.len() - 1] == 3653.5, "the ticks are {lasts:?}");
        assert_eq!(lasts[0], 3649.5, "the floor is not asked first: {lasts:?}");
    }

    /// A closed market's quote is pushed again every few seconds. The open bar
    /// stays the feed's own: the dead tick does not price it, nor close it.
    #[tokio::test]
    async fn biquote_hub_stream_stale_tick() {
        let m = DateTime::from_timestamp(Utc::now().timestamp() / 60 * 60 - 6 * 3600, 0).unwrap();
        let seed = Bar { t: m.timestamp_millis(), o: 3794.172, h: 3795.934, l: 3794.172, c: 3794.721, v: 131.0, ..Default::default() };
        let (b, _) = hub_server(seed, vec![tick_now(m + chrono::TimeDelta::seconds(39), 3795.08)]);
        let open: Mutex<Vec<Bar>> = Mutex::new(Vec::new());
        let _ = tokio::time::timeout(Duration::from_millis(1500), b.stream("Biquote:XAUUSD", "1m", &mut |bar, closed, _| {
            assert!(!closed, "the dead tick closed the bar: {bar:?}");
            open.lock().push(bar);
        }))
        .await;
        let open = open.into_inner();
        assert!(!open.is_empty(), "the feed's open bar never came");
        for bar in open {
            assert!(bar.c == seed.c && bar.h == seed.h && bar.l == seed.l && bar.t == seed.t, "the dead tick priced the open bar: {bar:?}");
        }
    }

    /// The chart's open bar is the ticks': its close moves on every one, and the
    /// first tick of a new window closes it.
    #[tokio::test]
    async fn biquote_hub_stream() {
        let m = minute_now();
        let seed = Bar { t: m.timestamp_millis(), o: 3650.0, h: 3651.0, l: 3649.0, c: 3650.0, v: 7.0, ..Default::default() };
        let at = |s: i64| m + chrono::TimeDelta::seconds(s);
        let pushes = vec![
            tick_now(at(30), 3652.0),
            tick_now(at(40), 3653.0),
            tick_now(at(65), 3655.0), // a minute on: the bar before it closes
            tick_now(at(70), 3656.0),
        ];
        let (b, _) = hub_server(seed, pushes);
        let open: Mutex<Vec<Bar>> = Mutex::new(Vec::new());
        let closed: Mutex<Vec<Bar>> = Mutex::new(Vec::new());
        let _ = tokio::time::timeout(Duration::from_secs(3), b.stream("Biquote:XAUUSD", "1m", &mut |bar, is_closed, _| {
            if is_closed {
                closed.lock().push(bar);
            } else {
                open.lock().push(bar);
            }
        }))
        .await;
        let (open, closed) = (open.into_inner(), closed.into_inner());
        // The floor repeats the feed's own bar; the ticks' bars come on top of it.
        let (mt, m1) = (m.timestamp_millis(), (m + chrono::TimeDelta::minutes(1)).timestamp_millis());
        for (t, c) in [(mt, 3652.0), (mt, 3653.0), (m1, 3656.0)] {
            assert!(open.iter().any(|b| b.t == t && b.c == c), "no bar closing at {c} in {open:?}");
        }
        assert!(open.iter().any(|b| b.h == 3653.0), "the high does not follow the ticks: {open:?}");
        assert!(closed.len() == 1 && closed[0].t == mt && closed[0].c == 3653.0 && closed[0].l == 3649.0, "the closed bar is {closed:?}");
        let last = open[open.len() - 1];
        assert!(last.t == m1 && last.o == 3655.0, "the new bar opens at the tick: {last:?}");
    }

    /// The REST API is the floor under a dropped socket, not the feed: while the
    /// hub's subscriptions are in, nothing is polled.
    #[tokio::test]
    async fn biquote_hub_polls_rest_only_when_down() {
        let (mut b, asks) = hub_server(Bar::default(), vec![tick_now(Utc::now(), 3652.5)]);
        b.every = Duration::from_millis(40);
        let watch = async {
            let _ = tokio::time::timeout(Duration::from_secs(2), b.watch(&["Biquote:XAUUSD".into()], &mut |_| {})).await;
        };
        let check = async {
            tokio::time::sleep(Duration::from_millis(400)).await; // the handshake, the subscription, the first ask
            let settled = asks.load(Ordering::SeqCst);
            assert!(settled > 0, "the watchlist was never priced by the REST API");
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert_eq!(asks.load(Ordering::SeqCst), settled, "the REST API was asked more times with the hub up");
        };
        tokio::join!(watch, check);
    }
}
