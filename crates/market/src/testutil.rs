//! Stubbed networks for this crate's tests.

use std::sync::Arc;

use parking_lot::Mutex;
use rb_net::{Http, Request, Response, Stub, WsMsg, WsPeer, ws_pair};

pub(crate) type Asked = Arc<Mutex<Vec<String>>>;

/// Answers each request with the body of the first key its URL holds (404 for
/// none), noting the URLs.
pub(crate) fn answers(bodies: &[(&str, &str)]) -> (Http, Asked) {
    let bodies: Vec<(String, String)> = bodies.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
    let asked = Asked::default();
    let log = asked.clone();
    let http = Stub::http(move |r| {
        log.lock().push(r.url.clone());
        Ok(match bodies.iter().find(|(k, _)| r.url.contains(k.as_str())) {
            Some((_, v)) => Response::ok(v.clone()),
            None => Response::status(404, ""),
        })
    });
    (http, asked)
}

/// Sends `text` to the client. A peer that `serve` drops closes the socket
/// once what was sent has been read.
pub(crate) fn serve_ws(peer: &WsPeer, text: &str) {
    let _ = peer.tx.send(WsMsg::Text(text.into()));
}

/// REST answered by `rest`, each WebSocket fed by `serve` with its URL and
/// then closed. The URLs of both are noted.
pub(crate) fn stub_ws(
    rest: impl Fn(&Request) -> rb_net::Result<Response> + Send + Sync + 'static,
    serve: impl Fn(&str, &WsPeer) + Send + Sync + 'static,
) -> (Http, Asked) {
    let asked = Asked::default();
    let (a, b) = (asked.clone(), asked.clone());
    let stub = Stub::new(move |r| {
        a.lock().push(r.url.clone());
        rest(r)
    })
    .with_ws(move |r| {
        b.lock().push(r.url.clone());
        let (ws, peer) = ws_pair();
        serve(&r.url, &peer);
        Ok(ws)
    });
    (Http::new(stub), asked)
}
