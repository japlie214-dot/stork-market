//! An offline Exness Trader API for the tests: one stub is the Gateway and the
//! Access Point, and it refuses any request whose six signing headers do not
//! verify, as Exness does. Nothing here opens a socket: give [`Server::http`]
//! to the client under test.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signature, SigningKey, Verifier};
use futures_util::StreamExt;
use futures_util::future::{BoxFuture, FutureExt};
use parking_lot::Mutex;
use rb_net::{Http, NetError, Response, Streaming, Transport, Ws, WsMsg, WsPeer, ws_pair};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Credentials;

const API_KEY: &str = "exnsk-test";

/// A signed request the server took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub idem: String,
    pub body: Vec<u8>,
}

type Handler = Arc<dyn Fn(&rb_net::Request) -> Response + Send + Sync>;
type Ticks = Arc<dyn Fn(WsPeer, Value) -> BoxFuture<'static, ()> + Send + Sync>;

struct State {
    account: String,
    routes: HashMap<String, Handler>,
    ticks: Option<Ticks>,
    discoveries: usize,
    requests: Vec<Request>,
}

struct Inner {
    url: String,
    key: SigningKey,
    state: Mutex<State>,
}

/// Answers routes by "METHOD /path" (the path without its query).
#[derive(Clone)]
pub struct Server {
    pub url: String,
    pub api_key: &'static str,
    inner: Arc<Inner>,
    http: Http,
}

/// Answers `v` with `status`.
pub fn json(status: u16, v: Value) -> impl Fn(&rb_net::Request) -> Response + Send + Sync + 'static {
    move |_| reply(status, &v)
}

fn reply(status: u16, v: &Value) -> Response {
    let mut res = Response::status(status, format!("{v}\n"));
    res.headers.push(("Content-Type".into(), "application/json".into()));
    res
}

/// The first value of `name` in a request's query.
pub fn query(req: &rb_net::Request, name: &str) -> Option<String> {
    let u = url::Url::parse(&req.url).ok()?;
    u.query_pairs().find(|(n, _)| n == name).map(|(_, v)| v.into_owned())
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

impl Server {
    /// A server for account 123456 and API key exnsk-test. Each has its own
    /// address, so that none inherits another's cached Access Point.
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let url = format!("http://exness-{}.test", NEXT.fetch_add(1, Ordering::Relaxed));
        let inner = Arc::new(Inner {
            url: url.clone(),
            key: SigningKey::from_bytes(&[7; 32]),
            state: Mutex::new(State {
                account: "123456".into(),
                routes: HashMap::new(),
                ticks: None,
                discoveries: 0,
                requests: Vec::new(),
            }),
        });
        let http = Http::new(Wire(inner.clone()));
        Self { url, api_key: API_KEY, inner, http }
    }

    /// The stub network that reaches this server and nothing else.
    pub fn http(&self) -> Http {
        self.http.clone()
    }

    /// The credentials of the server's account: its key as the 128 hex digits
    /// Exness hands out.
    pub fn creds(&self) -> Credentials {
        let key = &self.inner.key;
        Credentials {
            gateway: self.url.clone(),
            account_id: self.inner.state.lock().account.clone(),
            api_key: API_KEY.into(),
            secret: hex::encode(key.to_keypair_bytes()),
        }
    }

    pub fn set_account(&self, account: &str) {
        self.inner.state.lock().account = account.into();
    }

    pub fn route(&self, route: &str, handler: impl Fn(&rb_net::Request) -> Response + Send + Sync + 'static) {
        self.inner.state.lock().routes.insert(route.into(), Arc::new(handler));
    }

    /// The ticks socket, after its subscribe message. The socket closes when
    /// the future drops its peer.
    pub fn ticks<F>(&self, f: impl Fn(WsPeer, Value) -> F + Send + Sync + 'static)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.inner.state.lock().ticks = Some(Arc::new(move |peer, sub| f(peer, sub).boxed()));
    }

    /// How many times the Access Point was asked for.
    pub fn discoveries(&self) -> usize {
        self.inner.state.lock().discoveries
    }

    /// The signed requests taken so far, discovery left out.
    pub fn requests(&self) -> Vec<Request> {
        self.inner.state.lock().requests.clone()
    }
}

struct Wire(Arc<Inner>);

enum Answer {
    Http(Response),
    Ticks(Ticks),
}

impl Inner {
    /// `scheme` is the one the request must be for: "http" or "ws".
    fn serve(&self, scheme: &str, req: &rb_net::Request) -> rb_net::Result<Answer> {
        let ours = format!("{scheme}{}", self.url.trim_start_matches("http"));
        let uri = req
            .url
            .strip_prefix(&ours)
            .filter(|rest| rest.starts_with('/'))
            .ok_or_else(|| NetError::Io(format!("no network in tests: {}", req.url)))?;
        // What a real client would put on the request line.
        let sent = url::Url::parse(&format!("{}{uri}", self.url)).map_err(|e| NetError::Bad(e.to_string()))?;
        let path = sent.path().to_owned();
        let query_text = sent.query().unwrap_or_default().to_owned();
        let uri = match sent.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.clone(),
        };
        if let Err(why) = self.verify(req, &uri) {
            let refused = json!({"code": 1001, "error_message": "AUTH_INVALID_SIGNATURE", "description": why});
            return Ok(Answer::Http(reply(401, &refused)));
        }
        let mut state = self.state.lock();
        if path == "/v1/trading/access-point" {
            state.discoveries += 1;
            if query(req, "account_id").as_deref() != Some(&state.account) {
                let missing = json!({"code": 2000, "error_message": "ACCOUNT_NOT_FOUND"});
                return Ok(Answer::Http(reply(404, &missing)));
            }
            let found = json!({"access_point": self.url, "account_id": state.account});
            return Ok(Answer::Http(reply(200, &found)));
        }
        state.requests.push(Request {
            method: req.method.clone(),
            path: path.clone(),
            query: query_text,
            idem: req.get_header("EXN-IDEMPOTENCY-KEY").unwrap_or_default().to_owned(),
            body: req.body.clone(),
        });
        if path.ends_with("/ws/ticks")
            && let Some(ticks) = &state.ticks
        {
            return Ok(Answer::Ticks(ticks.clone()));
        }
        let handler = state.routes.get(&format!("{} {path}", req.method)).cloned();
        drop(state);
        Ok(Answer::Http(match handler {
            Some(h) => h(req),
            None => reply(404, &json!({"code": 3011, "error_message": "REQUEST_METHOD_NOT_ALLOWED"})),
        }))
    }

    /// Checks the six signing headers against the request, as the API does.
    fn verify(&self, r: &rb_net::Request, uri: &str) -> Result<(), String> {
        let header = |name| r.get_header(name).unwrap_or_default();
        let idem = r.get_header("EXN-IDEMPOTENCY-KEY").ok_or("no EXN-IDEMPOTENCY-KEY")?;
        if header("EXN-SIGN-VERSION") != "1" {
            return Err("sign version".into());
        }
        let data = B64.decode(header("EXN-DATA")).map_err(|_| "EXN-DATA is not unpadded base64url")?;
        let signed = B64
            .decode(header("EXN-SIGN"))
            .ok()
            .and_then(|s| Signature::from_slice(&s).ok())
            .is_some_and(|s| self.key.verifying_key().verify(&data, &s).is_ok());
        if !signed {
            return Err("signature".into());
        }
        #[derive(Deserialize)]
        struct Payload {
            api_key: String,
            idempotency_key: String,
            timestamp: i64,
            sign_version: i32,
            method: String,
            path: String,
            body_hash: String,
        }
        let p: Payload = serde_json::from_slice(&data).map_err(|_| "payload")?;
        let why = if p.api_key != API_KEY || header("EXN-API-KEY") != p.api_key {
            "api key".into()
        } else if p.idempotency_key != idem {
            "idempotency key".into()
        } else if r.method == "GET" && !idem.is_empty() {
            "a read must send an empty idempotency key".into()
        } else if r.method != "GET" && !(5..=128).contains(&idem.len()) {
            "a write needs a 5 to 128 character idempotency key".into()
        } else if p.timestamp.to_string() != header("EXN-TIMESTAMP") || p.sign_version != 1 {
            "timestamp or version".into()
        } else if p.method != r.method || p.path != uri {
            format!("method or path: signed {} {}, sent {} {uri}", p.method, p.path, r.method)
        } else if p.body_hash != B64.encode(Sha256::digest(&r.body)) {
            "body hash".into()
        } else {
            return Ok(());
        };
        Err(why)
    }
}

fn refused(res: &Response) -> NetError {
    let reason = match res.status {
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Refused",
    };
    let body: String = res.text().chars().take(300).collect();
    NetError::Bad(format!("WebSocket refused: {} {reason}: {body}", res.status))
}

#[async_trait]
impl Transport for Wire {
    async fn send(&self, req: rb_net::Request) -> rb_net::Result<Response> {
        match self.0.serve("http", &req)? {
            Answer::Http(res) => Ok(res),
            Answer::Ticks(_) => Ok(Response::status(426, "")),
        }
    }

    async fn stream(&self, req: rb_net::Request) -> rb_net::Result<Streaming> {
        let mut head = self.send(req).await?;
        let body = std::mem::take(&mut head.body);
        Ok(Streaming { head, body: futures_util::stream::iter([Ok(body.into())]).boxed() })
    }

    async fn ws(&self, req: rb_net::Request) -> rb_net::Result<Ws> {
        match self.0.serve("ws", &req)? {
            Answer::Http(res) => Err(refused(&res)),
            Answer::Ticks(ticks) => {
                let (conn, mut peer) = ws_pair();
                tokio::spawn(async move {
                    let Some(msg) = peer.rx.recv().await else { return };
                    let sub = match msg {
                        WsMsg::Text(s) => serde_json::from_str(&s),
                        WsMsg::Binary(b) => serde_json::from_slice(&b),
                    };
                    ticks(peer, sub.unwrap_or(Value::Null)).await;
                });
                Ok(conn)
            }
        }
    }
}
