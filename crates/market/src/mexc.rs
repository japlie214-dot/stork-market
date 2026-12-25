//! MEXC's spot pairs (mexc.go). The API is shaped as Binance's, but for its
//! names of bar lengths and its pages of 500 bars; its streams come as
//! protobuf only, the JSON ones being shut. From mainland China it takes a
//! proxy (the system's).

use std::any::Any;

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker, ohlcv, parse_klines, ticker},
    exchange::{MEXC_LENGTHS, bar_length_of, code},
    feed::*,
    interval::grouping_of,
    market::{Bar, get, null_default, query},
    ws::subscribe,
};

pub const MEXC_PREFIX: &str = "MEXC:";
const MEXC_REST: &str = "https://api.mexc.com";
const MEXC_WS: &str = "wss://wbs-api.mexc.com/ws";
const MEXC_PAGE: usize = 500;

/// MEXC's spot pairs, by OpenBar's names for them: "MEXC:BTCUSDT".
#[derive(Debug, Clone, Default)]
pub struct Mexc {
    pub http: Http,
}

/// Go's `math.Pow10`.
pub(crate) fn pow10(n: i32) -> f64 {
    if n >= 0 { 10f64.powi(n) } else { 1.0 / 10f64.powi(n.saturating_neg()) }
}

/// MEXC tells a price's step as a number of decimals.
fn parse_mexc_symbols(body: &[u8]) -> anyhow::Result<Vec<Symbol>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Market {
        #[serde(deserialize_with = "null_default")]
        symbol: String,
        #[serde(deserialize_with = "null_default")]
        base_asset: String,
        #[serde(deserialize_with = "null_default")]
        quote_asset: String,
        #[serde(deserialize_with = "null_default")]
        quote_precision: i32,
    }
    #[derive(Deserialize)]
    struct Info {
        #[serde(default)]
        symbols: Vec<Market>,
    }
    let r: Info = serde_json::from_slice(body)?;
    Ok(r.symbols
        .into_iter()
        .map(|s| Symbol {
            name: format!("{MEXC_PREFIX}{}", s.symbol),
            base: s.base_asset,
            quote: s.quote_asset,
            tick: pow10(s.quote_precision.saturating_neg()),
            desc: String::new(),
        })
        .collect())
}

fn parse_mexc_tickers(body: &[u8]) -> anyhow::Result<Vec<Ticker>> {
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
    }
    let rows: Vec<Row> = serde_json::from_slice(body)?;
    Ok(rows
        .into_iter()
        // a market without a trade has no volume, null
        .filter_map(|r| ticker(&format!("{MEXC_PREFIX}{}", r.symbol), &r.open_price, &r.last_price, &r.quote_volume).ok())
        .filter(|t| t.quote_volume > 0.0)
        .collect())
}

fn mexc_ping() -> Value {
    json!({"method": "PING"})
}

fn mexc_subscription(channels: &[String]) -> [Value; 1] {
    [json!({"method": "SUBSCRIPTION", "params": channels})]
}

/// What MEXC's spot stream sent: a bar or a market's day, and when; neither
/// for its answers to a subscription or a ping, which come as JSON.
#[derive(Debug, Default)]
struct Push {
    kline: Option<Bar>,
    ticker: Option<Ticker>,
    at: i64,
}

fn parse_mexc_push(data: &[u8]) -> anyhow::Result<Push> {
    if data.first() == Some(&b'{') {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default, deserialize_with = "null_default")]
            msg: String,
        }
        let r: Answer = serde_json::from_slice(data)?;
        anyhow::ensure!(!r.msg.contains("Not Subscribed"), "{}", r.msg);
        return Ok(Push::default());
    }
    // PushDataV3ApiWrapper: 3 the symbol, 5 when it was made, 308 a bar
    // (PublicSpotKlineV3Api), 309 a day (PublicMiniTickerV3Api).
    let mut p = Push::default();
    let (mut symbol, mut kline, mut mini) = (&data[..0], None, None);
    pb_fields(data, |num, v, b| match num {
        3 => symbol = b,
        5 => p.at = v as i64,
        308 => kline = Some(b),
        309 => mini = Some(b),
        _ => {}
    })?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if let Some(kline) = kline {
        // 2 the open time in seconds, 3 open, 4 close, 5 high, 6 low, 7 volume.
        let mut t = 0;
        let mut s: [String; 5] = Default::default();
        pb_fields(kline, |num, v, b| match num {
            2 => t = (v as i64).wrapping_mul(1000),
            3 => s[0] = text(b),
            5 => s[1] = text(b),
            6 => s[2] = text(b),
            4 => s[3] = text(b),
            7 => s[4] = text(b),
            _ => {}
        })?;
        p.kline = Some(ohlcv(t, [&s[0], &s[1], &s[2], &s[3], &s[4]]).context("mexc kline")?);
    } else if let Some(mini) = mini {
        // 2 the price, 4 its move over the zone subscribed to (24H), 7 the
        // day's volume in the quote asset.
        let (mut price, mut rate, mut quote) = (String::new(), String::new(), String::new());
        pb_fields(mini, |num, _, b| match num {
            2 => price = text(b),
            4 => rate = text(b),
            7 => quote = text(b),
            _ => {}
        })?;
        let symbol = text(symbol);
        let mut t = ticker(&format!("{MEXC_PREFIX}{symbol}"), "0", &price, &quote)?;
        let r: f64 = rate.parse().with_context(|| format!("mexc ticker {symbol}: parsing {}", rb_lang::go::quote(&rate)))?;
        t.open = t.last / (1.0 + r);
        p.ticker = Some(t);
    }
    Ok(p)
}

/// Go's `binary.Uvarint`: the value and how many bytes it took.
fn uvarint(data: &[u8]) -> Option<(u64, usize)> {
    let mut x = 0u64;
    for (i, &b) in data.iter().take(10).enumerate() {
        if b < 0x80 {
            if i == 9 && b > 1 {
                return None; // overflows 64 bits
            }
            return Some((x | u64::from(b) << (7 * i), i + 1));
        }
        x |= u64::from(b & 0x7f) << (7 * i);
    }
    None
}

/// Reads a protobuf message's fields, handing `f` each's number and its value:
/// `v` of a varint, `b` of a string or a message.
fn pb_fields<'a>(mut data: &'a [u8], mut f: impl FnMut(u64, u64, &'a [u8])) -> anyhow::Result<()> {
    while !data.is_empty() {
        let (key, n) = uvarint(data).context("protobuf: bad key")?;
        data = &data[n..];
        let num = key >> 3;
        match key & 7 {
            0 => {
                let (v, n) = uvarint(data).context("protobuf: bad varint")?;
                f(num, v, &[]);
                data = &data[n..];
            }
            2 => {
                let (l, n) = uvarint(data).context("protobuf: bad length")?;
                anyhow::ensure!(l <= (data.len() - n) as u64, "protobuf: bad length");
                let (field, rest) = data[n..].split_at(l as usize);
                f(num, 0, field);
                data = rest;
            }
            // fixed 64 or 32 bits, which MEXC's messages do not use
            wire @ (1 | 5) => {
                let w = if wire == 1 { 8 } else { 4 };
                anyhow::ensure!(data.len() >= w, "protobuf: short fixed field");
                data = &data[w..];
            }
            wire => anyhow::bail!("protobuf: wire type {wire}"),
        }
    }
    Ok(())
}

#[async_trait]
impl Feed for Mexc {
    /// Up to `limit` bars opening at or before `end`, asked for a page at a
    /// time from the newest.
    async fn klines(&self, symbol: &str, interval: &str, mut end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &MEXC_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1 << 30).await;
        }
        let iv = bar_length_of(interval)?;
        if end <= 0 {
            end = chrono::Utc::now().timestamp_millis();
        }
        let mut bars: Vec<Bar> = Vec::new();
        while bars.len() < limit {
            let n = MEXC_PAGE.min(limit - bars.len());
            // MEXC reads a page on from its start, up to before its end; one n
            // bars long has n at most.
            let (count, start, stop) = (n.to_string(), (end + 1 - n as i64 * iv.ms).to_string(), (end + 1).to_string());
            let q = query(&[("symbol", code(symbol)), ("interval", iv.mexc), ("limit", &count), ("startTime", &start), ("endTime", &stop)]);
            let body = get(&self.http, &format!("{MEXC_REST}/api/v3/klines?{q}")).await.context("mexc klines")?;
            let mut page = parse_klines(&body).context("mexc klines")?;
            let Some(first) = page.first() else { break };
            end = first.t - 1;
            page.append(&mut bars);
            bars = page;
        }
        Ok(bars)
    }

    /// Follows the current bar as Binance's does. MEXC does not say when a bar
    /// closes: closed is always false.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &MEXC_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let iv = bar_length_of(interval)?;
        let subs = mexc_subscription(&[format!("spot@public.kline.v3.api.pb@{}@{}", code(symbol), iv.mexc_full)]);
        subscribe(&self.http, MEXC_WS, &subs, Some(&mexc_ping()), |data| {
            let p = parse_mexc_push(data)?;
            if let Some(bar) = p.kline {
                f(bar, false, p.at);
            }
            Ok(())
        })
        .await
        .context("mexc stream")
    }

    /// Looks markets up by name; one unknown name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let codes: Vec<&str> = names.iter().map(|n| code(n)).collect();
        let q = match codes.as_slice() {
            [one] => query(&[("symbol", one)]),
            _ => query(&[("symbols", &codes.join(","))]),
        };
        let body = get(&self.http, &format!("{MEXC_REST}/api/v3/exchangeInfo?{q}")).await.context("mexc symbols")?;
        let syms = parse_mexc_symbols(&body).context("mexc symbols")?;
        anyhow::ensure!(syms.len() == names.len(), "mexc symbols: {} of {} found", syms.len(), names.len());
        Ok(syms)
    }

    /// Follows the markets' last 24 hours as Binance's does. MEXC takes 30
    /// subscriptions on a connection.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let channels: Vec<String> = symbols.iter().map(|s| format!("spot@public.miniTicker.v3.api.pb@{}@24H", code(s))).collect();
        subscribe(&self.http, MEXC_WS, &mexc_subscription(&channels), Some(&mexc_ping()), |data| {
            if let Some(t) = parse_mexc_push(data)?.ticker {
                f(t);
            }
            Ok(())
        })
        .await
        .context("mexc watch")
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn crypto(&self) -> Option<&dyn Crypto> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for Mexc {
    /// Every market traded in the last day, about 650 KB.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let body = get(&self.http, &format!("{MEXC_REST}/api/v3/ticker/24hr")).await.context("mexc tickers")?;
        parse_mexc_tickers(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bybit::tests::{bytes_ws, live_feed, sent},
        testutil::answers,
    };
    use rb_net::WsMsg;

    const KLINE_PB: &[u8] = include_bytes!("../testdata/mexc-kline.pb");
    const MINI_PB: &[u8] = include_bytes!("../testdata/mexc-miniticker.pb");

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).into()).collect()
    }

    // MEXC's spot answers, as it gave them: Binance's shape, a price's step as
    // decimals, a page read on from its start.
    #[tokio::test]
    async fn rest() {
        let (c, asked) = answers(&[
            ("endTime=1795669200000&", "[]"), // before the pair's first bar
            ("/klines", r#"[[1795669200000,"60971.2","61070.16","60772.51","60807.01","124.16871541",1795672800000,"7562528.58"],[1795672800000,"60807.01","60809.13","60643.87","60671.64","7.73620065",1795676400000,"469535.53"]]"#),
            ("/exchangeInfo", r#"{"symbols": [{"symbol": "PEPEUSDT", "status": "1", "baseAsset": "PEPE", "quoteAsset": "USDT", "quotePrecision": 9, "baseAssetPrecision": 0}]}"#),
            ("/ticker/24hr", r#"[{"symbol": "ETHUSDT", "priceChange": "35.09", "priceChangePercent": "0.0212", "prevClosePrice": "1653.67", "lastPrice": "1688.76", "bidPrice": "1688.74", "bidQty": "6.06894", "askPrice": "1688.75", "askQty": "3.49625", "openPrice": "1653.67", "highPrice": "1729.14", "lowPrice": "1610", "volume": "185479.55249", "quoteVolume": "308554797.3", "openTime": 1795672952031, "closeTime": 1795672959085, "count": null}, {"symbol": "NTXUSDT", "priceChange": "0", "priceChangePercent": "0", "prevClosePrice": "0.000699", "lastPrice": "0.000699", "bidPrice": "0.00033", "bidQty": "38234.87", "askPrice": "0.0006", "askQty": "8000", "openPrice": "0.000699", "highPrice": "0.000699", "lowPrice": "0.000699", "volume": "0", "quoteVolume": "0", "openTime": 1795672923007, "closeTime": 1795672959084, "count": null}, {"symbol":"NEWUSDT","openPrice":"1","lastPrice":"1","quoteVolume":null}]"#),
        ]);
        let m = Mexc { http: c };
        let bars = m.klines("MEXC:BTCUSDT", "1h", 1795672800000, 2).await.unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1], Bar { t: 1795672800000, o: 60807.01, h: 60809.13, l: 60643.87, c: 60671.64, v: 7.73620065, buy: 0.0 });
        let u = asked.lock()[0].clone();
        for part in ["interval=60m", "startTime=1795665600001", "endTime=1795672800001"] {
            assert!(u.contains(part), "asked {u}");
        }
        // 1000 bars take pages of 500 from the newest, until one is empty.
        asked.lock().clear();
        let bars = m.klines("MEXC:BTCUSDT", "1w", 1795672800000, 1000).await.unwrap();
        let pages = asked.lock().clone();
        assert_eq!((bars.len(), pages.len()), (2, 2), "{pages:?}");
        assert!(pages[0].contains("limit=500") && pages[1].contains("endTime=1795669200000") && pages[0].contains("interval=1W"), "{pages:?}");
        let syms = m.symbols(&names(&["MEXC:PEPEUSDT"])).await.unwrap();
        assert_eq!(syms.len(), 1);
        assert_eq!((syms[0].name.as_str(), syms[0].base.as_str()), ("MEXC:PEPEUSDT", "PEPE"));
        assert!((syms[0].tick - 1e-9).abs() <= 1e-18);
        assert!(m.symbols(&names(&["MEXC:PEPEUSDT", "MEXC:NOPEUSDT"])).await.is_err(), "an unknown pair found");
        let tk = m.tickers().await.unwrap();
        assert_eq!(tk, [Ticker { symbol: "MEXC:ETHUSDT".into(), open: 1653.67, last: 1688.76, quote_volume: 308554797.3 }]);
    }

    // MEXC's spot stream sends protobuf, as these did; its answers to a
    // subscription come as JSON.
    #[test]
    fn pushes() {
        let p = parse_mexc_push(KLINE_PB).unwrap();
        assert_eq!(p.kline, Some(Bar { t: 1795672800000, o: 60807.01, h: 60809.13, l: 60575.93, c: 60646.49, v: 25.33928457, buy: 0.0 }));
        assert!(p.at >= 1795672800000);
        let t = parse_mexc_push(MINI_PB).unwrap().ticker.unwrap();
        assert_eq!((t.symbol.as_str(), t.last, t.quote_volume), ("MEXC:BTCUSDT", 60646.47, 441061132.54));
        assert!((t.change() - 0.026).abs() <= 1e-9, "{t:?}");
        let p = parse_mexc_push(br#"{"id":0,"code":0,"msg":"spot@public.kline.v3.api.pb@BTCUSDT@Min60"}"#).unwrap();
        assert!(p.kline.is_none() && p.ticker.is_none(), "the answer to a subscription: {p:?}");
        let refused = r#"{"id":0,"code":0,"msg":"Not Subscribed successfully! [spot@public.kline.v3.api@BTCUSDT@Min60].  Reason： Blocked! "}"#;
        assert!(parse_mexc_push(refused.as_bytes()).is_err(), "a refused subscription taken");
        assert!(parse_mexc_push(&MINI_PB[..MINI_PB.len() - 3]).is_err(), "a cut message read");
    }

    #[tokio::test]
    async fn stream_and_watch_subscribe() {
        let refused = WsMsg::Text(r#"{"msg":"Not Subscribed successfully!"}"#.into());
        let (http, asked, peers) = bytes_ws(vec![WsMsg::Binary(KLINE_PB.to_vec()), WsMsg::Binary(MINI_PB.to_vec()), refused]);
        let m = Mexc { http };
        let mut bars = Vec::new();
        let err = m.stream("MEXC:BTCUSDT", "1h", &mut |b, closed, _| bars.push((b.c, closed))).await.unwrap_err();
        assert!(format!("{err:#}").starts_with("mexc stream: Not Subscribed"), "{err:#}");
        assert_eq!(bars, [(60646.49, false)]);
        assert_eq!(asked.lock()[0], MEXC_WS);
        let s = sent(&peers);
        assert_eq!(
            serde_json::from_str::<Value>(&s[0]).unwrap(),
            json!({"method": "SUBSCRIPTION", "params": ["spot@public.kline.v3.api.pb@BTCUSDT@Min60"]})
        );
        peers.lock().clear();
        let mut got = Vec::new();
        assert!(m.watch(&names(&["MEXC:BTCUSDT"]), &mut |t| got.push(t.symbol)).await.is_err());
        assert_eq!(got, ["MEXC:BTCUSDT"]);
        assert!(sent(&peers)[0].contains("spot@public.miniTicker.v3.api.pb@BTCUSDT@24H"));
    }

    // MEXC's 3 minutes are its minutes three to one from midnight UTC, the
    // group the oldest minute is in the middle of left out.
    #[tokio::test]
    async fn groups_what_it_lacks() {
        let t0: i64 = 1_795_672_800_000; // on a 3 minutes' boundary
        let rows: Vec<String> = (0..5) // the ith opening at i with volume 1
            .map(|i| format!(r#"[{},"{i}","{i}.5","{i}","{i}","1",0,"0"]"#, t0 - 60_000 + i * 60_000))
            .collect();
        let empty = format!("endTime={}&", t0 - 60_000);
        let (c, asked) = answers(&[(&empty, "[]"), ("/klines", &format!("[{}]", rows.join(",")))]);
        let bars = Mexc { http: c }.klines("MEXC:BTCUSDT", "3m", 0, 10).await.unwrap();
        let bar = |t, o, h, l, c, v| Bar { t, o, h, l, c, v, buy: 0.0 };
        assert_eq!(bars, [bar(t0, 1.0, 3.5, 1.0, 3.0, 3.0), bar(t0 + 180_000, 4.0, 4.5, 4.0, 4.0, 1.0)]);
        assert!(asked.lock()[0].contains("limit=33&"), "{:?}", asked.lock());
    }

    #[tokio::test]
    #[ignore = "asks MEXC itself"]
    async fn live_mexc() {
        let id = "MEXC:BTCUSDT";
        live_feed(crate::exchange::exchange_of(id).unwrap().feed(Http::default(), id), id).await;
    }
}
