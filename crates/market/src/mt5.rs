//! A MetaTrader 5 terminal, through the local mt5_bridge.py (mt5.go).
//!
//! Every market of a MetaTrader 5 terminal is read through mt5_bridge.py
//! (tools/mt5_bridge), a small server that runs on the same computer as the
//! terminal and answers on localhost: the terminal's symbols, their candles in
//! the terminal's own timeframes, and their live bars and quotes. A market is
//! named "MT5:EURUSD" for the terminal's "EURUSD", whatever suffix its broker
//! gives it ("EURUSD.a", "XAUUSDm", "#AAPL"). Bars and prices are the bid, as
//! MT5's charts show them; a market with no bid (an exchange's stock) is its
//! last price. Volume is MT5's tick volume.

use std::any::Any;

use anyhow::{anyhow, bail};
use async_trait::async_trait;
use rb_net::{Http, Request, WsMsg};
use serde::Deserialize;

use crate::{
    binance::{Symbol, Ticker},
    feed::*,
    instrument::Instrument,
    interval::grouping_of,
    market::{Bar, get, query},
    rest::status_error,
};

/// Reads every market of a MetaTrader 5 terminal through the bridge.
#[derive(Debug, Clone, Default)]
pub struct MT5 {
    pub http: Http,
    /// The bridge's address; "" is MT5_DEFAULT_BASE.
    pub base: String,
}

/// Where mt5_bridge.py listens unless told otherwise.
pub const MT5_DEFAULT_BASE: &str = "http://127.0.0.1:8765";
pub(crate) const MT5_PREFIX: &str = "MT5:";
/// The most candles one request takes.
const MT5_PAGE: usize = 5000;

pub fn is_mt5(id: &str) -> bool {
    id.starts_with(MT5_PREFIX)
}

pub fn mt5_name(code: &str) -> String {
    format!("{MT5_PREFIX}{code}")
}

fn mt5_code(id: &str) -> anyhow::Result<String> {
    match id.strip_prefix(MT5_PREFIX) {
        Some(code) if !code.is_empty() => Ok(code.to_owned()),
        _ => bail!("mt5: {} is not an MT5 market", rb_lang::go::quote(id)),
    }
}

/// The terminal's own timeframes, by OpenBar's bar size; the other sizes are
/// made of these.
const MT5_FRAMES: [(&str, &str); 22] = [
    ("1m", "M1"),
    ("2m", "M2"),
    ("3m", "M3"),
    ("4m", "M4"),
    ("5m", "M5"),
    ("6m", "M6"),
    ("10m", "M10"),
    ("12m", "M12"),
    ("15m", "M15"),
    ("20m", "M20"),
    ("30m", "M30"),
    ("1h", "H1"),
    ("2h", "H2"),
    ("3h", "H3"),
    ("4h", "H4"),
    ("6h", "H6"),
    ("8h", "H8"),
    ("12h", "H12"),
    ("1d", "D1"),
    ("1w", "W1"),
    ("1M", "MN1"),
    ("", ""),
];

/// The timeframes the other sizes are made of. Hours are made of single ones:
/// the terminal's 2 hours and up open by the broker's day, which is not UTC's.
const MT5_BASES: [&str; 15] = ["1m", "2m", "3m", "4m", "5m", "6m", "10m", "12m", "15m", "20m", "30m", "1h", "1d", "1w", "1M"];

fn mt5_frame(interval: &str) -> &'static str {
    MT5_FRAMES.iter().find(|(k, _)| *k == interval).map_or("", |(_, v)| v)
}

/// How bars of `interval` are made, `None` for one the terminal has. A broker's
/// day opens at its own midnight, hours from UTC's, and its week on a Sunday:
/// half a day on, a day and a half for a week, each is on the date it is of.
fn mt5_grouping(interval: &str) -> anyhow::Result<Option<crate::interval::Grouping>> {
    if !mt5_frame(interval).is_empty() {
        return Ok(None);
    }
    let (mut g, _) = grouping_of(interval, &MT5_BASES, chrono_tz::UTC)?;
    match g.iv.unit {
        'd' | 'M' => g.shift = 12 * 3_600_000,
        'w' => g.shift = 36 * 3_600_000,
        _ => {}
    }
    Ok(Some(g))
}

/// The bridge's error text, `{"error": "..."}`, in place of the whole response.
fn mt5_answer(err: anyhow::Error) -> anyhow::Error {
    let Some(se) = status_error(&err) else { return err };
    let Some((_, body)) = se.text.split_once(": ") else { return err };
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Answer {
        error: String,
    }
    match serde_json::from_str::<Answer>(body) {
        Ok(a) if !a.error.is_empty() => anyhow!("mt5: {}", a.error),
        _ => err,
    }
}

/// A candle as the bridge sends it: `t` is the open in Unix milliseconds, UTC.
#[derive(Deserialize, Default, Clone, Copy)]
#[serde(default)]
struct MT5Bar {
    t: i64,
    o: f64,
    h: f64,
    l: f64,
    c: f64,
    v: f64,
}

impl From<MT5Bar> for Bar {
    fn from(b: MT5Bar) -> Bar {
        Bar { t: b.t, o: b.o, h: b.h, l: b.l, c: b.c, v: b.v, buy: 0.0 }
    }
}

fn parse_mt5_candles(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Got {
        candles: Vec<MT5Bar>,
    }
    let got: Got = serde_json::from_slice(body).map_err(|e| anyhow!("mt5 candles: {e}"))?;
    let mut bars: Vec<Bar> = Vec::with_capacity(got.candles.len());
    for c in got.candles {
        if c.t <= 0 || bars.last().is_some_and(|b| b.t >= c.t) {
            continue;
        }
        bars.push(c.into());
    }
    Ok(bars)
}

/// A message of the quotes stream.
#[derive(Deserialize, Default)]
#[serde(default)]
struct MT5Quote {
    s: String,
    /// The bid, or the last price where there is no bid.
    p: f64,
    /// The day's open, 0 unknown.
    o: f64,
    error: String,
}

/// A symbol as the bridge lists it.
#[derive(Deserialize, Default)]
#[serde(default)]
struct MT5Info {
    name: String,
    description: String,
    /// Where the broker files it: "Forex\Majors\EURUSD".
    path: String,
    digits: i32,
    tick_size: f64,
    /// The currency its profit is in.
    quote: String,
}

impl MT5Info {
    fn tick(&self) -> f64 {
        if self.tick_size > 0.0 { self.tick_size } else { 10f64.powf(-f64::from(self.digits)) }
    }
}

impl MT5 {
    fn base(&self) -> &str {
        let base = if self.base.is_empty() { MT5_DEFAULT_BASE } else { &self.base };
        base.trim_end_matches('/')
    }

    fn offline(&self) -> anyhow::Error {
        anyhow!("{}", rb_lang::tf!("连不上 MT5 桥接程序（%s）：先打开 MT5 并登录，再运行 mt5_bridge.py", self.base()))
    }

    /// A GET of the bridge. An answer of the bridge's own (a bad symbol, the
    /// terminal not logged in) keeps what it said; no answer at all means the
    /// bridge is not running.
    async fn call(&self, path: &str, q: &[(&str, &str)]) -> anyhow::Result<Vec<u8>> {
        let mut u = format!("{}{path}", self.base());
        if !q.is_empty() {
            u.push('?');
            u.push_str(&query(q));
        }
        match get(&self.http, &u).await {
            Ok(body) => Ok(body),
            Err(e) if status_error(&e).is_some() => Err(mt5_answer(e)),
            Err(_) => Err(self.offline()),
        }
    }

    /// A WebSocket of the bridge at `path`.
    async fn socket(&self, path: &str, q: &[(&str, &str)]) -> anyhow::Result<rb_net::Ws> {
        let mut u = format!("{}{path}?{}", self.base(), query(q));
        if let Some(rest) = u.strip_prefix("https://") {
            u = format!("wss://{rest}");
        } else if let Some(rest) = u.strip_prefix("http://") {
            u = format!("ws://{rest}");
        }
        self.http.ws(Request::get(u)).await.map_err(|_| self.offline())
    }

    /// Reads the next message of `conn` as `T`, `None` once the bridge closed
    /// the socket normally.
    async fn read<T: serde::de::DeserializeOwned>(conn: &mut rb_net::Ws) -> anyhow::Result<Option<T>> {
        let msg = match conn.recv().await {
            Ok(m) => m,
            Err(rb_net::NetError::Closed) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let data = match &msg {
            WsMsg::Text(s) => s.as_bytes(),
            WsMsg::Binary(b) => b.as_slice(),
        };
        Ok(Some(serde_json::from_slice(data)?))
    }
}

/// Every symbol the terminal's server has, for the search: the ones in its
/// Market Watch and the rest. Its alias is the broker's own folder for it
/// ("Forex\Majors"), so a search for "crypto" or "indices" finds what the broker
/// files there. A terminal not logged in has none.
pub async fn mt5_list(m: &MT5) -> anyhow::Result<Vec<Instrument>> {
    let body = m.call("/symbols", &[]).await?;
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Got {
        symbols: Vec<MT5Info>,
    }
    let got: Got = serde_json::from_slice(&body).map_err(|e| anyhow!("mt5 symbols: {e}"))?;
    if got.symbols.is_empty() {
        bail!("{}", rb_lang::t("MT5 里没有品种：请先登录账户"));
    }
    Ok(got
        .symbols
        .into_iter()
        .filter(|s| !s.name.is_empty())
        .map(|s| Instrument {
            id: mt5_name(&s.name),
            code: s.name.clone(),
            name: s.description.clone(),
            alias: s.path.replace('\\', " "),
            venue: "MT5".into(),
            tick: s.tick(),
            ..Default::default()
        })
        .collect())
}

#[async_trait]
impl Feed for MT5 {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        if let Some(g) = mt5_grouping(interval)? {
            return g.klines(self, symbol, end, limit, MT5_PAGE).await;
        }
        let code = mt5_code(symbol)?;
        let count = limit.clamp(1, MT5_PAGE).to_string();
        let to = end.to_string();
        let mut q = vec![("symbol", code.as_str()), ("tf", mt5_frame(interval)), ("count", count.as_str())];
        if end > 0 {
            q.push(("to", to.as_str()));
        }
        let body = self.call("/candles", &q).await?;
        let mut bars = parse_mt5_candles(&body)?;
        if end > 0 {
            while bars.last().is_some_and(|b| b.t > end) {
                bars.pop();
            }
        }
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }

    /// Follows `symbol`'s bars of `interval`: the terminal's own bar forming and
    /// the one it just closed, so bars, volumes and time grid are the terminal's,
    /// not made again from ticks.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        if let Some(g) = mt5_grouping(interval)? {
            return g.stream(self, symbol, f).await;
        }
        let code = mt5_code(symbol)?;
        let mut conn = self.socket("/ws/bars", &[("symbol", &code), ("tf", mt5_frame(interval))]).await?;
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Msg {
            #[serde(flatten)]
            bar: MT5Bar,
            closed: bool,
            at: i64,
            error: String,
        }
        while let Some(msg) = Self::read::<Msg>(&mut conn).await? {
            if !msg.error.is_empty() {
                bail!("mt5: {}", msg.error);
            }
            if msg.bar.t <= 0 || msg.bar.c <= 0.0 || msg.bar.c.is_nan() {
                continue;
            }
            let at = if msg.at != 0 { msg.at } else { chrono::Utc::now().timestamp_millis() };
            f(msg.bar.into(), msg.closed, at);
        }
        Ok(())
    }

    /// The terminal's symbols with what they read as and the step of their
    /// prices.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let code = mt5_code(n)?;
            let body = self.call("/symbol", &[("name", &code)]).await?;
            let info: MT5Info = serde_json::from_slice(&body).map_err(|e| anyhow!("mt5 symbol: {e}"))?;
            out.push(Symbol { name: mt5_name(&code), base: code, quote: info.quote.clone(), tick: info.tick(), desc: info.description.clone() });
        }
        Ok(out)
    }

    /// Calls `f` with each market's price as the bridge sees it change.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let codes = symbols.iter().map(|s| mt5_code(s)).collect::<anyhow::Result<Vec<_>>>()?;
        if codes.is_empty() {
            return Ok(());
        }
        let joined = codes.join(",");
        let mut conn = self.socket("/ws/quotes", &[("symbols", &joined)]).await?;
        while let Some(q) = Self::read::<MT5Quote>(&mut conn).await? {
            if !q.error.is_empty() {
                bail!("mt5: {}", q.error);
            }
            if q.s.is_empty() || q.p <= 0.0 || q.p.is_nan() {
                continue;
            }
            f(Ticker { symbol: mt5_name(&q.s), open: q.o, last: q.p, ..Default::default() });
        }
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {



    use rb_net::{Response, Stub};
    use serde_json::json;

    use super::*;
    use crate::testutil::stub_ws;

    /// The bridge as mt5_bridge.py answers it; `asked` gets each request's URL.
    fn fake_bridge() -> (MT5, crate::testutil::Asked) {
        let rest = |r: &rb_net::Request| -> rb_net::Result<Response> {
            let u = url::Url::parse(&r.url).unwrap();
            let q: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
            let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
            Ok(match u.path() {
                "/candles" if get("symbol") == "NOPE" => Response::status(404, r#"{"error":"unknown symbol NOPE"}"#),
                "/candles" => Response::ok(
                    r#"{"candles":[
                        {"t":1000,"o":1,"h":2,"l":0.5,"c":1.5,"v":10},
                        {"t":2000,"o":1.5,"h":2.5,"l":1,"c":2,"v":20},
                        {"t":3000,"o":2,"h":3,"l":1.5,"c":2.5,"v":30}]}"#,
                ),
                "/symbols" => Response::ok(
                    r#"{"symbols":[
                        {"name":"EURUSD.a","description":"Euro vs US Dollar","path":"Forex\\Majors\\EURUSD.a","digits":5,"tick_size":0.00001,"quote":"USD"},
                        {"name":"US30","description":"Dow Jones","path":"Indices\\US30","digits":1,"tick_size":0},
                        {"name":"Volatility 75 Index","description":"","path":"Synthetics\\Volatility 75 Index","digits":2,"tick_size":0.01},
                        {"name":"","description":"x"}]}"#,
                ),
                "/symbol" => Response::ok(r#"{"name":"EURUSD.a","description":"Euro vs US Dollar","digits":5,"tick_size":0.00001,"quote":"USD"}"#),
                _ => Response::status(404, ""),
            })
        };
        let serve = |url: &str, peer: &rb_net::WsPeer| {
            let msgs: &[&str] = if url.contains("/ws/bars") {
                &[
                    r#"{"t":1000,"o":1,"h":2,"l":0.5,"c":1.5,"v":10,"closed":false,"at":1100}"#,
                    r#"{"t":1000,"o":1,"h":2,"l":0.5,"c":1.8,"v":11,"closed":true,"at":1200}"#,
                    r#"{"t":2000,"o":1.8,"h":1.8,"l":1.8,"c":1.8,"v":1,"closed":false,"at":1300}"#,
                ]
            } else {
                &[
                    r#"{"s":"EURUSD.a","p":1.1,"o":1.0,"t":5}"#,
                    r#"{"s":"US30","p":0,"o":0,"t":6}"#,
                    r#"{"s":"US30","p":40000.5,"o":39900,"t":7}"#,
                ]
            };
            for m in msgs {
                crate::testutil::serve_ws(peer, m);
            }
        };
        let (http, asked) = stub_ws(rest, serve);
        (MT5 { http, base: String::new() }, asked)
    }

    #[test]
    fn mt5_names() {
        assert!(is_mt5("MT5:EURUSD.a") && !is_mt5("EXNESS:EURUSD") && !is_mt5("BTCUSDT"), "is_mt5 mixes up markets");
        assert_eq!(mt5_name("#AAPL"), "MT5:#AAPL");
        for bad in ["EURUSD", "MT5:"] {
            assert!(mt5_code(bad).is_err(), "mt5_code({bad:?}) did not fail");
        }
        assert!(!crate::perp::is_perp("MT5:EURUSD.P"), "a broker's own .P is not a perpetual");
    }

    #[tokio::test]
    async fn mt5_klines() {
        let (m, asked) = fake_bridge();
        let bars = m.klines("MT5:EURUSD.a", "5m", 2500, 10).await.unwrap();
        // The bridge sent 1000, 2000 and 3000; one opening after end is dropped.
        assert!(bars.len() == 2 && bars[0].t == 1000 && bars[1].t == 2000 && bars[1].c == 2.0 && bars[1].v == 20.0, "bars = {bars:?}");
        let first = asked.lock()[0].clone();
        assert!(first.contains("symbol=EURUSD.a") && first.contains("tf=M5") && first.contains("to=2500") && first.contains("count=10"), "asked {asked:?}");
        let bars = m.klines("MT5:EURUSD.a", "1h", 0, 2).await.unwrap();
        assert!(bars.len() == 2 && bars[1].t == 3000, "newest: {bars:?}"); // the newest two
        let second = asked.lock()[1].clone();
        assert!(!second.contains("to=") && second.contains("tf=H1"), "a request for the newest sent {second:?}");
    }

    #[tokio::test]
    async fn mt5_klines_builds_what_the_terminal_lacks() {
        for (interval, tf) in [("10m", "M10"), ("8h", "H8"), ("7m", "M1"), ("45m", "M15")] {
            let (m, asked) = fake_bridge();
            m.klines("MT5:EURUSD.a", interval, 0, 1).await.unwrap();
            let first = asked.lock().first().cloned().unwrap_or_default();
            assert!(first.ends_with(&format!("tf={tf}")) || first.contains(&format!("tf={tf}&")), "{interval} asked {first}, want tf={tf}");
        }
    }

    #[tokio::test]
    async fn mt5_bridge_errors_keep_their_text() {
        let (m, _) = fake_bridge();
        let err = m.klines("MT5:NOPE", "5m", 0, 1).await.unwrap_err();
        assert!(err.to_string().contains("unknown symbol NOPE"), "err = {err}");
    }

    #[tokio::test]
    async fn mt5_offline_says_how_to_start_the_bridge() {
        let m = MT5 { http: Stub::offline(), base: "http://127.0.0.1:1".into() };
        let mut errs = Vec::new();
        errs.push(("klines", m.klines("MT5:EURUSD", "5m", 0, 1).await.err()));
        errs.push(("list", mt5_list(&m).await.err()));
        errs.push(("watch", m.watch(&["MT5:EURUSD".into()], &mut |_| {}).await.err()));
        errs.push(("stream", m.stream("MT5:EURUSD", "5m", &mut |_, _, _| {}).await.err()));
        for (name, err) in errs {
            let text = err.map(|e| e.to_string()).unwrap_or_default();
            assert!(text.contains("mt5_bridge.py"), "{name}: err = {text}");
        }
    }

    #[tokio::test]
    async fn mt5_stream() {
        let (m, asked) = fake_bridge();
        let mut seen: Vec<(Bar, bool, i64)> = Vec::new();
        m.stream("MT5:EURUSD.a", "5m", &mut |b, closed, at| seen.push((b, closed, at))).await.unwrap();
        assert!(seen.len() == 3 && !seen[0].1 && seen[1].1 && !seen[2].1, "seen = {seen:?}");
        assert!(seen[1].0.t == 1000 && seen[1].0.c == 1.8 && seen[2].0.t == 2000 && seen[1].2 == 1200, "seen = {seen:?}");
        let first = asked.lock()[0].clone();
        assert!(first.contains("symbol=EURUSD.a") && first.contains("tf=M5"), "asked {first}");
    }

    #[tokio::test]
    async fn mt5_watch() {
        let (m, asked) = fake_bridge();
        let mut ticks: Vec<Ticker> = Vec::new();
        m.watch(&["MT5:EURUSD.a".into(), "MT5:US30".into()], &mut |t| ticks.push(t)).await.unwrap();
        assert!(
            ticks.len() == 2 && ticks[0] == Ticker { symbol: "MT5:EURUSD.a".into(), open: 1.0, last: 1.1, ..Default::default() } && ticks[1].symbol == "MT5:US30" && ticks[1].last == 40000.5,
            "ticks = {ticks:?}"
        );
        assert!(asked.lock()[0].contains("symbols=EURUSD.a%2CUS30"), "asked {:?}", asked.lock());
    }

    #[tokio::test]
    async fn mt5_list_and_symbols() {
        let (m, _) = fake_bridge();
        let list = mt5_list(&m).await.unwrap();
        assert!(list.len() == 3 && list[2].id == "MT5:Volatility 75 Index", "list = {list:?}"); // Deriv's names have spaces
        let (eur, us30) = (&list[0], &list[1]);
        assert!(
            eur.id == "MT5:EURUSD.a" && eur.code == "EURUSD.a" && eur.name == "Euro vs US Dollar" && eur.venue == "MT5" && eur.tick == 0.00001 && eur.alias == "Forex Majors EURUSD.a",
            "eur = {eur:?}"
        );
        assert!(us30.tick == 0.1, "us30 tick = {}", us30.tick); // no tick size: a step of its digits
        let syms = m.symbols(&["MT5:EURUSD.a".into()]).await.unwrap();
        assert!(syms.len() == 1 && syms[0].name == "MT5:EURUSD.a" && syms[0].base == "EURUSD.a" && syms[0].quote == "USD" && syms[0].tick == 0.00001, "syms = {syms:?}");
    }

    /// A bridge answering every candles request with these opens, UTC.
    fn serve_mt5(opens: &[&str]) -> MT5 {
        let at = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap().and_utc().timestamp_millis();
        let bars: Vec<serde_json::Value> = opens.iter().enumerate().map(|(i, s)| json!({"t": at(s), "o": i + 1, "h": 99, "l": 1, "c": 1, "v": 1})).collect();
        let body = json!({"candles": bars}).to_string();
        MT5 { http: Stub::http(move |_| Ok(Response::ok(body.clone()))), base: String::new() }
    }

    /// A broker's day turns at 21:00 or 22:00 UTC the evening before, so its
    /// January opens in December and its week, stamped on Sunday, on Saturday.
    #[tokio::test]
    async fn mt5_long_bars_go_by_the_brokers_days() {
        let cases: [(&str, &[&str], &[(&str, f64)]); 3] = [
            (
                "3M",
                &["2025-12-31 22:00", "2026-01-31 22:00", "2026-02-28 22:00", "2026-03-31 21:00", "2026-04-30 21:00", "2026-05-31 21:00"],
                &[("2025-12-31 22:00", 3.0), ("2026-03-31 21:00", 3.0)],
            ),
            // The weeks of Monday 29 December and 5 January are a pair, as every other feed's are.
            ("2w", &["2025-12-27 22:00", "2026-01-03 22:00", "2026-01-10 22:00", "2026-01-17 22:00"], &[("2025-12-27 22:00", 2.0), ("2026-01-10 22:00", 2.0)]),
            ("2d", &["2026-01-04 22:00", "2026-01-05 22:00", "2026-01-06 22:00", "2026-01-07 22:00"], &[("2026-01-04 22:00", 2.0), ("2026-01-06 22:00", 2.0)]),
        ];
        for (interval, opens, want) in cases {
            let m = serve_mt5(opens);
            let bars = m.klines("MT5:EURUSD", interval, 0, 10).await.unwrap();
            let got: std::collections::HashMap<i64, f64> = bars.iter().map(|b| (b.t, b.v)).collect();
            let at = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap().and_utc().timestamp_millis();
            let ok = got.len() == want.len() && want.iter().all(|(s, n)| got.get(&at(s)) == Some(n));
            assert!(ok, "{interval}: bars {bars:?}, want {want:?}");
        }
    }

    /// Hours the terminal lacks are made of its 1-hour bars.
    #[tokio::test]
    async fn mt5_hours_are_made_of_hours() {
        let (m, asked) = fake_bridge();
        m.klines("MT5:EURUSD.a", "9h", 0, 1).await.unwrap();
        assert!(asked.lock()[0].contains("tf=H1"), "9h asked {:?}, want 1-hour bars", asked.lock());
    }

}
