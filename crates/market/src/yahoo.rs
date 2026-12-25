//! Yahoo Finance (yahoo.go). `Instrument` and its sessions are in
//! instrument.rs.
//!
//! Yahoo reads the chart, spark and search endpoints behind Yahoo Finance's own
//! pages, for CME futures, US stocks and currency pairs. They need no key, are
//! not a published API, and can change or throttle without notice. From mainland
//! China they take a proxy (the system's, like binance.com's).
//!
//! CME futures come 10 minutes late: Yahoo has no licence to show them live, and
//! no free source does. The prices are the exchange's own trades, on the
//! contract's tick; mainland portals' live futures prices are smoothed estimates
//! instead, off by points.

use std::{
    any::Any,
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use async_trait::async_trait;
use chrono::{Datelike, NaiveDate, NaiveTime, TimeDelta, Timelike, Utc};
use chrono_tz::Tz;
use rb_net::{Http, NetError};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    backup::Backup,
    binance::{Symbol, Ticker},
    europe::eu_of_ticker,
    feed::*,
    instrument::{ExtQuote, Instrument, NEW_YORK, Session, instrument_of, is_us_stock, is_yahoo, since_midnight},
    interval::{local, local_ms, parse_interval},
    listed::{SEOUL, TOKYO},
    market::{Bar, get, null_default, path_escape, query},
};

/// How long Yahoo is left alone after a failed request. It answers 429 for a
/// while once it has throttled an address; asking again at once from every
/// chart only keeps it shut.
const COOL_OFF: Duration = Duration::from_secs(15 * 60);

/// Shared by the copies the app hands to its charts: once Yahoo has failed,
/// they all go to the backup for a while rather than retry a throttled
/// endpoint on every frame.
#[derive(Debug, Default)]
pub struct YahooRest {
    until: parking_lot::Mutex<Option<Instant>>,
}

impl YahooRest {
    fn resting(&self) -> bool {
        self.until.lock().is_some_and(|u| Instant::now() < u)
    }

    fn fail(&self) {
        *self.until.lock() = Some(Instant::now() + COOL_OFF);
    }

    fn passed(&self) {
        *self.until.lock() = None;
    }
}

#[derive(Clone, Default)]
pub struct Yahoo {
    pub http: Http,
    /// The endpoints' host, "" for Yahoo's.
    pub base: String,
    /// How often Stream and Watch ask, 0 for 5 and 10 seconds.
    pub every: Duration,
    /// Takes over when one of Yahoo's own requests fails. `new` installs
    /// Sina/Naver/Cboe; tests of Yahoo itself leave it out.
    pub backup: Option<Arc<dyn YahooBackup>>,
    pub rest: Option<Arc<YahooRest>>,
    /// Keeps a future's intraday bars to the regular trading hours, 8:30 to
    /// 15:15 in Chicago (9:30 to 16:15 New York time), as TradingView's RTH
    /// does for every CME, CBOT, NYMEX and COMEX contract; without it they
    /// cover the whole electronic session (ETH). Days and weeks are the same
    /// either way.
    pub rth: bool,
    /// Adds a US stock's pre-market (4:00 to 9:30 New York time) and
    /// after-hours (16:00 to 20:00) to its intraday bars, as TradingView's ETH
    /// does. Yahoo has nothing from 20:00 to 4:00, and gives the bars outside
    /// the regular hours no volume.
    pub eth: bool,
}

const YAHOO_BASE: &str = "https://query1.finance.yahoo.com";

/// A bar size of Yahoo's: its name, how far back it goes and how much one
/// request may span, in ms.
#[derive(Debug)]
pub(crate) struct YahooInterval {
    name: &'static str,
    pub(crate) ms: i64,   // of Yahoo's bars
    back: i64, // 0: all the history there is
    span: i64, // 0: no limit
}

const DAY: i64 = 86_400_000;

// Yahoo keeps 1-minute bars for 30 days, 7 to a request, 5 to 30 minutes for
// 60 days and hours for 730; the limits are checked against its clock, so a
// day short of them.
static YAHOO_INTERVALS: [YahooInterval; 8] = [
    YahooInterval { name: "1m", ms: 60_000, back: 29 * DAY, span: 7 * DAY },
    YahooInterval { name: "5m", ms: 300_000, back: 59 * DAY, span: 0 },
    YahooInterval { name: "15m", ms: 900_000, back: 59 * DAY, span: 0 },
    YahooInterval { name: "30m", ms: 1_800_000, back: 59 * DAY, span: 0 },
    YahooInterval { name: "1h", ms: 3_600_000, back: 729 * DAY, span: 0 },
    YahooInterval { name: "1d", ms: DAY, back: 0, span: 0 },
    YahooInterval { name: "1wk", ms: 7 * DAY, back: 0, span: 0 },
    YahooInterval { name: "1mo", ms: 30 * DAY, back: 0, span: 0 },
];

fn yahoo_interval(name: &str) -> Option<&'static YahooInterval> {
    YAHOO_INTERVALS.iter().find(|i| i.name == name)
}

/// The longest of Yahoo's intraday bars whose length `fits`, and how many of
/// them make `size` ms.
fn made_of(size: i64, fits: impl Fn(i64) -> bool) -> Option<(&'static YahooInterval, usize)> {
    ["1h", "30m", "15m", "5m", "1m"]
        .iter()
        .filter_map(|n| yahoo_interval(n))
        .find(|s| size % s.ms == 0 && fits(s.ms))
        .map(|s| (s, (size / s.ms) as usize))
}

/// When the session holding a time began, by the plan's rule.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Start {
    Session, // the instrument's
    Eth,
    Rth,
}

/// How OpenBar's bars of a size are made from Yahoo's: from its bars of `src`,
/// `group` of them to one (1: as they are) counting from `start`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BarPlan {
    pub(crate) src: &'static YahooInterval,
    group: usize,
    start: Start,
    /// Of Yahoo's bars only those of a future's regular hours are taken.
    rth: bool,
    prepost: bool, // a US stock's hours before and after the regular ones too
}

impl BarPlan {
    /// The plan's bars' length, in ms.
    pub(crate) fn size(&self) -> i64 {
        self.src.ms * self.group as i64
    }

    pub(crate) fn start(&self, i: &Instrument, t: i64) -> i64 {
        match self.start {
            Start::Session => i.session_start(t),
            Start::Eth => eth_start(t),
            Start::Rth => rth_start(t),
        }
    }

    pub(crate) fn keeps(&self, t: i64) -> bool {
        !self.rth || in_rth(t)
    }

    fn group(&self, i: &Instrument, bars: &[Bar], from: i64) -> Vec<Bar> {
        group_bars(bars, self.group, self.src.ms, &|t| self.start(i, t), from)
    }
}

// The regular trading hours of CME's contracts, New York time: 9:30 to 16:15.
const RTH_OPEN: i64 = (9 * 60 + 30) * 60_000;
const RTH_CLOSE: i64 = (16 * 60 + 15) * 60_000;

/// Whether a bar opening at `t` (Unix ms) is in a future's regular trading
/// hours.
pub fn in_rth(t: i64) -> bool {
    (RTH_OPEN..RTH_CLOSE).contains(&since_midnight(t))
}

/// `h`:`m` New York time on the day holding `t`.
fn new_york_at(t: i64, h: u32, m: u32) -> i64 {
    let at = NaiveTime::from_hms_opt(h, m, 0).unwrap_or(NaiveTime::MIN);
    local_ms(NEW_YORK, local(NEW_YORK, t).date_naive().and_time(at))
}

/// When the regular session holding `t` began: 9:30 New York time that day.
pub(crate) fn rth_start(t: i64) -> i64 {
    new_york_at(t, 9, 30)
}

/// When a US stock's extended session holding `t` began: its pre-market, at
/// 4:00 New York time that day.
pub(crate) fn eth_start(t: i64) -> i64 {
    new_york_at(t, 4, 0)
}

/// Merges bars of `ms` each into bars of `n` of them, starting from the
/// session's first: four hours from 18:00 for a future, from 9:30 for a stock
/// or a future's regular hours; a day of them is the session, 23 or 25 hours
/// long when the clocks change. Groups beginning before `from` are missing bars
/// and left out.
pub(crate) fn group_bars(bars: &[Bar], n: usize, ms: i64, session_start: &dyn Fn(i64) -> i64, from: i64) -> Vec<Bar> {
    let size = ms * n as i64;
    let mut out: Vec<Bar> = Vec::new();
    for &b in bars {
        let s = session_start(b.t);
        let key = if size >= DAY { s } else { s + (b.t - s) / size * size };
        if key < from {
            continue;
        }
        if let Some(o) = out.last_mut().filter(|o| o.t == key) {
            o.h = rb_lang::go::max(o.h, b.h);
            o.l = rb_lang::go::min(o.l, b.l);
            o.c = b.c;
            o.v += b.v;
            continue;
        }
        out.push(Bar { t: key, ..b });
    }
    out
}

/// Calls `passed` when a stream is given up on: a chart switched away is not
/// Yahoo failing.
struct PassOnDrop<'a>(Option<&'a Yahoo>);

impl Drop for PassOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(y) = self.0 {
            y.passed();
        }
    }
}

impl Yahoo {
    /// The app's Yahoo with the free backup sources installed. The backup only
    /// ever runs after one of Yahoo's requests has failed.
    pub fn new(http: Http) -> Self {
        Self {
            backup: Some(Arc::new(Backup::new(http.clone()))),
            rest: Some(Arc::default()),
            http,
            ..Default::default()
        }
    }

    /// The backup with `self`'s own hours, so that its bars open when these do.
    fn backup(&self) -> Option<Arc<dyn YahooBackup>> {
        let b = self.backup.clone()?;
        Some(match b.as_any().downcast_ref::<Backup>() {
            Some(x) => {
                let mut x = x.clone();
                (x.rth, x.eth) = (self.rth, self.eth);
                Arc::new(x)
            }
            None => b,
        })
    }

    fn on_backup(&self) -> bool {
        self.rest.as_ref().is_some_and(|r| r.resting())
    }

    fn failed(&self) {
        if let Some(r) = &self.rest {
            r.fail();
        }
    }

    fn passed(&self) {
        if let Some(r) = &self.rest {
            r.passed();
        }
    }

    fn has_backup(&self, id: &str) -> bool {
        self.backup.as_ref().is_some_and(|b| b.has(id))
    }

    /// Those of `ids` the backup knows.
    fn backed(&self, ids: &[String]) -> Vec<String> {
        ids.iter().filter(|id| self.has_backup(id)).cloned().collect()
    }

    fn base(&self) -> &str {
        if self.base.is_empty() { YAHOO_BASE } else { &self.base }
    }

    fn chart_url(&self, ticker: &str) -> String {
        format!("{}/v8/finance/chart/{}", self.base(), path_escape(ticker))
    }

    /// How `self` makes `i`'s bars of `interval`: as Yahoo has them, or grouped
    /// from the session's start (3 minutes of 1, 2, 4 and 12 hours of hours),
    /// and for a future's regular hours bars opening from 9:30 on, from Yahoo's
    /// that divide both (its hours open on the hour: an hour from 9:30 is two
    /// half hours, which go back 60 days).
    ///
    /// A currency pair's days are its hours from midnight in London: Yahoo's
    /// own days close at the day before's close (over two years of EUR/USD, 23
    /// basis points off the hours' close at the median, 3 off the next day's),
    /// so they go back as far as its hours do, 730 days.
    pub(crate) fn plan(&self, i: &Instrument, interval: &str) -> Option<BarPlan> {
        let (src, group) = match interval {
            "1m" | "5m" | "15m" | "30m" | "1h" => (yahoo_interval(interval)?, 1),
            "3m" => (yahoo_interval("1m")?, 3),
            "2h" => (yahoo_interval("1h")?, 2),
            "4h" => (yahoo_interval("1h")?, 4),
            "12h" => (yahoo_interval("1h")?, 12),
            "1d" if i.fx || i.hours_only => (yahoo_interval("1h")?, 24),
            "1d" => (yahoo_interval("1d")?, 1),
            "1w" => (yahoo_interval("1wk")?, 1),
            "1M" => (yahoo_interval("1mo")?, 1),
            // minutes or hours of the user's own: of the longest of Yahoo's
            // that divides them
            _ => {
                let iv = parse_interval(interval).filter(|iv| iv.intraday())?;
                // Yahoo has none for seconds.
                made_of(iv.ms(), |_| true)?
            }
        };
        let mut p = BarPlan { src, group, start: Start::Session, rth: false, prepost: false };
        if self.eth && is_us_stock(&i.id) && p.src.ms < DAY {
            // Yahoo's hours with the pre-market are uneven (9:00, 9:30, 10:30):
            // hours are made of half hours, counted from 4:00.
            let size = p.size();
            if let Some(x) = made_of(size, |ms| ms <= 1_800_000) {
                (p.src, p.group) = x;
            }
            (p.start, p.prepost) = (Start::Eth, true);
            return Some(p);
        }
        if !self.rth || !i.future || p.src.ms >= DAY {
            return Some(p);
        }
        let size = p.size();
        if let Some(x) = made_of(size, |ms| RTH_OPEN % ms == 0) {
            (p.src, p.group) = x;
        }
        (p.start, p.rth) = (Start::Rth, true);
        Some(p)
    }

    /// Up to `limit` bars opening at or before `end`, oldest first, as
    /// Binance's: `end` is Unix ms, 0 for now, and fewer than `limit` means the
    /// history Yahoo keeps begins there. It asks back in widening steps until it
    /// has `limit` bars or reaches that beginning.
    async fn own_klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let Some(i) = instrument_of(symbol).filter(|_| is_yahoo(symbol)) else {
            anyhow::bail!("yahoo: no market {}", rb_lang::go::quote(symbol));
        };
        if let Some(g) = i.grouping(interval) {
            return g.klines(self, symbol, end, limit, 5000).await;
        }
        let Some(p) = self.plan(&i, interval) else {
            anyhow::bail!("yahoo: no {interval} bars");
        };
        let yi = p.src;
        let now = Utc::now().timestamp_millis();
        let mut to = if end > 0 { end + 1 } else { now + 60_000 };
        // Nothing older than this to ask for: 1970, a second in, as chart asks
        // from a second before.
        let floor = if yi.back > 0 { now - yi.back } else { 1000 };
        if to <= floor {
            return Ok(Vec::new());
        }
        let want = (limit * p.group) as i64;
        let mut span = want.saturating_mul(yi.ms).saturating_mul(2).min(to - floor);
        let mut base: Vec<Bar> = Vec::new(); // Yahoo's bars from `from` onwards, oldest first
        let mut out;
        loop {
            if yi.span > 0 {
                span = span.min(yi.span);
            }
            let mut from = to - span;
            let at_floor = from <= floor;
            if at_floor {
                from = floor;
            }
            let mut got = self.fetch_chart(&i, yi, from.div_euclid(1000), to.div_euclid(1000), p.prepost).await?;
            // Yahoo stretches the range to whole days for daily bars: keep to
            // it, or pages overlap.
            got.retain(|b| b.t >= from && b.t < to && p.keeps(b.t));
            got.append(&mut base);
            base = got;
            out = if p.group > 1 { p.group(&i, &base, from) } else { base.clone() };
            if out.len() >= limit || at_floor {
                break;
            }
            // Short of limit: what is left goes back to where Yahoo's history
            // begins (a week at a time for minutes), in one request rather than
            // widening steps: a stock listed last year has its days in two.
            (to, span) = (from, from - floor);
        }
        out.drain(..out.len().saturating_sub(limit));
        Ok(out)
    }

    /// Whether `bars`, oldest first, have a period of `interval` twice, as a
    /// cache of Yahoo's bars and the backup's does where the two open at
    /// different times. A bar opening at an odd time alone is not one: Yahoo
    /// has a few such days.
    pub fn repeats(&self, symbol: &str, interval: &str, bars: &[Bar]) -> bool {
        let (true, Some(iv), Some(i)) = (Backup::default().has(symbol), parse_interval(interval), instrument_of(symbol)) else {
            return false;
        };
        let twice = |open: &dyn Fn(i64) -> i64| bars.windows(2).any(|w| open(w[0].t) == open(w[1].t));
        if let Some(g) = i.grouping(interval) {
            return twice(&|t| g.key(t));
        }
        if iv.intraday() {
            let Some(p) = self.plan(&i, interval).filter(|p| p.size() != 0) else {
                return false;
            };
            return twice(&|t| {
                let s = p.start(&i, t);
                s + (t - s) / p.size() * p.size()
            });
        }
        twice(&|t| iv.bucket(t, i.clock(), false))
    }

    /// Asks for `i`'s bars of `yi` opening in [from, to), Unix seconds, those
    /// before and after the regular hours too with `prepost`.
    ///
    /// Yahoo gives the bar holding period1 no volume, whatever it traded, so it
    /// is asked from a second earlier: that bar opens before `from` and is left
    /// out.
    async fn fetch_chart(&self, i: &Instrument, yi: &YahooInterval, from: i64, to: i64, prepost: bool) -> anyhow::Result<Vec<Bar>> {
        // Ask for the split/dividend events and Yahoo's adjusted close: stocks
        // are drawn 前复权 by default, as Chinese apps show them. The ratio of
        // adjclose to close scales a bar's whole OHLC onto the latest basis.
        let (period1, period2) = ((from - 1).to_string(), to.to_string());
        let mut q = vec![
            ("interval", yi.name),
            ("period1", &period1),
            ("period2", &period2),
            ("events", "div,split"),
            ("includeAdjustedClose", "true"),
        ];
        if prepost {
            q.push(("includePrePost", "true"));
        }
        let url = format!("{}?{}", self.chart_url(&i.ticker), query(&q));
        let mut body = get(&self.http, &url).await;
        // the connection dropped, as through a proxy it now and then does
        if body.as_ref().is_err_and(|e| e.downcast_ref::<NetError>().is_some()) {
            body = get(&self.http, &url).await;
        }
        let body = match body {
            Ok(b) => b,
            // Asked for days before the market's first, Yahoo answers 400.
            Err(e) if format!("{e:#}").contains("Data doesn't exist") => return Ok(Vec::new()),
            Err(e) => return Err(e.context(format!("yahoo {}", i.code))),
        };
        let mut c = parse_chart(&body, yi.name).with_context(|| format!("yahoo {}", i.code))?;
        c.bars.retain(|b| b.t >= from * 1000);
        Ok(c.bars)
    }

    async fn own_stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let i = instrument_of(symbol);
        if let Some(g) = i.as_ref().and_then(|i| i.grouping(interval)) {
            return g.stream(self, symbol, f).await;
        }
        let planned = i.filter(|_| is_yahoo(symbol)).and_then(|i| Some((self.plan(&i, interval)?, i)));
        let Some((p, i)) = planned else {
            anyhow::bail!("yahoo: no {interval} bars of {}", rb_lang::go::quote(symbol));
        };
        let yi = p.src;
        let every = if self.every.is_zero() { Duration::from_secs(5) } else { self.every };
        let size = p.size();
        let mut last = 0; // the newest bar's open, Unix ms
        loop {
            let now = Utc::now().timestamp_millis();
            let mut from = now - 4 * DAY;
            if yi.name == "1mo" {
                from = now - 62 * DAY; // two months, whatever the day: this one opened up to 31 days ago
            } else if yi.ms >= DAY {
                from = now - 30 * DAY;
            }
            // The bar before too, in case the newest is the first of a new one.
            // Days and longer keep the weeks back: asked from after its last
            // day, Yahoo answers the latest quote alone, nothing to place it by.
            if last > 0 && yi.ms < DAY {
                from = last - size;
            }
            let mut got = self
                .fetch_chart(&i, yi, from / 1000, (now + 60_000) / 1000, p.prepost)
                .await
                .context("yahoo stream")?;
            got.retain(|b| p.keeps(b.t));
            if p.group > 1 {
                got = p.group(&i, &got, from);
            }
            if let Some(newest) = got.last() {
                last = newest.t;
                for &b in &got[got.len().saturating_sub(2)..] {
                    f(b, false, now);
                }
            }
            tokio::time::sleep(every).await;
        }
    }

    /// Looks markets up: a future or a currency pair from the table, a stock
    /// from its chart's heading, for its name and how many decimals its prices
    /// take.
    async fn own_symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut out = Vec::new();
        for n in names {
            let Some(i) = instrument_of(n).filter(|_| is_yahoo(n)) else {
                anyhow::bail!("yahoo: no market {}", rb_lang::go::quote(n));
            };
            let mut s = Symbol { name: i.id.clone(), base: i.code.clone(), tick: i.tick, desc: i.name.clone(), ..Default::default() };
            if !i.future && !i.fx {
                // Yahoo's priceHint is 4 for every pair, USD/JPY's too
                let what = || format!("yahoo {}", i.code);
                let body = get(&self.http, &format!("{}?interval=1d&range=1d", self.chart_url(&i.ticker))).await.with_context(what)?;
                let m = parse_meta(&body).with_context(what)?;
                // the VIX keeps its Chinese name
                s.desc = [&i.name, &m.long, &m.short].into_iter().find(|x| !x.is_empty()).cloned().unwrap_or_default();
                let hint = if m.price_hint == 0 { 2 } else { m.price_hint };
                s.tick = 10f64.powf(-(hint as f64));
                if matches!(i.loc, Some(SEOUL | TOKYO)) && !i.index {
                    s.tick = i.tick; // won and yen, which Yahoo gives two decimals
                }
            }
            out.push(s);
        }
        Ok(out)
    }

    /// The last price and the last session's close of each market, in one
    /// request a score of them. A currency pair's come from its hours, one
    /// request a pair: spark rounds a pair to four decimals (its priceHint),
    /// and its days close at the day before's close (see `plan`). A request
    /// failing leaves out only its markets: the error comes back with none to
    /// show.
    async fn own_quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut rest = Vec::new();
        let mut out = Vec::new();
        let mut failed = None;
        for id in ids {
            match instrument_of(id).filter(|i| i.fx) {
                None => rest.push(id.clone()),
                Some(i) => match self.pair_quote(&i).await {
                    Ok(t) => out.extend(t),
                    Err(e) => failed = Some(e),
                },
            }
        }
        let (got, err) = self.spark(&rest).await;
        failed = err.or(failed);
        out.extend(got);
        match failed {
            Some(e) if out.is_empty() => Err(e),
            _ => {
                out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
                Ok(out)
            }
        }
    }

    /// A currency pair's last hour's close, moving from the close of the last
    /// hour before its day began, as its day bar does.
    async fn pair_quote(&self, i: &Instrument) -> anyhow::Result<Option<Ticker>> {
        let now = Utc::now().timestamp();
        let Some(hour) = yahoo_interval("1h") else { return Ok(None) };
        let bars = self.fetch_chart(i, hour, now - 5 * 86_400, now + 3600, false).await?;
        let Some(last) = bars.last() else { return Ok(None) };
        let start = i.session_start(last.t);
        let open = bars.iter().rev().find(|b| b.t < start).map_or(last.c, |b| b.c);
        Ok(Some(Ticker { symbol: i.id.clone(), last: last.c, open, ..Default::default() }))
    }

    /// Asks for the quotes of `ids` over a day of days, a score at a time:
    /// those of the requests that came, and the last error of those that did
    /// not.
    async fn spark(&self, ids: &[String]) -> (Vec<Ticker>, Option<anyhow::Error>) {
        let mut out = Vec::new();
        let mut failed = None;
        for chunk in ids.chunks(20) {
            let mut tickers = Vec::new();
            let mut by_ticker = HashMap::new();
            for id in chunk {
                if let Some(i) = instrument_of(id).filter(|_| is_yahoo(id)) {
                    tickers.push(i.ticker.clone());
                    by_ticker.insert(i.ticker, id.clone());
                }
            }
            if tickers.is_empty() {
                continue;
            }
            let q = query(&[("symbols", &tickers.join(",")), ("range", "1d"), ("interval", "1d")]);
            let got = match get(&self.http, &format!("{}/v8/finance/spark?{q}", self.base())).await {
                Ok(body) => parse_spark(&body, &by_ticker),
                Err(e) => Err(e),
            };
            match got {
                Ok(got) => out.extend(got),
                Err(e) => failed = Some(e.context("yahoo quotes")),
            }
        }
        (out, failed)
    }

    /// Finds US stocks and ETFs, and Europe's shares and UCITS ETFs, by symbol
    /// or name.
    async fn own_search(&self, q: &str) -> anyhow::Result<Vec<Instrument>> {
        let params = query(&[("q", q), ("quotesCount", "12"), ("newsCount", "0"), ("listsCount", "0")]);
        let base = if self.base() == YAHOO_BASE { "https://query2.finance.yahoo.com" } else { self.base() };
        let body = get(&self.http, &format!("{base}/v1/finance/search?{params}")).await.context("yahoo search")?;
        parse_search(&body)
    }

    /// A ticker's bars between `from` and `to` (Unix seconds) as Yahoo names
    /// them ("^GSPC", "60m"), for a probe's look at what it answers.
    pub async fn chart(&self, ticker: &str, interval: &str, from: i64, to: i64) -> anyhow::Result<Chart> {
        let (from, to) = (from.to_string(), to.to_string());
        let q = query(&[("interval", interval), ("period1", &from), ("period2", &to), ("events", "split")]);
        let what = || format!("yahoo {ticker}");
        let body = get(&self.http, &format!("{}?{q}", self.chart_url(ticker))).await.with_context(what)?;
        parse_chart(&body, interval).with_context(what)
    }

    /// A US stock's pre-market or after-hours price, from its minutes of the day
    /// with those hours; `None` while the regular session runs. Yahoo's chart
    /// heading has no preMarketPrice or postMarketPrice, and its quote endpoint
    /// wants a sign-in, so the price is the newest minute's.
    pub async fn extended(&self, id: &str) -> anyhow::Result<Option<ExtQuote>> {
        let Some(i) = instrument_of(id).filter(|_| is_us_stock(id)) else {
            return Ok(None);
        };
        let q = query(&[("interval", "1m"), ("range", "1d"), ("includePrePost", "true")]);
        let body = get(&self.http, &format!("{}?{q}", self.chart_url(&i.ticker))).await.with_context(|| format!("yahoo {}", i.code))?;
        parse_extended(&body)
    }
}

#[async_trait]
impl Feed for Yahoo {
    /// Asks Yahoo first and falls back to the free sources if it does not
    /// answer. The fallback is skipped entirely while Yahoo is cooling off.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        if self.on_backup()
            && self.has_backup(symbol)
            && let Some(b) = self.backup()
        {
            return b.klines(symbol, interval, end, limit).await;
        }
        let got = self.own_klines(symbol, interval, end, limit).await;
        match got {
            Err(_) if self.has_backup(symbol) => {
                self.failed();
                match self.backup() {
                    Some(b) => b.klines(symbol, interval, end, limit).await,
                    None => got,
                }
            }
            Ok(_) => {
                self.passed();
                got
            }
            Err(_) => got,
        }
    }

    /// The newest bars as Yahoo has them, every few seconds, until a request
    /// fails. Yahoo has no stream to follow; this asks for the last few bars
    /// again and again, from a few days back the first time, so that a closed
    /// market has its last bar too.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        if self.on_backup()
            && self.has_backup(symbol)
            && let Some(b) = self.backup()
        {
            return b.stream(symbol, interval, f).await;
        }
        let mut guard = PassOnDrop(Some(self));
        let got = self.own_stream(symbol, interval, &mut *f).await;
        guard.0 = None;
        match got {
            Err(e) if self.has_backup(symbol) => {
                self.failed();
                match self.backup() {
                    Some(b) => b.stream(symbol, interval, f).await,
                    None => Err(e),
                }
            }
            Ok(()) => {
                self.passed();
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        if self.on_backup()
            && let Some(b) = &self.backup
        {
            let all = self.backed(names);
            if all.len() == names.len() {
                return b.symbols(&all).await;
            }
        }
        let got = self.own_symbols(names).await;
        if got.is_ok() {
            self.passed();
        } else if let Some(b) = &self.backup {
            let known = self.backed(names);
            if !known.is_empty()
                && let Ok(back) = b.symbols(&known).await
            {
                self.failed();
                return Ok(back);
            }
        }
        got
    }

    /// Each market's quote every five seconds or so, as often as `stream` asks
    /// for the chart's bars, until no quote comes.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let every = if self.every.is_zero() { Duration::from_secs(5) } else { self.every };
        loop {
            for t in self.quotes(symbols).await? {
                f(t);
            }
            tokio::time::sleep(every).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
    fn searcher(&self) -> Option<&dyn Searcher> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for Yahoo {
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        if self.on_backup()
            && let Some(b) = &self.backup
        {
            let known = self.backed(ids);
            if known.len() == ids.len() {
                return b.quotes(&known).await;
            }
        }
        let got = self.own_quotes(ids).await;
        if got.is_ok() {
            self.passed();
        } else if let Some(b) = &self.backup {
            let known = self.backed(ids);
            if !known.is_empty()
                && let Ok(back) = b.quotes(&known).await
            {
                self.failed();
                return Ok(back);
            }
        }
        got
    }
}

#[async_trait]
impl Searcher for Yahoo {
    async fn search(&self, query: &str) -> anyhow::Result<Vec<Instrument>> {
        if self.on_backup()
            && let Some(b) = &self.backup
        {
            return b.search(query).await;
        }
        let got = self.own_search(query).await;
        match (&got, &self.backup) {
            (Ok(_), _) => self.passed(),
            (Err(_), Some(b)) => {
                self.failed();
                return b.search(query).await;
            }
            (Err(_), None) => {}
        }
        got
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct YahooMeta {
    #[serde(rename = "shortName", deserialize_with = "null_default")]
    short: String,
    #[serde(rename = "longName", deserialize_with = "null_default")]
    long: String,
    #[serde(rename = "priceHint", deserialize_with = "null_default")]
    price_hint: i32,
}

/// The first 200 characters of an answer of an unexpected shape.
fn odd_shape(body: &[u8]) -> anyhow::Error {
    let head: String = String::from_utf8_lossy(body).chars().take(200).collect();
    anyhow::anyhow!("unexpected chart shape: {head}")
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ChartError {
    #[serde(deserialize_with = "null_default")]
    code: String,
    #[serde(deserialize_with = "null_default")]
    description: String,
}

#[derive(Deserialize)]
struct Envelope<T: Default> {
    #[serde(default)]
    chart: T,
}

#[derive(Debug, Deserialize)]
#[serde(default, bound = "R: Deserialize<'de>")]
struct Results<R> {
    #[serde(deserialize_with = "null_default")]
    result: Vec<R>,
    error: Option<ChartError>,
}

impl<R> Default for Results<R> {
    fn default() -> Self {
        Self { result: Vec::new(), error: None }
    }
}

/// The chart's results, or what Yahoo said went wrong.
fn results<R: for<'de> Deserialize<'de>>(body: &[u8]) -> anyhow::Result<Vec<R>> {
    let r: Envelope<Results<R>> = serde_json::from_slice(body)?;
    if let Some(e) = r.chart.error {
        anyhow::bail!("{}: {}", e.code, e.description);
    }
    Ok(r.chart.result)
}

fn parse_meta(body: &[u8]) -> anyhow::Result<YahooMeta> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Heading {
        #[serde(deserialize_with = "null_default")]
        meta: YahooMeta,
    }
    let mut r: Vec<Heading> = results(body)?;
    match (r.pop(), r.is_empty()) {
        (Some(h), true) => Ok(h.meta),
        _ => Err(odd_shape(body)),
    }
}

/// One symbol's bars and what is needed to label them.
#[derive(Debug, Clone, Default)]
pub struct Chart {
    pub bars: Vec<Bar>,
    pub timezone: String, // the exchange's IANA zone, e.g. America/New_York
    pub skipped: usize,   // rows without prices or outside the regular session
    pub splits: usize,    // splits inside the range; prices are already adjusted for them
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ResultMeta {
    #[serde(rename = "exchangeTimezoneName", deserialize_with = "null_default")]
    timezone: String,
    #[serde(rename = "instrumentType", deserialize_with = "null_default")]
    kind: String, // FUTURE for the CME's
    #[serde(rename = "dataGranularity", deserialize_with = "null_default")]
    granularity: String,
    #[serde(rename = "regularMarketPrice", deserialize_with = "null_default")]
    regular: f64,
    /// Intraday only: see [`trading_periods`].
    #[serde(rename = "tradingPeriods")]
    sessions: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Events {
    #[serde(deserialize_with = "null_default")]
    splits: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Quotes {
    #[serde(deserialize_with = "null_default")]
    open: Vec<Option<f64>>,
    #[serde(deserialize_with = "null_default")]
    high: Vec<Option<f64>>,
    #[serde(deserialize_with = "null_default")]
    low: Vec<Option<f64>>,
    #[serde(deserialize_with = "null_default")]
    close: Vec<Option<f64>>,
    #[serde(deserialize_with = "null_default")]
    volume: Vec<Option<f64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Adjusted {
    #[serde(deserialize_with = "null_default")]
    adjclose: Vec<Option<f64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Indicators {
    #[serde(deserialize_with = "null_default")]
    quote: Vec<Quotes>,
    #[serde(deserialize_with = "null_default")]
    adjclose: Vec<Adjusted>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ChartResult {
    #[serde(deserialize_with = "null_default")]
    meta: ResultMeta,
    #[serde(deserialize_with = "null_default")]
    timestamp: Vec<i64>,
    #[serde(deserialize_with = "null_default")]
    events: Events,
    #[serde(deserialize_with = "null_default")]
    indicators: Indicators,
}

/// Whether two names are the same bars: 60m and 1h are.
fn same_size(a: &str, b: &str) -> bool {
    let norm = |s| if s == "60m" { "1h" } else { s };
    norm(a) == norm(b)
}

/// A bar size of Yahoo's in seconds.
fn granularity(name: &str) -> i64 {
    match name {
        "1m" => 60,
        "5m" => 300,
        "15m" => 900,
        "30m" => 1800,
        "1h" | "60m" => 3600,
        "1d" => 86_400,
        "1wk" => 7 * 86_400,
        "1mo" => 28 * 86_400, // the shortest
        _ => 0,
    }
}

fn parse_chart(body: &[u8], interval: &str) -> anyhow::Result<Chart> {
    let mut r: Vec<ChartResult> = results(body)?;
    if r.len() != 1 || r[0].indicators.quote.len() > 1 {
        return Err(odd_shape(body));
    }
    let res = r.remove(0);
    let meta = res.meta;
    if res.timestamp.is_empty() {
        // nothing traded in the range
        return Ok(Chart { timezone: meta.timezone, ..Default::default() });
    }
    // Yahoo quietly answers with coarser bars than asked for (range=max turns
    // 1d into 3mo); drawing those as the asked size would be wrong.
    if !same_size(&meta.granularity, interval) {
        anyhow::bail!("asked for {interval} bars, got {}", meta.granularity);
    }
    let Some(q) = res.indicators.quote.first() else {
        return Err(odd_shape(body));
    };
    let adj = res.indicators.adjclose.first().map_or(&[][..], |a| &a.adjclose);
    let sessions = trading_periods(&meta.sessions);
    let size = granularity(interval);
    let mut c = Chart { splits: res.events.splits.len(), bars: Vec::with_capacity(res.timestamp.len()), ..Default::default() };
    let mut j = 0;
    for (i, &ts) in res.timestamp.iter().enumerate() {
        let (Some(o), Some(h), Some(l), Some(cl)) = (at(&q.open, i), at(&q.high, i), at(&q.low, i), at(&q.close, i)) else {
            c.skipped += 1;
            continue;
        };
        // Yahoo's adjclose is the close of this same bar on the latest
        // dividend/split basis. Scaling the whole OHLC by adjclose/close gives
        // 前复权 prices without shifting with the chart's end date.
        let factor = match at(adj, i) {
            Some(a) if cl > 0.0 && a > 0.0 && a / cl > 0.0 && (a / cl).is_finite() => a / cl,
            _ => 1.0,
        };
        // B3's latest rows carry the close alone, the rest 0: it is all that is
        // known of them.
        let known = |p: f64| if p == 0.0 { cl } else { p };
        let b = Bar {
            t: ts * 1000,
            o: known(o) * factor,
            h: known(h) * factor,
            l: known(l) * factor,
            c: cl * factor,
            v: at(&q.volume, i).unwrap_or(0.0),
            buy: 0.0,
        };
        // After the close Yahoo appends the closing quote as one more intraday
        // bar opening right at the session's end, with no volume. (A bar with
        // trades outside the sessions it lists is kept: a future's Sunday
        // evening may not be listed.)
        if !sessions.is_empty() {
            while j < sessions.len() && sessions[j].end <= ts {
                j += 1;
            }
            if (j == sessions.len() || ts < sessions[j].start) && b.v == 0.0 {
                c.skipped += 1;
                continue;
            }
        }
        c.bars.push(b);
    }
    // While it trades, the last row is the latest quote, at its own time
    // (12:05:23 among 1-minute bars, Thursday among weeks beginning on Monday):
    // it belongs to the bar it falls in, its volume not that bar's (none on a
    // minute, the day's on a week). Past the last day listed (a future's Sunday
    // evening) it opens the day Yahoo lists from midnight.
    if let [.., prev, last] = c.bars[..]
        && size > 0
    {
        let mut open = last.t;
        if size >= 86_400 {
            let loc = meta.timezone.parse().unwrap_or(NEW_YORK);
            open = period_open(last.t, prev.t, interval, loc, meta.kind == "FUTURE");
        } else if last.t - prev.t < size * 1000 {
            open = prev.t;
        }
        let n = c.bars.len();
        if open <= prev.t {
            let p = &mut c.bars[n - 2];
            p.h = rb_lang::go::max(p.h, last.h);
            p.l = rb_lang::go::min(p.l, last.l);
            p.c = last.c;
            c.bars.pop();
            c.skipped += 1;
        } else {
            c.bars[n - 1].t = open;
        }
    }
    // One left that is no bar's opening, with nothing before it to fold into.
    if size < 86_400 && c.bars.last().is_some_and(|b| b.t % 60_000 != 0) {
        c.bars.pop();
        c.skipped += 1;
    }
    c.timezone = meta.timezone;
    Ok(c)
}

/// When Yahoo's day, week or month (by `interval`) holding the quote at `t`
/// opens, Unix ms: at the time of day `prev`, a bar of its, opens on `loc`'s
/// clock (so across a change of the clocks too), a week on Monday, a month on
/// the 1st. A future trades from 18:00 New York time for the next day.
fn period_open(t: i64, prev: i64, interval: &str, loc: Tz, future: bool) -> i64 {
    let mut day: NaiveDate = local(loc, t).date_naive();
    if future && local(NEW_YORK, t).hour() >= 18 {
        day += TimeDelta::days(1);
    }
    day = match interval {
        "1wk" => day - TimeDelta::days(i64::from(day.weekday().num_days_from_monday())),
        "1mo" => day.with_day(1).unwrap_or(day),
        _ => day,
    };
    let p = local(loc, prev);
    let time = NaiveTime::from_hms_opt(p.hour(), p.minute(), p.second()).unwrap_or(NaiveTime::MIN);
    local_ms(loc, day.and_time(time))
}

/// A session of a day of Yahoo's chart, [start, end) in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TradingPeriod {
    start: i64,
    end: i64,
    session: Session,
}

/// The chart's tradingPeriods, oldest first: one list of {start, end} a day,
/// regular; or, with includePrePost, {"pre": [[...]], "regular": [[...]],
/// "post": [[...]]}, each of those lists alike. None for days and longer.
fn trading_periods(raw: &Value) -> Vec<TradingPeriod> {
    #[derive(Deserialize)]
    #[serde(default)]
    #[derive(Default)]
    struct Period {
        start: i64,
        end: i64,
    }
    type Days = Option<Vec<Option<Vec<Period>>>>;
    let parts: HashMap<String, Days> = match Days::deserialize(raw) {
        Ok(days) => HashMap::from([("regular".into(), days)]),
        Err(_) => HashMap::deserialize(raw).unwrap_or_default(),
    };
    let mut out = Vec::new();
    for (name, session) in [("pre", Session::Pre), ("regular", Session::Regular), ("post", Session::Post)] {
        let days = parts.get(name).and_then(Option::as_ref);
        for p in days.into_iter().flatten().flatten().flatten() {
            out.push(TradingPeriod { start: p.start, end: p.end, session });
        }
    }
    out.sort_by_key(|p| p.start);
    out
}

fn parse_extended(body: &[u8]) -> anyhow::Result<Option<ExtQuote>> {
    let r: Vec<ChartResult> = results(body)?;
    let [res] = &r[..] else { return Ok(None) };
    let [q] = &res.indicators.quote[..] else { return Ok(None) };
    let newest = res.timestamp.iter().enumerate().rev().find_map(|(i, &ts)| Some((ts, at(&q.close, i)?)));
    let Some((ts, price)) = newest else { return Ok(None) };
    let base = res.meta.regular;
    // The closing quote can come at the period's very end.
    Ok(trading_periods(&res.meta.sessions)
        .into_iter()
        .find(|p| ts >= p.start && ts <= p.end && p.session != Session::Regular && base > 0.0)
        .map(|p| ExtQuote { session: p.session, price, base, at: ts / 60 * 60_000 }))
}

pub(crate) fn at(s: &[Option<f64>], i: usize) -> Option<f64> {
    s.get(i).copied().flatten()
}

/// Reads {"NQ=F": {"close": [...], "chartPreviousClose": p}, ...}: the last
/// close is the price now, the move is from p.
fn parse_spark(body: &[u8], by_ticker: &HashMap<String, String>) -> anyhow::Result<Vec<Ticker>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Spark {
        #[serde(deserialize_with = "null_default")]
        close: Vec<Option<f64>>,
        #[serde(rename = "chartPreviousClose")]
        prev_close: Option<f64>,
    }
    let r: BTreeMap<String, Option<Spark>> = serde_json::from_slice(body)?;
    let mut out = Vec::new();
    for (ticker, s) in r {
        let (Some(id), Some(s)) = (by_ticker.get(&ticker), s) else { continue };
        let last = s.close.iter().rev().find_map(|c| *c).unwrap_or(0.0);
        if last == 0.0 {
            continue;
        }
        let open = s.prev_close.filter(|&p| p > 0.0).unwrap_or(last);
        out.push(Ticker { symbol: id.clone(), last, open, ..Default::default() });
    }
    out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    Ok(out)
}

// Yahoo's codes for the exchanges in New York: Nasdaq's markets, the NYSE, NYSE
// American and Arca, and Cboe's BZX.
const US_EXCHANGES: [&str; 7] = ["NMS", "NGM", "NCM", "NYQ", "ASE", "PCX", "BTS"];

pub(crate) fn parse_search(body: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Quote {
        #[serde(deserialize_with = "null_default")]
        symbol: String,
        #[serde(rename = "quoteType", deserialize_with = "null_default")]
        kind: String,
        #[serde(deserialize_with = "null_default")]
        exchange: String,
        #[serde(rename = "shortname", deserialize_with = "null_default")]
        short: String,
        #[serde(rename = "longname", deserialize_with = "null_default")]
        long: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Found {
        #[serde(deserialize_with = "null_default")]
        quotes: Vec<Quote>,
    }
    let r: Found = serde_json::from_slice(body)?;
    let mut out = Vec::new();
    for q in r.quotes {
        if q.kind != "EQUITY" && q.kind != "ETF" || q.symbol.is_empty() {
            continue;
        }
        let name = if q.long.is_empty() { &q.short } else { &q.long }.trim().to_owned();
        if let Some(mut i) = eu_of_ticker(&q.symbol) {
            // a European share or UCITS ETF: SAP.DE is XETR:SAP
            if i.name.is_empty() {
                i.name = name;
            }
            out.push(i);
            continue;
        }
        if !US_EXCHANGES.contains(&q.exchange.as_str()) || q.symbol.contains(['.', '=', '^']) {
            continue;
        }
        out.push(Instrument {
            id: format!("US:{}", q.symbol),
            code: q.symbol.clone(),
            ticker: q.symbol,
            tick: 0.01,
            name,
            ..Default::default()
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "yahoo_tests.rs"]
mod tests;
