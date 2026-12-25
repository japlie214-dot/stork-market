//! Reading an exchange's WebSocket (the stream loop of binance.go).

use std::{future::pending, time::Duration};

use rb_net::{Http, NetError, Request, WsMsg};
use serde_json::Value;
use tokio::time::{Instant, sleep_until};

/// How long a stream may say nothing before it counts as dead: a connection
/// whose network went away can otherwise wait on a read forever.
pub(crate) const SILENCE: Duration = Duration::from_secs(60);

/// How often [`subscribe`] pings: Bybit and MEXC close a connection that has
/// not pinged for 30 seconds to a minute.
pub(crate) const PING_EVERY: Duration = Duration::from_secs(15);

const READ_LIMIT: usize = 4 << 20;

/// Reads the WebSocket at `url`, handing each message to `f`, until the future
/// is dropped, the connection drops, it says nothing for a while or `f` fails.
/// It only returns with an error.
pub async fn stream_from<F>(http: &Http, url: &str, f: F) -> anyhow::Result<()>
where
    F: FnMut(&[u8]) -> anyhow::Result<()> + Send,
{
    subscribe(http, url, &[], None, f).await
}

/// [`stream_from`] for the exchanges whose streams are asked for on the
/// connection: it sends each of `subs`, as JSON, once the connection opens,
/// and `ping`, unless `None`, every 15 seconds. A string ping is sent as plain
/// text: Bitget answers a JSON ping with 30002 and closes the stream.
pub async fn subscribe<F>(http: &Http, url: &str, subs: &[Value], ping: Option<&Value>, mut f: F) -> anyhow::Result<()>
where
    F: FnMut(&[u8]) -> anyhow::Result<()> + Send,
{
    let mut ws = http.ws(Request::get(url)).await?;
    for s in subs {
        ws.send(WsMsg::Text(s.to_string())).await?;
    }
    let ping = ping.map(|p| match p {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    let mut next_ping = Instant::now() + PING_EVERY;
    let mut deadline = Instant::now() + SILENCE;
    loop {
        let tick = async {
            match ping {
                Some(_) => sleep_until(next_ping).await,
                None => pending().await,
            }
        };
        tokio::select! {
            msg = ws.recv() => {
                let msg = msg?;
                let data: &[u8] = match &msg {
                    WsMsg::Text(s) => s.as_bytes(),
                    WsMsg::Binary(b) => b,
                };
                if data.len() > READ_LIMIT {
                    return Err(NetError::Bad(format!("message over {READ_LIMIT} bytes")).into());
                }
                f(data)?;
                deadline = Instant::now() + SILENCE;
            }
            () = sleep_until(deadline) => return Err(NetError::Timeout.into()),
            () = tick => {
                next_ping = Instant::now() + PING_EVERY;
                if let Some(p) = &ping {
                    // A failed ping ends nothing by itself: the read says why.
                    let _ = ws.send(WsMsg::Text(p.clone())).await;
                }
            }
        }
    }
}
