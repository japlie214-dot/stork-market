//! Bitstamp's spot pairs or perpetuals (bitstamp.go).
//!
//! Bitstamp has traded bitcoin since 2011, its bars going back to its first
//! day, 18 August 2011 (#127). Its REST API pages bars back by their end, a
//! thousand at a time; it has no stream of bars, so the newest are asked for
//! every two seconds.

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    time::Duration,
};

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::Deserialize;

use crate::{
    binance::{Symbol, Ticker, ohlcv, ticker},
    exchange::code,
    feed::*,
    interval::{Grouping, grouping_of, parse_interval},
    market::{Bar, get, null_default, query},
};

pub const BITSTAMP_PREFIX: &str = "BITSTAMP:";
const BITSTAMP_REST: &str = "https://www.bitstamp.net";
const BITSTAMP_PAGE: usize = 1000;

const BITSTAMP_LENGTHS: [&str; 13] = ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "1w", "1M"];

/// The bar lengths Bitstamp has, in seconds. Weeks and months it has not: they
/// are made of days.
fn step(interval: &str) -> Option<u32> {
    Some(match interval {
        "1m" => 60,
        "3m" => 180,
        "5m" => 300,
        "15m" => 900,
        "30m" => 1800,
        "1h" => 3600,
        "2h" => 7200,
        "4h" => 14400,
        "6h" => 21600,
        "12h" => 43200,
        "1d" => 86400,
        _ => return None,
    })
}

/// Bitstamp's spot pairs, or with `perp` its perpetuals, by OpenBar's names for
/// them: "BITSTAMP:BTCUSD", "BITSTAMP:BTCUSD.P".
#[derive(Debug, Clone, Default)]
pub struct Bitstamp {
    pub http: Http,
    pub perp: bool,
}

/// A market as /api/v2/markets/ lists it.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Market {
    #[serde(rename = "market_symbol", deserialize_with = "null_default")]
    symbol: String,
    #[serde(rename = "base_currency", deserialize_with = "null_default")]
    base: String,
    #[serde(rename = "counter_currency", deserialize_with = "null_default")]
    quote: String,
    #[serde(rename = "counter_decimals", deserialize_with = "null_default")]
    decimals: i32,
    #[serde(rename = "market_type", deserialize_with = "null_default")]
    kind: String,
}

/// OpenBar's name for a market: "BITSTAMP:BTCUSD", "BITSTAMP:BTCUSD.P".
fn id(symbol: &str) -> String {
    let (code, perp) = match symbol.strip_suffix("-perp") {
        Some(code) => (code, ".P"),
        None => (symbol, ""),
    };
    format!("{BITSTAMP_PREFIX}{}{perp}", code.to_uppercase())
}

fn parse_bitstamp_ohlc(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Row {
        #[serde(rename = "timestamp", deserialize_with = "null_default")]
        t: String,
        #[serde(rename = "open", deserialize_with = "null_default")]
        o: String,
        #[serde(rename = "high", deserialize_with = "null_default")]
        h: String,
        #[serde(rename = "low", deserialize_with = "null_default")]
        l: String,
        #[serde(rename = "close", deserialize_with = "null_default")]
        c: String,
        #[serde(rename = "volume", deserialize_with = "null_default")]
        v: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Data {
        #[serde(deserialize_with = "null_default")]
        ohlc: Vec<Row>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Reply {
        #[serde(deserialize_with = "null_default")]
        data: Data,
    }
    let r: Reply = serde_json::from_slice(body)?;
    r.data
        .ohlc
        .iter()
        .map(|row| {
            let t: i64 = row.t.parse().with_context(|| format!("parsing {}", rb_lang::go::quote(&row.t)))?;
            ohlcv(t * 1000, [&row.o, &row.h, &row.l, &row.c, &row.v])
        })
        .collect()
}

fn parse_bitstamp_tickers(body: &[u8], kind: &str) -> anyhow::Result<Vec<Ticker>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Row {
        #[serde(deserialize_with = "null_default")]
        pair: String,
        #[serde(rename = "open_24", deserialize_with = "null_default")]
        open: String,
        #[serde(deserialize_with = "null_default")]
        last: String,
        #[serde(deserialize_with = "null_default")]
        volume: String,
        #[serde(rename = "market_type", deserialize_with = "null_default")]
        kind: String,
    }
    let rows: Vec<Row> = serde_json::from_slice(body).context("bitstamp tickers")?;
    Ok(rows
        .iter()
        .filter(|r| r.kind == kind)
        .filter_map(|r| {
            // a market not yet traded has no open
            let mut t = ticker(&id(&r.pair.replace('/', "").to_lowercase()), &r.open, &r.last, &r.volume).ok()?;
            t.quote_volume *= t.last; // Bitstamp tells the volume in the base asset
            Some(t)
        })
        .collect())
}

impl Bitstamp {
    /// The market's name at Bitstamp: "btcusd", "btcusd-perp".
    fn code(&self, symbol: &str) -> String {
        let c = code(symbol).to_lowercase();
        if self.perp { c + "-perp" } else { c }
    }

    /// How bars of `interval` are made of Bitstamp's; the flag is false for its
    /// own.
    fn grouping(&self, interval: &str) -> anyhow::Result<(Grouping, bool)> {
        if let Some(iv) = parse_interval(interval)
            && iv.n == 1
            && (iv.unit == 'w' || iv.unit == 'M')
        {
            let n = if iv.unit == 'w' { 7 } else { 31 };
            return Ok((Grouping::new(iv, "1d", n, chrono_tz::UTC), true));
        }
        grouping_of(interval, &BITSTAMP_LENGTHS, chrono_tz::UTC)
    }

    fn kind(&self) -> &'static str {
        if self.perp { "PERPETUAL" } else { "SPOT" }
    }
}

#[async_trait]
impl Feed for Bitstamp {
    /// Up to `limit` bars opening at or before `end`, a page at a time from the
    /// newest.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = self.grouping(interval)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1 << 30).await;
        }
        let step = step(interval).with_context(|| format!("no bars of {}", rb_lang::go::quote(interval)))?.to_string();
        let mut end = if end > 0 { end } else { chrono::Utc::now().timestamp_millis() };
        let mut bars: Vec<Bar> = Vec::new();
        while bars.len() < limit {
            let n = BITSTAMP_PAGE.min(limit - bars.len());
            let (n_s, end_s) = (n.to_string(), (end / 1000).to_string());
            let q = query(&[("step", &step), ("limit", &n_s), ("end", &end_s)]);
            let url = format!("{BITSTAMP_REST}/api/v2/ohlc/{}/?{q}", self.code(symbol));
            let body = get(&self.http, &url).await.context("bitstamp klines")?;
            let mut page = parse_bitstamp_ohlc(&body).context("bitstamp klines")?;
            let Some(first) = page.first() else {
                break;
            };
            end = first.t - 1;
            let short = page.len() < n; // the market's first bar
            page.append(&mut bars);
            bars = page;
            if short {
                break;
            }
        }
        Ok(bars)
    }

    /// Asks for the newest bars every two seconds. closed is always false.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = self.grouping(interval)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        loop {
            let got = self.klines(symbol, interval, 0, 2).await?;
            let now = chrono::Utc::now().timestamp_millis();
            for bar in got {
                f(bar, false, now);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Looks markets up by name, from the list of every market, 100 KB; one
    /// unknown name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let body = get(&self.http, &format!("{BITSTAMP_REST}/api/v2/markets/")).await.context("bitstamp symbols")?;
        let list: Vec<Market> = serde_json::from_slice(&body).context("bitstamp symbols")?;
        let by_id: HashMap<String, Symbol> = list
            .into_iter()
            .filter(|m| m.kind == self.kind())
            .map(|m| {
                let name = id(&m.symbol);
                // Parsed, so that the step is the nearest float to the power of ten.
                let tick = format!("1e{}", -i64::from(m.decimals)).parse().unwrap_or(0.0);
                (name.clone(), Symbol { name, base: m.base, quote: m.quote, tick, desc: String::new() })
            })
            .collect();
        names.iter().map(|n| by_id.get(n).cloned().with_context(|| format!("bitstamp symbols: no market {n}"))).collect()
    }

    /// Asks for every market's last 24 hours every five seconds, handing `f`
    /// those of `symbols`.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let want: HashSet<&str> = symbols.iter().map(String::as_str).collect();
        loop {
            for t in self.tickers().await? {
                if want.contains(t.symbol.as_str()) {
                    f(t);
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn crypto(&self) -> Option<&dyn Crypto> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for Bitstamp {
    /// Every market's last 24 hours, 80 KB for spot and perpetuals both.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let body = get(&self.http, &format!("{BITSTAMP_REST}/api/v2/ticker/")).await.context("bitstamp tickers")?;
        parse_bitstamp_tickers(&body, self.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{exchange::exchange_of, testutil::answers};
    use chrono::{DateTime, Datelike, TimeZone, Utc, Weekday};
    use parking_lot::Mutex;
    use rb_net::{Response, Stub};
    use std::sync::Arc;

    /// Answers /ohlc/ as Bitstamp does: up to limit (at most 1000) bars of step
    /// every day from `listed` to `newest` (seconds), the last opening at or
    /// before end.
    fn fake(market: &str, listed: i64, newest: i64, asked: Arc<Mutex<Vec<String>>>) -> Http {
        let path = format!("/api/v2/ohlc/{market}/");
        Stub::http(move |r| {
            asked.lock().push(r.url.clone());
            let u = url::Url::parse(&r.url).unwrap();
            if u.path() != path {
                return Ok(Response::status(404, ""));
            }
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).unwrap().1.parse::<i64>().unwrap();
            let (step, limit, end) = (q("step"), q("limit"), q("end"));
            assert!(limit <= 1000, "limit {limit} over 1000");
            let mut s = end.min(newest) / step * step;
            let mut rows = Vec::new();
            while s >= listed && (rows.len() as i64) < limit {
                rows.push(format!(r#"{{"timestamp":"{s}","open":"1","high":"2","low":"0.5","close":"1.5","volume":"2"}}"#));
                s -= step;
            }
            rows.reverse();
            Ok(Response::ok(format!(r#"{{"data":{{"pair":"BTC/USD","ohlc":[{}]}}}}"#, rows.join(","))))
        })
    }

    // Bitstamp's days go back page by page to its first, in August 2011 (#127);
    // its weeks, which it has not, are made of them, from Mondays.
    #[tokio::test]
    async fn history() {
        let listed = Utc.with_ymd_and_hms(2011, 8, 18, 0, 0, 0).unwrap();
        let newest = Utc.with_ymd_and_hms(2018, 12, 31, 0, 0, 0).unwrap();
        let days = (newest - listed).num_days() as usize + 1;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ex = exchange_of("BITSTAMP:BTCUSD").unwrap();
        assert_eq!(ex.name, "Bitstamp");
        let feed = ex.feed(fake("btcusd", listed.timestamp(), newest.timestamp(), asked.clone()), "BITSTAMP:BTCUSD");
        let bars = feed.klines("BITSTAMP:BTCUSD", "1d", 0, 5000).await.unwrap();
        assert_eq!(bars.len(), days);
        assert_eq!((bars[0].t, bars[days - 1].t), (listed.timestamp_millis(), newest.timestamp_millis()));
        for (i, pair) in bars.windows(2).enumerate() {
            assert_eq!(pair[1].t - pair[0].t, 86_400_000, "day {i}");
        }
        assert_eq!(asked.lock().len(), 3, "pages: {:?}", asked.lock());

        let weeks = feed.klines("BITSTAMP:BTCUSD", "1w", newest.timestamp_millis(), 3).await.unwrap();
        assert_eq!(weeks.len(), 3);
        for w in &weeks[..2] {
            let d = DateTime::from_timestamp_millis(w.t).unwrap();
            assert!(d.weekday() == Weekday::Mon && w.v == 14.0, "week {d}: {w:?}, want a Monday's of seven days");
        }
    }

    // A perpetual's name asks for its market at Bitstamp; the tickers are split
    // between spot pairs and perpetuals, the volume in the quote asset.
    #[tokio::test]
    async fn perpetuals_and_tickers() {
        let listed = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).unwrap().timestamp();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ex = exchange_of("BITSTAMP:BTCUSD.P").unwrap();
        let feed = ex.feed(fake("btcusd-perp", listed, listed + 3600, asked.clone()), "BITSTAMP:BTCUSD.P");
        let bars = feed.klines("BITSTAMP:BTCUSD.P", "1h", 0, 2).await.unwrap();
        assert_eq!(bars.len(), 2, "asked {:?}", asked.lock());
        let body = br#"[{"pair":"BTC/USD","open_24":"40000","last":"44000","volume":"2","market_type":"SPOT"},
            {"pair":"BTC/USD-PERP","open_24":"40000","last":"44000","volume":"3","market_type":"PERPETUAL"}]"#;
        for (kind, name, volume) in [("SPOT", "BITSTAMP:BTCUSD", 88000.0), ("PERPETUAL", "BITSTAMP:BTCUSD.P", 132000.0)] {
            let want = Ticker { symbol: name.into(), open: 40000.0, last: 44000.0, quote_volume: volume };
            assert_eq!(parse_bitstamp_tickers(body, kind).unwrap(), [want], "{kind}");
        }
    }

    #[tokio::test]
    async fn symbols_by_kind() {
        let (http, _) = answers(&[(
            "/api/v2/markets/",
            r#"[{"market_symbol":"btcusd","base_currency":"BTC","counter_currency":"USD","counter_decimals":0,"market_type":"SPOT"},
                {"market_symbol":"btcusd-perp","base_currency":"BTC","counter_currency":"USD","counter_decimals":2,"market_type":"PERPETUAL"}]"#,
        )]);
        let perp = Bitstamp { http: http.clone(), perp: true };
        let got = perp.symbols(&["BITSTAMP:BTCUSD.P".into()]).await.unwrap();
        assert!(got[0].tick == 0.01 && got[0].base == "BTC", "{got:?}");
        assert!(perp.symbols(&["BITSTAMP:BTCUSD".into()]).await.is_err());
        let spot = Bitstamp { http, perp: false };
        assert_eq!(spot.symbols(&["BITSTAMP:BTCUSD".into()]).await.unwrap()[0].tick, 1.0);
    }

    #[tokio::test]
    #[ignore = "asks Bitstamp itself"]
    async fn live_bitstamp() {
        for (name, perp) in [("BITSTAMP:BTCUSD", false), ("BITSTAMP:BTCUSD.P", true)] {
            let b = Bitstamp { http: Http::default(), perp };
            let bars = b.klines(name, "1d", 0, 2).await.unwrap();
            let syms = b.symbols(&[name.into()]).await.unwrap();
            let t = b.tickers().await.unwrap().into_iter().find(|t| t.symbol == name);
            println!("{name}: {bars:?} {syms:?} {t:?}");
            assert!(bars.len() == 2 && t.is_some());
        }
    }
}
