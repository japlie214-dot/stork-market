//! A service made of a function, for tests of the client and of the screens.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::client::{Progress, Settings};
use crate::error::{Error, ErrorKind, Result};
use crate::transport::{Connect, Connection};

pub enum Reply {
    Result(Value),
    Error(Error),
    /// Progress, then the reply.
    After(Vec<Progress>, Box<Reply>),
    /// Never answers.
    Silent,
    /// The process stops.
    Exit,
}

#[derive(Default)]
pub struct Log {
    /// Each request as `(method, params)`.
    pub calls: Vec<(String, Value)>,
    pub cancelled: Vec<u64>,
    pub starts: usize,
    pub settings: Settings,
}

type Handler = dyn Fn(&str, &Value) -> Reply + Send + Sync;

#[derive(Clone)]
pub struct Fake {
    handler: Arc<Handler>,
    pub log: Arc<Mutex<Log>>,
}

impl Fake {
    pub fn new(handler: impl Fn(&str, &Value) -> Reply + Send + Sync + 'static) -> Self {
        Fake { handler: Arc::new(handler), log: Arc::default() }
    }

    /// Answers `hello`, `search_companies`, `financials` and `filing_document`
    /// with sample data in the service's shape; `no_data` for the rest.
    pub fn recorded() -> Self {
        Fake::new(|method, _| {
            let text = match method {
                "hello" => include_str!("../recorded/hello.json"),
                "search_companies" => include_str!("../recorded/search_companies.json"),
                "financials" => include_str!("../recorded/financials.json"),
                "filing_document" => include_str!("../recorded/filing_document.json"),
                _ => return Reply::Error(Error::new(ErrorKind::NoData, "nothing recorded")),
            };
            match serde_json::from_str(text) {
                Ok(value) => Reply::Result(value),
                Err(e) => Reply::Error(Error::new(ErrorKind::Parse, e.to_string())),
            }
        })
    }
}

fn wire(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::NotFound => "not_found",
        ErrorKind::NoData => "no_data",
        ErrorKind::RateLimited => "rate_limited",
        ErrorKind::Network => "network",
        ErrorKind::BadRequest => "bad_request",
        ErrorKind::Parse => "parse",
        ErrorKind::Identity => "identity",
        _ => "internal",
    }
}

impl Connect for Fake {
    fn connect(&self, settings: &Settings) -> Result<Connection> {
        let (send, mut requests) = mpsc::unbounded_channel::<String>();
        let (answers, receive) = mpsc::unbounded_channel();
        let fake = self.clone();
        {
            let mut log = fake.log.lock();
            log.starts += 1;
            log.settings = settings.clone();
        }
        tokio::spawn(async move {
            while let Some(line) = requests.recv().await {
                let request: Value = serde_json::from_str(&line).unwrap_or_default();
                let id = request["id"].clone();
                if request["cancel"] == json!(true) {
                    fake.log.lock().cancelled.extend(id.as_u64());
                    continue;
                }
                let method = request["method"].as_str().unwrap_or("").to_string();
                fake.log.lock().calls.push((method.clone(), request["params"].clone()));
                let mut reply = (fake.handler)(&method, &request["params"]);
                while let Reply::After(steps, next) = reply {
                    for p in steps {
                        let event = json!({"id": id, "event": "progress", "done": p.done, "total": p.total, "note": p.note});
                        let _ = answers.send(event.to_string());
                    }
                    reply = *next;
                }
                let answer = match reply {
                    Reply::Result(result) => json!({"id": id, "ok": true, "result": result}),
                    Reply::Error(e) => json!({"id": id, "ok": false, "error":
                        {"kind": wire(e.kind), "message": e.message, "retry_after": e.retry_after}}),
                    Reply::Silent | Reply::After(..) => continue,
                    Reply::Exit => break,
                };
                let _ = answers.send(answer.to_string());
            }
        });
        Ok(Connection { send, receive, log: Arc::new(Mutex::new(VecDeque::new())), guard: Box::new(()) })
    }
}
