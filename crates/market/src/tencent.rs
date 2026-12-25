//! Tencent's quotes (腾讯财经, gtimg.cn), where OpenBar turns while Eastmoney
//! does not answer (tencent.go): the same A shares, Hong Kong's and their
//! indices, as they trade, from China with or without a proxy. Its bars are
//! adjusted from the newest back (前复权) as Eastmoney's, and its A shares'
//! volumes come in the same lots of 100 (measured 2026-12-02: 600795's day and
//! 5-minute volumes, and 上证指数's day, equal Eastmoney's). It gives 800 of an
//! A share's minute bars a request (more asked gets 320), back from a time
//! given, and keeps more of them than Eastmoney: about four weeks of 1 minute,
//! six months of 5, a year of 30 and of 60 (measured 2026-12-09 on 600795);
//! 640 days a request. Of Hong Kong's, no bars shorter than a day but its
//! price each minute of the last five days, which OpenBar makes its bars of.
//! Its Hong Kong indices' volumes are no number of shares (恒生指数's day:
//! Tencent 152,710,499,872, Eastmoney 8,970,237,440), so their bars from it
//! carry none.
//!
//! Methods of [`Eastmoney`].

use std::{collections::HashMap, future::Future, time::Duration};

use anyhow::Context as _;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rb_lang::go::{max, min, quote};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{
    adjustment::PriceAdjustment,
    ashare::AShareSource,
    binance::{Symbol, Ticker},
    eastfeed::{followed, period_start, time_of_day},
    eastmoney::Eastmoney,
    instrument::{Instrument, instrument_of},
    interval::{Interval, local, local_ms, parse_interval},
    listed::{HONG_KONG, SHANGHAI, hm, is_eastmoney},
    market::{Bar, get, null_default},
};

const TENCENT_WEB: &str = "https://web.ifzq.gtimg.cn";
const TENCENT_BARS: &str = "https://ifzq.gtimg.cn";
const TENCENT_PRICES: &str = "https://qt.gtimg.cn";

/// How many of Tencent's pages a request of bars takes at most: 1,000 bars of
/// 3 minutes are 3,000 of 1.
const TENCENT_PAGES: usize = 8;

/// How OpenBar's bars of an interval are made of Tencent's: its days, weeks or
/// months (`days`), or an A share's minutes of `unit`, grouped by `n` steps
/// when `n` says; Hong Kong's from its minutes by `n` of `hk_step` (1 for none
/// given).
#[derive(Debug, Clone, Copy, Default)]
struct TencentPlan {
    days: &'static str,
    unit: &'static str,
    step: Duration,
    hk_step: Duration,
    n: usize,
}

/// `interval`'s plan: the fixed ones, or for minutes or hours of the user's
/// own, of 5 minutes where they divide it, else of minutes, from each part of
/// the day's open.
fn tencent_plan_of(interval: &str) -> Option<TencentPlan> {
    let min = |m: u64| Duration::from_secs(m * 60);
    let of = |unit, step: u64, hk: u64, n| TencentPlan { unit, step: min(step), hk_step: min(hk), n, ..Default::default() };
    let days = |days| TencentPlan { days, ..Default::default() };
    Some(match interval {
        "1m" => of("m1", 0, 1, 0),
        "3m" => of("m1", 1, 1, 3),
        "5m" => of("m5", 0, 5, 0),
        "15m" => of("m15", 0, 15, 0),
        "30m" => of("m30", 0, 30, 0),
        "1h" => of("m60", 0, 60, 0),
        "2h" => of("m60", 60, 60, 2),
        "4h" => of("m60", 60, 60, 4),
        "12h" => of("m60", 60, 60, 12),
        "1d" => days("day"),
        "1w" => days("week"),
        "1M" => days("month"),
        _ => {
            let iv = parse_interval(interval).filter(Interval::intraday)?;
            let unit = if iv.ms() % 300_000 == 0 { "m5" } else { "m1" };
            let step = Duration::from_millis(iv.ms() as u64);
            TencentPlan { unit, step, hk_step: step, n: 1, ..Default::default() }
        }
    })
}

fn tencent_unit(unit: &str) -> Duration {
    let m: u64 = unit[1..].parse().unwrap_or(0);
    Duration::from_secs(m * 60)
}

/// Tencent's name for `in_`: sh600795, sz399001, hk00700, hkHSI.
pub(crate) fn tencent_code(in_: &Instrument) -> String {
    let prefix = match in_.id.split_once(':').map_or(in_.id.as_str(), |x| x.0) {
        "SSE" => "sh",
        "SZSE" => "sz",
        "HKEX" => "hk",
        _ => "",
    };
    format!("{prefix}{}", in_.code)
}

/// One of Tencent's bars: when, open, close, high, low and volume, and more
/// OpenBar does not read.
struct TencentRow {
    at: String,
    v: [f64; 5],
}

impl TencentRow {
    fn bar(&self, t: i64, lot: f64) -> Bar {
        let v = self.v;
        Bar { t, o: v[0], c: v[1], h: v[2], l: v[3], v: v[4] * lot, buy: 0.0 }
    }
}

// A price written plain or quoted.
fn parsed(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn tencent_rows(raw: Option<&Value>) -> anyhow::Result<Vec<TencentRow>> {
    let rows: Vec<&Value> = match raw {
        Some(Value::Array(rows)) => rows.iter().collect(),
        Some(Value::Null) => Vec::new(),
        _ => anyhow::bail!("no bars: not a list of rows"),
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let row = (|| {
            let f = r.as_array().filter(|f| f.len() >= 6)?;
            let at = f[0].as_str()?.to_owned();
            let mut v = [0.0; 5];
            for (x, s) in v.iter_mut().zip(&f[1..]) {
                *x = parsed(s)?;
            }
            Some(TencentRow { at, v })
        })();
        out.push(row.ok_or_else(|| anyhow::anyhow!("bar {r}"))?);
    }
    Ok(out)
}

/// `bars` with `b` after them, or in the last when it opens with it.
pub(crate) fn merged(bars: &mut Vec<Bar>, b: Bar) {
    match bars.last_mut() {
        Some(x) if x.t == b.t => (x.h, x.l, x.c, x.v) = (max(x.h, b.h), min(x.l, b.l), b.c, x.v + b.v),
        _ => bars.push(b),
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default, deserialize_with = "null_default")]
    msg: String,
    #[serde(default)]
    data: Value,
}

#[derive(Deserialize)]
struct Day {
    #[serde(default, deserialize_with = "null_default")]
    date: String,
    #[serde(default, deserialize_with = "null_default")]
    data: Vec<String>,
}

impl Instrument {
    /// Turns its volumes from Tencent into shares: A shares' lots of 100; none
    /// for Hong Kong's indices.
    pub(crate) fn tencent_lot(&self) -> f64 {
        if self.loc == Some(SHANGHAI) {
            100.0
        } else if self.index {
            0.0
        } else {
            1.0
        }
    }

    /// `bars` but the first day's, which a page may have begun inside of:
    /// grouped, its first group would be short.
    pub(crate) fn whole_days(&self, mut bars: Vec<Bar>) -> Vec<Bar> {
        let day = |b: &Bar| local(self.clock(), b.t).date_naive();
        if let Some(first) = bars.first().map(day)
            && let Some(i) = bars.iter().position(|b| day(b) != first)
        {
            bars.drain(..i);
        }
        bars
    }

    /// When Tencent's bar of `step` ending at `end` opens: `step` before, but
    /// for an auction's, which ends as a part of the day opens (9:30, Hong
    /// Kong's 13:00 too) and is the first minute's.
    pub(crate) fn opening(&self, end: i64, step: Duration) -> i64 {
        let tod = time_of_day(self, end);
        if self.sessions().iter().any(|s| s.open == tod) { end } else { end - step.as_millis() as i64 }
    }
}

impl Eastmoney {
    /// Where Tencent's bars and prices are; `None` when OpenBar has no Tencent
    /// to ask, a test's Eastmoney's.
    pub(crate) fn tencent(&self) -> Option<(String, String)> {
        let or = |s: &str, d: &str| if s.is_empty() { d.to_owned() } else { s.to_owned() };
        if !self.tencent.is_empty() {
            Some((self.tencent.clone(), self.tencent.clone()))
        } else if self.a_share_source == AShareSource::Tencent {
            Some((or(&self.his, TENCENT_WEB), or(&self.push, TENCENT_PRICES)))
        } else if self.his.is_empty() && self.push.is_empty() {
            Some((TENCENT_WEB.into(), TENCENT_PRICES.into()))
        } else {
            None
        }
    }

    /// Eastmoney's answer, or Tencent's when Eastmoney has none.
    pub(crate) async fn or_tencent<T>(
        &self,
        east: impl Future<Output = anyhow::Result<T>>,
        tencent: impl Future<Output = anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        match east.await {
            Err(err) if self.tencent().is_some() => tencent.await.map_err(|terr| followed(err, format!("; tencent: {terr:#}"))),
            got => got,
        }
    }

    /// Klines' bars from Tencent, the ones after `end` not yet left out.
    pub(crate) async fn tencent_klines(&self, in_: &Instrument, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let p = tencent_plan_of(interval).ok_or_else(|| anyhow::anyhow!("tencent: no {interval} bars"))?;
        if !p.days.is_empty() {
            return self.tencent_days(in_, p.days, end, limit).await;
        }
        if in_.loc == Some(HONG_KONG) {
            // its minutes, grouped into the rest
            let bars = self.tencent_points(in_).await?;
            return Ok(if interval == "1m" { bars } else { in_.group(&bars, &in_.starts(p.hk_step, p.n.max(1))) });
        }
        let unit = tencent_unit(p.unit);
        let per = if p.n > 0 { ((p.step.as_nanos() * p.n as u128 / unit.as_nanos()) as usize).max(1) } else { 1 };
        let (mut bars, more) = self.tencent_minutes(in_, p.unit, end, limit.saturating_mul(per)).await?;
        if p.n == 0 {
            return Ok(bars);
        }
        if more {
            bars = in_.whole_days(bars);
        }
        Ok(in_.group(&bars, &in_.starts(p.step, p.n)))
    }

    /// Asks Tencent's bars for `path`, and returns what it has of `code`.
    async fn tencent_get(&self, path: &str, code: &str) -> anyhow::Result<Map<String, Value>> {
        let mut base = self.tencent().map(|t| t.0).unwrap_or_default();
        // ifzq.gtimg.cn trips Tencent's 501 WAF on fqkline/get, while
        // web.ifzq.gtimg.cn 301-redirects mkline to an unreachable host; each
        // path goes to the host Tencent serves it from.
        if self.tencent.is_empty()
            && !(self.a_share_source == AShareSource::Tencent && !self.his.is_empty())
            && path.starts_with("/appstock/app/kline/mkline")
        {
            base = TENCENT_BARS.into();
        }
        let ctx = || format!("tencent {code}");
        let body = get(&self.http, &format!("{base}{path}")).await.with_context(ctx)?;
        let mut r: Answer = serde_json::from_slice(&body).with_context(ctx)?;
        // An unknown code gets "data":[] and a msg.
        match r.data.get_mut(code).map(Value::take) {
            Some(Value::Object(fields)) => Ok(fields),
            _ => anyhow::bail!("tencent: no market {code} ({})", r.msg),
        }
    }

    /// `limit`+1 of `in_`'s bars of `unit` (day, week, month) dated up to
    /// `end`'s day (all to now for 0), as Eastmoney's klines: a day at its
    /// market's opening, a week or a month (dated by its last trading day) at
    /// its Monday's or its 1st's. Tencent gives 640 a request at most, so a
    /// page of 1,000 takes two.
    pub(crate) async fn tencent_days(&self, in_: &Instrument, unit: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let path = if in_.loc == Some(HONG_KONG) { "/appstock/app/hkfqkline/get" } else { "/appstock/app/fqkline/get" };
        let (klt, iv) = match unit {
            "week" => (102, 'w'),
            "month" => (103, 'M'),
            _ => (101, 'd'),
        };
        let code = tencent_code(in_);
        let mut day = if end > 0 { local(in_.clock(), end).format("%Y-%m-%d").to_string() } else { String::new() };
        let fq = match self.effective_adjustment(&in_.id, Interval::new(1, iv)) {
            PriceAdjustment::Backward => "hfq",
            PriceAdjustment::None => "",
            PriceAdjustment::Forward => "qfq",
        };
        let key = format!("{fq}{unit}");
        let mut out: Vec<Bar> = Vec::new();
        while out.len() <= limit {
            let n = (limit + 1 - out.len()).min(640);
            let f = self.tencent_get(&format!("{path}?param={code},{unit},,{day},{n},{fq}"), &code).await?;
            let raw = f.get(&key).filter(|v| !v.is_null());
            anyhow::ensure!(raw.is_some(), "tencent {code}: no {key} bars");
            let rows = tencent_rows(raw).with_context(|| format!("tencent {code}"))?;
            let mut page = Vec::with_capacity(rows.len());
            for r in &rows {
                let d = NaiveDate::parse_from_str(&r.at, "%Y-%m-%d")
                    .map_err(|_| anyhow::anyhow!("tencent {code}: bar {}", quote(&r.at)))?;
                let t = local_ms(in_.clock(), period_start(d, klt).and_time(NaiveTime::MIN)) + in_.opens.as_millis() as i64;
                page.push(r.bar(t, in_.tencent_lot()));
            }
            page.append(&mut out);
            out = page;
            if rows.len() < n {
                break;
            }
            let first = NaiveDate::parse_from_str(&rows[0].at, "%Y-%m-%d").unwrap_or_default();
            day = (first - chrono::TimeDelta::days(1)).format("%Y-%m-%d").to_string();
        }
        Ok(out)
    }

    /// At least `rows` of an A share's bars of `unit` (m1, m5, m15, m30, m60)
    /// opening at or before `end` (0 for now), pages of 800 back, or all
    /// Tencent keeps, and whether it may keep more. Tencent stamps them at
    /// their ends in Beijing time as Eastmoney: 202612021450 is the 5 minutes
    /// from 14:45; the opening auction's 1-minute bar, 0930, is the first
    /// minute's. A page has the bars stamped before the time asked.
    async fn tencent_minutes(&self, in_: &Instrument, unit: &str, end: i64, rows: usize) -> anyhow::Result<(Vec<Bar>, bool)> {
        const PAGE: usize = 800;
        let (code, step) = (tencent_code(in_), tencent_unit(unit));
        let mut before = String::new();
        if end > 0 {
            // the bar opening at end is stamped a step later
            let at = end + step.as_millis() as i64 + 60_000;
            before = local(SHANGHAI, at).format("%Y%m%d%H%M").to_string();
        }
        let mut rs: Vec<TencentRow> = Vec::new();
        let mut more = true;
        let mut n = 0;
        while more && rs.len() < rows && n < TENCENT_PAGES {
            n += 1;
            let path = format!("/appstock/app/kline/mkline?param={code},{unit},{before},{PAGE}");
            let f = match self.tencent_get(&path, &code).await {
                Ok(f) => f,
                // the older pages another time
                Err(_) if !rs.is_empty() && self.a_share_source != AShareSource::Tencent => break,
                Err(e) => return Err(e),
            };
            let mut got = tencent_rows(f.get(unit)).with_context(|| format!("tencent {code}"))?;
            more = got.len() == PAGE;
            if more {
                before = got[0].at.clone();
            }
            got.append(&mut rs);
            rs = got;
        }
        let mut out = Vec::with_capacity(rs.len());
        for r in &rs {
            let t = NaiveDateTime::parse_from_str(&r.at, "%Y%m%d%H%M")
                .map_err(|_| anyhow::anyhow!("tencent {code}: bar {}", quote(&r.at)))?;
            merged(&mut out, r.bar(in_.opening(local_ms(SHANGHAI, t), step), in_.tencent_lot()));
        }
        Ok((out, more))
    }

    /// A Hong Kong market's 1-minute bars of the last five days, made of
    /// Tencent's price each minute: "0931 349.600 1041811 …", the minute's
    /// end, its last price, and the day's volume so far. A minute opens at the
    /// price of the one before; the auctions' prices, at 9:30 and 13:00, open
    /// the minute after.
    async fn tencent_points(&self, in_: &Instrument) -> anyhow::Result<Vec<Bar>> {
        let code = tencent_code(in_);
        let mut f = self.tencent_get(&format!("/appstock/app/day/query?code={code}"), &code).await?;
        let days: Option<Vec<Day>> = f
            .remove("data")
            .context("unexpected end of JSON input")
            .and_then(|v| Ok(serde_json::from_value(v)?))
            .with_context(|| format!("tencent {code}"))?;
        let mut out = Vec::new();
        for d in days.unwrap_or_default().iter().rev() {
            // newest first
            let day = NaiveDate::parse_from_str(&d.date, "%Y%m%d")
                .map_err(|_| anyhow::anyhow!("tencent {code}: day {}", quote(&d.date)))?;
            let day = local_ms(in_.clock(), day.and_time(NaiveTime::MIN));
            let (mut last, mut total) = (0.0, 0.0);
            for (i, p) in d.data.iter().enumerate() {
                let minute = || -> Option<(u64, u64, f64, f64)> {
                    let f: Vec<&str> = p.split_whitespace().collect();
                    if f.len() < 3 || f[0].len() != 4 {
                        return None;
                    }
                    Some((f[0].get(..2)?.parse().ok()?, f[0].get(2..)?.parse().ok()?, f[1].parse().ok()?, f[2].parse().ok()?))
                };
                let Some((h, m, price, sum)) = minute() else { anyhow::bail!("tencent {code}: minute {}", quote(p)) };
                let o = if i == 0 { price } else { last };
                let t = in_.opening(day + hm(h, m).as_millis() as i64, Duration::from_secs(60));
                let v = (sum - total) * in_.tencent_lot();
                merged(&mut out, Bar { t, o, h: max(o, price), l: min(o, price), c: price, v, buy: 0.0 });
                (last, total) = (price, sum);
            }
        }
        Ok(out)
    }

    /// Quotes from Tencent, fifty to a request, in lines of
    /// v_sh600795="1~国电电力~600795~5.42~5.46~…": the name, the code, the
    /// price and the last session's close. The name is in GBK, whose second
    /// bytes may be a "~", so the price is found after the code.
    pub(crate) async fn tencent_quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let base = self.tencent().map(|t| t.1).unwrap_or_default();
        let mut by_code = HashMap::new();
        let mut codes = Vec::new();
        for id in ids {
            if let Some(in_) = instrument_of(id).filter(|_| is_eastmoney(id)) {
                codes.push(tencent_code(&in_));
                by_code.insert(tencent_code(&in_), in_);
            }
        }
        let mut out = Vec::new();
        for chunk in codes.chunks(50) {
            let body = get(&self.http, &format!("{base}/q={}", chunk.join(","))).await.context("tencent quotes")?;
            // Lossy decoding keeps every ASCII byte, the separators among them.
            for line in String::from_utf8_lossy(&body).split(';') {
                let (name, val) = line.trim().split_once('=').unwrap_or((line.trim(), ""));
                let Some(in_) = by_code.get(name.strip_prefix("v_").unwrap_or(name)) else { continue };
                let f: Vec<&str> = val.trim_matches('"').split('~').collect();
                let Some(i) = f.iter().position(|x| *x == in_.code).filter(|i| i + 2 < f.len()) else { continue };
                let last: f64 = f[i + 1].parse().unwrap_or(0.0);
                if last <= 0.0 {
                    continue; // suspended, or not yet traded
                }
                let before: f64 = f[i + 2].parse().unwrap_or(0.0);
                let open = if before > 0.0 { before } else { last };
                out.push(Ticker { symbol: in_.id.clone(), open, last, ..Default::default() });
            }
        }
        Ok(out)
    }

    /// `in_`'s name and price step from Tencent: the name, in UTF-8 with its
    /// days; the step from the decimals its price is written with (5.42,
    /// 343.000), an index's OpenBar's own (Tencent writes 恒生指数's with 3,
    /// Eastmoney 2).
    pub(crate) async fn tencent_symbol(&self, in_: &Instrument) -> anyhow::Result<Symbol> {
        let code = tencent_code(in_);
        let path = if in_.loc == Some(HONG_KONG) { "/appstock/app/hkfqkline/get" } else { "/appstock/app/fqkline/get" };
        let f = self.tencent_get(&format!("{path}?param={code},day,,,1,qfq"), &code).await?;
        let q = f.get("qt").and_then(|qt| qt.get(&code)).and_then(Value::as_array).filter(|q| q.len() >= 4);
        let Some((q, name)) = q.and_then(|q| Some((q, q[1].as_str()?))) else { anyhow::bail!("tencent: no market {code}") };
        let price = q[3].as_str().map_or_else(|| q[3].to_string(), str::to_owned);
        let tick = match price.split_once('.') {
            Some((_, frac)) if !in_.index => 10f64.powf(-(frac.len() as f64)),
            _ => in_.tick,
        };
        Ok(Symbol {
            name: in_.id.clone(),
            base: in_.code.clone(),
            tick,
            desc: if in_.name.is_empty() { name.to_owned() } else { in_.name.clone() },
            ..Default::default()
        })
    }
}

#[cfg(test)]
#[path = "tencent_tests.rs"]
pub(crate) mod tests;
