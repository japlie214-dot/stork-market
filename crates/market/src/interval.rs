//! Bar sizes, and making those a feed lacks of those it has (interval.go).

use std::sync::Arc;

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone};
use chrono_tz::Tz;

use crate::{
    exchange::join_bar,
    feed::{Feed, OnBar},
    market::Bar,
};

/// A bar size as TradingView takes it: `n` of a unit, seconds (s), minutes
/// (m), hours (h), days (d), weeks (w) or months (M). Its key is how OpenBar
/// names it: "5s", "6m", "3h", "2d", "1w", "3M".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Interval {
    pub n: u32,
    pub unit: char,
}

// The units, the most of each TradingView takes, and their length; a month's
// is 30 days, as long as the chart counts it.
const UNITS: [(char, u32, i64); 6] = [
    ('s', 59, 1000),
    ('m', 1440, 60_000),
    ('h', 24, 3_600_000),
    ('d', 365, 86_400_000),
    ('w', 52, 7 * 86_400_000),
    ('M', 12, 30 * 86_400_000),
];

/// Reads a key, written one way only: "1h", not "60m"; "6m", not "06m".
pub fn parse_interval(key: &str) -> Option<Interval> {
    let unit = key.chars().last()?;
    let num = &key[..key.len() - unit.len_utf8()];
    let n: u32 = num.parse().ok()?;
    if n == 0 || n.to_string() != num || unit == 'm' && n.is_multiple_of(60) {
        return None;
    }
    UNITS.iter().any(|&(u, most, _)| u == unit && n <= most).then_some(Interval { n, unit })
}

impl Interval {
    pub const fn new(n: u32, unit: char) -> Self {
        Self { n, unit }
    }

    pub fn key(&self) -> String {
        format!("{}{}", self.n, self.unit)
    }

    /// How long a bar is, a month counted as 30 days.
    pub fn ms(&self) -> i64 {
        UNITS.iter().find(|u| u.0 == self.unit).map_or(0, |u| i64::from(self.n) * u.2)
    }

    /// Whether it is seconds, minutes or hours.
    pub fn intraday(&self) -> bool {
        matches!(self.unit, 's' | 'm' | 'h')
    }

    /// How many bars of `base` make one: minutes and hours of minutes or
    /// hours, days of days, weeks of weeks, months of months; `None` where
    /// `base` does not divide it.
    fn of(&self, base: Interval) -> Option<usize> {
        if self.intraday() != base.intraday() || !self.intraday() && self.unit != base.unit {
            return None;
        }
        let (a, b) = (self.ms(), base.ms());
        (b != 0 && a % b == 0).then(|| (a / b) as usize)
    }

    /// When the bar holding `t` (Unix ms) opens on `loc`'s clock: minutes and
    /// hours from midnight, the day's last shorter where they do not divide a
    /// day, as TradingView's; days from 1 January 1970, or with `weekdays`,
    /// Monday to Friday counted only, as a market closed at the weekend
    /// trades; weeks from a Monday, months from January.
    pub(crate) fn bucket(&self, t: i64, loc: Tz, weekdays: bool) -> i64 {
        let d = local(loc, t);
        let date = d.date_naive();
        let epoch = NaiveDate::default();
        // Days since 1 January 1970 by the calendar, whatever the clocks did.
        let mut days = (date - epoch).num_days();
        let n = i64::from(self.n);
        let midnight = |days: i64| local_ms(loc, (epoch + chrono::TimeDelta::days(days)).and_time(NaiveTime::MIN));
        match self.unit {
            'd' => {
                if weekdays {
                    // the weekday's index, from the Monday before 1 January 1970
                    let mut wd = (days + 3) / 7 * 5 + ((days + 3) % 7).min(4);
                    wd = wd / n * n;
                    days = wd / 5 * 7 + wd % 5 - 3;
                } else {
                    days = days / n * n;
                }
                midnight(days)
            }
            // 1 January 1970 was a Thursday, three days after a Monday
            'w' => {
                let weeks = (days + 3) / 7 / n * n;
                midnight(weeks * 7 - 3)
            }
            'M' => {
                let m = (i64::from(d.year()) * 12 + i64::from(d.month0())) / n * n;
                NaiveDate::from_ymd_opt((m / 12) as i32, (m % 12 + 1) as u32, 1).map_or(t, |d| local_ms(loc, d.and_time(NaiveTime::MIN)))
            }
            _ => {
                let size = self.ms();
                let day = midnight(days);
                if size == 0 { t } else { day + (t - day) / size * size }
            }
        }
    }
}

/// `t` (Unix ms) on `loc`'s clock.
pub(crate) fn local(loc: Tz, t: i64) -> DateTime<Tz> {
    loc.timestamp_millis_opt(t).single().unwrap_or_else(|| loc.timestamp_nanos(0))
}

/// Go's `time.Date(...).UnixMilli()`: a time the clocks show twice is the
/// first of the two, and one they skip is read with the offset before the
/// jump, which lands after it.
pub(crate) fn local_ms(loc: Tz, at: NaiveDateTime) -> i64 {
    match loc.from_local_datetime(&at).earliest() {
        Some(d) => d.timestamp_millis(),
        None => {
            let before = at - chrono::TimeDelta::days(1);
            let offset = loc.offset_from_utc_datetime(&before).fix().local_minus_utc();
            at.and_utc().timestamp_millis() - i64::from(offset) * 1000
        }
    }
}

/// When a bar's day began, by the market's own rule.
pub type SessionFn = Arc<dyn Fn(i64) -> i64 + Send + Sync>;

/// How a feed with no bars of `iv` makes them: `n` of its `base` bars each, by
/// `iv`'s buckets on `loc`'s clock, each bar's open moved on by `shift` first,
/// days counted on weekdays only where `weekdays` says.
#[derive(Clone)]
pub struct Grouping {
    pub iv: Interval,
    pub base: String,
    pub n: usize,
    pub loc: Tz,
    pub shift: i64,
    pub weekdays: bool,
    /// When set, when a bar's day began (a metal's at 18:00 in New York): bars
    /// group by it, and each group opens there.
    pub session: Option<SessionFn>,
}

impl std::fmt::Debug for Grouping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Grouping({} of {} x {}, {}, shift {}, weekdays {}, session {})", self.iv.key(), self.n, self.base, self.loc, self.shift, self.weekdays, self.session.is_some())
    }
}

impl Grouping {
    pub fn new(iv: Interval, base: impl Into<String>, n: usize, loc: Tz) -> Self {
        Self { iv, base: base.into(), n, loc, shift: 0, weekdays: false, session: None }
    }

    pub(crate) fn key(&self, t: i64) -> i64 {
        match &self.session {
            Some(s) => s(t),
            None => self.iv.bucket(t + self.shift, self.loc, self.weekdays),
        }
    }

    /// Merges bars into the buckets. A minute's or an hour's opens at its
    /// bucket, a longer one at its first bar, as the market's own days open.
    pub fn group(&self, bars: &[Bar]) -> Vec<Bar> {
        let mut out: Vec<Bar> = Vec::new();
        let mut key = 0;
        for &b in bars {
            let k = self.key(b.t);
            if k == key
                && let Some(last) = out.last_mut()
            {
                *last = join_bar(*last, b);
                continue;
            }
            key = k;
            let mut b = b;
            if self.iv.intraday() || self.session.is_some() {
                b.t = k;
            }
            out.push(b);
        }
        out
    }

    /// `f`'s klines of `iv` made of its base bars, asked `page` at most at a
    /// time from the newest: enough for `limit` of them and the one before,
    /// the oldest left out where it may be missing its first bars.
    pub async fn klines(&self, f: &dyn Feed, symbol: &str, mut end: i64, limit: usize, page: usize) -> anyhow::Result<Vec<Bar>> {
        let want = (limit + 1) * self.n;
        let mut src: Vec<Bar> = Vec::new();
        let mut more = true;
        while src.len() < want {
            let k = page.min(want - src.len());
            let mut got = f.klines(symbol, &self.base, end, k).await?;
            let (len, first) = (got.len(), got.first().map(|b| b.t));
            got.append(&mut src);
            src = got;
            match first {
                Some(first) if len >= k => end = first - 1,
                _ => {
                    more = false;
                    break;
                }
            }
        }
        let mut bars = self.group(&src);
        let cut = !bars.is_empty() && (more || (self.iv.intraday() || self.session.is_some()) && bars[0].t < src[0].t);
        if cut {
            bars.remove(0);
        }
        let skip = bars.len().saturating_sub(limit);
        bars.drain(..skip);
        Ok(bars)
    }

    /// Follows `f`'s bars of `iv` made of its base ones: the newest group's
    /// bars so far first, then each update of them. `closed` is always false.
    pub async fn stream(&self, f: &dyn Feed, symbol: &str, out: OnBar<'_>) -> anyhow::Result<()> {
        let seed = f.klines(symbol, &self.base, 0, self.n).await?;
        let mut gr = Grouper::new(self.clone());
        for b in seed {
            gr.add(b);
        }
        f.stream(symbol, &self.base, &mut |b, _, at| out(gr.add(b), false, at)).await
    }
}

/// Follows the newest group as its base bars stream in: seeded with the
/// group's bars so far, it turns each bar into the group holding it.
pub struct Grouper {
    g: Grouping,
    parts: Vec<Bar>, // the newest group's, by open
}

impl Grouper {
    pub fn new(g: Grouping) -> Self {
        Self { g, parts: Vec::new() }
    }

    pub fn add(&mut self, b: Bar) -> Bar {
        let g = &self.g;
        let key = g.key(b.t);
        self.parts.retain(|p| g.key(p.t) == key && p.t != b.t);
        self.parts.push(b);
        self.parts.sort_by_key(|p| p.t);
        g.group(&self.parts)[0]
    }
}

/// How a feed with bars of `natives` makes bars of `key`: `n` of the longest
/// of them that divides it. The flag is false for one of `natives` itself,
/// which needs no grouping.
pub fn grouping_of(key: &str, natives: &[&str], loc: Tz) -> anyhow::Result<(Grouping, bool)> {
    let no_bars = || anyhow::anyhow!("no bars of {}", rb_lang::go::quote(key));
    let iv = parse_interval(key).ok_or_else(no_bars)?;
    let best = natives
        .iter()
        .filter_map(|k| Some((*k, iv.of(parse_interval(k)?)?)))
        .min_by_key(|x| x.1);
    let (base, n) = best.filter(|x| x.1 > 0).ok_or_else(no_bars)?;
    Ok((Grouping::new(iv, base, n, loc), n > 1))
}

/// How a stock's or a future's feed makes days, weeks or months more than one:
/// of its days, weeks or months, by the day each is on in its market, its days
/// by weekdays: 2 days are two sessions, not a Friday alone for the weekend
/// after it. Their opens are at midnight, at the open, or for a future at
/// 18:00 the evening before: twelve hours on, each is on its day.
pub fn calendar_grouping(key: &str, loc: Tz) -> Option<Grouping> {
    let iv = parse_interval(key)?;
    if iv.intraday() || iv.n == 1 {
        return None;
    }
    let mut g = Grouping::new(iv, format!("1{}", iv.unit), iv.n as usize, loc);
    (g.shift, g.weekdays) = (12 * 3_600_000, true);
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binance::{Symbol, Ticker};
    use crate::feed::OnTicker;
    use async_trait::async_trait;
    use parking_lot::Mutex;

    #[test]
    fn keys_are_written_one_way() {
        for key in ["1s", "59s", "1m", "6m", "1439m", "1h", "24h", "1d", "2d", "1w", "3M", "12M"] {
            assert_eq!(parse_interval(key).map(|i| i.key()).as_deref(), Some(key));
        }
        for key in ["", "m", "0m", "06m", "+5m", "60m", "120m", "60s", "25h", "13M", "1y", "1.5h", "1分"] {
            assert_eq!(parse_interval(key), None, "{key}");
        }
        let (g, grouped) = grouping_of("7m", &["1m", "3m", "1h"], chrono_tz::UTC).unwrap();
        assert_eq!((g.base.as_str(), g.n, grouped), ("1m", 7, true));
        assert!(!grouping_of("1h", &["1m", "1h"], chrono_tz::UTC).unwrap().1);
        assert!(grouping_of("1s", &["1m"], chrono_tz::UTC).is_err());
        assert!(calendar_grouping("1d", chrono_tz::UTC).is_none());
        assert_eq!(calendar_grouping("2d", chrono_tz::UTC).unwrap().base, "1d");
    }

    // A feed of 1-minute bars: those of a page asked for, then on its stream
    // updates of them.
    struct FakeMinutes {
        page: Vec<Bar>,
        updates: Vec<Bar>,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl Feed for FakeMinutes {
        async fn klines(&self, _: &str, iv: &str, _: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
            self.asked.lock().push(format!("klines {iv} {limit}"));
            Ok(self.page.clone())
        }
        async fn stream(&self, _: &str, iv: &str, f: OnBar<'_>) -> anyhow::Result<()> {
            self.asked.lock().push(format!("stream {iv}"));
            for &b in &self.updates {
                f(b, false, b.t);
            }
            anyhow::bail!("closed")
        }
        async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<Symbol>> {
            Ok(Vec::new())
        }
        async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
            let _ = Ticker::default();
            Ok(())
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn bar(t: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { t, o, h, l, c, v, buy: 0.0 }
    }

    // A grouped stream starts from the group's minutes so far, and each update
    // of a minute is the group holding it, a new group starting afresh.
    #[tokio::test]
    async fn stream_grouped() {
        let t0 = 1_795_672_800_000;
        let f = FakeMinutes {
            page: vec![bar(t0 - 60_000, 9.0, 9.0, 9.0, 9.0, 5.0), bar(t0, 1.0, 2.0, 1.0, 2.0, 1.0)],
            updates: vec![
                bar(t0 + 60_000, 2.0, 3.0, 2.0, 3.0, 1.0),
                bar(t0 + 60_000, 2.0, 4.0, 0.5, 3.5, 2.0),
                bar(t0 + 180_000, 3.5, 3.6, 3.4, 3.5, 1.0),
            ],
            asked: Mutex::default(),
        };
        let mut got = Vec::new();
        let g = Grouping::new(Interval::new(3, 'm'), "1m", 3, chrono_tz::UTC);
        assert!(g.stream(&f, "MEXC:BTCUSDT", &mut |b, _, _| got.push(b)).await.is_err());
        let want = [
            bar(t0, 1.0, 3.0, 1.0, 3.0, 2.0),
            bar(t0, 1.0, 4.0, 0.5, 3.5, 3.0), // the minute updated, not added twice
            bar(t0 + 180_000, 3.5, 3.6, 3.4, 3.5, 1.0),
        ];
        assert_eq!(got, want);
        assert_eq!(*f.asked.lock(), ["klines 1m 3", "stream 1m"]);
    }
}
