//! Leaving a host alone once it has throttled this address (rest.go).

use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use rb_net::Http;

/// What a throttled request says, and every request to the same host while
/// OpenBar rests from it: asking again before the exchange lets this address
/// back in is what turns a throttle into a ban.
pub const ERR_THROTTLED: &str = "交易所说这台电脑请求太频繁，OpenBar 先停一会儿再问，免得 IP 被封";

/// An answer other than 200: its code, what it said, and how long it asked to
/// be left alone, if it did.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{text}")]
pub struct StatusError {
    pub code: u16,
    pub text: String,
    pub retry_after: Duration,
}

impl StatusError {
    /// Whether the server is turning requests away for their rate: Binance
    /// answers 429 to too many and 418 once it has banned the address, Bybit
    /// 403 "access too frequent" for its limit by address.
    pub fn throttled(&self) -> bool {
        self.code == 429 || self.code == 418 || self.code == 403 && self.text.contains("access too frequent")
    }

    /// How long a throttled host is left alone: as long as it asks, a minute
    /// at least, and the ten Bybit asks after its 403.
    fn rest_for(&self) -> Duration {
        let least = if self.code == 403 { 600 } else { 60 };
        self.retry_after.max(Duration::from_secs(least))
    }
}

/// Whether `err` is a throttle (Go's `errors.Is(err, ErrThrottled)`).
pub fn is_throttled(err: &anyhow::Error) -> bool {
    err.chain().any(|e| e.downcast_ref::<StatusError>().is_some_and(StatusError::throttled))
}

/// The [`StatusError`] in `err`'s chain.
pub fn status_error(err: &anyhow::Error) -> Option<&StatusError> {
    err.chain().find_map(|e| e.downcast_ref::<StatusError>())
}

type Rests = HashMap<(usize, String), (Instant, Http)>;

// When each host that throttled a client may be asked again through it. The
// app asks every exchange through one client, so its address rests as a whole.
// The client is kept so its address is not given to another.
static HOST_RESTS: LazyLock<Mutex<Rests>> = LazyLock::new(Default::default);

/// How long `host` is still left alone through `http`, if it is.
pub fn resting(http: &Http, host: &str) -> Option<Duration> {
    let rests = HOST_RESTS.lock();
    let (until, _) = rests.get(&(http.id(), host.to_owned()))?;
    let d = until.saturating_duration_since(Instant::now());
    (!d.is_zero()).then_some(d)
}

/// Leaves `host` alone through `http` after `err`, if it is a throttle, for as
/// long as it says, or longer if it already is.
pub fn note_throttle(http: &Http, host: &str, err: &StatusError) {
    if !err.throttled() {
        return;
    }
    let until = Instant::now() + err.rest_for();
    let mut rests = HOST_RESTS.lock();
    let e = rests.entry((http.id(), host.to_owned())).or_insert_with(|| (until, http.clone()));
    e.0 = e.0.max(until);
}

/// [`note_throttle`] for an error that may or may not be a [`StatusError`].
pub fn note_throttle_err(http: &Http, host: &str, err: &anyhow::Error) {
    if let Some(se) = status_error(err) {
        note_throttle(http, host, se);
    }
}

/// What a request to `host` gets while OpenBar rests from it.
pub fn resting_error(host: &str, d: Duration) -> StatusError {
    let secs = (d.as_millis() + 500) / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let text = if h > 0 {
        format!("{h}h{m}m{s}s")
    } else if m > 0 {
        format!("{m}m{s}s")
    } else {
        format!("{s}s")
    };
    StatusError { code: 429, text: format!("{host}: resting {text} after a throttle"), retry_after: d }
}

pub(crate) fn retry_after(header: Option<&str>) -> Duration {
    match header.and_then(|h| h.parse::<i64>().ok()) {
        Some(s) if s > 0 => Duration::from_secs(s as u64),
        _ => Duration::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::get;
    use rb_net::{Response, Stub};
    use std::sync::Arc;

    // A host that throttles this address is left alone, by every request
    // after it, for as long as it asks and a minute at least (#82); Bybit's
    // 403 counts; other failures do not.
    #[tokio::test]
    async fn throttled_host_rests() {
        let sent: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let count = sent.clone();
        let answer = move |r: &rb_net::Request| {
            let host = r.host();
            *count.lock().entry(host.clone()).or_default() += 1;
            Ok(match host.as_str() {
                "a.test" => {
                    let mut res = Response::status(429, "slow down");
                    res.headers.push(("Retry-After".into(), "90".into()));
                    res
                }
                "b.test" => Response::status(403, "access too frequent"),
                _ => Response::status(404, "no"),
            })
        };
        let h = Stub::http(answer.clone());
        for (host, rest) in [("a.test", 90), ("b.test", 600)] {
            for _ in 0..3 {
                let err = get(&h, &format!("https://{host}/x")).await.unwrap_err();
                assert!(is_throttled(&err), "{host}: {err:#}");
            }
            let d = resting(&h, host).unwrap();
            assert_eq!(sent.lock()[host], 1);
            assert!(d > Duration::from_secs(rest - 1) && d <= Duration::from_secs(rest), "{host}: {d:?}");
        }
        for _ in 0..2 {
            let err = get(&h, "https://c.test/x").await.unwrap_err();
            assert!(!is_throttled(&err), "a 404: {err:#}");
        }
        assert!(resting(&h, "c.test").is_none());
        assert_eq!(sent.lock()["c.test"], 2);
        // Another client, as another test's, asks as it likes.
        let other = Stub::http(answer);
        let err = get(&other, "https://a.test/x").await.unwrap_err();
        assert!(is_throttled(&err));
        assert_eq!(sent.lock()["a.test"], 2);
    }

    // Bybit's 10006 in a 200 body is bybit.rs's to test.
    #[test]
    fn resting_says_how_long() {
        assert_eq!(resting_error("x.test", Duration::from_millis(89_600)).text, "x.test: resting 1m30s after a throttle");
    }
}
