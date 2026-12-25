//! Exness's markets, with the user's API key (exness.go).
//!
//! Exness is read through its Trader API 1.0.2: the account's instruments, their
//! candles and their live ticks, named "EXNESS:XAUUSD" for the account's
//! "XAUUSD". The credentials are the Exness trading account's, kept with the
//! other exchange accounts; `api` is `None` while there is none. Bars and prices
//! are the bid, as the candles' default price type is.

use std::sync::Arc;

use anyhow::{anyhow, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_exness::Client;
use rb_net::WsMsg;
use serde::Deserialize;

use crate::{
    binance::{Symbol, Ticker},
    feed::*,
    instrument::Instrument,
    interval::{grouping_of, parse_interval},
    market::{Bar, path_escape, query},
};

/// Reads an Exness trading account's market data.
#[derive(Clone, Default)]
pub struct Exness {
    /// Go's `API *exness.Client`; `None` until the user's key is set.
    pub api: Option<Arc<Client>>,
}

pub(crate) const EXNESS_PREFIX: &str = "EXNESS:";
/// The most candles one request takes.
const EXNESS_PAGE: usize = 1000;

/// The candle timeframes the API has, by OpenBar's bar size; the other sizes
/// are made of these.
const EXNESS_FRAMES: [(&str, &str); 15] = [
    ("1s", "S1"),
    ("5s", "S5"),
    ("15s", "S15"),
    ("1m", "M1"),
    ("3m", "M3"),
    ("5m", "M5"),
    ("10m", "M10"),
    ("15m", "M15"),
    ("30m", "M30"),
    ("1h", "H1"),
    ("2h", "H2"),
    ("4h", "H4"),
    ("1d", "D1"),
    ("1w", "W1"),
    ("1M", "MN"),
];

const EXNESS_LENGTHS: [&str; 15] = ["1s", "5s", "15s", "1m", "3m", "5m", "10m", "15m", "30m", "1h", "2h", "4h", "1d", "1w", "1M"];

pub fn is_exness(id: &str) -> bool {
    id.starts_with(EXNESS_PREFIX)
}

/// OpenBar's name for the account's instrument code.
pub fn exness_name(code: &str) -> String {
    format!("{EXNESS_PREFIX}{code}")
}

fn exness_code(id: &str) -> anyhow::Result<String> {
    match id.strip_prefix(EXNESS_PREFIX) {
        Some(code) if !code.is_empty() && !code.contains(['/', '?', '#', '&', ' ']) => Ok(code.to_owned()),
        _ => bail!("exness: {} is not an Exness market", rb_lang::go::quote(id)),
    }
}

impl Exness {
    fn api(&self) -> anyhow::Result<&Client> {
        match &self.api {
            Some(api) if api.creds.ready() => Ok(api),
            _ => bail!("{}", rb_lang::t("还没有配置 Exness：请在「交易所 API」里添加 Exness 账户（Gateway 地址、账户 ID、API Key 和签名私钥）")),
        }
    }

    /// Opens the account's ticks socket and subscribes `codes`, then hands each
    /// instrument's bid and time to `f`, until the socket closes or fails.
    async fn ticks(&self, codes: &[String], f: &mut (dyn FnMut(&str, f64, i64) + Send)) -> anyhow::Result<()> {
        let api = self.api()?;
        let mut conn = api.dial(&api.account("/v1/server-events", "/ws/ticks")).await?;
        let sub = serde_json::json!({"id": "openbar-ticks", "subscribe": {"event": "ticks", "instruments": codes, "send-last-ticks-on-subscribe": true}});
        conn.send(WsMsg::Text(sub.to_string())).await?;
        loop {
            let msg = match conn.recv().await {
                Ok(m) => m,
                // The peer closed the socket normally: the stream is over.
                Err(rb_net::NetError::Closed) => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            let data = match &msg {
                WsMsg::Text(s) => s.as_bytes(),
                WsMsg::Binary(b) => b.as_slice(),
            };
            let t: ExnessTick = serde_json::from_slice(data)?;
            if t.code != 0 || !t.error_message.is_empty() {
                return Err(rb_exness::Error { status: 0, code: t.code, name: t.error_message, description: t.description }.into());
            }
            if t.instrument.is_empty() || t.bid <= 0.0 || t.bid.is_nan() {
                continue;
            }
            let at = DateTime::parse_from_rfc3339(&t.timestamp).map_or_else(|_| Utc::now().timestamp_millis(), |ts| ts.timestamp_millis());
            f(&t.instrument, t.bid, at);
        }
    }
}

/// A message of the ticks stream: a tick, or an error reply.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ExnessTick {
    instrument: String,
    bid: f64,
    timestamp: String,
    code: i64,
    error_message: String,
    description: String,
}

/// A candle's prices, of one side.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ExnessOhlc {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ExnessCandle {
    time: String,
    #[serde(flatten)]
    prices: ExnessOhlc,
    /// `price_type=both`.
    bid: Option<ExnessOhlc>,
    volume: f64,
}

fn parse_exness_candles(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Got {
        candles: Vec<ExnessCandle>,
    }
    let got: Got = serde_json::from_slice(body).map_err(|e| anyhow!("exness candles: {e}"))?;
    let mut bars: Vec<Bar> = Vec::with_capacity(got.candles.len());
    for c in got.candles {
        let t = DateTime::parse_from_rfc3339(&c.time).map_err(|e| anyhow!("exness candles: {e}"))?.timestamp_millis();
        let p = c.bid.unwrap_or(c.prices);
        if bars.last().is_some_and(|b| b.t >= t) {
            continue;
        }
        bars.push(Bar { t, o: p.open, h: p.high, l: p.low, c: p.close, v: c.volume, buy: 0.0 });
    }
    Ok(bars)
}

/// The account's instruments the search lists: tradable ones only.
pub async fn exness_list(e: &Exness) -> anyhow::Result<Vec<Instrument>> {
    let api = e.api()?;
    let body = api.request("GET", &api.account("/v1/configuration", "/instruments?tradable_only=true"), None, "").await?;
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Got {
        instruments: Vec<String>,
    }
    let got: Got = serde_json::from_slice(&body).map_err(|e| anyhow!("exness instruments: {e}"))?;
    Ok(got
        .instruments
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(|n| Instrument { id: exness_name(&n), code: n, venue: "Exness".into(), ..Default::default() })
        .collect())
}

#[async_trait]
impl Feed for Exness {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, ok) = grouping_of(interval, &EXNESS_LENGTHS, chrono_tz::UTC)?;
        if ok {
            return g.klines(self, symbol, end, limit, EXNESS_PAGE).await;
        }
        let api = self.api()?;
        let code = exness_code(symbol)?;
        let from = if end > 0 { DateTime::<Utc>::from_timestamp_millis(end).unwrap_or_default() } else { Utc::now() };
        let frame = EXNESS_FRAMES.iter().find(|(k, _)| *k == interval).map_or("", |(_, v)| v);
        let count = -(limit.clamp(1, EXNESS_PAGE) as i64);
        let from = from.format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
        let q = query(&[("instrument", &code), ("timeframe", frame), ("from", &from), ("count", &count.to_string())]);
        let body = api.request("GET", &format!("{}?{q}", api.account("/v1/market-data", "/candles")), None, "").await?;
        let mut bars = parse_exness_candles(&body)?;
        if end > 0 {
            while bars.last().is_some_and(|b| b.t > end) {
                bars.pop();
            }
        }
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }

    /// Follows `symbol`'s bars of `interval` as its ticks come: the bar forming
    /// grows with each bid, and closes as a tick opens the next.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, ok) = grouping_of(interval, &EXNESS_LENGTHS, chrono_tz::UTC)?;
        if ok {
            return g.stream(self, symbol, f).await;
        }
        let code = exness_code(symbol)?;
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("exness: no {interval} bars"))?;
        let seed = self.klines(symbol, interval, 0, 1).await?;
        let mut open = !seed.is_empty();
        let mut cur = seed.last().copied().unwrap_or_default();
        self.ticks(&[code], &mut |_: &str, bid: f64, at: i64| {
            let k = iv.bucket(at, chrono_tz::UTC, false);
            if open && k < cur.t {
                return; // older than the bar forming
            }
            if !open || k > cur.t {
                if open {
                    f(cur, true, at);
                }
                cur = Bar { t: k, o: bid, h: bid, l: bid, c: bid, ..Default::default() };
                open = true;
            } else {
                cur.h = rb_lang::go::max(cur.h, bid);
                cur.l = rb_lang::go::min(cur.l, bid);
                cur.c = bid;
            }
            cur.v += 1.0;
            f(cur, false, at);
        })
        .await
    }

    /// The account's instruments' step of prices, from each one's trading
    /// conditions.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let api = self.api()?;
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let code = exness_code(n)?;
            let path = api.account("/v1/configuration", &format!("/instruments/{}/conditions", path_escape(&code)));
            let body = api.request("GET", &path, None, "").await?;
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Conditions {
                description: String,
                quote_currency: String,
                point_digits: Option<i64>,
            }
            let c: Conditions = serde_json::from_slice(&body).map_err(|e| anyhow!("exness conditions: {e}"))?;
            out.push(Symbol {
                name: exness_name(&code),
                base: code,
                quote: c.quote_currency,
                desc: c.description,
                tick: c.point_digits.map_or(0.0, |d| 10f64.powf(-(d as f64))),
            });
        }
        Ok(out)
    }

    /// Calls `f` with each market's bid as the ticks stream brings it.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let codes = symbols.iter().map(|s| exness_code(s)).collect::<anyhow::Result<Vec<_>>>()?;
        self.ticks(&codes, &mut |code: &str, bid: f64, _: i64| f(Ticker { symbol: exness_name(code), last: bid, ..Default::default() })).await
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use rb_exness::exnesstest::{self, Server};
    use rb_net::WsMsg;
    use serde_json::{Value, json};

    use super::*;

    fn qv(q: &[(String, String)], k: &str) -> String {
        q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    fn feed() -> (Server, Exness) {
        let srv = Server::new();
        let api = Client::new(srv.http(), srv.creds());
        (srv, Exness { api: Some(Arc::new(api)) })
    }

    /// Answers `count` candles of the timeframe asked, a minute apart for M1 and
    /// five seconds for S5, the newest opening before `from`, and notes each
    /// request's query.
    fn candles(asked: Arc<Mutex<Vec<Vec<(String, String)>>>>) -> impl Fn(&rb_net::Request) -> rb_net::Response + Send + Sync + 'static {
        move |r| {
            let q: Vec<(String, String)> = url::Url::parse(&r.url).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
            let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
            asked.lock().push(q.clone());
            let from = DateTime::parse_from_rfc3339(&get("from")).unwrap().timestamp();
            let step: i64 = match get("timeframe").as_str() {
                "S5" => 5,
                "M1" => 60,
                "H1" => 3600,
                "H2" => 7200,
                _ => 0,
            };
            let last = from - from.rem_euclid(step);
            let n: i64 = get("count").parse().unwrap_or(0);
            let out: Vec<Value> = (0..-n)
                .rev()
                .map(|i| {
                    let at = last - i * step;
                    let p = (at % 1000) as f64;
                    let time = DateTime::<Utc>::from_timestamp(at, 0).unwrap().format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
                    json!({"time": time, "open": p, "high": p + 2.0, "low": p - 1.0, "close": p + 1.0, "volume": 3})
                })
                .collect();
            exnesstest::json(200, json!({"candles": out}))(r)
        }
    }

    /// Klines ask the account's candles by the API's timeframe names, seconds
    /// among them, page back from where the older page ends, and make the bar
    /// sizes the API has not from those it has.
    #[tokio::test]
    async fn exness_klines() {
        let (srv, feed) = feed();
        let asked = Arc::new(Mutex::new(Vec::new()));
        srv.route("GET /v1/market-data/accounts/123456/candles", candles(asked.clone()));
        let bars = feed.klines("EXNESS:XAUUSD", "5s", 0, 50).await.unwrap();
        assert!(bars.len() == 50 && bars[1].t - bars[0].t == 5000, "5s: {} bars", bars.len());
        let first = asked.lock()[0].clone();
        assert!(qv(&first, "instrument") == "XAUUSD" && qv(&first, "timeframe") == "S5" && qv(&first, "count") == "-50", "asked {first:?}");

        let end = bars[0].t - 1;
        let older = feed.klines("EXNESS:XAUUSD", "5s", end, 20).await.unwrap();
        assert!(older.len() == 20 && older[older.len() - 1].t <= end, "older page: {} bars", older.len());
        let want = DateTime::<Utc>::from_timestamp_millis(end).unwrap().format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
        assert_eq!(qv(&asked.lock()[1], "from"), want);

        let six = feed.klines("EXNESS:XAUUSD", "6h", 0, 3).await.unwrap();
        assert!(six.len() == 3 && six[1].t - six[0].t == 6 * 3_600_000, "6h: {six:?}");
        let tf = qv(&asked.lock().last().unwrap().clone(), "timeframe");
        assert_eq!(tf, "H2", "6h made of {tf}");
    }

    /// The ticks stream subscribes the instruments with a signed handshake; each
    /// bid grows the bar forming and a tick past it closes it. Watch hands the
    /// bids on as quotes.
    #[tokio::test]
    async fn exness_ticks() {
        let (srv, feed) = feed();
        srv.route("GET /v1/market-data/accounts/123456/candles", candles(Arc::new(Mutex::new(Vec::new()))));
        let base = DateTime::<Utc>::from_timestamp(Utc::now().timestamp() / 60 * 60 + 60, 0).unwrap();
        let subscribed: Arc<Mutex<Vec<Value>>> = Arc::default();
        let seen = subscribed.clone();
        srv.ticks(move |peer, sub| {
            let seen = seen.clone();
            async move {
                let instruments = sub["subscribe"]["instruments"].as_array().cloned().unwrap_or_default();
                *seen.lock() = instruments;
                for (i, bid) in [2000.0, 2003.0, 1998.0, 2001.0].into_iter().enumerate() {
                    // The last one opens the next minute.
                    let at = base + chrono::TimeDelta::seconds(20 * i as i64);
                    let tick = json!({"instrument": "XAUUSD", "bid": bid, "ask": bid + 0.2, "timestamp": at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)});
                    let _ = peer.tx.send(WsMsg::Text(tick.to_string()));
                }
            }
        });
        let mut got: Vec<(Bar, bool)> = Vec::new();
        feed.stream("EXNESS:XAUUSD", "1m", &mut |b, closed, _| got.push((b, closed))).await.unwrap();
        assert_eq!(*subscribed.lock(), vec![json!("XAUUSD")]);
        let closed: Vec<Bar> = got.iter().filter(|(_, c)| *c).map(|(b, _)| *b).collect();
        let first = closed[closed.len() - 1];
        assert!(first.t == base.timestamp_millis() && first.o == 2000.0 && first.h == 2003.0 && first.l == 1998.0 && first.c == 1998.0, "closed bar {first:?}");
        let (last, last_closed) = got[got.len() - 1];
        assert!(last.t == (base + chrono::TimeDelta::minutes(1)).timestamp_millis() && last.c == 2001.0 && !last_closed, "forming bar {last:?}");

        let mut quotes: Vec<Ticker> = Vec::new();
        feed.watch(&["EXNESS:XAUUSD".into()], &mut |t| quotes.push(t)).await.unwrap();
        assert!(quotes.len() == 4 && quotes[3] == Ticker { symbol: "EXNESS:XAUUSD".into(), last: 2001.0, ..Default::default() }, "quotes {quotes:?}");
    }

    /// The search's list is the account's tradable instruments; Symbols reads an
    /// instrument's price step from its conditions. With no account, every call
    /// says how to set one up.
    #[tokio::test]
    async fn exness_instruments() {
        let (srv, feed) = feed();
        srv.route("GET /v1/configuration/accounts/123456/instruments", |r| {
            assert_eq!(exnesstest::query(r, "tradable_only").as_deref(), Some("true"));
            exnesstest::json(200, json!({"instruments": ["XAUUSD", "EURUSD", "BTCUSD"]}))(r)
        });
        srv.route(
            "GET /v1/configuration/accounts/123456/instruments/XAUUSD/conditions",
            exnesstest::json(200, json!({"instrument": "XAUUSD", "description": "Gold vs US Dollar", "base_currency": "XAU", "quote_currency": "USD", "point_digits": 3})),
        );
        let list = exness_list(&feed).await.unwrap();
        assert!(list.len() == 3 && list[0].id == "EXNESS:XAUUSD" && list[2].code == "BTCUSD", "list {list:?}");
        let syms = feed.symbols(&["EXNESS:XAUUSD".into()]).await.unwrap();
        let want = Symbol { name: "EXNESS:XAUUSD".into(), base: "XAUUSD".into(), quote: "USD".into(), tick: 0.001, desc: "Gold vs US Dollar".into() };
        assert!(syms.len() == 1 && syms[0] == want, "symbols {syms:?}");
        assert!(Exness::default().klines("EXNESS:XAUUSD", "1h", 0, 10).await.is_err(), "an Exness market loaded with no account");
    }
}
