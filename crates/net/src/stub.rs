//! A network for tests: every request is answered by a closure, and every
//! WebSocket is a pair of channels. Nothing here opens a socket.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use parking_lot::Mutex;
use tokio::sync::mpsc;

use crate::{Http, NetError, Request, Response, Result, Streaming, Transport, Ws, WsConn, WsMsg};

type Answer = dyn Fn(&Request) -> Result<Response> + Send + Sync;
type Accept = dyn Fn(&Request) -> Result<Ws> + Send + Sync;

/// `Stub::http(|req| Ok(Response::ok("{}")))`. WebSockets are refused unless
/// `with_ws` says otherwise. `seen` are the requests made, in order.
pub struct Stub {
    answer: Box<Answer>,
    accept: Option<Box<Accept>>,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl Stub {
    pub fn new(answer: impl Fn(&Request) -> Result<Response> + Send + Sync + 'static) -> Self {
        Self { answer: Box::new(answer), accept: None, seen: Arc::default() }
    }
    pub fn with_ws(mut self, accept: impl Fn(&Request) -> Result<Ws> + Send + Sync + 'static) -> Self {
        self.accept = Some(Box::new(accept));
        self
    }
    pub fn seen(&self) -> Arc<Mutex<Vec<Request>>> {
        self.seen.clone()
    }
    pub fn http(answer: impl Fn(&Request) -> Result<Response> + Send + Sync + 'static) -> Http {
        Http::new(Self::new(answer))
    }
    /// Refuses everything, naming the address asked for.
    pub fn offline() -> Http {
        Self::http(|r| Err(NetError::Io(format!("no network in tests: {}", r.url))))
    }
}

#[async_trait]
impl Transport for Stub {
    async fn send(&self, req: Request) -> Result<Response> {
        self.seen.lock().push(req.clone());
        (self.answer)(&req)
    }
    async fn stream(&self, req: Request) -> Result<Streaming> {
        let mut head = self.send(req).await?;
        let body = std::mem::take(&mut head.body);
        Ok(Streaming { head, body: futures_util::stream::iter([Ok(body.into())]).boxed() })
    }
    async fn ws(&self, req: Request) -> Result<Ws> {
        self.seen.lock().push(req.clone());
        match &self.accept {
            Some(f) => f(&req),
            None => Err(NetError::Io(format!("no network in tests: {}", req.url))),
        }
    }
}

/// The server's end of a stubbed WebSocket. Dropping it closes the socket.
pub struct WsPeer {
    pub tx: mpsc::UnboundedSender<WsMsg>,
    pub rx: mpsc::UnboundedReceiver<WsMsg>,
}

struct MemWs {
    tx: mpsc::UnboundedSender<WsMsg>,
    rx: mpsc::UnboundedReceiver<WsMsg>,
}

pub fn ws_pair() -> (Ws, WsPeer) {
    let (a, b) = mpsc::unbounded_channel();
    let (c, d) = mpsc::unbounded_channel();
    (Box::new(MemWs { tx: a, rx: d }), WsPeer { tx: c, rx: b })
}

#[async_trait]
impl WsConn for MemWs {
    async fn send(&mut self, msg: WsMsg) -> Result<()> {
        self.tx.send(msg).map_err(|_| NetError::Closed)
    }
    async fn ping(&mut self) -> Result<()> {
        if self.tx.is_closed() { Err(NetError::Closed) } else { Ok(()) }
    }
    async fn recv(&mut self) -> Result<WsMsg> {
        self.rx.recv().await.ok_or(NetError::Closed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers_and_records() {
        let stub = Stub::new(|r| Ok(Response::ok(r.url.clone())));
        let seen = stub.seen();
        let http = Http::new(stub);
        assert_eq!(http.send(Request::get("https://x.test/a")).await.unwrap().text(), "https://x.test/a");
        assert_eq!(seen.lock().len(), 1);
        assert!(http.ws(Request::get("wss://x.test")).await.is_err());
    }

    #[tokio::test]
    async fn socket_talks_both_ways_then_closes() {
        let (mut ws, mut peer) = ws_pair();
        ws.send(WsMsg::Text("hi".into())).await.unwrap();
        assert_eq!(peer.rx.recv().await, Some(WsMsg::Text("hi".into())));
        peer.tx.send(WsMsg::Text("yo".into())).unwrap();
        assert_eq!(ws.recv().await.unwrap(), WsMsg::Text("yo".into()));
        drop(peer);
        assert!(matches!(ws.recv().await, Err(NetError::Closed)));
    }

    /// The real client against a socket server on this machine: its
    /// handshake is made by hand over reqwest's upgrade.
    #[tokio::test]
    async fn real_socket_on_loopback() {
        use futures_util::SinkExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let m = ws.next().await.unwrap().unwrap();
            ws.send(m).await.unwrap();
        });
        let mut ws = Http::default().ws(Request::get(format!("ws://{addr}/s"))).await.unwrap();
        ws.send(WsMsg::Text("echo".into())).await.unwrap();
        assert_eq!(ws.recv().await.unwrap(), WsMsg::Text("echo".into()));
    }
}
