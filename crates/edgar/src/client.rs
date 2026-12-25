//! Requests by id over one service process, which is started when first
//! needed and started again, ever later, when it stops.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::error::{Error, ErrorKind, Result};
use crate::transport::{Connect, Connection, Service};
use crate::types::{Hello, Response};

/// What the service is told through its environment. Empty fields leave the
/// service's own defaults (identity `RustBar Desktop`, per-user cache folder).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// How the client names itself to SEC: `EDGAR_IDENTITY`.
    pub identity: String,
    /// `RUSTBAR_EDGAR_DIR`.
    pub cache_dir: Option<PathBuf>,
    /// `EDGAR_RATE_LIMIT_PER_SEC`.
    pub rate_limit: Option<u32>,
}

impl Settings {
    pub(crate) fn env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        let mut env = Vec::new();
        if !self.identity.trim().is_empty() {
            env.push(("EDGAR_IDENTITY", self.identity.trim().into()));
        }
        if let Some(dir) = self.cache_dir.as_ref().filter(|d| !d.as_os_str().is_empty()) {
            env.push(("RUSTBAR_EDGAR_DIR", dir.into()));
        }
        if let Some(rate) = self.rate_limit {
            env.push(("EDGAR_RATE_LIMIT_PER_SEC", rate.to_string().into()));
        }
        env
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    pub note: String,
}

/// A method's parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params(pub Map<String, Value>);

impl Params {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.0.insert(name.into(), value.into());
        self
    }
}

enum Event {
    Progress(Progress),
    Done(Result<Value>),
}

/// The waiting requests; `None` once the service has stopped.
type Pending = Arc<Mutex<Option<HashMap<u64, mpsc::UnboundedSender<Event>>>>>;

struct Link {
    send: mpsc::UnboundedSender<String>,
    pending: Pending,
    log: Arc<Mutex<VecDeque<String>>>,
    /// When it last said anything.
    heard: Arc<Mutex<Instant>>,
    _guard: Box<dyn Send + Sync>,
}

impl Link {
    fn stopped(&self) -> Error {
        let mut message = String::from("The EDGAR data service stopped.");
        if let Some(line) = self.log.lock().iter().rev().find(|l| !l.trim().is_empty()) {
            message = format!("{message} {line}");
        }
        Error::new(ErrorKind::Unavailable, message)
    }
}

#[derive(Default)]
struct State {
    settings: Settings,
    link: Option<Arc<Link>>,
    failures: u32,
    not_before: Option<Instant>,
}

impl State {
    fn failed(&mut self) {
        self.link = None;
        self.failures = self.failures.saturating_add(1);
        self.not_before = Some(Instant::now() + backoff(self.failures));
    }
}

/// Half a second, doubling, at most 30.
fn backoff(failures: u32) -> Duration {
    Duration::from_millis(500 << failures.saturating_sub(1).min(6)).min(Duration::from_secs(30))
}

struct Inner {
    connector: Box<dyn Connect>,
    state: Mutex<State>,
    next_id: AtomicU64,
}

/// Cheap to clone; all clones share the one service.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

impl Client {
    pub fn new(settings: Settings) -> Self {
        Self::with(settings, Service::default())
    }

    /// With another transport, such as [`crate::fake::Fake`].
    pub fn with(settings: Settings, connector: impl Connect + 'static) -> Self {
        Client(Arc::new(Inner {
            connector: Box::new(connector),
            state: Mutex::new(State { settings, ..State::default() }),
            next_id: AtomicU64::new(1),
        }))
    }

    pub fn settings(&self) -> Settings {
        self.0.state.lock().settings.clone()
    }

    /// New settings take a new process: requests already sent finish on the old one.
    pub fn set_settings(&self, settings: Settings) {
        let mut state = self.0.state.lock();
        if state.settings != settings {
            *state = State { settings, ..State::default() };
        }
    }

    /// Any method of the contract. The helpers below this are shorthands.
    pub fn call(&self, method: &str, params: Params) -> Request {
        Request {
            client: self.clone(),
            method: method.into(),
            params,
            timeout: default_timeout(method),
            progress: None,
        }
    }

    /// Lets `link`'s process go: it ends as the last request on it does, and
    /// the next request starts another.
    fn retire(&self, link: &Arc<Link>) {
        let mut state = self.0.state.lock();
        if state.link.as_ref().is_some_and(|l| Arc::ptr_eq(l, link)) {
            state.link = None;
        }
    }

    pub async fn hello(&self) -> Result<Hello> {
        let value = self.call("hello", Params::new()).raw().await?;
        serde_json::from_value(value).map_err(|e| Error::new(ErrorKind::Parse, e.to_string()))
    }

    /// The running service, starting it after the back-off if there is none.
    async fn link(&self) -> Result<Arc<Link>> {
        loop {
            let wait = {
                let mut state = self.0.state.lock();
                if let Some(link) = &state.link {
                    return Ok(link.clone());
                }
                match state.not_before {
                    Some(at) if at > Instant::now() => at,
                    _ => {
                        return match self.0.connector.connect(&state.settings) {
                            Ok(connection) => {
                                let link = attach(connection, Arc::downgrade(&self.0));
                                state.link = Some(link.clone());
                                Ok(link)
                            }
                            Err(error) => {
                                state.failed();
                                Err(error)
                            }
                        };
                    }
                }
            };
            tokio::time::sleep_until(wait).await;
        }
    }
}

fn attach(connection: Connection, client: Weak<Inner>) -> Arc<Link> {
    let Connection { send, mut receive, log, guard } = connection;
    let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
    let waiting = pending.clone();
    let heard = Arc::new(Mutex::new(Instant::now()));
    let last = heard.clone();
    tokio::spawn(async move {
        while let Some(line) = receive.recv().await {
            *last.lock() = Instant::now();
            if deliver(&line, &waiting)
                && let Some(client) = client.upgrade()
            {
                client.state.lock().failures = 0;
            }
        }
        // Count the stop unless the process was retired on purpose.
        if let Some(client) = client.upgrade() {
            let mut state = client.state.lock();
            if state.link.as_ref().is_some_and(|l| Arc::ptr_eq(&l.pending, &waiting)) {
                state.failed();
            }
        }
        waiting.lock().take();
    });
    Arc::new(Link { send, pending, log, heard, _guard: guard })
}

/// Hand one line to its request. True when it was an answer.
fn deliver(line: &str, pending: &Pending) -> bool {
    let Ok(mut message) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let Some(id) = message.get("id").and_then(Value::as_u64) else {
        return false;
    };
    let mut pending = pending.lock();
    let Some(pending) = pending.as_mut() else {
        return false;
    };
    if message.get("event").is_some() {
        if let Some(waiting) = pending.get(&id) {
            let progress = Progress {
                done: message["done"].as_u64().unwrap_or(0),
                total: message["total"].as_u64(),
                note: message["note"].as_str().unwrap_or("").into(),
            };
            let _ = waiting.send(Event::Progress(progress));
        }
        return false;
    }
    let result = if message["ok"].as_bool() == Some(true) {
        Ok(message["result"].take())
    } else {
        let error = &message["error"];
        Err(Error {
            kind: ErrorKind::from_wire(error["kind"].as_str().unwrap_or("")),
            message: error["message"].as_str().unwrap_or("unknown error").into(),
            retry_after: error["retry_after"].as_f64().map(|s| s.ceil().max(0.0) as u64),
        })
    };
    if let Some(waiting) = pending.remove(&id) {
        let _ = waiting.send(Event::Done(result));
    }
    true
}

/// Cancels the request if it is dropped before its answer.
struct Sent {
    link: Arc<Link>,
    id: u64,
    answered: bool,
}

impl Drop for Sent {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        if let Some(pending) = self.link.pending.lock().as_mut() {
            pending.remove(&self.id);
        }
        let _ = self.link.send.send(json!({"id": self.id, "cancel": true}).to_string());
    }
}

/// How long the service may stay silent; progress starts the time again.
fn default_timeout(method: &str) -> Duration {
    Duration::from_secs(match method {
        "hello" => 60,
        "bulk_download" => 1800,
        _ => 300,
    })
}

/// A request not yet sent: `send().await` sends it, dropping that future
/// cancels it.
#[must_use]
pub struct Request {
    client: Client,
    method: String,
    params: Params,
    timeout: Duration,
    progress: Option<Box<dyn FnMut(Progress) + Send>>,
}

impl Request {
    /// `null` leaves the parameter out.
    pub fn param(mut self, name: &str, value: impl Into<Value>) -> Self {
        let value = value.into();
        if !value.is_null() {
            self.params = self.params.set(name, value);
        }
        self
    }

    /// Skip the service's cache.
    pub fn refresh(self) -> Self {
        self.param("refresh", true)
    }

    pub fn timeout(mut self, silence: Duration) -> Self {
        self.timeout = silence;
        self
    }

    pub fn on_progress(mut self, progress: impl FnMut(Progress) + Send + 'static) -> Self {
        self.progress = Some(Box::new(progress));
        self
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn params(&self) -> &Params {
        &self.params
    }

    pub async fn send(self) -> Result<Response> {
        Response::from_value(self.raw().await?)
    }

    /// The `result` as it came.
    pub async fn raw(mut self) -> Result<Value> {
        let silent = || Error::new(ErrorKind::Timeout, "The EDGAR data service did not answer in time.");
        let link = tokio::time::timeout(self.timeout, self.client.link()).await.map_err(|_| silent())??;
        let id = self.client.0.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut events) = mpsc::unbounded_channel();
        match link.pending.lock().as_mut() {
            Some(pending) => pending.insert(id, tx),
            None => return Err(link.stopped()),
        };
        let mut sent = Sent { link: link.clone(), id, answered: false };
        let request = json!({"id": id, "method": self.method, "params": self.params.0});
        link.send.send(request.to_string()).map_err(|_| link.stopped())?;
        loop {
            match tokio::time::timeout(self.timeout, events.recv()).await {
                Err(_) => {
                    // Not a word to anyone for as long as this one waited, and
                    // that the full wait: hung, not busy or starting.
                    if self.timeout >= default_timeout("") && link.heard.lock().elapsed() >= self.timeout {
                        self.client.retire(&link);
                    }
                    return Err(silent());
                }
                Ok(None) => return Err(link.stopped()),
                Ok(Some(Event::Progress(p))) => {
                    if let Some(report) = &mut self.progress {
                        report(p);
                    }
                }
                Ok(Some(Event::Done(result))) => {
                    sent.answered = true;
                    return result;
                }
            }
        }
    }
}
