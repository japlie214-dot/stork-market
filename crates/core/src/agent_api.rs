//! agent_api.go: the loopback-only HTTP JSON bridge for local AI and agents,
//! off by default, 127.0.0.1 only. Owner: api and edgar.
//!
//! The routes that read and change the chart, `/mcp` (mcp.rs) and, new in
//! RustBar, `/api/edgar` (agent_edgar.rs). No route places an order.

use std::{convert::Infallible, net::SocketAddrV4, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, Response, StatusCode, body::{Bytes, Incoming}, header, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rb_lang::{go::format_float, t};
use rb_market as market;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::oneshot, task::JoinSet, time::timeout};

use crate::{
    alerts::{ALERT_CONDS, PriceAlert},
    geom::Rect,
    model::Model,
    post::Post,
    spawn::Task,
    style::{HexColor, Zone},
};

/// RustBar's default port, one above OpenBar's 19836, so both can run.
pub const DEFAULT_LOCAL_API_PORT: i64 = 19837;

/// The largest request body read.
pub const MAX_API_BODY: usize = 1 << 20;

/// Where the app's picture of a chart goes, or why there is none.
pub type SnapshotReply = oneshot::Sender<Result<Vec<u8>, String>>;
/// Takes a picture of the window's `Rect` (the active chart, in points).
pub type SnapshotHook = Arc<dyn Fn(Rect, SnapshotReply) + Send + Sync>;

#[derive(Default)]
pub struct ApiState {
    /// The server running, stopped as this drops.
    pub server: Option<Task>,
    pub err: String,
    pub addr: String,
    /// Filled in by the app; without it `/api/snapshot.png` answers 503.
    pub snapshot: Option<SnapshotHook>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiSnapshot {
    pub symbol: String,
    pub interval: String,
    pub chart_type: String,
    pub scale: String,
    pub last_price: f64,
    pub bar_count: usize,
    pub replay_active: bool,
    pub watchlist: Vec<String>,
    pub indicators: Vec<String>,
    pub compares: Vec<String>,
    pub alerts_count: usize,
    pub drawings_count: usize,
    pub notes_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiBar {
    pub t: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiBars {
    pub symbol: String,
    pub interval: String,
    pub count: usize,
    pub bars: Vec<ApiBar>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiNote {
    #[serde(flatten)]
    pub note: crate::notes::ChartNote,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub symbol: String,
}

/// OHLCV bars as CSV, their times RFC 3339 in `zone`.
pub fn format_bars_csv(bars: &[market::Bar], zone: Zone) -> Vec<u8> {
    let mut out = String::with_capacity(bars.len() * 64 + 64);
    out.push_str("time,timestamp_ms,open,high,low,close,volume\n");
    for b in bars {
        let at = zone.at(b.t);
        let offset = (at.and_utc().timestamp() - b.t.div_euclid(1000) + 30).div_euclid(60);
        let offset = match offset {
            0 => "Z".to_string(),
            m => format!("{}{:02}:{:02}", if m < 0 { '-' } else { '+' }, m.abs() / 60, m.abs() % 60),
        };
        let f = |v: f64| format_float(v, 'f', -1);
        out += &format!("{}{offset},{},{},{},{},{},{}\n", at.format("%Y-%m-%dT%H:%M:%S"), b.t, f(b.o), f(b.h), f(b.l), f(b.c), f(b.v));
    }
    out.into_bytes()
}

/// A typed port: empty is the default, else one of [1024, 65535].
pub fn validate_port_input(s: &str) -> Option<i64> {
    match s.trim() {
        "" => Some(DEFAULT_LOCAL_API_PORT),
        s => s.parse().ok().filter(|n| (1024..=65535).contains(n)),
    }
}

/// The port the settings' value stands for.
pub fn local_api_port(p: i64) -> u16 {
    u16::try_from(p).ok().filter(|p| *p != 0).unwrap_or(DEFAULT_LOCAL_API_PORT as u16)
}

/// 26 base32 letters of the system's randomness, as Go's `rand.Text`.
fn random_key() -> Option<String> {
    let mut bytes = [0u8; 26];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[usize::from(b & 31)])).collect())
}

impl Model {
    /// Makes the key once; whether it did.
    pub fn ensure_local_api_key(&mut self) -> bool {
        if !self.set.local_api_key.is_empty() {
            return false;
        }
        let Some(key) = random_key() else { return false };
        self.set.local_api_key = key;
        true
    }

    /// Reconciles the running server with the settings.
    pub fn sync_local_api(&mut self) {
        if !self.set.local_api {
            self.stop_local_api();
            self.api.err.clear();
            return;
        }
        if self.ensure_local_api_key() {
            self.save();
        }
        let want = format!("127.0.0.1:{}", local_api_port(self.set.local_api_port));
        if self.api.server.is_some() && self.api.addr == want {
            return;
        }
        // the error is kept for the settings page
        let _ = self.start_local_api_on(&want);
    }

    /// Serves on `addr`, whose host must be 127.0.0.1; port 0 takes a free one.
    pub fn start_local_api_on(&mut self, addr: &str) -> anyhow::Result<()> {
        let parsed = addr.parse::<SocketAddrV4>().ok().filter(|a| *a.ip() == std::net::Ipv4Addr::LOCALHOST);
        let Some(parsed) = parsed else {
            let e = format!("local API must bind 127.0.0.1 only, got {addr:?}");
            self.api.err = e.clone();
            anyhow::bail!(e);
        };
        self.stop_local_api();
        let bind = || {
            let listener = std::net::TcpListener::bind(parsed)?;
            listener.set_nonblocking(true)?;
            let at = listener.local_addr()?;
            Ok::<_, std::io::Error>((listener, at))
        };
        let mut bound = bind();
        // A server just stopped (a restart of the window) lets go of its port
        // a moment later.
        for _ in 0..10 {
            if !matches!(&bound, Err(e) if e.kind() == std::io::ErrorKind::AddrInUse) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            bound = bind();
        }
        match bound {
            Ok((listener, at)) => {
                self.api.addr = at.to_string();
                self.api.err.clear();
                let post = self.post();
                self.api.server = Some(self.spawn(serve(listener, post)));
                Ok(())
            }
            Err(e) => {
                self.api.err = e.to_string();
                Err(e.into())
            }
        }
    }

    pub fn stop_local_api(&mut self) {
        self.api.server = None;
        self.api.addr.clear();
    }

    pub(crate) fn api_snapshot(&self) -> ApiSnapshot {
        let c = self.active_cell();
        let price = self.last_price();
        let default = |v: &str, fallback: &str| if v.is_empty() { fallback.to_owned() } else { v.to_owned() };
        ApiSnapshot {
            symbol: c.symbol.clone(), interval: c.interval.clone(),
            chart_type: default(&self.set.chart.kind, "candles"), scale: default(&self.set.chart.scale, "regular"),
            last_price: if price.ok { price.last } else { 0.0 }, bar_count: c.bars.len(),
            replay_active: c.replay.active, watchlist: self.watched_symbols(),
            indicators: c.indicators.iter().map(|i| i.kind.clone()).collect(),
            compares: c.compares.iter().map(|i| i.symbol.clone()).collect(),
            alerts_count: self.active_alert_count(), drawings_count: self.set.drawings.get(&c.symbol).map_or(0, Vec::len),
            notes_count: self.set.notes.get(&c.symbol).map_or(0, Vec::len),
        }
    }

    pub(crate) fn api_bars(&self, limit: usize) -> ApiBars {
        let c = self.active_cell();
        let bars = c.bars[c.bars.len().saturating_sub(limit)..].iter().map(|b| ApiBar {
            t: b.t, o: b.o, h: b.h, l: b.l, c: b.c, v: b.v,
        }).collect::<Vec<_>>();
        ApiBars { symbol: c.symbol.clone(), interval: c.interval.clone(), count: bars.len(), bars }
    }

    /// Draws a horizontal line, a text or a trend line on the active chart.
    fn api_drawing(&mut self, kind: &str, req: &DrawingRequest, color: HexColor) -> i64 {
        let id = self.active_id();
        self.on(id, |m| {
            let bars = m.c().map(|c| c.bars.clone()).unwrap_or_default();
            let latest = bars.last().map_or_else(|| m.now(), |b| b.t);
            m.remember("");
            let n = if kind == "trend" { 2 } else { 1 };
            let mut d = m.new_drawing(kind, n);
            let (time, price) = (req.time.unwrap_or(0), req.price.unwrap_or(0.0));
            if n == 1 {
                d.pts[0].t = if time == 0 { latest } else { time };
                d.pts[0].p = price;
            } else {
                let t2 = match req.time2.unwrap_or(0) {
                    0 => latest,
                    t => t,
                };
                let t1 = match time {
                    0 if bars.len() >= 20 => bars[bars.len() - 20].t,
                    0 => bars.first().map_or_else(|| t2 - m.interval_ms() * 10, |b| b.t),
                    t => t,
                };
                (d.pts[0].t, d.pts[0].p) = (t1, price);
                (d.pts[1].t, d.pts[1].p) = (t2, req.price2.unwrap_or(0.0));
            }
            let text = req.text.as_deref().unwrap_or_default().trim();
            if !text.is_empty() {
                d.text = text.into();
            }
            if color.is_set() {
                d.color = color;
            }
            let drawing = d.id;
            let mut all = m.drawings().to_vec();
            all.push(d);
            m.set_drawings(all);
            m.save();
            drawing
        })
        .unwrap_or_default()
    }
}

async fn serve(listener: std::net::TcpListener, post: Post) {
    let Ok(listener) = TcpListener::from_std(listener) else { return };
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = connections.join_next(), if !connections.is_empty() => {},
            incoming = listener.accept(), if connections.len() < 16 => {
                let Ok((stream, _)) = incoming else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let post = post.clone();
                connections.spawn(async move {
                    let mut builder = http1::Builder::new();
                    builder.keep_alive(false).max_buf_size(8192)
                        .timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(5));
                    // longer than the slowest route, a filing's figures
                    let _ = timeout(Duration::from_secs(90), builder.serve_connection(TokioIo::new(stream), service_fn(move |req| {
                        let post = post.clone();
                        async move { Ok::<_, Infallible>(handle(req, post).await) }
                    }))).await;
                });
            }
        }
    }
}

pub(crate) type Reply = Response<Full<Bytes>>;

pub(crate) fn bytes(status: StatusCode, content_type: &str, body: Vec<u8>) -> Reply {
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = status;
    let h = r.headers_mut();
    if let Ok(v) = header::HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert("x-content-type-options", header::HeaderValue::from_static("nosniff"));
    r
}

pub(crate) fn reply(status: StatusCode, body: &impl Serialize) -> Reply {
    bytes(status, "application/json; charset=utf-8", serde_json::to_vec(body).unwrap_or_default())
}

pub(crate) fn fail(status: StatusCode, message: impl AsRef<str>) -> Reply {
    reply(status, &json!({"error": message.as_ref()}))
}

/// Runs `f` on the model in a frame of the window's, and answers with what it
/// returns. The request given up, `f` does not run.
pub(crate) async fn on_model<T: Send + 'static>(post: &Post, f: impl FnOnce(&mut Model) -> T + Send + 'static) -> Result<T, String> {
    let (send, recv) = oneshot::channel();
    post.post(move |m| {
        if send.is_closed() {
            return;
        }
        let _ = send.send(f(m));
    });
    match timeout(Duration::from_secs(5), recv).await {
        Ok(Ok(v)) => Ok(v),
        _ => Err("chart is not responding".into()),
    }
}

/// The request's body up to `MAX_API_BODY`, and whether there was more.
pub(crate) async fn read_body(mut body: Incoming) -> Result<(Vec<u8>, bool), String> {
    let read = async {
        let (mut out, mut total) = (Vec::new(), 0usize);
        while let Some(frame) = body.frame().await {
            let Ok(data) = frame.map_err(|e| e.to_string())?.into_data() else { continue };
            total += data.len();
            out.extend_from_slice(&data[..data.len().min(MAX_API_BODY - out.len())]);
            // some of what is over is read too, so the client hears the answer
            if total > 8 * MAX_API_BODY {
                break;
            }
        }
        Ok((out, total > MAX_API_BODY))
    };
    timeout(Duration::from_secs(15), read).await.map_err(|_| "the body took too long".to_string())?
}

pub(crate) fn is_json(req: &Request<Incoming>) -> bool {
    req.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json"))
}

/// A POST's JSON object, or the answer that refuses it. Past `MAX_API_BODY`
/// the body is cut, as Go's LimitReader cuts it.
async fn decode<T: DeserializeOwned + Default>(req: Request<Incoming>) -> Result<T, Reply> {
    if !is_json(&req) {
        return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type must be application/json"));
    }
    let bad = |e: String| fail(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}"));
    let (body, _) = read_body(req.into_body()).await.map_err(bad)?;
    // one value, and whatever follows it left alone, as Go's decoder
    let value = Value::deserialize(&mut serde_json::Deserializer::from_slice(&body)).map_err(|e| bad(e.to_string()))?;
    match value {
        Value::Null => Ok(T::default()),
        Value::Object(_) => serde_json::from_value(value).map_err(|e| bad(e.to_string())),
        _ => Err(bad("not an object".into())),
    }
}

/// The first value of `name` in the query, decoded.
pub(crate) fn query(req: &Request<Incoming>, name: &str) -> String {
    form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
        .find_map(|(k, v)| (k == name).then(|| v.into_owned()))
        .unwrap_or_default()
}

/// Refuses what a web page could send: any Origin, and a Host that is not this
/// machine's (DNS rebinding).
fn refused(req: &Request<Incoming>) -> Option<Reply> {
    // A page's image or frame sends no Origin; the browser says so only here.
    let from_page = req.headers().get("sec-fetch-site").is_some_and(|v| v != "none" && v != "same-origin");
    if from_page || req.headers().contains_key(header::ORIGIN) {
        return Some(fail(StatusCode::FORBIDDEN, "cross-origin requests are not allowed"));
    }
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let local = hosts.next().and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<hyper::http::uri::Authority>().ok())
        .is_some_and(|a| matches!(a.host().to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "[::1]"));
    if !local || hosts.next().is_some() || req.uri().authority().is_some() {
        return Some(fail(StatusCode::FORBIDDEN, "non-loopback Host header is not allowed"));
    }
    None
}

async fn handle(req: Request<Incoming>, post: Post) -> Reply {
    if let Some(no) = refused(&req) {
        return no;
    }
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    let allowed: &[Method] = match path.as_str() {
        "/api/state" | "/api/bars" | "/api/export.csv" | "/api/snapshot.png" | "/api/edgar" => &[Method::GET],
        "/api/chart" | "/api/alert" | "/api/drawing" => &[Method::POST],
        "/api/notes" => &[Method::GET, Method::POST],
        "/mcp" => return crate::mcp::handle(req, post).await,
        _ => return fail(StatusCode::NOT_FOUND, "not found"),
    };
    if !allowed.contains(&method) {
        return fail(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    }
    let result = match path.as_str() {
        "/api/state" => on_model(&post, |m| m.api_snapshot()).await.map(|s| reply(StatusCode::OK, &s)),
        "/api/bars" => bars(req, &post).await,
        "/api/export.csv" => export_csv(&post).await,
        "/api/snapshot.png" => snapshot(&post).await,
        "/api/edgar" => return crate::agent_edgar::route(req, &post).await,
        "/api/chart" => chart(req, &post).await,
        "/api/alert" => alert(req, &post).await,
        "/api/drawing" => drawing(req, &post).await,
        _ if method == Method::GET => notes(req, &post).await,
        _ => add_note(req, &post).await,
    };
    result.unwrap_or_else(|e| fail(StatusCode::SERVICE_UNAVAILABLE, e))
}

async fn bars(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let raw = query(&req, "limit");
    let limit = match raw.trim() {
        "" => 200,
        v => match v.parse::<i64>() {
            Ok(n) => n.clamp(1, 5000) as usize,
            Err(_) => return Ok(fail(StatusCode::BAD_REQUEST, "invalid limit")),
        },
    };
    on_model(post, move |m| m.api_bars(limit)).await.map(|b| reply(StatusCode::OK, &b))
}

async fn export_csv(post: &Post) -> Result<Reply, String> {
    let (bars, zone, sym, iv) = on_model(post, |m| {
        let c = m.active_cell();
        (c.bars.clone(), m.set.chart.loc(), c.symbol.clone(), c.interval.clone())
    })
    .await?;
    let mut r = bytes(StatusCode::OK, "text/csv; charset=utf-8", format_bars_csv(&bars, zone));
    // a symbol is whatever was asked for: nothing of it may end the header
    let name: String = format!("{}-{iv}", sym.replace([':', '/'], "-")).chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
    if let Ok(v) = header::HeaderValue::from_bytes(format!("attachment; filename=\"{name}.csv\"").as_bytes()) {
        r.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

async fn snapshot(post: &Post) -> Result<Reply, String> {
    let (send, recv) = oneshot::channel();
    post.post(move |m| {
        if send.is_closed() {
            return;
        }
        let c = m.active_cell();
        let (bounds, empty) = (c.bounds, c.bounds.w < 1.0 || c.bounds.h < 1.0 || c.bars.is_empty());
        match &m.api.snapshot {
            _ if empty => drop(send.send(Err(t("图表还没画出来")))),
            Some(hook) => hook(bounds, send),
            None => drop(send.send(Err("there is no window to take a picture of".into()))),
        }
    });
    // a minimized window draws no frames, and so has no picture
    match timeout(Duration::from_secs(5), recv).await {
        Ok(Ok(Ok(png))) => Ok(bytes(StatusCode::OK, "image/png", png)),
        Ok(Ok(Err(e))) => Err(e),
        _ => Err("chart is not responding".into()),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ChartRequest {
    symbol: Option<String>,
    interval: Option<String>,
}

async fn chart(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let r: ChartRequest = match decode(req).await {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    let symbol = r.symbol.unwrap_or_default().trim().to_owned();
    let mut interval = r.interval.unwrap_or_default().trim().to_owned();
    if symbol.is_empty() && interval.is_empty() {
        return Ok(fail(StatusCode::BAD_REQUEST, "symbol or interval is required"));
    }
    if !interval.is_empty() {
        let Some(known) = crate::chart::interval_of(&interval) else { return Ok(fail(StatusCode::BAD_REQUEST, "invalid interval")) };
        interval = known.key.to_string();
    }
    let (symbol, interval) = on_model(post, move |m| {
        let c = m.active_cell();
        let sym = if symbol.is_empty() { c.symbol.clone() } else { symbol };
        let iv = if interval.is_empty() { c.interval.clone() } else { interval };
        if sym != c.symbol || iv != c.interval {
            m.open_synced(&sym, &iv);
            m.watch_quotes();
        }
        // the market may have no bars of iv: minutes for seconds
        (sym, m.active_cell().interval.clone())
    })
    .await?;
    Ok(reply(StatusCode::OK, &json!({"ok": true, "symbol": symbol, "interval": interval})))
}

fn positive(v: f64) -> bool {
    v > 0.0 && v.is_finite()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AlertRequest {
    symbol: Option<String>,
    price: Option<f64>,
    cond: Option<String>,
    note: Option<String>,
    once: Option<bool>,
}

async fn alert(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let r: AlertRequest = match decode(req).await {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    let price = r.price.unwrap_or(0.0);
    if !positive(price) {
        return Ok(fail(StatusCode::BAD_REQUEST, "price must be a positive number"));
    }
    let cond = match r.cond.as_deref().unwrap_or_default().trim() {
        "" => "cross".to_owned(),
        c => c.to_owned(),
    };
    if !ALERT_CONDS.iter().any(|o| o.key == cond) {
        return Ok(fail(StatusCode::BAD_REQUEST, "invalid cond: must be cross, up, or down"));
    }
    let added = cond.clone();
    let (id, symbol) = on_model(post, move |m| {
        let symbol = match r.symbol.unwrap_or_default().trim() {
            "" => m.active_cell().symbol.clone(),
            s => s.to_owned(),
        };
        m.add_alert(PriceAlert {
            symbol: symbol.clone(), price, cond: added, note: r.note.unwrap_or_default(),
            once: r.once.unwrap_or(true), ..Default::default()
        });
        (m.alerts.id, symbol)
    })
    .await?;
    Ok(reply(StatusCode::OK, &json!({"ok": true, "id": id, "symbol": symbol, "price": price, "cond": cond})))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DrawingRequest {
    kind: Option<String>,
    price: Option<f64>,
    price2: Option<f64>,
    time: Option<i64>,
    time2: Option<i64>,
    text: Option<String>,
    color: Option<String>,
}

async fn drawing(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let r: DrawingRequest = match decode(req).await {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    let kind = r.kind.as_deref().unwrap_or_default().trim().to_owned();
    if !matches!(kind.as_str(), "hline" | "text" | "trend") {
        return Ok(fail(StatusCode::BAD_REQUEST, "unsupported drawing kind: must be hline, text, or trend"));
    }
    if !positive(r.price.unwrap_or(0.0)) {
        return Ok(fail(StatusCode::BAD_REQUEST, "price must be a positive number"));
    }
    if kind == "trend" && !positive(r.price2.unwrap_or(0.0)) {
        return Ok(fail(StatusCode::BAD_REQUEST, "price2 must be a positive number for trend"));
    }
    let Some(color) = HexColor::parse(r.color.as_deref().unwrap_or_default().trim()) else {
        return Ok(fail(StatusCode::BAD_REQUEST, "invalid color"));
    };
    let drawn = kind.clone();
    let id = on_model(post, move |m| m.api_drawing(&drawn, &r, color)).await?;
    Ok(reply(StatusCode::OK, &json!({"ok": true, "id": id, "kind": kind})))
}

async fn notes(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let asked = query(&req, "symbol").trim().to_owned();
    let (symbol, notes) = on_model(post, move |m| {
        let all = asked == "*";
        let symbol = if !all && asked.is_empty() { m.active_cell().symbol.clone() } else { asked };
        let notes: Vec<ApiNote> = m.sorted_notes(all, &symbol).into_iter().map(|e| ApiNote { note: e.note, symbol: e.sym }).collect();
        (symbol, notes)
    })
    .await?;
    Ok(reply(StatusCode::OK, &json!({"symbol": symbol, "notes": notes})))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NoteRequest {
    symbol: Option<String>,
    text: Option<String>,
    author: Option<String>,
}

async fn add_note(req: Request<Incoming>, post: &Post) -> Result<Reply, String> {
    let r: NoteRequest = match decode(req).await {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    let text = r.text.unwrap_or_default();
    let required = || fail(StatusCode::BAD_REQUEST, "text is required");
    if text.trim().is_empty() {
        return Ok(required());
    }
    let added = on_model(post, move |m| {
        let symbol = match r.symbol.unwrap_or_default().trim() {
            "" => m.active_cell().symbol.clone(),
            s => s.to_owned(),
        };
        let author = match r.author.unwrap_or_default().trim() {
            "" => "agent".to_owned(),
            a => a.to_owned(),
        };
        m.add_note(&symbol, &text, &author).map(|note| ApiNote { note, symbol })
    })
    .await?;
    Ok(match added {
        Some(note) => reply(StatusCode::OK, &json!({"ok": true, "note": note})),
        None => required(),
    })
}
