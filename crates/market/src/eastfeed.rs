//! Eastmoney's quotes, as its site has them (eastfeed.go): push2his the bars,
//! push2 the prices, both from China without a proxy. A shares come 3 seconds
//! late, Hong Kong's at once. It keeps a month and a half of minutes (a day of
//! 1-minute bars) and the days and weeks since a market listed. Neither streams
//! the way Binance does: OpenBar asks again every few seconds, as its site
//! does.

use std::{any::Any, collections::HashMap, sync::LazyLock, time::Duration};

use anyhow::Context as _;
use async_trait::async_trait;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};
use parking_lot::Mutex;
use rb_lang::go::{max, min, quote};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::Instant;

use crate::{
    adjustment::PriceAdjustment,
    ashare::{AShareSource, is_a_share},
    binance::{Symbol, Ticker},
    eastmoney::Eastmoney,
    feed::{Feed, OnBar, OnTicker, Quoter},
    instrument::{Instrument, instrument_of},
    interval::{Interval, calendar_grouping, local, local_ms, parse_interval},
    listed::{SHANGHAI, is_eastmoney},
    market::{Bar, get, null_default, query},
    rest::{StatusError, status_error},
};

const EAST_HIS_BASE: &str = "https://push2his.eastmoney.com";
const EAST_PUSH_BASE: &str = "https://push2.eastmoney.com";

// Eastmoney shuts out an address that asks too much: its quote servers hang
// up on it, for an hour or more, and asking meanwhile may keep it shut. So
// after a request fails OpenBar stops asking for a while, a minute at first,
// doubling to a quarter of an hour, and asks again once that is over; one
// that comes through ends the rest. Each server rests apart: push2 (the
// prices) hangs up far more often than push2his (the bars), and one does not
// shut the other (measured 2026-12-02: push2's stock/get 0 of 8 requests
// answered while push2his answered 3 of 8, interleaved). The search, on
// another server, is apart too. Requests go out EAST_GAP apart at least, so
// that eight charts of A shares opening at once, or following their bars, do
// not ask all together. While Eastmoney does not answer, Tencent does
// (tencent.rs).
const EAST_REST: Duration = Duration::from_secs(60);
const EAST_REST_MAX: Duration = Duration::from_secs(15 * 60);
// Most tests ask a fake Eastmoney many times over: no gap for them.
const EAST_GAP: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 200 });

/// What a request gets while OpenBar rests from asking Eastmoney.
pub const ERR_EASTMONEY_RESTING: &str = "东方财富暂时拒绝了这台电脑的请求（问得太频繁会被封一阵），OpenBar 先歇几分钟再问";

/// [`ERR_EASTMONEY_RESTING`], perhaps with what Tencent or TDX said after it.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct EastmoneyResting(pub String);

/// Whether `err` is Eastmoney's rest (Go's `errors.Is(err, ErrEastmoneyResting)`).
pub fn is_eastmoney_resting(err: &anyhow::Error) -> bool {
    err.chain().any(|e| e.is::<EastmoneyResting>()) || err.downcast_ref::<EastmoneyResting>().is_some()
}

// `first` and then `more`, still known for what `first` was (Go's
// fmt.Errorf("%w; …")).
pub(crate) fn followed(first: anyhow::Error, more: String) -> anyhow::Error {
    let text = format!("{first:#}{more}");
    if is_eastmoney_resting(&first) {
        EastmoneyResting(text).into()
    } else if let Some(se) = status_error(&first) {
        StatusError { code: se.code, text, retry_after: se.retry_after }.into()
    } else {
        anyhow::anyhow!(text)
    }
}

pub(crate) struct Gate {
    until: Option<Instant>,
    wait: Duration,
    next: Option<Instant>, // when the next request may go
    pub(crate) gap: Duration,
    pub(crate) rest: Duration,
    pub(crate) rest_max: Duration,
}

impl Default for Gate {
    fn default() -> Self {
        Self { until: None, wait: Duration::ZERO, next: None, gap: EAST_GAP, rest: EAST_REST, rest_max: EAST_REST_MAX }
    }
}

// By the server's base URL.
pub(crate) static EAST_GATES: LazyLock<Mutex<HashMap<String, Gate>>> = LazyLock::new(Default::default);

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_NOW: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

// The clock `pace` goes by, Unix ms.
fn east_now() -> i64 {
    #[cfg(test)]
    if let Some(t) = TEST_NOW.get() {
        return t;
    }
    chrono::Utc::now().timestamp_millis()
}

/// How OpenBar's bars of an interval are made of Eastmoney's of `klt`
/// (minutes; 101 days, 102 weeks, 103 months): as they are, or `n` steps of
/// them to one from each part of the day's open (`Instrument::starts`).
#[derive(Debug, Clone, Copy, Default)]
struct EastPlan {
    klt: u32,
    step: Duration,
    n: usize,
}

impl EastPlan {
    fn grouped(self) -> bool {
        self.n > 0
    }
}

/// `interval`'s plan: the fixed ones, or for minutes or hours of the user's
/// own, of 5 minutes where they divide it, else of minutes, from each part of
/// the day's open.
fn east_plan_of(interval: &str) -> Option<EastPlan> {
    let as_is = |klt| EastPlan { klt, ..Default::default() };
    let of = |klt, step_min: u64, n| EastPlan { klt, step: Duration::from_secs(step_min * 60), n };
    Some(match interval {
        "1m" => as_is(1),
        "3m" => of(1, 1, 3),
        "5m" => as_is(5),
        "15m" => as_is(15),
        "30m" => as_is(30),
        "1h" => of(5, 60, 1),
        "2h" => of(5, 60, 2),
        "4h" => of(5, 60, 4),
        "12h" => of(5, 60, 12),
        "1d" => as_is(101),
        "1w" => as_is(102),
        "1M" => as_is(103),
        _ => {
            let iv = parse_interval(interval).filter(Interval::intraday)?;
            let klt = if iv.ms() % 300_000 == 0 { 5 } else { 1 };
            EastPlan { klt, step: Duration::from_millis(iv.ms() as u64), n: 1 }
        }
    })
}

/// How many minute bars of a klt are asked for at once: all there are, a day
/// of 1 minute (240 in Shanghai, 330 in Hong Kong), a month and a half of 5,
/// 15 and 30 (about 1,600, 550 and 280 in Hong Kong). Asking for more than
/// there could be looks like scraping to Eastmoney, which shuts out who does.
fn east_minutes(klt: u32) -> usize {
    match klt {
        1 => 400,
        5 => 2500,
        15 => 900,
        30 => 500,
        _ => 0,
    }
}

/// A number Eastmoney writes plain or quoted, 0 where it has "-" or nothing.
pub(crate) fn number(raw: &Value) -> f64 {
    let v = match raw {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    };
    v.filter(|v| !v.is_nan()).unwrap_or(0.0)
}

/// The day a bar of `klt` dated `d` opens: a week's (102) on its Monday, a
/// month's (103) on its 1st, a day's on `d`.
pub(crate) fn period_start(d: NaiveDate, klt: u32) -> NaiveDate {
    match klt {
        102 => d - chrono::TimeDelta::days(i64::from(d.weekday().num_days_from_monday())),
        103 => d.with_day(1).unwrap_or(d),
        _ => d,
    }
}

/// `t` (Unix ms) less the midnight before it on `in_`'s clock.
pub(crate) fn time_of_day(in_: &Instrument, t: i64) -> Duration {
    let n = local(in_.clock(), t);
    Duration::from_secs(u64::from(n.num_seconds_from_midnight())) + Duration::from_nanos(u64::from(n.nanosecond()))
}

impl Instrument {
    /// Whether its market trades at `t` (Unix ms), or is about to or has just:
    /// a weekday, from 5 minutes before a part of the day opens to 15 after it
    /// closes (the auctions, and the last bars settling). Holidays are not
    /// known.
    pub(crate) fn trading(&self, t: i64) -> bool {
        if matches!(local(self.clock(), t).weekday(), Weekday::Sat | Weekday::Sun) {
            return false;
        }
        let tod = time_of_day(self, t).as_millis() as i64;
        self.sessions()
            .iter()
            .any(|s| tod >= s.open.as_millis() as i64 - 300_000 && tod < s.close.as_millis() as i64 + 900_000)
    }

    /// Reads Eastmoney's bars, "2026-10-29 09:35,open,close,high,low,volume":
    /// a minute bar stamped in Beijing time at its end, a day by its date, a
    /// week or a month by its last trading day's. OpenBar's open at their
    /// beginnings: 9:30, a day at its market's opening, a week at its
    /// Monday's, a month at its 1st's. Shanghai's and Shenzhen's volumes come
    /// in lots of 100 shares.
    fn east_bars(&self, lines: &[String], klt: u32) -> anyhow::Result<Vec<Bar>> {
        let lot = if self.loc == Some(SHANGHAI) { 100.0 } else { 1.0 };
        let mut out = Vec::with_capacity(lines.len());
        for l in lines {
            let bad = || anyhow::anyhow!("bar {}", quote(l));
            let f: Vec<&str> = l.split(',').collect();
            if f.len() < 6 {
                return Err(bad());
            }
            let mut v = [0.0f64; 5];
            for (x, s) in v.iter_mut().zip(&f[1..]) {
                *x = s.parse().map_err(|_| bad())?;
            }
            let t = if klt >= 101 {
                let d = NaiveDate::parse_from_str(f[0], "%Y-%m-%d").map_err(|_| bad())?;
                local_ms(self.clock(), period_start(d, klt).and_time(NaiveTime::MIN)) + self.opens.as_millis() as i64
            } else {
                let e = NaiveDateTime::parse_from_str(f[0], "%Y-%m-%d %H:%M").map_err(|_| bad())?;
                local_ms(SHANGHAI, e) - i64::from(klt) * 60_000
            };
            out.push(Bar { t, o: v[0], c: v[1], h: v[2], l: v[3], v: v[4] * lot, buy: 0.0 });
        }
        Ok(out)
    }

    /// Merges bars into longer ones beginning at `starts`
    /// (`Instrument::starts`) as TradingView makes them: 5 minutes into hours
    /// or 4 hours, from each part of the day's open, the last of a part
    /// shorter (Hong Kong's 11:30 to noon). A group whose first bars are not
    /// among `bars` is left out.
    pub(crate) fn group(&self, bars: &[Bar], starts: &[Duration]) -> Vec<Bar> {
        if starts.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Bar> = Vec::new();
        let mut partial = -1;
        for (i, &b) in bars.iter().enumerate() {
            let key = self.bucket(b.t, starts);
            if i == 0 && key < b.t {
                partial = key;
            }
            if key == partial {
                continue;
            }
            match out.last_mut() {
                Some(o) if o.t == key => {
                    (o.h, o.l, o.c, o.v) = (max(o.h, b.h), min(o.l, b.l), b.c, o.v + b.v);
                }
                _ => out.push(Bar { t: key, ..b }),
            }
        }
        out
    }

    /// When the bar of `starts` holding `t` began.
    fn bucket(&self, t: i64, starts: &[Duration]) -> i64 {
        let loc = self.clock();
        let day = local_ms(loc, local(loc, t).date_naive().and_time(NaiveTime::MIN));
        let mut s = starts[0];
        for &x in starts {
            if day + x.as_millis() as i64 <= t {
                s = x;
            }
        }
        day + s.as_millis() as i64
    }
}

// The bars not after `end`; all of them for 0.
fn up_to(mut bars: Vec<Bar>, end: i64) -> Vec<Bar> {
    if end > 0 {
        bars.retain(|b| b.t <= end);
    }
    bars
}

// The newest `limit`.
fn newest(mut bars: Vec<Bar>, limit: usize) -> Vec<Bar> {
    bars.drain(..bars.len().saturating_sub(limit));
    bars
}

#[derive(Deserialize)]
struct Answer<T> {
    #[serde(default = "Option::default")]
    data: Option<T>,
}

#[derive(Deserialize)]
struct KlineData {
    #[serde(default, deserialize_with = "null_default")]
    klines: Vec<String>,
}

#[derive(Deserialize)]
struct QuoteData {
    #[serde(default, deserialize_with = "null_default")]
    diff: Vec<QuoteRow>,
}

#[derive(Deserialize)]
struct QuoteRow {
    #[serde(default, rename = "f2")]
    last: Value,
    #[serde(default, rename = "f12", deserialize_with = "null_default")]
    code: String,
    #[serde(default, rename = "f13", deserialize_with = "null_default")]
    market: i64,
    #[serde(default, rename = "f18")]
    before: Value,
}

#[derive(Deserialize)]
struct SymbolData {
    #[serde(default, rename = "f58", deserialize_with = "null_default")]
    name: String,
    #[serde(default, rename = "f59", deserialize_with = "null_default")]
    decimals: i32,
}

impl Eastmoney {
    pub(crate) fn his(&self) -> String {
        if self.his.is_empty() { EAST_HIS_BASE.into() } else { self.his.clone() }
    }

    pub(crate) fn push(&self) -> String {
        if self.push.is_empty() { EAST_PUSH_BASE.into() } else { self.push.clone() }
    }

    /// `every` where it is set; otherwise manual TDX polls every 15 seconds
    /// because its TCP connections are not reused. HTTP providers and Auto use
    /// 5 seconds.
    pub(crate) fn every(&self) -> Duration {
        if !self.every.is_zero() {
            self.every
        } else if self.a_share_source == AShareSource::Tdx {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(5)
        }
    }

    /// [`Self::every`] while any market in `ins` trades at `now`, or 12 times
    /// that when all are closed. Without A shares, the TDX setting keeps HTTP
    /// defaults.
    pub(crate) fn pace(&self, ins: &[Instrument], now: i64) -> Duration {
        let every = if self.a_share_source == AShareSource::Tdx && !ins.iter().any(|i| is_a_share(&i.id)) {
            self.with_source(AShareSource::Auto).every()
        } else {
            self.every()
        };
        if ins.iter().any(|i| i.trading(now)) { every } else { 12 * every }
    }

    pub(crate) fn with_source(&self, a_share_source: AShareSource) -> Self {
        Self { a_share_source, ..self.clone() }
    }

    // The source chosen is for mainland stocks and indices only.
    fn for_market(&self, symbol: &str) -> Self {
        if is_a_share(symbol) { self.clone() } else { self.with_source(AShareSource::Auto) }
    }

    /// Asks `base` + `path`, unless OpenBar rests from that server, a gap after
    /// the request before at least, and rests after a request that fails (not
    /// one whose future is dropped).
    pub(crate) async fn fetch(&self, base: &str, path: &str) -> anyhow::Result<Vec<u8>> {
        let now = Instant::now();
        let at = {
            let mut gates = EAST_GATES.lock();
            let g = gates.entry(base.to_owned()).or_default();
            if g.until.is_some_and(|u| now < u) {
                return Err(EastmoneyResting(ERR_EASTMONEY_RESTING.into()).into());
            }
            let at = g.next.filter(|&n| n > now).unwrap_or(now);
            g.next = Some(at + g.gap);
            at
        };
        if at > now {
            tokio::time::sleep_until(at).await;
        }
        let body = get(&self.http, &format!("{base}{path}")).await;
        let mut gates = EAST_GATES.lock();
        let g = gates.entry(base.to_owned()).or_default();
        match &body {
            Ok(_) => g.wait = Duration::ZERO,
            Err(_) => {
                g.wait = (g.wait * 2).max(g.rest).min(g.rest_max);
                g.until = Some(Instant::now() + g.wait);
            }
        }
        body
    }

    fn market(&self, symbol: &str) -> anyhow::Result<Instrument> {
        instrument_of(symbol)
            .filter(|_| is_eastmoney(symbol))
            .ok_or_else(|| anyhow::anyhow!("eastmoney: no market {}", quote(symbol)))
    }

    /// [`Feed::klines`]' bars from Eastmoney, grouped as `p` says, the ones
    /// after `end` not yet left out.
    async fn east_klines(&self, in_: &Instrument, p: EastPlan, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let mut bars = if p.klt < 101 {
            let n = east_minutes(p.klt);
            let bars = self.klines_of(in_, p.klt, "20500101", n).await?;
            if p.grouped() && bars.len() == n { in_.whole_days(bars) } else { bars }
        } else {
            // A page of days, weeks or months dated up to end's day, the one
            // opening after end (that day's own) left out later.
            let day = if end > 0 { local(in_.clock(), end).format("%Y%m%d").to_string() } else { "20500101".into() };
            self.klines_of(in_, p.klt, &day, limit + 1).await?
        };
        if p.grouped() {
            bars = in_.group(&bars, &in_.starts(p.step, p.n));
        }
        Ok(bars)
    }

    /// Asks for `lmt` of `in_`'s bars of `klt` dated up to `day` (YYYYMMDD).
    async fn klines_of(&self, in_: &Instrument, klt: u32, day: &str, lmt: usize) -> anyhow::Result<Vec<Bar>> {
        let unit = if klt >= 101 { 'd' } else { 'm' };
        let fqt = match self.effective_adjustment(&in_.id, Interval::new(1, unit)) {
            PriceAdjustment::Backward => "2",
            PriceAdjustment::None => "0",
            PriceAdjustment::Forward => "1",
        };
        let (klt_s, lmt) = (klt.to_string(), lmt.to_string());
        let q = query(&[
            ("secid", &in_.ticker),
            ("fields1", "f1,f2,f3"),
            ("fields2", "f51,f52,f53,f54,f55,f56"),
            ("klt", &klt_s),
            ("fqt", fqt),
            ("end", day),
            ("lmt", &lmt),
        ]);
        let ctx = || format!("eastmoney {}", in_.code);
        let body = self.fetch(&self.his(), &format!("/api/qt/stock/kline/get?{q}")).await.with_context(ctx)?;
        let r: Answer<KlineData> = serde_json::from_slice(&body).with_context(ctx)?;
        let Some(data) = r.data else { anyhow::bail!("eastmoney: no market {} ({})", in_.code, in_.ticker) };
        in_.east_bars(&data.klines, klt).with_context(ctx)
    }

    /// Quotes from Eastmoney, fifty to a request.
    async fn east_quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut by_secid = HashMap::new();
        let mut secids = Vec::new();
        for id in ids {
            if let Some(in_) = instrument_of(id).filter(|_| is_eastmoney(id)) {
                secids.push(in_.ticker.clone());
                by_secid.insert(in_.ticker, id.clone());
            }
        }
        let mut out = Vec::new();
        for chunk in secids.chunks(50) {
            let q = query(&[("fltt", "2"), ("secids", &chunk.join(",")), ("fields", "f2,f12,f13,f18")]);
            let body = self.fetch(&self.push(), &format!("/api/qt/ulist.np/get?{q}")).await.context("eastmoney quotes")?;
            let r: Answer<QuoteData> = serde_json::from_slice(&body).context("eastmoney quotes")?;
            let Some(data) = r.data else { continue };
            for d in data.diff {
                let last = number(&d.last);
                let Some(id) = by_secid.get(&format!("{}.{}", d.market, d.code)) else { continue };
                if last <= 0.0 {
                    continue; // "-": suspended, or not yet traded
                }
                let before = number(&d.before);
                let open = if before > 0.0 { before } else { last };
                out.push(Ticker { symbol: id.clone(), open, last, ..Default::default() });
            }
        }
        Ok(out)
    }

    async fn east_symbol(&self, in_: &Instrument) -> anyhow::Result<Symbol> {
        let q = query(&[("secid", &in_.ticker), ("fltt", "2"), ("fields", "f57,f58,f59")]);
        let ctx = || format!("eastmoney {}", in_.code);
        let body = self.fetch(&self.push(), &format!("/api/qt/stock/get?{q}")).await.with_context(ctx)?;
        let r: Answer<SymbolData> = serde_json::from_slice(&body).with_context(ctx)?;
        let Some(data) = r.data.filter(|d| !d.name.is_empty()) else {
            anyhow::bail!("eastmoney: no market {} ({})", in_.code, in_.ticker)
        };
        Ok(Symbol {
            name: in_.id.clone(),
            base: in_.code.clone(),
            tick: 10f64.powf(-f64::from(data.decimals)),
            desc: if in_.name.is_empty() { data.name } else { in_.name.clone() },
            ..Default::default()
        })
    }

    // Klines in auto mode, and for Hong Kong: Eastmoney, then Tencent, then
    // TDX for what is missing.
    async fn auto_klines(&self, in_: &Instrument, interval: &str, p: EastPlan, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (mut bars, mut err) = match self.east_klines(in_, p, end, limit).await {
            Ok(b) => (up_to(b, end), None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let mainland = in_.loc == Some(SHANGHAI) && p.klt < 101;
        // Eastmoney has an A share's newest minutes only (east_minutes): the
        // ones before its first, or all while it does not answer, are
        // Tencent's, which keeps more.
        if self.tencent().is_some() && (err.is_some() || bars.len() < limit && mainland) {
            let before = bars.first().map_or(end, |b| b.t - 1);
            match self.tencent_klines(in_, interval, before, limit.saturating_sub(bars.len())).await {
                Ok(older) => {
                    let mut older = up_to(older, before);
                    older.append(&mut bars);
                    (bars, err) = (older, None);
                }
                Err(terr) => err = err.map(|e| followed(e, format!("; tencent: {terr:#}"))),
            }
        }
        if crate::tdx_history::tdx_plan_of(interval).is_some() && mainland && self.has_tdx() && (err.is_some() || bars.len() < limit) {
            let before = bars.first().map_or(end, |b| b.t - 1);
            let history = self.tdx_period_klines(in_, interval, before, limit.saturating_sub(bars.len()));
            let older = tokio::time::timeout(crate::tdx::TDX_TIMEOUT, history)
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("context deadline exceeded")));
            match older {
                Ok(mut older) => {
                    older.append(&mut bars);
                    (bars, err) = (older, None);
                }
                Err(terr) if bars.is_empty() => {
                    err = Some(match err {
                        Some(e) => followed(e, format!("; intraday history: {terr:#}")),
                        None => terr.context("intraday history"),
                    });
                }
                Err(_) => {}
            }
        }
        match err {
            Some(e) => Err(e),
            None => Ok(newest(bars, limit)),
        }
    }
}

#[async_trait]
impl Feed for Eastmoney {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let in_ = self.market(symbol)?;
        let e = self.for_market(symbol);
        if limit == 0 {
            return Ok(Vec::new());
        }
        if let Some(g) = calendar_grouping(interval, in_.clock()) {
            return g.klines(&e, symbol, end, limit, 5000).await;
        }
        let p = east_plan_of(interval).ok_or_else(|| anyhow::anyhow!("eastmoney: no {interval} bars"))?;
        let selected = match e.a_share_source {
            AShareSource::Auto => return e.auto_klines(&in_, interval, p, end, limit).await,
            AShareSource::Eastmoney => e.east_klines(&in_, p, end, limit).await,
            AShareSource::Tencent => e.tencent_klines(&in_, interval, end, limit).await,
            AShareSource::Tdx => e.tdx_period_klines(&in_, interval, end, limit).await,
        }?;
        Ok(newest(up_to(selected, end), limit))
    }

    /// Polls the newest two bars using the selected A-share provider, or
    /// Eastmoney with Tencent fallback in auto mode and for Hong Kong.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let in_ = self.market(symbol)?;
        let e = self.for_market(symbol);
        if let Some(g) = calendar_grouping(interval, in_.clock()) {
            return g.stream(&e, symbol, f).await;
        }
        let p = east_plan_of(interval).ok_or_else(|| anyhow::anyhow!("eastmoney: no {interval} bars"))?;
        // Two days of 5 minutes and more: the newest whole groups.
        let lmt = if p.grouped() { 200 } else { 2 };
        loop {
            let now = chrono::Utc::now().timestamp_millis();
            let bars = if e.a_share_source != AShareSource::Auto {
                e.klines(symbol, interval, 0, 2).await
            } else {
                e.or_tencent(
                    async {
                        let bars = e.klines_of(&in_, p.klt, "20500101", lmt).await?;
                        Ok(if p.grouped() { in_.group(&bars, &in_.starts(p.step, p.n)) } else { bars })
                    },
                    e.tencent_klines(&in_, interval, 0, 2),
                )
                .await
            };
            for b in newest(bars.context("market stream")?, 2) {
                f(b, false, now);
            }
            tokio::time::sleep(e.pace(std::slice::from_ref(&in_), east_now())).await;
        }
    }

    /// Looks markets up: their Chinese names and how many decimals their
    /// prices take.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut out = Vec::new();
        for n in names {
            let in_ = self.market(n)?;
            let provider = self.for_market(n);
            out.push(match provider.a_share_source {
                AShareSource::Tdx => Symbol {
                    name: in_.id.clone(),
                    base: in_.code.clone(),
                    tick: in_.tick,
                    desc: [&in_.name, &in_.alias, &in_.code].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default(),
                    ..Default::default()
                },
                AShareSource::Eastmoney => provider.east_symbol(&in_).await?,
                AShareSource::Tencent => provider.tencent_symbol(&in_).await?,
                AShareSource::Auto => provider.or_tencent(self.east_symbol(&in_), provider.tencent_symbol(&in_)).await?,
            });
        }
        Ok(out)
    }

    /// Calls `f` with each market's quote every few seconds, until a request
    /// fails.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let ins: Vec<Instrument> = symbols.iter().filter(|s| is_eastmoney(s)).filter_map(|s| instrument_of(s)).collect();
        loop {
            for t in self.quotes(symbols).await? {
                f(t);
            }
            tokio::time::sleep(self.pace(&ins, east_now())).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for Eastmoney {
    /// Each market's price and its last session's close.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        if self.a_share_source == AShareSource::Auto {
            return self.or_tencent(self.east_quotes(ids), self.tencent_quotes(ids)).await;
        }
        let (ashare, other): (Vec<String>, Vec<String>) = ids.iter().cloned().partition(|id| is_a_share(id));
        let mut out = match self.a_share_source {
            AShareSource::Eastmoney => self.east_quotes(&ashare).await?,
            AShareSource::Tencent => self.tencent_quotes(&ashare).await?,
            _ => self.tdx_quotes(&ashare).await?,
        };
        let auto = self.with_source(AShareSource::Auto);
        out.extend(auto.or_tencent(auto.east_quotes(&other), auto.tencent_quotes(&other)).await?);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "eastfeed_tests.rs"]
pub(crate) mod tests;
