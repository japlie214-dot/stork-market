//! Requests to the service and their answers, one per method and parameters.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rb_edgar::{Client, Error, Params, Progress, Response};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

#[derive(Clone, Debug)]
pub(crate) struct Query {
    pub method: &'static str,
    pub params: Params,
}

impl Query {
    pub fn new(method: &'static str) -> Query {
        Query { method, params: Params::new() }
    }

    /// An empty text parameter is left out.
    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Query {
        let value = value.into();
        if !value.is_null() && value.as_str() != Some("") {
            self.params = self.params.set(name, value);
        }
        self
    }

    /// Only filings of this stretch of time.
    pub fn within(self, span: rb_ui::kit::Span) -> Query {
        let day = |d: Option<chrono::NaiveDate>| d.map(|d| d.to_string()).unwrap_or_default();
        self.with("start_date", day(span.from)).with("end_date", day(span.to))
    }

    fn key(&self) -> String {
        format!("{} {}", self.method, Value::Object(self.params.0.clone()))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Slot {
    Loading(Option<Progress>),
    Ready(Arc<Response>),
    /// The error and when it came, for the wait SEC asks.
    Failed(Error, Instant),
}

struct Entry {
    slot: Arc<Mutex<Slot>>,
    task: AbortHandle,
}

impl Drop for Entry {
    // Dropping the request's future tells the service to stop.
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn lock(slot: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct Loader {
    pub client: Client,
    handle: Handle,
    wake: Arc<dyn Fn() + Send + Sync>,
    entries: HashMap<String, Entry>,
}

impl Loader {
    pub fn new(client: Client, handle: Handle, wake: Arc<dyn Fn() + Send + Sync>) -> Loader {
        Loader { client, handle, wake, entries: HashMap::new() }
    }

    /// The answer so far; the first asking sends the request.
    pub fn get(&mut self, query: &Query) -> Slot {
        let key = query.key();
        if let Some(entry) = self.entries.get(&key) {
            return lock(&entry.slot).clone();
        }
        self.send(key, query, false);
        Slot::Loading(None)
    }

    /// What is already known, without asking.
    pub fn peek(&self, query: &Query) -> Option<Slot> {
        self.entries.get(&query.key()).map(|e| lock(&e.slot).clone())
    }

    /// Asks again; `refresh` also skips the service's cache.
    pub fn retry(&mut self, query: &Query, refresh: bool) {
        self.send(query.key(), query, refresh);
    }

    fn send(&mut self, key: String, query: &Query, refresh: bool) {
        let slot = Arc::new(Mutex::new(Slot::Loading(None)));
        let (progress_slot, progress_wake) = (slot.clone(), self.wake.clone());
        let mut request = self.client.call(query.method, query.params.clone()).on_progress(move |p| {
            *lock(&progress_slot) = Slot::Loading(Some(p));
            progress_wake();
        });
        if refresh {
            request = request.refresh();
        }
        let (done, wake) = (slot.clone(), self.wake.clone());
        let task = self.handle.spawn(async move {
            let answer = match request.send().await {
                Ok(response) => Slot::Ready(Arc::new(response)),
                Err(error) => Slot::Failed(error, Instant::now()),
            };
            *lock(&done) = answer;
            wake();
        });
        self.entries.insert(key, Entry { slot, task: task.abort_handle() });
    }

    pub fn busy(&self) -> bool {
        self.entries.values().any(|e| matches!(*lock(&e.slot), Slot::Loading(_)))
    }

    /// Forgets every answer and cancels what is still running.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
