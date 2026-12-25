//! The one way RustBar reaches a network: HTTP, streamed bodies and
//! WebSockets through a [`Transport`], so tests swap in a stub and never
//! touch a real host.

mod real;
mod stub;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::stream::BoxStream;

pub use stub::{Stub, WsPeer, ws_pair};

#[derive(Debug, Clone, thiserror::Error)]
pub enum NetError {
    #[error("{0}")]
    Io(String),
    #[error("timed out")]
    Timeout,
    #[error("connection closed")]
    Closed,
    #[error("{0}")]
    Bad(String),
}

pub type Result<T> = std::result::Result<T, NetError>;

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// For the whole exchange; `None` is the client's 30 seconds. A streamed
    /// body is bounded only until its headers arrive.
    pub timeout: Option<Duration>,
    /// Answers a redirect as it is. For signed requests: following one would
    /// send an order twice, or its key to another host.
    pub no_redirect: bool,
}

impl Request {
    pub fn new(method: &str, url: impl Into<String>) -> Self {
        Self { method: method.into(), url: url.into(), ..Self::default() }
    }
    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }
    pub fn post(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self { body: body.into(), ..Self::new("POST", url) }
    }
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.headers.push((name.into(), value.into()));
        self
    }
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = Some(d);
        self
    }
    pub fn get_header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
    pub fn host(&self) -> String {
        url::Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self { status: 200, headers: Vec::new(), body: body.into() }
    }
    pub fn status(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self { status, headers: Vec::new(), body: body.into() }
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// A response whose body arrives in pieces (`body` of `head` is empty).
pub struct Streaming {
    pub head: Response,
    pub body: BoxStream<'static, Result<Bytes>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMsg {
    Text(String),
    Binary(Vec<u8>),
}

/// One open WebSocket. Pings are answered for you; dropping it closes it.
#[async_trait]
pub trait WsConn: Send {
    async fn send(&mut self, msg: WsMsg) -> Result<()>;
    async fn ping(&mut self) -> Result<()>;
    /// The next text or binary message; `Err(Closed)` once the peer is gone.
    async fn recv(&mut self) -> Result<WsMsg>;
}

pub type Ws = Box<dyn WsConn>;

#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&self, req: Request) -> Result<Response>;
    async fn stream(&self, req: Request) -> Result<Streaming>;
    /// `req.url` is `ws://` or `wss://`; its headers go with the handshake.
    async fn ws(&self, req: Request) -> Result<Ws>;
}

/// A cheap handle on a transport. `Http::default()` is the real network,
/// through the system's proxy; there is one connection pool a process.
#[derive(Clone)]
pub struct Http(Arc<dyn Transport>);

impl Http {
    pub fn new(t: impl Transport + 'static) -> Self {
        Self(Arc::new(t))
    }
    pub async fn send(&self, req: Request) -> Result<Response> {
        self.0.send(req).await
    }
    pub async fn stream(&self, req: Request) -> Result<Streaming> {
        self.0.stream(req).await
    }
    pub async fn ws(&self, req: Request) -> Result<Ws> {
        self.0.ws(req).await
    }
    /// Tells transports apart, for state kept by client (as cooldowns are).
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as *const () as usize
    }
}

impl Default for Http {
    fn default() -> Self {
        static REAL: std::sync::OnceLock<Http> = std::sync::OnceLock::new();
        REAL.get_or_init(|| Http::new(real::Real::new())).clone()
    }
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Http({:x})", self.id())
    }
}
