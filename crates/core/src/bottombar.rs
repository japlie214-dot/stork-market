//! bottombar.go: the range presets and 转到日期. Owner: chart math.

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime};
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

    /// Does, on the chart laid out, what waited for its bars: a range picked,
    /// and a date gone to.
    pub fn seek_pending(&mut self) {
        let (bars, _) = self.display_bars();
        let Some(c) = self.c_mut() else { return };
        if c.loading || bars.is_empty() || c.plot_w <= 0.0 {
            if !c.err.is_empty() {
                c.pending_fit.clear();
                c.goto_at = 0;
            }
            return;
        }
        let key = std::mem::take(&mut c.pending_fit);
        if !key.is_empty() {
            self.fit_range(&key);
        }
        if self.c().is_some_and(|c| c.goto_at != 0) {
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
    }
}
