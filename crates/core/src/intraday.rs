//! intraday.go: the days' minutes, double-clicked open: their data. The dialog
//! keeps an [`Intraday`] and draws it. Owner: chart math.

use std::{collections::HashMap, sync::Arc};

use parking_lot::Mutex;
use rb_market as market;
use rb_market::Bar;

use crate::{
    app::{day_session, err_text, shorten},
    intraday_period::intraday_slots,
    model::Model,
    spawn::Task,
};

pub const MAX_INTRA_DAYS: usize = 10;

pub struct Intraday {
    pub sym: String,
    pub name: String,
    /// The chart's days as the dialog opened.
    pub days: Arc<Vec<Bar>>,
    /// The newest day shown, an index of days.
    pub last: usize,
    /// How many days show, 1 to MAX_INTRA_DAYS.
    pub span: usize,
    pub decimals: i64,
    /// Whether the bars count what traded: a currency pair's do not, nor have
    /// an average.
    pub volume: bool,
    pub feed: Arc<dyn market::Feed>,
    /// The days asked for, by their bar's time.
    pub got: HashMap<i64, Arc<Mutex<DayMinutes>>>,
    pub tasks: Vec<Task>,
    /// A touchpad's scrolling not yet a day.
    pub wheel: f32,
    /// Till then a click beside the dialog is the second of a double click,
    /// not one closing it.
    pub keep: i64,
}

/// A day's minutes as they came: of 1 minute or of 5 ("" none to be had), or
/// what went wrong.
#[derive(Debug, Clone, Default)]
pub struct DayMinutes {
    pub bars: Vec<Bar>,
    pub iv: String,
    /// The minutes a whole day trades, 0 unknown.
    pub minutes: i64,
    pub err: String,
    pub in_: bool,
}

/// A day with minutes to draw, and the close the day before (0 unknown).
#[derive(Debug, Clone, Default)]
pub struct ShownDay {
    pub day: Bar,
    pub prev: f64,
    pub m: DayMinutes,
}

/// The days shown: those with minutes, oldest first, and of the rest how many
/// are on their way, have none to be had and failed, with the first failure.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub days: Vec<ShownDay>,
    pub waiting: usize,
    pub none: usize,
    pub failed: usize,
    pub err: String,
}

/// How long a bar of `iv` is: 5 minutes or 1.
pub fn iv_ms(iv: &str) -> i64 {
    if iv == "5m" { 300_000 } else { 60_000 }
}

/// When the bars of `sym`'s day opening at `t` open, from `from` to `to`, when
/// it opens and how many minutes it trades. A future's day begins the evening
/// before, China's the weekday evening before and over by 18:00, its night's
/// minutes the next day's; the auction before a market opens belongs to its
/// day. Binance and the currency pairs trade round the clock.
pub fn day_window(sym: &str, t: i64) -> (i64, i64, i64, i64) {
    let Some(i) = day_session(sym) else { return (t, t, t + 86_400_000, 1440) };
    let open = i.session_start(t);
    let from = if i.fx || !i.spot.is_zero() { open } else { open - 10 * 60_000 };
    let mut to = open + 86_400_000;
    if market::is_cn_future(sym) {
        let loc = i.loc.unwrap_or(chrono_tz::Tz::UTC);
        let d = chrono::DateTime::from_timestamp_millis(t).unwrap_or_default().with_timezone(&loc);
        if let Some(end) = d.date_naive().and_hms_opt(18, 0, 0).and_then(|n| n.and_local_timezone(loc).earliest()) {
            to = end.timestamp_millis();
        }
    }
    (from, open, to, i64::from(i.minutes()))
}

/// The bars opening in [from, to): of a minute where the feed still has all of
/// them, else of 5 minutes (Eastmoney keeps a day of minutes, Yahoo a month);
/// none where it has neither.
pub async fn day_bars(feed: &dyn market::Feed, sym: &str, from: i64, open: i64, to: i64, now: i64) -> anyhow::Result<(Vec<Bar>, String)> {
    for iv in ["1m", "5m"] {
        let (bars, whole) = bars_in(feed, sym, iv, from, open, to, now).await?;
        if whole && !bars.is_empty() {
            return Ok((bars, iv.into()));
        }
    }
    Ok((Vec::new(), String::new()))
}

/// Pages back from `to` until it reaches `open`, a page of a thousand at a time
/// (a day of Binance's minutes takes two), and keeps the bars from `from` to
/// `to`. The flag is whether the feed's bars go back to `open`, so that none of
/// the day's are missing: Eastmoney's minutes begin at today's.
/// shortcut: a market's first day reads as missing when it opens late; fine
/// while nobody looks at listing days.
async fn bars_in(feed: &dyn market::Feed, sym: &str, iv: &str, from: i64, open: i64, to: i64, now: i64) -> anyhow::Result<(Vec<Bar>, bool)> {
    let mut end = if to > now { 0 } else { to - 1 }; // the day is still on
    let mut bars: Vec<Bar> = Vec::new();
    let mut whole = false;
    for _ in 0..4 {
        let got = feed.klines(sym, iv, end, 1000).await?;
        let (first, n) = (got.first().map(|b| b.t), got.len());
        let mut all = got;
        all.append(&mut bars);
        bars = all;
        if first.is_some_and(|t| t <= open) {
            whole = true;
            break;
        }
        match first {
            Some(t) if n >= 1000 => end = t - 1,
            _ => break,
        }
    }
    bars.retain(|b| b.t >= from && b.t < to);
    Ok((bars, whole))
}

impl Intraday {
    /// The oldest day shown.
    pub fn first(&self) -> usize {
        self.last + 1 - self.span
    }

    /// The close the day before day `i`, 0 unknown.
    pub fn prev(&self, i: usize) -> f64 {
        if i > 0 { self.days[i - 1].c } else { 0.0 }
    }

    pub fn shown(&self) -> Shown {
        let mut s = Shown::default();
        for i in self.first()..=self.last {
            let m = self.got.get(&self.days[i].t).map(|m| m.lock().clone()).filter(|m| m.in_);
            match m {
                None => s.waiting += 1,
                Some(m) if !m.err.is_empty() => {
                    s.failed += 1;
                    if s.err.is_empty() {
                        s.err = m.err;
                    }
                }
                Some(m) if m.bars.is_empty() => s.none += 1,
                Some(m) => s.days.push(ShownDay { day: self.days[i], prev: self.prev(i), m }),
            }
        }
        s
    }
}

impl Model {
    /// Asks for the minutes of the days shown not asked for yet, each day on its
    /// own: those in come back when the days shown move.
    pub fn load_intraday(&mut self, d: &mut Intraday) {
        for i in d.first()..=d.last {
            let t = d.days[i].t;
            if d.got.contains_key(&t) {
                continue;
            }
            let (from, open, to, minutes) = day_window(&d.sym, t);
            let slot = Arc::new(Mutex::new(DayMinutes { minutes, ..Default::default() }));
            d.got.insert(t, slot.clone());
            let (feed, sym, post, now) = (d.feed.clone(), d.sym.clone(), self.post(), self.now());
            d.tasks.push(self.spawn(async move {
                let got = day_bars(feed.as_ref(), &sym, from, open, to, now).await;
                {
                    let mut m = slot.lock();
                    m.in_ = true;
                    match got {
                        Ok((bars, iv)) => {
                            // How many minutes the day trades, as its first bar
                            // says: a day the evening before left no night has its
                            // day sessions alone, and no calendar is needed.
                            if let (Some(_), Some(b)) = (day_session(&sym), bars.first()) {
                                m.minutes = intraday_slots(&sym, b.t) as i64;
                            }
                            (m.bars, m.iv) = (bars, iv);
                        }
                        Err(e) => m.err = shorten(&err_text(&e), 160),
                    }
                }
                post.post_model(|_| {}); // a frame shows them
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    /// Answers klines from bars by size, as Binance does: at most `limit` of
    /// them opening at or before `end`.
    #[derive(Default)]
    struct Paged {
        bars: HashMap<&'static str, Vec<Bar>>,
        asked: Mutex<usize>,
    }

    #[async_trait]
    impl market::Feed for Paged {
        async fn klines(&self, _sym: &str, iv: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
            *self.asked.lock() += 1;
            let mut all = self.bars.get(iv).map_or(&[][..], Vec::as_slice);
            if end > 0 {
                all = &all[..all.partition_point(|b| b.t <= end)];
            }
            Ok(all[all.len().saturating_sub(limit)..].to_vec())
        }
        async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
            unimplemented!()
        }
        async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
            unimplemented!()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn run(from: i64, n: usize, ms: i64) -> Vec<Bar> {
        (0..n).map(|i| Bar { t: from + i as i64 * ms, o: 1.0, h: 1.0, l: 1.0, c: 1.0, v: 1.0, ..Default::default() }).collect()
    }

    /// TestDayBars
    #[tokio::test]
    async fn day_bars_of_a_minute_or_five() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 1).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
        let (from, to, now) = (day, day + 86_400_000, day + 100 * 86_400_000);
        // Three days of minutes: the middle one takes two pages of a thousand.
        let f = Paged { bars: [("1m", run(day - 86_400_000, 3 * 1440, 60_000))].into(), ..Default::default() };
        let (got, iv) = day_bars(&f, "BTCUSDT", from, from, to, now).await.unwrap();
        assert_eq!((iv.as_str(), got.len(), got[0].t, got[1439].t, *f.asked.lock()), ("1m", 1440, from, to - 60_000, 2));
        // Minutes from the day's noon on only: the 5 minutes, which go back further.
        let f = Paged { bars: [("1m", run(day + 43_200_000, 2 * 1440, 60_000)), ("5m", run(day - 86_400_000, 3 * 288, 300_000))].into(), ..Default::default() };
        let (got, iv) = day_bars(&f, "BTCUSDT", from, from, to, now).await.unwrap();
        assert_eq!((iv.as_str(), got.len()), ("5m", 288));
        // Eastmoney's minutes begin at today's open, and today's auction before it: whole.
        let open = day + 34_200_000;
        let mut bars = run(open - 60_000, 1, 60_000);
        bars.extend(run(open, 240, 60_000));
        let f = Paged { bars: [("1m", bars)].into(), ..Default::default() };
        let (got, iv) = day_bars(&f, "SSE:600519", open - 600_000, open, open + 86_400_000, now).await.unwrap();
        assert_eq!((iv.as_str(), got.len()), ("1m", 241));
        // Neither goes back that far.
        let f = Paged { bars: [("1m", run(to, 100, 60_000)), ("5m", run(to, 100, 300_000))].into(), ..Default::default() };
        let (got, iv) = day_bars(&f, "BTCUSDT", from, from, to, now).await.unwrap();
        assert!(got.is_empty() && iv.is_empty());
    }
}
