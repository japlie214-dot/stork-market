//! bottombar.go: the range presets and 转到日期. Owner: chart math.

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime};
use rb_lang::tf;
use rb_market::Bar;

use crate::{
    chart::{self, MIN_SPACING, Prices},
    model::Model,
};

pub const BOTTOM_BAR_H: f32 = 28.0;

/// The bars from a start to the newest, in bars of `iv` when the chart's do
/// not fit it: (key, label, iv).
pub const RANGE_PRESETS: [(&str, &str, &str); 8] = [
    ("1D", "1天", "5m"), ("5D", "5天", "15m"), ("1M", "1个月", "1h"), ("3M", "3个月", "4h"),
    ("6M", "6个月", "1d"), ("YTD", "YTD", "1d"), ("1Y", "1年", "1d"), ("All", "全部", "1w"),
];

/// The bar sizes a stretch of time is shown in, finest first.
const SPAN_BARS: [&str; 7] = ["5m", "15m", "1h", "4h", "1d", "1w", "1M"];

/// Go's layouts 转到日期 reads.
pub const GOTO_LAYOUTS: [&str; 5] = ["2006-01-02 15:04", "2006-01-02", "2006/01/02 15:04", "2006/01/02", "20060102"];

#[derive(Debug, Clone, Default)]
pub struct GotoState {
    pub open: bool,
    /// The date typed, what is wrong with it, and whether its field takes the
    /// focus.
    pub text: String,
    pub err: String,
    pub focus: bool,
    /// 0: a day; 1: a stretch of time.
    pub mode: usize,
}

/// When the range `key` starts, counting back from `end` on the chart's
/// clock; `None` for 全部.
fn range_start(key: &str, end: NaiveDateTime) -> Option<NaiveDateTime> {
    let months = |n| end.checked_sub_months(Months::new(n));
    match key {
        "1D" => end.checked_sub_days(Days::new(1)),
        "5D" => end.checked_sub_days(Days::new(5)),
        "1M" => months(1),
        "3M" => months(3),
        "6M" => months(6),
        "YTD" => NaiveDate::from_ymd_opt(end.year(), 1, 1).map(|d| d.and_time(NaiveTime::MIN)),
        "1Y" => months(12),
        _ => None,
    }
}

impl Model {
    fn range_from(&self, key: &str, bars: &[Bar]) -> Option<i64> {
        let zone = self.set.chart.loc();
        let end = zone.at(bars.last()?.t);
        range_start(key, end).map(|at| zone.ms(at))
    }

    /// Whether the chart's own bars show the range `key` well.
    fn range_fits(&mut self, key: &str, iv: &str) -> bool {
        let (bars, _) = self.display_bars();
        let n = bars.len();
        let Some(c) = self.c() else { return false };
        if n == 0 || c.loading {
            return false;
        }
        if c.interval == iv {
            return true;
        }
        let iv_ms = self.interval_ms();
        let Some(from) = self.range_from(key, &bars) else {
            return chart::interval_of(iv).is_some_and(|want| iv_ms >= want.ms);
        };
        if self.set.chart.kind == "renko" && bars[0].t <= from && n - bars.partition_point(|b| b.t < from) >= 2 {
            return true;
        }
        iv_ms > 0 && (20..=500).contains(&((bars[n - 1].t - from) / iv_ms))
    }

    /// Fits the bars from the start of the range `key` to the newest into the
    /// chart, the room on the right kept, the prices fitted to them.
    fn fit_range(&mut self, key: &str) {
        let (bars, _) = self.display_bars();
        let n = bars.len();
        let Some(c) = self.c() else { return };
        let w = c.plot_w;
        if n == 0 || w <= 0.0 {
            return;
        }
        let i0 = self.range_from(key, &bars).map_or(0, |from| bars.partition_point(|b| b.t < from));
        self.fit_bars(i0);
    }

    /// Fits bar `i0` to the newest into the chart.
    fn fit_bars(&mut self, i0: usize) {
        let n = self.display_bars().0.len();
        let Some(w) = self.c().map(|c| c.plot_w) else { return };
        let (home, widest) = (self.home(), self.widest());
        let Some(c) = self.c_mut() else { return };
        c.view.spacing = (w / ((n - i0) as f32 + home)).max(MIN_SPACING).min(widest);
        c.view.offset = home;
        let mut v = c.view;
        self.clamp_view(&mut v, w, n);
        if let Some(c) = self.c_mut() {
            c.view = v;
            c.scale = Prices::default();
        }
        self.sync_time();
    }

    /// A range preset picked: fitted at once where the chart's bars can show
    /// it, else in the range's own bar size, once those are in.
    pub fn pick_range(&mut self, key: &str) {
        let Some(&(key, _, iv)) = RANGE_PRESETS.iter().find(|p| p.0 == key) else { return };
        if self.range_fits(key, iv) {
            self.fit_range(key);
            return;
        }
        let Some(sym) = self.c().map(|c| c.symbol.clone()) else { return };
        self.open_synced(&sym, iv);
        if let Some(c) = self.c_mut() {
            c.pending_fit = key.into();
        }
        self.seek_pending();
    }

    /// Whether the chart's source, or this computer, has bars of `iv` back to
    /// `from`, near enough to page to.
    fn reaches(&self, iv: &str, from: i64, now: i64) -> bool {
        let Some((sym, ms)) = self.c().map(|c| c.symbol.clone()).zip(chart::interval_of(iv).map(|i| i.ms)) else { return false };
        const DAY: i64 = 86_400_000;
        // Pages of a thousand bars: past forty of them it is a long wait.
        if (now - from) / ms.max(1) > 40_000 {
            return false;
        }
        // Yahoo's own ends; the bars kept here may go further.
        let days = match ms {
            _ if !rb_market::is_yahoo(&sym) || self.twelve_serves(&sym) => return true,
            ..300_000 => 28,
            300_000..3_600_000 => 58,
            3_600_000..DAY => 728,
            _ => return true,
        };
        now - from <= days * DAY || self.keeps_bars_at(&sym, iv, from)
    }

    /// The day the chart is to show. A day further back than the bar size goes is shown
    /// in the finest one that has it, and that is said.
    pub fn go_to_day(&mut self, at: i64) {
        let now = self.now();
        let Some((sym, iv)) = self.c().map(|c| (c.symbol.clone(), c.interval.clone())) else { return };
        if !self.reaches(&iv, at, now)
            && let Some(coarser) = self.coarser(&iv, at, now)
        {
            self.open_synced(&sym, &coarser);
            let name = |iv: &str| chart::interval_of(iv).map_or(iv.to_owned(), |i| i.name());
            self.say(&tf!("%s 的数据没有那么早，已换成 %s", name(&iv), name(&coarser)));
        }
        if let Some(c) = self.c_mut() {
            c.goto_at = at;
            c.pending_span = None;
        }
        self.seek_pending();
    }

    /// The finest usual bar size longer than `iv` that goes back to `from`.
    fn coarser(&self, iv: &str, from: i64, now: i64) -> Option<String> {
        let ms = chart::interval_of(iv).map_or(0, |i| i.ms);
        SPAN_BARS.iter().find(|o| chart::interval_of(o).is_some_and(|i| i.ms > ms) && self.reaches(o, from, now)).map(|o| (*o).into())
    }

    /// Shows `from` to `to`, Unix ms, in a bar size that fits it.
    pub fn show_span(&mut self, from: i64, to: i64) {
        let now = self.now();
        let Some((sym, iv)) = self.c().map(|c| (c.symbol.clone(), c.interval.clone())) else { return };
        let fits = |o: &str, least: i64| chart::interval_of(o).is_some_and(|i| (least..=600).contains(&((to - from) / i.ms.max(1))));
        if !(fits(&iv, 40) && self.reaches(&iv, from, now)) {
            let pick = SPAN_BARS.iter().find(|o| fits(o, 0) && self.reaches(o, from, now)).unwrap_or(&"1M");
            if *pick != iv {
                self.open_synced(&sym, pick);
            }
        }
        if let Some(c) = self.c_mut() {
            c.pending_span = Some((from, to));
            c.goto_at = 0;
        }
        self.seek_pending();
    }

    /// Fits the stretch asked for into the chart, once the bars go back to it.
    fn seek_span(&mut self, from: i64, to: i64) {
        let (bars, _) = self.display_bars();
        let Some(c) = self.c_mut() else { return };
        if bars.is_empty() {
            return;
        }
        if from < bars[0].t && !c.at_start {
            self.center_on(0);
            self.load_older();
            return;
        }
        c.pending_span = None;
        let first = bars.partition_point(|b| b.t < from).min(bars.len() - 1);
        let after = bars.partition_point(|b| b.t <= to).max(first + 1);
        if after == bars.len() {
            self.fit_bars(first);
            return;
        }
        let widest = self.widest();
        let Some(c) = self.c_mut() else { return };
        c.view.spacing = (c.plot_w / (after - first) as f32).max(MIN_SPACING).min(widest);
        self.center_on((first + after) / 2);
        if let Some(c) = self.c_mut() {
            c.scale = Prices::default();
        }
        self.sync_time();
    }

    /// Does, on the chart laid out, what waited for its bars: a range picked,
    /// and a date gone to.
    pub fn seek_pending(&mut self) {
        let (bars, _) = self.display_bars();
        let Some(c) = self.c_mut() else { return };
        if c.loading || bars.is_empty() || c.plot_w <= 0.0 {
            if !c.err.is_empty() {
                c.pending_fit.clear();
                c.pending_span = None;
                c.goto_at = 0;
            }
            return;
        }
        let key = std::mem::take(&mut c.pending_fit);
        if !key.is_empty() {
            self.fit_range(&key);
        }
        if let Some((from, to)) = self.c().and_then(|c| c.pending_span) {
            self.seek_span(from, to);
        } else if self.c().is_some_and(|c| c.goto_at != 0) {
            self.seek_date();
        }
    }

    /// Centers the bar holding `goto_at`. One older than the bars loaded waits
    /// while the pages before them come, the first bar centered so that they
    /// are asked for; older than the market's first, it is the first.
    fn seek_date(&mut self) {
        let (bars, _) = self.display_bars();
        let Some(c) = self.c_mut() else { return };
        if bars.is_empty() {
            return;
        }
        if c.goto_at < bars[0].t && !c.at_start {
            self.center_on(0);
            self.load_older();
            return;
        }
        let at = std::mem::take(&mut c.goto_at);
        // Further back than there are bars: say where they begin.
        if at < bars[0].t {
            let first = self.set.chart.loc().at(bars[0].t).format("%Y-%m-%d").to_string();
            self.say(&tf!("最早的数据从 %s 开始", first));
        }
        self.center_on(bars.partition_point(|b| b.t <= at).saturating_sub(1));
        if let Some(c) = self.c_mut() {
            c.scale = Prices::default();
        }
        self.sync_time();
    }

    /// Scrolls bar `i` to the middle of the chart.
    pub(crate) fn center_on(&mut self, i: usize) {
        let n = self.display_bars().0.len();
        let Some(c) = self.c() else { return };
        let (mut v, w) = (c.view, c.plot_w);
        if n == 0 {
            return;
        }
        let right = i as f32 + (w / 2.0 - v.spacing / 2.0) / v.spacing;
        v.offset = right - (n - 1) as f32;
        self.clamp_view(&mut v, w, n);
        if let Some(c) = self.c_mut() {
            c.view = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_fits_and_a_date_is_gone_to() {
        let mut m = Model::test();
        let Some(c) = m.c_mut() else { panic!("a cell") };
        (c.plot_w, c.loading) = (800.0, false);
        let bars = c.bars.clone();
        m.pick_range("1D");
        // 25 hourly bars and the room on the right
        let want = 800.0 / (25.0 + m.home());
        assert!((m.c().map_or(0.0, |c| c.view.spacing) - want).abs() < 0.5);
        if let Some(c) = m.c_mut() {
            c.goto_at = bars[300].t + 1;
        }
        m.seek_pending();
        let c = m.c().map(|c| (c.view, c.goto_at)).unwrap_or_default();
        assert_eq!(c.1, 0);
        assert!((c.0.x(300, 800.0, bars.len()) - 400.0).abs() < 1.0);
        // A stretch in the middle fills the chart.
        m.clock.set(bars[bars.len() - 1].t);
        let (a, b) = (bars[200].t, bars[299].t);
        m.show_span(a, b);
        let c = m.c().map(|c| (c.view, c.pending_span, c.interval.clone())).unwrap();
        assert_eq!((c.1, c.2.as_str()), (None, "1h"));
        let x = |i| c.0.x(i, 800.0, bars.len());
        assert!(x(200) > -2.0 && x(200) < 12.0 && x(299) > 788.0 && x(299) < 802.0, "{} {}", x(200), x(299));
    }

    #[test]
    fn a_day_too_far_back_takes_a_longer_bar() {
        let mut m = Model::test();
        let now = m.now();
        const DAY: i64 = 86_400_000;
        if let Some(c) = m.c_mut() {
            c.symbol = "US:NVDA".into();
        }
        assert!(m.reaches("5m", now - 30 * DAY, now) && !m.reaches("5m", now - 100 * DAY, now));
        assert_eq!(m.coarser("5m", now - 100 * DAY, now).as_deref(), Some("1h"));
        assert_eq!(m.coarser("5m", now - 3000 * DAY, now).as_deref(), Some("1d"));
        if let Some(c) = m.c_mut() {
            c.symbol = "BTCUSDT".into();
        }
        assert!(m.reaches("5m", now - 100 * DAY, now) && !m.reaches("1m", now - 100 * DAY, now));
    }
}
