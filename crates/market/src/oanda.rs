//! OANDA's CFDs and pairs, with the user's token (oanda.go).
//!
//! OANDA's v20 REST API and its pricing stream: the forex pairs, the metals and
//! the CFDs the account has, named as TradingView names them: "Oanda:XAUUSD"
//! for the account's "XAU_USD".
//!
//! The token and the account are the user's own, kept in the settings. Bars
//! and prices are the mid of bid and ask; a bar's volume is the ticks it took.
//! A market the account cannot trade still has its bars, and its prices while
//! the stream carries it: it is asked for its bars again and again otherwise.

use std::{any::Any, collections::HashMap, collections::HashSet, time::Duration};

use anyhow::{anyhow, bail};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, stream::BoxStream};
use rb_net::{Http, Request, Streaming};
use serde::Deserialize;
use tokio::time::Instant;

use crate::{
    binance::{Symbol, Ticker},
    feed::*,
    instrument::Instrument,
    interval::{grouping_of, parse_interval},
    listed::LONDON,
    market::{Bar, path_escape, query, status_line},
    spot::spot_session,
};

const OANDA_LIVE: &str = "https://api-fxtrade.oanda.com";
const OANDA_DEMO: &str = "https://api-fxpractice.oanda.com";
const OANDA_LIVE_STREAM: &str = "https://stream-fxtrade.oanda.com";
const OANDA_DEMO_STREAM: &str = "https://stream-fxpractice.oanda.com";
/// How many bars one request asks for: OANDA takes 5000, and a thousand is what
/// the rest of OpenBar pages by.
const OANDA_PAGE: usize = 1000;

/// Reads OANDA's v20 REST API and follows its pricing stream.
#[derive(Debug, Clone, Default)]
pub struct Oanda {
    pub http: Http,
    pub token: String,
    pub account: String,
    /// The live account's hosts, false for the practice account's.
    pub live: bool,
    /// The hosts, "" for the ones `live` says; for the tests.
    pub base: String,
    pub stream_base: String,
    /// How often the bars are asked for where the stream is not, 0 for 2 seconds.
    pub every: Duration,
}

pub(crate) const OANDA_PREFIX: &str = "Oanda:";
/// What earlier builds wrote; still read, never written. The watchlists,
/// drawings and notes of theirs still name markets that way.
pub(crate) const OANDA_OLD_PREFIX: &str = "OANDA:";

pub(crate) const OANDA_INDICES: [&str; 18] = ["AU200", "CH20", "CN50", "DE30", "DE50", "EU50", "FR40", "HK33", "IN50", "JP225", "NAS100", "SG30", "SPX500", "TWIX", "UK100", "US2000", "US30", "US400"];

/// The bars OANDA has, as OpenBar names them; the others are made of these.
const OANDA_LENGTHS: [&str; 17] = ["1m", "2m", "4m", "5m", "10m", "15m", "30m", "1h", "2h", "3h", "4h", "6h", "8h", "12h", "1d", "1w", "1M"];

/// What OANDA calls the bars.
const OANDA_GRANULARITY: [(&str, &str); 17] = [
    ("1m", "M1"),
    ("2m", "M2"),
    ("4m", "M4"),
    ("5m", "M5"),
    ("10m", "M10"),
    ("15m", "M15"),
    ("30m", "M30"),
    ("1h", "H1"),
    ("2h", "H2"),
    ("3h", "H3"),
    ("4h", "H4"),
    ("6h", "H6"),
    ("8h", "H8"),
    ("12h", "H12"),
    ("1d", "D"),
    ("1w", "W"),
    ("1M", "M"),
];

pub fn is_oanda(id: &str) -> bool {
    id.starts_with(OANDA_PREFIX) || id.starts_with(OANDA_OLD_PREFIX)
}

/// The market's name as OpenBar writes it: "Oanda:XAUUSD" for the account's
/// "XAU_USD".
pub fn oanda_name(code: &str) -> String {
    format!("{OANDA_PREFIX}{}", code.replace('_', ""))
}

/// OANDA's own code for `id`: "XAU_USD" for "Oanda:XAUUSD". Its own names
/// always carry the underscore; one written without it has the quote
/// currency's three letters at its end.
pub(crate) fn oanda_code(id: &str) -> anyhow::Result<String> {
    let code = id
        .strip_prefix(OANDA_PREFIX)
        .or_else(|| id.strip_prefix(OANDA_OLD_PREFIX))
        .filter(|c| !c.is_empty())
        .ok_or_else(|| anyhow!("oanda: no market {}", rb_lang::go::quote(id)))?;
    if code.contains('_') {
        return Ok(code.to_owned());
    }
    if code.len() > 3 && code.is_char_boundary(code.len() - 3) {
        let (a, b) = code.split_at(code.len() - 3);
        return Ok(format!("{a}_{b}"));
    }
    Ok(code.to_owned())
}

/// What OANDA calls a bar of OpenBar's `key`.
fn oanda_granularity(key: &str) -> &'static str {
    OANDA_GRANULARITY.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v)
}

/// The markets OpenBar charts from OANDA even where the account does not trade
/// them: a demo account of pairs has no gold in its instruments at all, yet
/// OANDA has its bars and its prices. They are asked for, charted and quoted,
/// never ordered.
fn oanda_extras() -> Vec<Instrument> {
    vec![
        Instrument { id: "Oanda:XAUUSD".into(), code: "XAUUSD".into(), name: "Gold/USD".into(), alias: "黄金".into(), tick: 0.01, ..Default::default() },
        Instrument { id: "Oanda:XAGUSD".into(), code: "XAGUSD".into(), name: "Silver/USD".into(), alias: "白银".into(), tick: 0.001, ..Default::default() },
    ]
}

/// The market among the extras, if it is one.
fn oanda_extra(code: &str) -> Option<Instrument> {
    let code = code.replace('_', "");
    oanda_extras().into_iter().find(|i| i.code == code)
}

/// The `every` of the stream fallbacks: the configured one, or `defaults`.
fn every_or(every: Duration, defaults: Duration) -> Duration {
    if every.is_zero() { defaults } else { every }
}

/// Formats `ms` as Go's RFC3339Nano does: the fraction without its trailing zeros.
fn rfc3339_nano(ms: i64) -> String {
    let Some(t) = DateTime::<Utc>::from_timestamp_millis(ms) else { return String::new() };
    let base = t.format("%Y-%m-%dT%H:%M:%S").to_string();
    let frac = t.timestamp_subsec_millis();
    if frac == 0 {
        return format!("{base}Z");
    }
    format!("{base}.{}Z", format!("{frac:03}").trim_end_matches('0'))
}

fn with_auth(req: Request, token: &str) -> Request {
    req.header("Authorization", format!("Bearer {token}")).header("Accept-Datetime-Format", "RFC3339")
}

/// Asks OANDA's REST API at `url`, with the account's token.
async fn get_json(http: &Http, token: &str, url: String) -> anyhow::Result<Vec<u8>> {
    if token.is_empty() {
        bail!("oanda: no token in the settings");
    }
    let res = http.send(with_auth(Request::get(url), token)).await?;
    if res.status != 200 {
        let head = &res.body[..res.body.len().min(300)];
        bail!("{}: {}", status_line(res.status), String::from_utf8_lossy(head));
    }
    Ok(res.body)
}

impl Oanda {
    fn base(&self) -> &str {
        if !self.base.is_empty() {
            &self.base
        } else if self.live {
            OANDA_LIVE
        } else {
            OANDA_DEMO
        }
    }

    fn stream_base(&self) -> &str {
        if !self.stream_base.is_empty() {
            &self.stream_base
        } else if self.live {
            OANDA_LIVE_STREAM
        } else {
            OANDA_DEMO_STREAM
        }
    }

    fn every_or(&self, defaults: Duration) -> Duration {
        every_or(self.every, defaults)
    }

    async fn do_get(&self, url: String) -> anyhow::Result<Vec<u8>> {
        get_json(&self.http, &self.token, url).await
    }

    /// Up to `count` of `code`'s bars of `granularity` opening at or before
    /// `end`, oldest first, the newest when `end` is 0. Days and weeks open at
    /// London midnight and on Monday, as the rest of OpenBar's forex does; a
    /// spot CFD's day opens where its market does, at its open on its clock.
    /// `in_` is the default instrument for every other market.
    async fn candles(&self, code: &str, granularity: &str, end: i64, count: usize, in_: &Instrument) -> anyhow::Result<Vec<Bar>> {
        let count = count.to_string();
        let mut q: Vec<(&str, String)> = vec![
            ("granularity", granularity.to_owned()),
            ("count", count),
            ("price", "M".into()),
            ("dailyAlignment", "0".into()),
            ("alignmentTimezone", "Europe/London".into()),
            ("weeklyAlignment", "Monday".into()),
        ];
        if !in_.spot.is_zero() {
            set(&mut q, "dailyAlignment", (in_.opens.as_secs() / 3600).to_string());
            set(&mut q, "alignmentTimezone", in_.clock().name().to_owned());
        }
        if end > 0 {
            set(&mut q, "to", rfc3339_nano(end + 1));
        }
        let pairs: Vec<(&str, &str)> = q.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let url = format!("{}/v3/instruments/{}/candles?{}", self.base(), path_escape(code), query(&pairs));
        let body = self.do_get(url).await.map_err(|e| anyhow!("oanda {code}: {e}"))?;
        let mut bars = parse_candles(&body).map_err(|e| anyhow!("oanda {code}: {e}"))?;
        if end > 0 {
            bars.retain(|b| b.t <= end);
        }
        Ok(bars)
    }

    /// Asks for the newest two bars of `symbol` as REST has them, or none on an
    /// error.
    async fn newest(&self, symbol: &str, interval: &str, asked: &mut Option<Instant>) -> Vec<Bar> {
        *asked = Some(Instant::now());
        self.klines(symbol, interval, 0, 2).await.unwrap_or_default()
    }

    /// Follows the stream's price of `symbol`, opening, growing and closing its
    /// bars of `interval` as the price crosses them. OANDA sends four a second
    /// about an open market, a snapshot when the stream starts and a heartbeat
    /// every five seconds; a closed market sends the snapshot and the heartbeats
    /// only, and is left on the stream, for its bars are back at its open.
    ///
    /// The stream carries prices and no volume: a bar's volume is asked for from
    /// REST, as it opens, now and then while it is open, and once more as it
    /// closes, so that VWAP and the volume plots have it.
    async fn ticks(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let code = oanda_code(symbol)?;
        let in_ = spot_session(symbol).unwrap_or_default();
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("oanda: no {interval} bars"))?;
        let seed = self.klines(symbol, interval, 0, 2).await?;
        let mut open = !seed.is_empty();
        let mut cur = seed.last().copied().unwrap_or_default();
        // When the bar's volume was last asked for: not for a while, when the
        // bar opens, when it closes, and every few seconds between.
        let mut asked: Option<Instant> = None;
        let mut ps = PriceStream::open(&self.http, self, std::slice::from_ref(&code)).await?;
        while let Some(p) = ps.next().await? {
            let mut k = iv.bucket(p.at, LONDON, false);
            if !in_.spot.is_zero() && interval == "1d" {
                k = in_.session_start(p.at); // a spot CFD's day opens where its market does
            }
            if !open || k != cur.t {
                let bars = self.newest(symbol, interval, &mut asked).await;
                if open {
                    let mut closed = cur;
                    if let Some(b) = rest(&bars, cur.t) {
                        closed = b; // as REST has it, its volume and all
                    }
                    f(closed, true, p.at);
                }
                cur = Bar { t: k, o: p.mid, h: p.mid, l: p.mid, c: p.mid, ..Default::default() };
                open = true;
                if let Some(b) = rest(&bars, k) {
                    cur = b;
                }
            } else {
                cur.h = rb_lang::go::max(cur.h, p.mid);
                cur.l = rb_lang::go::min(cur.l, p.mid);
                cur.c = p.mid;
                if asked.is_none_or(|a| a.elapsed() > Duration::from_secs(5)) {
                    let bars = self.newest(symbol, interval, &mut asked).await;
                    if let Some(b) = rest(&bars, cur.t) {
                        cur.v = b.v;
                    }
                }
            }
            f(cur, false, p.at);
        }
        Ok(())
    }

    /// Asks for the two newest bars every two seconds, for a stream that
    /// failed: the bars still come, as REST has them.
    async fn poll(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let every = self.every_or(Duration::from_secs(2));
        loop {
            let got = self.klines(symbol, interval, 0, 2).await?;
            let now = Utc::now().timestamp_millis();
            for b in got {
                f(b, false, now);
            }
            tokio::time::sleep(every).await;
        }
    }

    /// The account's markets, as OANDA lists them.
    async fn instruments(&self) -> anyhow::Result<Vec<OandaInstrument>> {
        let body = oanda_list(&self.http, self).await.map_err(|e| anyhow!("oanda instruments: {e}"))?;
        parse_instruments(&body)
    }
}

/// The rest bar opening at `t`, if REST has it: the last one that does.
fn rest(bars: &[Bar], t: i64) -> Option<Bar> {
    bars.iter().rev().find(|b| b.t == t).copied()
}

/// Sets `k` to `v`, replacing what it held.
fn set(q: &mut Vec<(&'static str, String)>, k: &'static str, v: String) {
    q.retain(|(a, _)| *a != k);
    q.push((k, v));
}

/// Reads a candles answer: its bars from their open time, their mid prices
/// (bid's or ask's where the mid is missing).
fn parse_candles(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Ohlc {
        o: String,
        h: String,
        l: String,
        c: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Candle {
        time: String,
        volume: f64,
        mid: Option<Ohlc>,
        bid: Option<Ohlc>,
        ask: Option<Ohlc>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Candles {
        candles: Vec<Candle>,
        error_message: String,
    }
    let r: Candles = serde_json::from_slice(body)?;
    if !r.error_message.is_empty() {
        bail!("{}", r.error_message);
    }
    let mut out = Vec::with_capacity(r.candles.len());
    for c in r.candles {
        let Some(p) = c.mid.or(c.bid).or(c.ask) else { continue };
        let t = DateTime::parse_from_rfc3339(&c.time).map_err(|e| anyhow!("candle time {}: {e}", rb_lang::go::quote(&c.time)))?;
        let mut b = Bar { t: t.timestamp_millis(), v: c.volume, ..Default::default() };
        for (dst, s) in [(&mut b.o, &p.o), (&mut b.h, &p.h), (&mut b.l, &p.l), (&mut b.c, &p.c)] {
            *dst = s.parse().map_err(|e| anyhow!("candle {}: {e}", c.time))?;
        }
        out.push(b);
    }
    out.sort_by_key(|b| b.t);
    Ok(out)
}

/// One line of the pricing stream that carried a price: the mid of its best bid
/// and ask, and its time in Unix ms.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StreamPrice {
    pub instrument: String,
    pub mid: f64,
    pub at: i64,
}

/// The pricing stream, read a line at a time. A stream that goes silent for a
/// minute is dead: the heartbeats come every five seconds.
struct PriceStream {
    body: BoxStream<'static, rb_net::Result<Bytes>>,
    buf: Vec<u8>,
}

impl PriceStream {
    async fn open(http: &Http, o: &Oanda, codes: &[String]) -> anyhow::Result<Self> {
        if o.account.is_empty() {
            bail!("oanda: no account in the settings");
        }
        let instruments = codes.join(",");
        let q = query(&[("instruments", &instruments)]);
        let url = format!("{}/v3/accounts/{}/pricing/stream?{q}", o.stream_base(), path_escape(&o.account));
        let Streaming { head, mut body } = http.stream(with_auth(Request::get(url), &o.token)).await?;
        if head.status != 200 {
            // The first 300 bytes of the answer say why.
            let mut text = Vec::new();
            while let Some(Ok(chunk)) = body.next().await {
                text.extend_from_slice(&chunk);
                if text.len() >= 300 {
                    break;
                }
            }
            text.truncate(300);
            bail!("{}: {}", status_line(head.status), String::from_utf8_lossy(&text));
        }
        Ok(Self { body, buf: Vec::new() })
    }

    /// The next price, `None` once the stream has ended.
    async fn next(&mut self) -> anyhow::Result<Option<StreamPrice>> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if let Some(p) = parse_price_line(&line)? {
                    return Ok(Some(p));
                }
                continue;
            }
            if self.buf.len() > 4 << 20 {
                bail!("bufio.Scanner: token too long");
            }
            let chunk = match tokio::time::timeout(Duration::from_secs(60), self.body.next()).await {
                Err(_) => bail!("context canceled"),
                Ok(None) => {
                    let line = std::mem::take(&mut self.buf);
                    return if line.is_empty() { Ok(None) } else { parse_price_line(&line) };
                }
                Ok(Some(c)) => c?,
            };
            self.buf.extend_from_slice(&chunk);
        }
    }
}

/// One line of the pricing stream: a price, or a heartbeat.
#[derive(Deserialize, Default)]
#[serde(default)]
struct StreamLine {
    #[serde(rename = "type")]
    kind: String,
    instrument: String,
    time: String,
    bids: Vec<PriceLevel>,
    asks: Vec<PriceLevel>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PriceLevel {
    price: String,
}

impl StreamLine {
    /// The middle of the best bid and ask; a missing side reads as 0.
    fn mid(&self) -> f64 {
        let bid = self.bids.first().map_or(0.0, |l| l.price.parse().unwrap_or(0.0));
        let ask = self.asks.first().map_or(0.0, |l| l.price.parse().unwrap_or(0.0));
        if bid > 0.0 && ask > 0.0 {
            (bid + ask) / 2.0
        } else if bid > 0.0 {
            bid
        } else {
            ask
        }
    }

    /// The price's time in Unix ms, 0 when it came without one.
    fn at(&self) -> i64 {
        DateTime::parse_from_rfc3339(&self.time).map_or(0, |t| t.timestamp_millis())
    }
}

/// Reads a stream line: the price it carries, if it carried one (a heartbeat,
/// or news, carries none).
fn parse_price_line(line: &[u8]) -> anyhow::Result<Option<StreamPrice>> {
    let p: StreamLine = serde_json::from_slice(line)?;
    if p.kind != "PRICE" || p.instrument.is_empty() {
        return Ok(None);
    }
    Ok(Some(StreamPrice { mid: p.mid(), at: p.at(), instrument: p.instrument }))
}

/// Reads a pricing answer, the markets in `want` only.
fn parse_prices(body: &[u8], want: &HashSet<String>) -> anyhow::Result<Vec<Ticker>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Prices {
        prices: Vec<serde_json::Value>,
        error_message: String,
    }
    let r: Prices = serde_json::from_slice(body)?;
    if !r.error_message.is_empty() {
        bail!("{}", r.error_message);
    }
    let mut out = Vec::with_capacity(r.prices.len());
    for raw in r.prices {
        let Ok(p) = serde_json::from_value::<StreamLine>(raw) else { continue };
        if p.instrument.is_empty() || !want.contains(&p.instrument) {
            continue;
        }
        out.push(Ticker { symbol: oanda_name(&p.instrument), last: p.mid(), ..Default::default() });
    }
    out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    Ok(out)
}

/// What OANDA tells of one market.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct OandaInstrument {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    display_name: String,
    pip_location: i32,
}

impl OandaInstrument {
    /// The instrument as OpenBar knows it: its name, what it reads as and the
    /// step of its prices.
    fn symbol(&self) -> Symbol {
        Symbol { name: oanda_name(&self.name), base: self.name.replace('_', ""), tick: pip_tick(self.pip_location), desc: self.display_name.clone(), ..Default::default() }
    }
}

/// The step of prices of a market whose pip is 10 to the `pip_location`.
fn pip_tick(pip_location: i32) -> f64 {
    10f64.powf(f64::from(pip_location))
}

/// Reads the answer to [`oanda_list`]: the account's markets, or the error
/// OANDA answered with.
fn parse_instruments(data: &[u8]) -> anyhow::Result<Vec<OandaInstrument>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct List {
        instruments: Vec<OandaInstrument>,
        error_message: String,
    }
    let r: List = serde_json::from_slice(data)?;
    if !r.error_message.is_empty() {
        bail!("{}", r.error_message);
    }
    Ok(r.instruments)
}

/// Asks for every market the account has, as JSON.
pub async fn oanda_list(http: &Http, o: &Oanda) -> anyhow::Result<Vec<u8>> {
    if o.account.is_empty() {
        bail!("oanda: no account in the settings");
    }
    get_json(http, &o.token, format!("{}/v3/accounts/{}/instruments", o.base(), path_escape(&o.account))).await
}

/// The CFDs that track an index rather than a commodity: OANDA calls both of
/// them CFD.
fn oanda_kind(in_: &OandaInstrument) -> &'static str {
    match in_.kind.as_str() {
        "CURRENCY" => "oanda_forex",
        "METAL" => "oanda_commodity",
        "CFD" => {
            let code = in_.name.split('_').next().unwrap_or_default();
            if OANDA_INDICES.contains(&code) { "oanda_index" } else { "oanda_commodity" }
        }
        _ => "",
    }
}

/// Reads the account's markets as OpenBar's: "Oanda:XAUUSD", gold, with the
/// step of its prices, and the section of the search each is filed under.
pub fn parse_oanda_list(data: &[u8]) -> anyhow::Result<(Vec<Instrument>, HashMap<String, String>)> {
    let list = parse_instruments(data)?;
    let mut out = Vec::with_capacity(list.len() + 2);
    let mut kinds = HashMap::new();
    let mut seen = HashSet::new();
    for in_ in &list {
        if in_.name.is_empty() {
            continue;
        }
        let code = in_.name.replace('_', "");
        seen.insert(code.clone());
        out.push(Instrument { id: oanda_name(&in_.name), code, name: in_.display_name.clone(), tick: pip_tick(in_.pip_location), ..Default::default() });
        let kind = oanda_kind(in_);
        if !kind.is_empty() {
            kinds.insert(oanda_name(&in_.name), kind.to_owned());
        }
    }
    // Gold and silver are charted even where the account does not have them.
    for extra in oanda_extras() {
        if !seen.contains(&extra.code) {
            kinds.insert(extra.id.clone(), "oanda_commodity".to_owned());
            out.push(extra);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((out, kinds))
}

#[async_trait]
impl Feed for Oanda {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, ok) = grouping_of(interval, &OANDA_LENGTHS, LONDON)?;
        if ok {
            return g.klines(self, symbol, end, limit, OANDA_PAGE).await;
        }
        let code = oanda_code(symbol)?;
        let mut in_ = spot_session(symbol).unwrap_or_default();
        if in_.spot.is_zero() || interval != "1d" {
            in_ = Instrument::default();
        }
        let bars = self.candles(&code, oanda_granularity(interval), end, limit.min(OANDA_PAGE), &in_).await?;
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }

    /// Calls `f` for every update of the current bar as the account's pricing
    /// stream brings the mid price. A market the stream does not carry is asked
    /// for its bars every two seconds instead.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, ok) = grouping_of(interval, &OANDA_LENGTHS, LONDON)?;
        if ok {
            return g.stream(self, symbol, f).await;
        }
        if self.ticks(symbol, interval, &mut *f).await.is_ok() {
            return Ok(());
        }
        self.poll(symbol, interval, f).await
    }

    /// The markets of `names`, as the account lists them. OANDA answers a name
    /// it does not trade with a 404, so the whole list is read first.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let codes = names.iter().map(|n| oanda_code(n)).collect::<anyhow::Result<Vec<_>>>()?;
        let list = self.instruments().await?;
        let mut by_name: HashMap<String, OandaInstrument> = HashMap::with_capacity(list.len());
        for in_ in list {
            by_name.insert(in_.name.clone(), in_);
        }
        Ok(codes
            .iter()
            .map(|code| match by_name.get(code) {
                Some(in_) => in_.symbol(),
                // A market the account does not have: OANDA still has its bars,
                // so it is charted, with the extras' own step or none at all.
                None => match oanda_extra(code) {
                    Some(extra) => Symbol { name: extra.id, base: extra.code, tick: extra.tick, desc: extra.name, ..Default::default() },
                    None => Symbol { name: oanda_name(code), base: code.replace('_', ""), ..Default::default() },
                },
            })
            .collect())
    }

    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        oanda_watch(self, symbols, f).await
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for Oanda {
    /// The markets' last mid prices, one request for all of them.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let codes = ids.iter().map(|id| oanda_code(id)).collect::<anyhow::Result<Vec<_>>>()?;
        let joined = codes.join(",");
        let q = query(&[("instruments", &joined)]);
        let url = format!("{}/v3/accounts/{}/pricing?{q}", self.base(), path_escape(&self.account));
        let body = self.do_get(url).await.map_err(|e| anyhow!("oanda quotes: {e}"))?;
        let want: HashSet<String> = codes.into_iter().collect();
        parse_prices(&body, &want)
    }
}

/// Calls `f` with each market's price as the pricing stream brings it, until the
/// stream ends with an error. A stream that fails is asked for its prices every
/// five seconds instead.
pub(crate) async fn oanda_watch(o: &Oanda, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
    let codes = symbols.iter().map(|s| oanda_code(s)).collect::<anyhow::Result<Vec<_>>>()?;
    let streamed: anyhow::Result<()> = async {
        let mut ps = PriceStream::open(&o.http, o, &codes).await?;
        while let Some(p) = ps.next().await? {
            f(Ticker { symbol: oanda_name(&p.instrument), last: p.mid, ..Default::default() });
        }
        Ok(())
    }
    .await;
    if streamed.is_ok() {
        return Ok(());
    }
    let every = o.every_or(Duration::from_secs(5));
    loop {
        for t in o.quotes(symbols).await? {
            f(t);
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use chrono::SecondsFormat;
    use futures_util::stream;
    use parking_lot::Mutex;
    use rb_net::{NetError, Response, Transport, Ws};

    use super::*;

    type RestFn = Arc<dyn Fn(&Request) -> Response + Send + Sync>;
    type StreamFn = Arc<dyn Fn(&Request) -> Streaming + Send + Sync>;

    /// A transport answering REST and the pricing stream by route, the stream in
    /// the pieces the test gives.
    struct Canned {
        rest: RestFn,
        stream: StreamFn,
    }

    #[async_trait]
    impl Transport for Canned {
        async fn send(&self, req: Request) -> rb_net::Result<Response> {
            Ok((self.rest)(&req))
        }
        async fn stream(&self, req: Request) -> rb_net::Result<Streaming> {
            Ok((self.stream)(&req))
        }
        async fn ws(&self, req: Request) -> rb_net::Result<Ws> {
            Err(NetError::Io(format!("no network in tests: {}", req.url)))
        }
    }

    fn oanda_with(rest: impl Fn(&Request) -> Response + Send + Sync + 'static, stream: impl Fn(&Request) -> Streaming + Send + Sync + 'static) -> Oanda {
        let t = Canned { rest: Arc::new(rest), stream: Arc::new(stream) };
        Oanda { http: Http::new(t), token: "tok".into(), account: "ACC".into(), base: "https://oanda.test".into(), stream_base: "https://stream.test".into(), ..Default::default() }
    }

    /// A pricing stream answering `status` with `chunks`, then ending, or
    /// staying open when `pending`.
    fn lines(status: u16, chunks: Vec<String>, pending: bool) -> Streaming {
        let items: Vec<rb_net::Result<Bytes>> = chunks.into_iter().map(|c| Ok(Bytes::from(c))).collect();
        let body = if pending { stream::iter(items).chain(stream::pending()).boxed() } else { stream::iter(items).boxed() };
        Streaming { head: Response::status(status, ""), body }
    }

    fn not_streamed(_: &Request) -> Streaming {
        lines(404, Vec::new(), false)
    }

    fn route(r: &Request) -> (String, Vec<(String, String)>) {
        let u = url::Url::parse(&r.url).unwrap();
        (u.path().to_owned(), u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
    }

    fn arg(q: &[(String, String)], k: &str) -> String {
        q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    fn authorized(r: &Request) -> bool {
        r.get_header("Authorization") == Some("Bearer tok")
    }

    /// The minute three minutes ago, which the candles open at.
    fn at_three_minutes_ago() -> DateTime<Utc> {
        let now = Utc::now().timestamp() / 60 * 60;
        DateTime::from_timestamp(now - 180, 0).unwrap()
    }

    fn candle(at: DateTime<Utc>, i: i64, volume: i64) -> serde_json::Value {
        let (o, h, l, c) = (2650 + i, 2652 + i, 2649 + i, 2651 + i);
        let time = (at + chrono::TimeDelta::minutes(i)).to_rfc3339_opts(SecondsFormat::Nanos, true);
        serde_json::json!({"time": time, "volume": volume, "complete": true, "mid": {"o": o.to_string(), "h": h.to_string(), "l": l.to_string(), "c": c.to_string()}})
    }

    const INSTRUMENTS: &str = r#"{"instruments":[
        {"name":"XAU_USD","type":"METAL","displayName":"Gold/USD","pipLocation":-2,"displayPrecision":3},
        {"name":"EUR_USD","type":"CURRENCY","displayName":"EUR/USD","pipLocation":-5,"displayPrecision":5}]}"#;

    const PRICES: &str = r#"{"prices":[
        {"type":"PRICE","instrument":"EUR_USD","time":"2026-12-05T15:00:00.000000000Z","bids":[{"price":"1.0800"}],"asks":[{"price":"1.0802"}]},
        {"type":"PRICE","instrument":"XAU_USD","time":"2026-12-05T15:00:00.000000000Z","bids":[{"price":"2650.0"}],"asks":[{"price":"2651.0"}]}]}"#;

    /// OANDA as the Go test's server answers it: three minutes of gold, the
    /// account's markets and its pricing.
    fn server_rest(at: DateTime<Utc>) -> impl Fn(&Request) -> Response + Send + Sync + 'static {
        move |r| {
            let (path, q) = route(r);
            match path.as_str() {
                "/v3/instruments/XAU_USD/candles" => {
                    if !authorized(r) {
                        return Response::status(401, "bad token");
                    }
                    assert_eq!(arg(&q, "granularity"), "M1");
                    let candles: Vec<_> = (0..3).map(|i| candle(at, i, 10 + i)).collect();
                    Response::ok(serde_json::json!({"candles": candles}).to_string())
                }
                "/v3/accounts/ACC/instruments" => Response::ok(INSTRUMENTS),
                "/v3/accounts/ACC/pricing" => Response::ok(PRICES),
                _ => Response::status(404, ""),
            }
        }
    }

    fn price_line(instrument: &str, bid: &str, ask: &str, at: DateTime<Utc>) -> String {
        let time = at.to_rfc3339_opts(SecondsFormat::Nanos, true);
        format!(
            "{}\n",
            serde_json::json!({"type": "PRICE", "instrument": instrument, "time": time, "bids": [{"price": bid}], "asks": [{"price": ask}]})
        )
    }

    fn heartbeat(at: DateTime<Utc>) -> String {
        format!("{}\n", serde_json::json!({"type": "HEARTBEAT", "time": at.to_rfc3339_opts(SecondsFormat::Nanos, true)}))
    }

    fn oanda_server(stream: impl Fn(&Request) -> Streaming + Send + Sync + 'static, at: DateTime<Utc>) -> Oanda {
        oanda_with(server_rest(at), stream)
    }

    /// The market's name at OANDA and OpenBar's are each other's back.
    #[tokio::test]
    async fn oanda_names() {
        for (code, name) in [("XAU_USD", "Oanda:XAUUSD"), ("EUR_USD", "Oanda:EURUSD"), ("SPX500_USD", "Oanda:SPX500USD")] {
            assert_eq!(oanda_name(code), name);
            assert_eq!(oanda_code(name).unwrap(), code);
        }
        assert!(oanda_code("XAUUSD").is_err(), "a market without the prefix was read");
    }

    /// A stream that sends only heartbeats, a market that is shut, is stayed on,
    /// not asked about instead.
    #[tokio::test]
    async fn oanda_quiet_stream() {
        let candles = Arc::new(AtomicUsize::new(0));
        let counted = candles.clone();
        let o = oanda_with(
            move |r| {
                if route(r).0 == "/v3/instruments/XAU_USD/candles" {
                    counted.fetch_add(1, Ordering::SeqCst);
                    return Response::ok(r#"{"candles":[]}"#);
                }
                Response::status(404, "")
            },
            |_| {
                let at = Utc::now();
                let chunks = (0..5).map(|_| heartbeat(at)).collect();
                lines(200, chunks, true)
            },
        );
        let mut n = 0;
        let mut f = |_: Bar, _: bool, _: i64| n += 1;
        // The stream never ends on its own: the timeout is what stops it.
        let res = tokio::time::timeout(Duration::from_millis(400), o.stream("Oanda:XAUUSD", "1m", &mut f)).await;
        assert!(res.is_err(), "a quiet stream ended on its own: {res:?}");
        assert_eq!(n, 0, "bars from a quiet stream");
        assert_eq!(candles.load(Ordering::SeqCst), 1, "it asked instead of listening");
    }

    /// Gold's bars come back oldest first, its mid prices read.
    #[tokio::test]
    async fn oanda_bars() {
        let at = at_three_minutes_ago();
        let o = oanda_server(not_streamed, at);
        let bars = o.klines("Oanda:XAUUSD", "1m", 0, 2).await.unwrap();
        assert_eq!(bars.len(), 2);
        let last = bars[bars.len() - 1];
        assert!(last.t == (at + chrono::TimeDelta::minutes(2)).timestamp_millis() && last.c == 2653.0 && last.h == 2654.0 && last.v == 12.0, "the newest bar: {last:?}");
        assert!(o.klines("XAUUSD", "1m", 0, 2).await.is_err(), "a market without the prefix was read");
        let no_token = Oanda { token: String::new(), ..o };
        assert!(no_token.klines("Oanda:XAUUSD", "1m", 0, 2).await.is_err(), "asked without a token");
    }

    /// The pricing stream moves the newest bar of the chart as its price comes.
    #[tokio::test]
    async fn oanda_stream() {
        let at = at_three_minutes_ago();
        let o = oanda_server(
            move |_| {
                let chunks = vec![heartbeat(at), price_line("XAU_USD", "2655.4", "2655.6", at + chrono::TimeDelta::seconds(150))];
                lines(200, chunks, false)
            },
            at,
        );
        let mut got: Vec<Bar> = Vec::new();
        let mut f = |b: Bar, closed: bool, _: i64| {
            assert!(!closed, "a closed bar from a price");
            got.push(b);
        };
        o.stream("Oanda:XAUUSD", "1m", &mut f).await.unwrap();
        assert!(!got.is_empty(), "no bars from the stream");
        let last = got[got.len() - 1];
        assert!(last.c == 2655.5 && last.h == 2655.5 && last.o == 2652.0, "the bar the price moved: {last:?}");
    }

    /// The stream carries prices and no volume: a bar closed as the price crosses
    /// on is the one REST has, its volume and all, so VWAP has something to weigh.
    #[tokio::test]
    async fn oanda_stream_volume() {
        let now = Utc::now().timestamp() / 60 * 60;
        let at = DateTime::from_timestamp(now - 240, 0).unwrap();
        let o = oanda_with(
            move |r| {
                if route(r).0 != "/v3/instruments/XAU_USD/candles" {
                    return Response::status(404, "");
                }
                let candles: Vec<_> = (0..7).map(|i| candle(at, i, 100 + i)).collect();
                Response::ok(serde_json::json!({"candles": candles}).to_string())
            },
            move |_| {
                let chunks = vec![
                    price_line("XAU_USD", "2655.4", "2655.6", at + chrono::TimeDelta::seconds(390)), // inside the last bar the seed read
                    price_line("XAU_USD", "2655.4", "2655.6", at + chrono::TimeDelta::seconds(430)), // on into the next one
                ];
                lines(200, chunks, false)
            },
        );
        let (mut closed, mut open): (Vec<Bar>, Vec<Bar>) = (Vec::new(), Vec::new());
        let mut f = |b: Bar, is_closed: bool, _: i64| {
            if is_closed {
                closed.push(b);
            } else {
                open.push(b);
            }
        };
        o.stream("Oanda:XAUUSD", "1m", &mut f).await.unwrap();
        assert!(closed.len() == 1 && closed[0].t == (at + chrono::TimeDelta::minutes(6)).timestamp_millis() && closed[0].v == 106.0 && closed[0].c == 2657.0, "the bar closed: {closed:?}");
        let last = open[open.len() - 1];
        assert!(last.t == (at + chrono::TimeDelta::minutes(7)).timestamp_millis() && last.v == 0.0, "the bar opened: {last:?}");
    }

    /// The account's markets read as OpenBar's, with the step of their prices.
    #[tokio::test]
    async fn oanda_symbols() {
        let o = oanda_server(not_streamed, at_three_minutes_ago());
        let syms = o.symbols(&["Oanda:XAUUSD".into(), "Oanda:EURUSD".into()]).await.unwrap();
        assert!(syms.len() == 2 && syms[0].tick == 0.01 && syms[0].desc == "Gold/USD" && syms[1].tick == 0.00001, "{syms:?}");
        // A market the account has not: charted all the same, its step unknown.
        let got = o.symbols(&["Oanda:XPTUSD".into()]).await.unwrap();
        assert!(got[0].tick == 0.0 && got[0].name == "Oanda:XPTUSD", "{got:?}");

        let data = oanda_list(&o.http, &o).await.unwrap();
        let (list, kinds) = parse_oanda_list(&data).unwrap();
        let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
        assert!(list.len() == 3 && ids == ["Oanda:EURUSD", "Oanda:XAGUSD", "Oanda:XAUUSD"] && list[1].name == "Silver/USD" && list[2].name == "Gold/USD", "{ids:?}");
        assert!(kinds["Oanda:EURUSD"] == "oanda_forex" && kinds["Oanda:XAUUSD"] == "oanda_commodity", "{kinds:?}");

        // Gold is charted even where the account has no metals at all.
        let (only, only_kinds) = parse_oanda_list(br#"{"instruments":[{"name":"EUR_USD","displayName":"EUR/USD","pipLocation":-5}]}"#).unwrap();
        assert!(only.len() == 3 && only[2].id == "Oanda:XAUUSD" && only[2].alias == "黄金", "{only:?}");
        assert_eq!(only_kinds["Oanda:XAGUSD"], "oanda_commodity");

        // An index CFD files under the indices, a commodity CFD under the commodities.
        let cfd = br#"{"instruments":[{"name":"SPX500_USD","displayName":"US SPX 500","type":"CFD","pipLocation":-1},{"name":"BCO_USD","displayName":"Brent Crude Oil","type":"CFD","pipLocation":-3}]}"#;
        let (_, cfd_kinds) = parse_oanda_list(cfd).unwrap();
        assert!(cfd_kinds["Oanda:SPX500USD"] == "oanda_index" && cfd_kinds["Oanda:BCOUSD"] == "oanda_commodity", "cfd kinds {cfd_kinds:?}");

        // Quotes: the middle of bid and ask, by market.
        let ts = o.quotes(&["Oanda:XAUUSD".into()]).await.unwrap();
        assert!(ts.len() == 1 && ts[0].last == 2650.5, "{ts:?}");
    }

    /// The old prefix still names a market: earlier builds wrote "OANDA:".
    #[test]
    fn oanda_old_prefix() {
        assert!(is_oanda("OANDA:XAUUSD"), "not OANDA's");
        assert_eq!(oanda_code("OANDA:XAUUSD").unwrap(), "XAU_USD");
    }

    /// A spot CFD's daily bars are aligned where its market opens: 18:00 in New
    /// York for the CME's metals, index CFDs and energy; 01:00 in London for
    /// Brent; a currency pair's at midnight in London.
    #[tokio::test]
    async fn oanda_spot_daily_alignment() {
        let seen: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        let log = seen.clone();
        let o = oanda_with(
            move |r| {
                let (path, q) = route(r);
                let code = path.trim_start_matches("/v3/instruments/").trim_end_matches("/candles").to_owned();
                let spec = format!("{} {} {}", arg(&q, "granularity"), arg(&q, "dailyAlignment"), arg(&q, "alignmentTimezone"));
                log.lock().insert(code, spec);
                Response::ok(r#"{"candles":[{"time":"2026-12-17T23:00:00Z","volume":1,"complete":true,"mid":{"o":"1","h":"2","l":"1","c":"1"}}]}"#)
            },
            not_streamed,
        );
        for sym in ["Oanda:XAUUSD", "Oanda:SPX500USD", "Oanda:EURUSD", "Oanda:WTICOUSD", "Oanda:NATGASUSD", "Oanda:XCUUSD", "Oanda:BCOUSD"] {
            o.klines(sym, "1d", 0, 1).await.unwrap();
        }
        let want = [
            ("XAU_USD", "D 18 America/New_York"),
            ("SPX500_USD", "D 18 America/New_York"),
            ("EUR_USD", "D 0 Europe/London"),
            ("WTICO_USD", "D 18 America/New_York"),
            ("NATGAS_USD", "D 18 America/New_York"),
            ("XCU_USD", "D 18 America/New_York"),
            ("BCO_USD", "D 1 Europe/London"),
        ];
        let seen = seen.lock();
        for (code, spec) in want {
            assert_eq!(seen.get(code).map(String::as_str), Some(spec), "{code} daily bars");
        }
    }

    #[test]
    fn every_bar_length_has_its_granularity() {
        for k in OANDA_LENGTHS {
            assert!(!oanda_granularity(k).is_empty(), "{k}");
        }
        assert_eq!(oanda_granularity("1M"), "M");
    }

    #[test]
    fn a_pricing_error_is_told() {
        let e = parse_prices(br#"{"errorMessage":"Insufficient authorization"}"#, &HashSet::new()).unwrap_err();
        assert_eq!(e.to_string(), "Insufficient authorization");
    }
}
