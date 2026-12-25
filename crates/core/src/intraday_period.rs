//! intraday_period.go: 分时, the session's minutes. Owner: chart math.
//!
//! Ported by the lead: `INTRADAY_KEY`, `intraday_of`, `IntradayFeed`.

use std::{any::Any, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Timelike;
use rb_market as market;
use rb_market::Bar;

use crate::{
    app::day_session,
    chart::{MIN_SPACING, Prices},
    model::Model,
};

pub const INTRADAY_KEY: &str = "分时";
pub const INTRADAY_BAR: &str = "1m";

pub fn intraday_of(iv: &str) -> &str {
    if iv == INTRADAY_KEY { INTRADAY_BAR } else { iv }
}

/// `f` asking for minutes in place of 分时, and `f` itself for every other bar
/// size: what the chart reads from a feed besides bars, a perpetual's funding,
/// is still the feed's own.
pub fn intraday_feed_of(f: Arc<dyn market::Feed>, iv: &str) -> Arc<dyn market::Feed> {
    if iv != INTRADAY_KEY { f } else { Arc::new(IntradayFeed(f)) }
}

/// A feed asked for minutes under 分时.
pub struct IntradayFeed(pub Arc<dyn market::Feed>);

#[async_trait]
impl market::Feed for IntradayFeed {
    async fn klines(&self, sym: &str, iv: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        self.0.klines(sym, intraday_of(iv), end, limit).await
    }
    async fn stream(&self, sym: &str, iv: &str, f: market::OnBar<'_>) -> anyhow::Result<()> {
        self.0.stream(sym, intraday_of(iv), f).await
    }
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        self.0.symbols(names).await
    }
    async fn watch(&self, symbols: &[String], f: market::OnTicker<'_>) -> anyhow::Result<()> {
        self.0.watch(symbols, f).await
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    async fn initial_klines(&self, sym: &str, iv: &str, limit: usize, preview: &mut (dyn FnMut(Vec<Bar>) + Send)) -> anyhow::Result<Vec<Bar>> {
        self.0.initial_klines(sym, intraday_of(iv), limit, preview).await
    }
    async fn cached_history_before(&self, sym: &str, iv: &str, before: i64) -> Vec<Bar> {
        self.0.cached_history_before(sym, intraday_of(iv), before).await
    }
    fn funder(&self) -> Option<&dyn market::Funder> {
        self.0.funder()
    }
}

/// Each bar's 均价: what its session has paid so far, the bars' typical
/// prices weighted by what they traded, from the session's first bar. A bar
/// that traded nothing holds the one before it; a session trading nothing at
/// all, a currency pair's, is the plain average of its prices.
pub fn intraday_avgs(bars: &[Bar], day: impl Fn(i64) -> i64) -> Vec<f64> {
    let (mut session, mut pv, mut v, mut p, mut n) = (0, 0.0, 0.0, 0.0, 0.0);
    bars.iter()
        .enumerate()
        .map(|(i, b)| {
            let d = day(b.t);
            if i == 0 || d != session {
                (session, pv, v, p, n) = (d, 0.0, 0.0, 0.0, 0.0);
            }
            let typical = (b.h + b.l + b.c) / 3.0;
            if b.v > 0.0 {
                (pv, v) = (pv + typical * b.v, v + b.v);
            }
            (p, n) = (p + typical, n + 1.0);
            if v > 0.0 { pv / v } else { p / n }
        })
        .collect()
}

/// How many minutes the day of a bar at `at` trades: the instrument's own that
/// day, less its night's where the bar is no night's (a day beginning at its
/// open, the evening before having held none, as after a holiday).
fn day_minutes_of(i: &market::Instrument, at: i64) -> u32 {
    const NINE_PM: Duration = Duration::from_secs(21 * 3600);
    if i.night <= NINE_PM {
        return i.day_minutes(at);
    }
    let loc = i.loc.unwrap_or(chrono_tz::Tz::UTC);
    let d = chrono::DateTime::from_timestamp_millis(at).unwrap_or_default().with_timezone(&loc);
    let m = u64::from(d.hour() * 60 + d.minute());
    if m >= 21 * 60 || m < i.opens.as_secs() / 60 {
        return i.minutes(); // the evening's, or the small hours of the night's
    }
    i.minutes() - ((i.night - NINE_PM).as_secs() / 60) as u32
}

/// The minutes the session of `sym` that begins at the bar `at` trades; a
/// day's for a market whose session is unknown, as a pair trades round the
/// clock.
pub fn intraday_slots(sym: &str, at: i64) -> usize {
    day_session(sym).map(|i| day_minutes_of(&i, at)).filter(|&m| m > 0).unwrap_or(24 * 60) as usize
}

impl Model {
    /// Fits the session the chart is in, once each time its bars are opened
    /// under 分时, laid over the plot as the minutes it trades, so that a day
    /// still on fills only the part it has traded.
    pub fn intraday_fit(&mut self, w: f32, bars: &[Bar]) {
        let Some(c) = self.c() else { return };
        if c.interval != INTRADAY_KEY || w <= 0.0 || c.iv_fit == c.r#gen {
            return;
        }
        let Some(last) = bars.last() else { return };
        let day = self.day_of();
        let s = day(last.t);
        let i0 = bars.partition_point(|b| b.t < s);
        let traded = bars.len() - i0;
        if traded < 2 {
            return; // a session just begun: not yet a day to fit
        }
        let slots = intraday_slots(&c.symbol, bars[i0].t).max(traded);
        let widest = self.widest();
        let Some(c) = self.c_mut() else { return };
        c.iv_fit = c.r#gen;
        c.view.spacing = (w / slots as f32).max(MIN_SPACING).min(widest);
        c.view.offset = w / c.view.spacing - traded as f32; // the first bar at the left edge
        c.scale = Prices::default();
        self.sync_time();
    }

    /// Spreads 分时's prices as far above the close before the session as
    /// below, so that a gap reads as one; several sessions in sight are read
    /// as their bars are.
    pub fn intraday_scale(&mut self, bars: &[Bar], from: usize, to: usize, lo: f64, hi: f64) -> (f64, f64) {
        let day = self.day_of();
        let Some(c) = self.c_mut() else { return (lo, hi) };
        c.iv_ref = 0.0;
        if c.interval != INTRADAY_KEY || from > to || to >= bars.len() {
            return (lo, hi);
        }
        let s = day(bars[to].t);
        let i0 = (from..=to).find(|&i| day(bars[i].t) == s).unwrap_or(to + 1);
        if i0 > from + 1 || i0 > to || i0 == 0 || day(bars[i0 - 1].t) == s {
            return (lo, hi);
        }
        let reference = bars[i0 - 1].c;
        if reference <= 0.0 {
            return (lo, hi);
        }
        let mut far = rb_lang::go::max(hi - reference, reference - lo);
        if far <= 0.0 {
            far = reference * 0.01;
        }
        c.iv_ref = reference;
        (reference - far, reference + far)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_average_is_weighted_by_volume_and_restarts_each_day() {
        let bar = |t, p: f64, v| Bar { t, o: p, h: p, l: p, c: p, v, ..Default::default() };
        let day = |t: i64| t / 100;
        let got = intraday_avgs(&[bar(0, 10.0, 1.0), bar(1, 20.0, 3.0), bar(2, 40.0, 0.0), bar(100, 5.0, 0.0), bar(101, 7.0, 0.0)], day);
        assert_eq!(got, [10.0, 17.5, 17.5, 5.0, 6.0]);
    }
}
