//! The candle shape every quote and exchange API is turned into, and the one
//! way a request is sent (market.go).

use rb_net::{Http, Request};
use serde::{Deserialize, Deserializer, Serialize};

use crate::rest::{StatusError, note_throttle, resting, resting_error, retry_after};

/// One candle. `t` is the open time in Unix milliseconds. `buy` is the volume
/// of the trades taking an ask, where Binance tells it, else 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    #[serde(rename = "T")]
    pub t: i64,
    #[serde(rename = "O")]
    pub o: f64,
    #[serde(rename = "H")]
    pub h: f64,
    #[serde(rename = "L")]
    pub l: f64,
    #[serde(rename = "C")]
    pub c: f64,
    #[serde(rename = "V")]
    pub v: f64,
    #[serde(rename = "Buy")]
    pub buy: f64,
}

pub async fn get(http: &Http, url: &str) -> anyhow::Result<Vec<u8>> {
    send(http, Request::get(url)).await
}

/// Sends `req`, as a browser would unless it names its own user agent, and
/// reads the answer: a [`StatusError`] for one other than 200.
pub async fn send(http: &Http, mut req: Request) -> anyhow::Result<Vec<u8>> {
    let host = req_host(&req);
    if let Some(d) = resting(http, &host) {
        return Err(resting_error(&host, d).into());
    }
    // Yahoo answers 429 to curl's and Go's default user agents.
    if req.get_header("User-Agent").is_none_or(str::is_empty) {
        req = req.header("User-Agent", "Mozilla/5.0");
    }
    if req.url.contains(".eastmoney.com/") || req.url.contains("/api/qt/") {
        // As Eastmoney's own quote pages ask: it shuts out who asks otherwise
        // and too much.
        req = req.header("Referer", "https://quote.eastmoney.com/");
    }
    let res = http.send(req).await?;
    if res.status != 200 {
        let body: String = res.text().chars().take(300).collect();
        let err = StatusError {
            code: res.status,
            text: format!("{}: {body}", status_line(res.status)),
            retry_after: retry_after(res.header("Retry-After")),
        };
        note_throttle(http, &host, &err);
        return Err(err.into());
    }
    Ok(res.body)
}

/// The host of `req` with its port, if it names one: what Go's `URL.Host` is.
fn req_host(req: &Request) -> String {
    url::Url::parse(&req.url)
        .ok()
        .and_then(|u| {
            let h = u.host_str()?;
            Some(match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_owned(),
            })
        })
        .unwrap_or_default()
}

/// Go's `Response.Status`: "429 Too Many Requests".
pub(crate) fn status_line(code: u16) -> String {
    let text = match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        418 => "I'm a teapot",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    };
    format!("{code} {text}")
}

/// Reads a JSON `null` as the type's zero value, as Go's decoder leaves it.
/// Use with `#[serde(default, deserialize_with = "null_default")]`.
pub(crate) fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Go's `url.QueryEscape`.
pub(crate) fn query_escape(s: &str) -> String {
    escape(s, "", true)
}

/// Go's `url.PathEscape`, for one path segment.
pub(crate) fn path_escape(s: &str) -> String {
    escape(s, "$&+:=@", false)
}

fn escape(s: &str, keep: &str, plus: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.as_bytes().contains(&b) {
            out.push(b as char);
        } else if b == b' ' && plus {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Go's `url.Values.Encode`: the keys in order, both sides escaped. A key
/// given more than once keeps its values' order.
pub(crate) fn query(pairs: &[(&str, &str)]) -> String {
    let mut pairs = pairs.to_vec();
    pairs.sort_by_key(|p| p.0);
    let parts: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v))).collect();
    parts.join("&")
}
