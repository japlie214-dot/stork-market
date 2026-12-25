//! Binance's public market-data mirror, which needs no key and, unlike
//! api.binance.com, answers from mainland China without a proxy. It serves spot
//! markets only (binance.go). Its book, trades and icons are in book.rs,
//! trades.rs and icons.rs.

use std::any::Any;

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    exchange::BINANCE_SPOT_LENGTHS,
    feed::{BookStreamer, Crypto, Feed, OnBar, OnTicker, TradeFeed},
    interval::grouping_of,
    market::{Bar, get, null_default, query},
    ws::stream_from,
};

const BINANCE_REST: &str = "https://data-api.binance.vision";
const BINANCE_WS: &str = "wss://data-stream.binance.vision";

/// Reads spot markets. The hosts are "" for Binance's; tests set them.
#[derive(Debug, Clone, Default)]
pub struct Binance {
    pub http: Http,
    pub base: String,
    pub ws: String,
    /// The daily archives' host, as `base`.
    pub archive: String,
}

/// What names a market and rounds its prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Symbol {
    pub name: String,
    pub base: String,
    pub quote: String,
    pub tick: f64, // the smallest price step
    /// What it is, where the name does not say: "纳指 E-mini", "Apple Inc.".
    pub desc: String,
}

/// A market's last 24 hours.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Ticker {
    pub symbol: String,
    pub open: f64,
    pub last: f64,
    pub quote_volume: f64, // in the quote asset
}

impl Ticker {
    /// The move over the 24 hours, as a fraction.
    pub fn change(&self) -> f64 {
        if self.open == 0.0 { 0.0 } else { self.last / self.open - 1.0 }
    }
}

impl Binance {
    pub fn new(http: Http) -> Self {
        Self { http, ..Default::default() }
    }

    pub(crate) fn rest_url(&self) -> &str {
        if self.base.is_empty() { BINANCE_REST } else { &self.base }
    }

    pub(crate) fn ws_url(&self) -> &str {
        if self.ws.is_empty() { BINANCE_WS } else { &self.ws }
    }

    /// Binance's clock in Unix ms, for lining a bar-close countdown up with the
    /// exchange instead of this machine's clock.
    pub async fn server_time(&self) -> anyhow::Result<i64> {
        #[derive(Deserialize)]
        struct Time {
            #[serde(default, rename = "serverTime")]
            server_time: i64,
        }
        let body = get(&self.http, &format!("{}/api/v3/time", self.rest_url())).await.context("binance time")?;
        Ok(serde_json::from_slice::<Time>(&body)?.server_time)
    }
}

#[async_trait]
impl Feed for Binance {
    /// Up to `limit` (at most 1000) bars opening at or before `end`, oldest
    /// first. To page back, pass the first bar's `t - 1`.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &BINANCE_SPOT_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        let (limit, end_time) = (limit.to_string(), end.to_string());
        let mut q = vec![("symbol", symbol), ("interval", interval), ("limit", &limit)];
        if end > 0 {
            q.push(("endTime", &end_time));
        }
        let body = get(&self.http, &format!("{}/api/v3/klines?{}", self.rest_url(), query(&q))).await.context("binance klines")?;
        parse_klines(&body)
    }

    /// Calls `f` for every update of the current bar, about every 2 seconds,
    /// until the connection drops, which Binance does to every connection after
    /// 24 hours, so callers reconnect. The same `t` keeps arriving with new
    /// values until closed is true.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &BINANCE_SPOT_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let url = format!("{}/ws/{}@kline_{interval}", self.ws_url(), symbol.to_lowercase());
        stream_from(&self.http, &url, |data| {
            let (bar, closed, at) = parse_kline_event(data)?;
            f(bar, closed, at);
            Ok(())
        })
        .await
        .context("binance stream")
    }

    /// Looks markets up by name. One unknown name fails the whole lookup.
    /// (Every market at once is 6 MB; this is a few KB each.)
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let q = match names {
            [one] => query(&[("symbol", one)]),
            _ => query(&[("symbols", &serde_json::to_string(names)?)]),
        };
        let body = get(&self.http, &format!("{}/api/v3/exchangeInfo?{q}", self.rest_url())).await.context("binance symbols")?;
        parse_symbols(&body)
    }

    /// Calls `f` with a market's last 24 hours as it changes, about once a
    /// second each, until the connection drops.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let streams: Vec<String> = symbols.iter().map(|s| format!("{}@miniTicker", s.to_lowercase())).collect();
        let url = format!("{}/stream?streams={}", self.ws_url(), streams.join("/"));
        stream_from(&self.http, &url, |data| {
            f(parse_mini_ticker(data)?);
            Ok(())
        })
        .await
        .context("binance watch")
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn crypto(&self) -> Option<&dyn Crypto> {
        Some(self)
    }
    fn book_streamer(&self) -> Option<&dyn BookStreamer> {
        Some(self)
    }
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for Binance {
    /// Every market traded in the last two days, about 1 MB.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let url = format!("{}/api/v3/ticker/24hr?type=MINI", self.rest_url());
        let body = get(&self.http, &url).await.context("binance tickers")?;
        parse_tickers(&body, chrono::Utc::now().timestamp_millis() - 48 * 3_600_000)
    }
}

pub(crate) fn parse_symbols(body: &[u8]) -> anyhow::Result<Vec<Symbol>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Filter {
        #[serde(deserialize_with = "null_default")]
        filter_type: String,
        #[serde(deserialize_with = "null_default")]
        tick_size: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Market {
        symbol: String,
        base_asset: String,
        quote_asset: String,
        filters: Vec<Filter>,
    }
    #[derive(Deserialize)]
    struct Info {
        #[serde(default)]
        symbols: Vec<Market>,
    }
    let r: Info = serde_json::from_slice(body)?;
    Ok(r.symbols
        .into_iter()
        .map(|s| {
            let tick = s.filters.iter().filter(|f| f.filter_type == "PRICE_FILTER").next_back().and_then(|f| f.tick_size.parse().ok());
            Symbol { name: s.symbol, base: s.base_asset, quote: s.quote_asset, tick: tick.unwrap_or(0.0), desc: String::new() }
        })
        .collect())
}

// The list keeps delisted markets too, frozen at their last day: those closed
// before `since`, or without a trade, are dropped.
pub(crate) fn parse_tickers(body: &[u8], since: i64) -> anyhow::Result<Vec<Ticker>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Row {
        #[serde(deserialize_with = "null_default")]
        symbol: String,
        #[serde(deserialize_with = "null_default")]
        open_price: String,
        #[serde(deserialize_with = "null_default")]
        last_price: String,
        #[serde(deserialize_with = "null_default")]
        quote_volume: String,
        #[serde(deserialize_with = "null_default")]
        close_time: i64,
    }
    let rows: Vec<Row> = serde_json::from_slice(body)?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let t = ticker(&r.symbol, &r.open_price, &r.last_price, &r.quote_volume)?;
        if r.close_time >= since && t.quote_volume > 0.0 {
            out.push(t);
        }
    }
    Ok(out)
}

pub(crate) fn ticker(symbol: &str, open: &str, last: &str, quote_volume: &str) -> anyhow::Result<Ticker> {
    let num = |s: &str| s.parse::<f64>().with_context(|| format!("ticker {symbol}: parsing {}", rb_lang::go::quote(s)));
    Ok(Ticker { symbol: symbol.into(), open: num(open)?, last: num(last)?, quote_volume: num(quote_volume)? })
}

/// Each row is `[openTime, "open", "high", "low", "close", "volume",
/// closeTime, quoteVolume, trades, "takerBuyVolume", ...]`.
pub(crate) fn parse_klines(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    let rows: Option<Vec<Vec<Value>>> = serde_json::from_slice(body)?;
    rows.unwrap_or_default()
        .into_iter()
        .map(|row| {
            let at = row.first().and_then(Value::as_f64).context("kline open time")?;
            let t = at as i64;
            let num = |i: usize| -> anyhow::Result<f64> {
                let s = row.get(i).and_then(Value::as_str).with_context(|| format!("kline {t}: expected quoted price or volume"))?;
                s.parse().with_context(|| format!("kline {t}: parsing {}", rb_lang::go::quote(s)))
            };
            let buy = row.get(9).and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0.0);
            Ok(Bar { t, o: num(1)?, h: num(2)?, l: num(3)?, c: num(4)?, v: num(5)?, buy })
        })
        .collect()
}

pub(crate) fn unexpected(data: &[u8]) -> anyhow::Error {
    let text: String = String::from_utf8_lossy(data).chars().take(200).collect();
    anyhow::anyhow!("unexpected message {text}")
}

/// A kline event: the bar, whether it has closed, and Binance's event time.
pub(crate) fn parse_kline_event(data: &[u8]) -> anyhow::Result<(Bar, bool, i64)> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct K {
        t: i64,
        o: String,
        h: String,
        l: String,
        c: String,
        v: String,
        #[serde(rename = "V")]
        taker: String,
        #[serde(rename = "x")]
        done: bool,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Event {
        #[serde(rename = "e")]
        kind: String,
        #[serde(rename = "E")]
        at: i64,
        k: K,
    }
    let m: Event = serde_json::from_slice(data)?;
    if m.kind != "kline" {
        return Err(unexpected(data));
    }
    let k = m.k;
    let mut bar = ohlcv(k.t, [&k.o, &k.h, &k.l, &k.c, &k.v])?;
    bar.buy = k.taker.parse().unwrap_or(0.0);
    Ok((bar, k.done, m.at))
}

// A combined stream wraps each event as {"stream": ..., "data": event}.
pub(crate) fn parse_mini_ticker(data: &[u8]) -> anyhow::Result<Ticker> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Mini {
        #[serde(rename = "e")]
        kind: String,
        s: String,
        c: String,
        o: String,
        q: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Event {
        data: Mini,
    }
    let d = serde_json::from_slice::<Event>(data)?.data;
    if d.kind != "24hrMiniTicker" {
        return Err(unexpected(data));
    }
    ticker(&d.s, &d.o, &d.c, &d.q)
}

pub(crate) fn ohlcv(t: i64, s: [&str; 5]) -> anyhow::Result<Bar> {
    let num = |i: usize| s[i].parse::<f64>().with_context(|| format!("parsing {}", rb_lang::go::quote(s[i])));
    Ok(Bar { t, o: num(0)?, h: num(1)?, l: num(2)?, c: num(3)?, v: num(4)?, buy: 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{perp::Perp, testutil::answers};
    use rb_net::{Response, Stub};

    #[test]
    fn klines_parse() {
        let body = r#"[[1502928000000,"4261.48000000","4485.39000000","4200.74000000","4285.08000000","795.15037700",1503014399999,"3454770.05073206",3427,"616.24854100","2678216.40060401","0"]]"#;
        let want = Bar { t: 1502928000000, o: 4261.48, h: 4485.39, l: 4200.74, c: 4285.08, v: 795.150377, buy: 616.248541 };
        assert_eq!(parse_klines(body.as_bytes()).unwrap(), [want]);
        assert!(parse_klines(br#"[[1,"x","1","1","1","1"]]"#).is_err(), "a non-numeric price parsed");
    }

    // The example from Binance's docs: t/T, l/L, v/V and e/E differ only in case.
    #[test]
    fn kline_event_keeps_case_pairs_apart() {
        let data = br#"{"e":"kline","E":1672515782136,"s":"BNBBTC","k":{"t":1672515780000,"T":1672515839999,"s":"BNBBTC","i":"1m","f":100,"L":200,"o":"0.0010","c":"0.0020","h":"0.0025","l":"0.0015","v":"1000","n":100,"x":false,"q":"1.0000","V":"500","Q":"0.500","B":"123456"}}"#;
        let want = Bar { t: 1672515780000, o: 0.001, h: 0.0025, l: 0.0015, c: 0.002, v: 1000.0, buy: 500.0 };
        assert_eq!(parse_kline_event(data).unwrap(), (want, false, 1672515782136));
        assert!(parse_kline_event(br#"{"result":null,"id":1}"#).is_err(), "a non-kline message parsed");
    }

    // Binance's spot pairs have bars of a second, of which 15 seconds' are made
    // (#113); its perpetuals have none.
    #[tokio::test]
    async fn spot_seconds() {
        const START: i64 = 1_797_000_000_000; // on a minute
        let http = Stub::http(|r| {
            let u = url::Url::parse(&r.url).unwrap();
            let get = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned());
            if get("interval").as_deref() != Some("1s") {
                return Ok(Response::status(400, r#"{"code":-1120,"msg":"Invalid interval."}"#));
            }
            let limit: i64 = get("limit").unwrap().parse().unwrap();
            let end = get("endTime").map_or(START + 59_000, |e| e.parse::<i64>().unwrap() / 1000 * 1000);
            let rows: Vec<String> = (0..limit)
                .map(|i| {
                    let t = end - (limit - 1 - i) * 1000;
                    let p = (t - START) as f64 / 1000.0;
                    format!(r#"[{t},"{p}","{}","{}","{p}","1",{},"1",1,"0.5","0.5","0"]"#, p + 0.5, p - 0.5, t + 999)
                })
                .collect();
            Ok(Response::ok(format!("[{}]", rows.join(","))))
        });
        let bars = Binance::new(http.clone()).klines("BTCUSDT", "15s", 0, 3).await.unwrap();
        assert_eq!(bars.len(), 3, "{bars:?}");
        for (i, b) in bars.iter().enumerate() {
            let open = START + 15_000 * (i as i64 + 1);
            let first = (open - START) as f64 / 1000.0;
            assert_eq!((b.t, b.v, b.o, b.c), (open, 15.0, first, first + 14.0), "bar {i}");
        }
        assert!(Perp::new(http).klines("BTCUSDT", "15s", 0, 3).await.is_err(), "Binance's perpetuals made bars of seconds");
    }

    // A bar size of the user's own is made of the longest the exchange has that
    // divides it: Binance's 6 minutes of its 3, its 7 of its 1 from midnight
    // UTC, the day's last 7 minutes shorter (1440 is 205 of them and 5).
    #[tokio::test]
    async fn bars_of_your_own() {
        let day: i64 = 1_795_651_200_000; // midnight UTC
        assert_eq!(day % 86_400_000, 0, "not midnight");
        let rows: Vec<String> = (0..20) // 23:50 to 00:09
            .map(|i| {
                let at = day - 600_000 + i * 60_000;
                format!(r#"[{at},"1","2","0.5","1.5","1",{},"1"]"#, at + 59_999)
            })
            .collect();
        let (http, asked) = answers(&[("/klines", &format!("[{}]", rows.join(",")))]);
        let b = Binance::new(http);
        let bars = b.klines("BTCUSDT", "7m", 0, 1000).await.unwrap();
        let opens: Vec<i64> = bars.iter().map(|b| (b.t - day) / 60_000).collect();
        // 23:55 opens the day's last, 5 minutes long; 23:48's, its first two
        // minutes missing, is left out.
        assert!(asked.lock()[0].contains("interval=1m&"), "{:?}", asked.lock());
        assert_eq!(opens, [-5, 0, 7]);
        assert_eq!([bars[0].v, bars[1].v, bars[2].v], [5.0, 7.0, 3.0]);
        asked.lock().clear();
        b.klines("BTCUSDT", "6m", 0, 10).await.unwrap();
        assert!(asked.lock()[0].contains("interval=3m&"), "6m: {:?}", asked.lock());
        assert!(b.klines("BTCUSDT", "60m", 0, 10).await.is_err(), "60m taken: it is 1h");
    }

    // Days more than one are made of the days, from 1 January 1970 in UTC.
    #[tokio::test]
    async fn two_days_of_days() {
        const DAY: i64 = 86_400_000;
        let d0 = 20782 * DAY;
        let rows: Vec<String> = (0..4)
            .map(|i| format!(r#"[{},"{}","9","0.5","{}","1",{},"1"]"#, d0 + i * DAY, i + 1, i + 1, d0 + (i + 1) * DAY - 1))
            .collect();
        let (http, _) = answers(&[("/klines", &format!("[{}]", rows.join(",")))]);
        let bars = Binance::new(http).klines("BTCUSDT", "2d", 0, 10).await.unwrap();
        let bar = |t, o, c| Bar { t, o, h: 9.0, l: 0.5, c, v: 2.0, buy: 0.0 };
        assert_eq!(bars, [bar(d0, 1.0, 2.0), bar(d0 + 2 * DAY, 3.0, 4.0)]);
    }
}
