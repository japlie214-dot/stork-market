//! A loopback HTTP client for the local API, running the model's frames while
//! it waits.
#![allow(dead_code)]

use std::{future::Future, time::Duration};

use rb_core::{Model, spawn::Spawner};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&self.body)))
    }
}

/// Sends `request` as written and reads until the server closes.
pub async fn raw(addr: &str, request: Vec<u8>) -> Answer {
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(&request).await.unwrap();
    let mut all = Vec::new();
    c.read_to_end(&mut all).await.unwrap();
    let at = all.windows(4).position(|w| w == b"\r\n\r\n").expect("no answer");
    let head = String::from_utf8_lossy(&all[..at]).to_lowercase();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("no status");
    Answer { status, head, body: all[at + 4..].to_vec() }
}

/// A request with `headers` (each ending in CRLF); `Host` is added unless given.
pub async fn send(addr: &str, method: &str, path: &str, headers: &str, body: &[u8]) -> Answer {
    let host = if headers.contains("Host:") { String::new() } else { format!("Host: {addr}\r\n") };
    let mut req = format!("{method} {path} HTTP/1.1\r\n{host}{headers}Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    req.extend_from_slice(body);
    raw(addr, req).await
}

pub const JSON: &str = "Content-Type: application/json\r\n";

pub async fn get(addr: &str, path: &str) -> Answer {
    send(addr, "GET", path, "", b"").await
}

pub async fn post(addr: &str, path: &str, body: &str) -> Answer {
    send(addr, "POST", path, JSON, body.as_bytes()).await
}

/// Runs `work`, the model's posted jobs meanwhile (the window's frames).
pub async fn drive<T>(model: &mut Model, work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            out = &mut work => return out,
            _ = tokio::time::sleep(Duration::from_millis(1)) => { model.drain(); }
        }
    }
}

/// Serves `model` on a free port; the address.
pub fn serve(model: &mut Model) -> String {
    model.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    model.start_local_api_on("127.0.0.1:0").unwrap();
    model.api.addr.clone()
}

/// MCP as a client speaks it.
pub struct Mcp {
    pub addr: String,
    pub key: String,
    pub id: i64,
}

impl Mcp {
    pub async fn post(&self, body: Value) -> Answer {
        let mut headers = format!("{JSON}Accept: application/json, text/event-stream\r\n");
        if !self.key.is_empty() {
            headers += &format!("Authorization: Bearer {}\r\n", self.key);
        }
        send(&self.addr, "POST", "/mcp", &headers, body.to_string().as_bytes()).await
    }

    /// Sends a request and returns its result, failing on an error.
    pub async fn call(&mut self, model: &mut Model, method: &str, params: Value) -> Value {
        self.id += 1;
        let a = drive(model, self.post(json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}))).await;
        let rep = a.json();
        assert!(a.status == 200 && rep["error"].is_null() && rep["id"] == self.id, "{method}: {} {rep}", a.status);
        rep["result"].clone()
    }

    /// A tool's structured result, whether it said it failed, and its text.
    pub async fn tool(&mut self, model: &mut Model, name: &str, args: Value) -> (Value, bool, String) {
        let res = self.call(model, "tools/call", json!({"name": name, "arguments": args})).await;
        let text = res["content"][0]["text"].as_str().unwrap().to_owned();
        (res["structuredContent"].clone(), res["isError"] == true, text)
    }
}
