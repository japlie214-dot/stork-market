use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{self, Message, handshake::client::generate_key, handshake::derive_accept_key, protocol::Role},
};

use crate::{NetError, Request, Response, Result, Streaming, Transport, Ws, WsConn, WsMsg};

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Real {
    http: reqwest::Client,
    /// For `Request::no_redirect`.
    direct: reqwest::Client,
    /// HTTP/1.1 only: a WebSocket starts as an Upgrade, made through reqwest
    /// so that it takes the system's proxy as every other request does.
    ws: reqwest::Client,
}

impl Real {
    fn client(&self, req: &Request) -> &reqwest::Client {
        if req.no_redirect { &self.direct } else { &self.http }
    }

    pub fn new() -> Self {
        let base = || reqwest::Client::builder().connect_timeout(Duration::from_secs(15));
        Self {
            http: base().build().expect("HTTP client"),
            direct: base().redirect(reqwest::redirect::Policy::none()).build().expect("HTTP client"),
            ws: base().http1_only().build().expect("WebSocket client"),
        }
    }
}

fn err(e: reqwest::Error) -> NetError {
    if e.is_timeout() {
        return NetError::Timeout;
    }
    // reqwest keeps the reason in the sources; the first line alone says
    // only "error sending request".
    let mut text = e.without_url().to_string();
    text.truncate(300);
    NetError::Io(text)
}

fn build(c: &reqwest::Client, req: &Request) -> Result<reqwest::RequestBuilder> {
    let method = reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| NetError::Bad(e.to_string()))?;
    let mut b = c.request(method, &req.url);
    for (n, v) in &req.headers {
        b = b.header(n, v);
    }
    if !req.body.is_empty() {
        b = b.body(req.body.clone());
    }
    Ok(b)
}

fn head(res: &reqwest::Response) -> Response {
    Response {
        status: res.status().as_u16(),
        headers: res
            .headers()
            .iter()
            .map(|(n, v)| (n.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        body: Vec::new(),
    }
}

#[async_trait]
impl Transport for Real {
    async fn send(&self, req: Request) -> Result<Response> {
        let res = build(self.client(&req), &req)?.timeout(req.timeout.unwrap_or(TIMEOUT)).send().await.map_err(err)?;
        let mut out = head(&res);
        out.body = res.bytes().await.map_err(err)?.to_vec();
        Ok(out)
    }

    async fn stream(&self, req: Request) -> Result<Streaming> {
        let sent = build(self.client(&req), &req)?.send();
        let res = tokio::time::timeout(req.timeout.unwrap_or(TIMEOUT), sent)
            .await
            .map_err(|_| NetError::Timeout)?
            .map_err(err)?;
        Ok(Streaming { head: head(&res), body: res.bytes_stream().map(|r| r.map_err(err)).boxed() })
    }

    async fn ws(&self, mut req: Request) -> Result<Ws> {
        req.url = match req.url.split_once("://") {
            Some(("wss", rest)) => format!("https://{rest}"),
            Some(("ws", rest)) => format!("http://{rest}"),
            _ => return Err(NetError::Bad(format!("not a WebSocket address: {}", req.url))),
        };
        req.method = "GET".into();
        req.body.clear();
        let key = generate_key();
        let wait = req.timeout.unwrap_or(TIMEOUT);
        let sent = build(&self.ws, &req)?
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", &key)
            .send();
        let res = tokio::time::timeout(wait, sent).await.map_err(|_| NetError::Timeout)?.map_err(err)?;
        if res.status().as_u16() != 101 {
            let status = res.status();
            let body: String = res.text().await.unwrap_or_default().chars().take(300).collect();
            return Err(NetError::Bad(format!("WebSocket refused: {status}: {body}")));
        }
        let accept = res.headers().get("Sec-WebSocket-Accept").and_then(|v| v.to_str().ok());
        if accept != Some(derive_accept_key(key.as_bytes()).as_str()) {
            return Err(NetError::Bad("WebSocket refused: wrong accept key".into()));
        }
        let io = res.upgrade().await.map_err(err)?;
        Ok(Box::new(RealWs(WebSocketStream::from_raw_socket(io, Role::Client, None).await)))
    }
}

struct RealWs(WebSocketStream<reqwest::Upgraded>);

fn ws_err(e: tungstenite::Error) -> NetError {
    match e {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => NetError::Closed,
        e => NetError::Io(e.to_string()),
    }
}

#[async_trait]
impl WsConn for RealWs {
    async fn send(&mut self, msg: WsMsg) -> Result<()> {
        let m = match msg {
            WsMsg::Text(s) => Message::text(s),
            WsMsg::Binary(b) => Message::binary(b),
        };
        self.0.send(m).await.map_err(ws_err)
    }
    async fn ping(&mut self) -> Result<()> {
        self.0.send(Message::Ping(Default::default())).await.map_err(ws_err)
    }
    async fn recv(&mut self) -> Result<WsMsg> {
        loop {
            match self.0.next().await {
                None | Some(Ok(Message::Close(_))) => return Err(NetError::Closed),
                Some(Err(e)) => return Err(ws_err(e)),
                Some(Ok(Message::Text(t))) => return Ok(WsMsg::Text(t.to_string())),
                Some(Ok(Message::Binary(b))) => return Ok(WsMsg::Binary(b.to_vec())),
                Some(Ok(_)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    /// A server on this computer that sends everybody on to /next.
    fn server() -> (String, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                let answer = if line.contains("/next") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                } else {
                    "HTTP/1.1 307 Moved\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = tx.send(line);
                let _ = c.write_all(answer.as_bytes());
            }
        });
        (at, rx)
    }

    #[tokio::test]
    async fn a_signed_order_is_never_sent_on_to_another_address() {
        let (at, seen) = server();
        let mut order = Request::post(format!("{at}/order"), "{}").header("X-KEY", "k");
        order.no_redirect = true;
        assert_eq!(Real::new().send(order).await.unwrap().status, 307);
        assert_eq!(seen.try_iter().count(), 1);
        let page = Real::new().send(Request::get(format!("{at}/page"))).await.unwrap();
        assert_eq!((page.status, seen.try_iter().count()), (200, 2));
    }
}
