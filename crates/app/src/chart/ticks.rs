//! chart.go's time axis: which bars get a label, and where days begin.

use chrono::{Datelike, NaiveDateTime};
use rb_core::{
    chart::month_text,
    style::{Zone, clock_seconds_text, clock_text},
};
use rb_lang::tf;
use rb_market::Bar;

/// A tick labels bar `i` on the time axis. Its level is what changed there:
/// 1 the time of day, 2 the day, 3 the month, 4 the year.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub i: usize,
    pub text: String,
    pub level: u8,
}

/// A label step groups times into buckets; a label goes where the bucket
/// changes.
#[derive(Clone, Copy)]
enum Step {
    /// Wall-clock time in the bars' zone, so 6 hours falls on 00:00, 06:00,
    /// 12:00 and 18:00 there.
    Seconds(i64),
    /// The 1st and the 16th.
    HalfMonth,
    Months(i64),
}

impl Step {
    /// Seconds, roughly.
    fn approx(self) -> i64 {
        match self {
            Step::Seconds(d) => d,
            Step::HalfMonth => 15 * 86_400,
            Step::Months(k) => k * 30 * 86_400,
        }
    }

    fn bucket(self, t: NaiveDateTime) -> i64 {
        let month = t.year() as i64 * 12 + t.month() as i64;
        match self {
            Step::Seconds(d) => t.and_utc().timestamp() / d,
            Step::HalfMonth => month * 2 + (t.day().min(16) / 16) as i64,
            Step::Months(k) => (month - 1) / k,
        }
    }
}

const STEPS: [Step; 23] = {
    use Step::{HalfMonth, Months, Seconds};
    [
        Seconds(10), Seconds(15), Seconds(30), Seconds(60), Seconds(300), Seconds(900), Seconds(1800), Seconds(3600), Seconds(7200),
        Seconds(3 * 3600), Seconds(6 * 3600), Seconds(12 * 3600), Seconds(86_400), Seconds(2 * 86_400), Seconds(3 * 86_400),
        HalfMonth, Months(1), Months(3), Months(6), Months(12), Months(24), Months(60), Months(120),
    ]
};

/// The least room, in points, between two time labels.
pub const MIN_LABEL_GAP: f32 = 72.0;

/// The labels for bars `from..=to`, `iv_ms` apart and `spacing` points apart,
/// telling time in `zone`: the finest round step that leaves room, labelled
/// where it changes. Where two labels crowd, the one marking the bigger change
/// stays.
pub fn time_ticks(bars: &[Bar], from: usize, to: usize, iv_ms: i64, spacing: f32, zone: Zone, clock12: bool) -> Vec<Tick> {
    let iv = (iv_ms / 1000).max(1);
    let step = STEPS
        .into_iter()
        .find(|s| s.approx() >= iv && s.approx() as f32 / iv as f32 * spacing >= MIN_LABEL_GAP)
        .unwrap_or(STEPS[STEPS.len() - 1]);
    let mut out: Vec<Tick> = Vec::new();
    for i in from.max(1)..=to.min(bars.len().saturating_sub(1)) {
        let (a, b) = (zone.at(bars[i - 1].t), zone.at(bars[i].t));
        if step.bucket(a) == step.bucket(b) {
            continue;
        }
        let (level, text) = if a.year() != b.year() {
            (4, b.year().to_string())
        } else if a.month() != b.month() {
            (3, month_text(b.month()))
        } else if a.ordinal() != b.ordinal() {
            (2, tf!("%d日", b.day()))
        } else if step.approx() < 60 {
            (1, clock_seconds_text(b, clock12))
        } else {
            (1, clock_text(b, clock12))
        };
        let t = Tick { i, text, level };
        if let Some(last) = out.last_mut()
            && (i - last.i) as f32 * spacing < MIN_LABEL_GAP
        {
            if t.level > last.level {
                *last = t;
            }
            continue;
        }
        out.push(t);
    }
    out
}

/// Where a day begins among the bars: in bar `i`, `frac` of the way from its
/// open to its close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayBreak {
    pub i: usize,
    pub frac: f32,
}

/// Where days begin among bars `from..=to`, `iv_ms` long; `day_of` is when the
/// day holding a time (Unix ms) began: midnight somewhere, or a session's
/// opening. A day beginning while a bar is open, as a 12-hour bar opening at
/// 20:00 is, is marked inside it; one in a gap of the data, at the open of the
/// bar after the gap.
pub fn day_breaks(bars: &[Bar], from: usize, to: usize, iv_ms: i64, mut day_of: impl FnMut(i64) -> i64) -> Vec<DayBreak> {
    let mut out = Vec::new();
    let (first, last) = (from.max(1), (to + 1).min(bars.len().saturating_sub(1)));
    if first > last {
        return out;
    }
    let mut previous = day_of(bars[first - 1].t);
    for i in first..=last {
        let m = day_of(bars[i].t);
        if previous == m {
            continue;
        }
        previous = m;
        let prev = bars[i - 1].t;
        if m > prev && m < prev + iv_ms {
            out.push(DayBreak { i: i - 1, frac: (m - prev) as f32 / iv_ms as f32 });
        } else {
            out.push(DayBreak { i, frac: 0.0 });
        }
    }
    out
}

/// `day_of` for days beginning at midnight in `zone`.
pub fn midnights(zone: Zone) -> impl Fn(i64) -> i64 {
    move |ms| zone.ms(zone.at(ms).date().and_time(chrono::NaiveTime::MIN))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn bars(start: i64, n: usize, iv: i64) -> Vec<Bar> {
        (0..n).map(|i| Bar { t: start + i as i64 * iv, ..Default::default() }).collect()
    }

    fn at(zone: Zone, y: i32, m: u32, d: u32, h: u32) -> i64 {
        zone.ms(chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap())
    }

    fn texts(t: &[Tick]) -> Vec<&str> {
        t.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn time_ticks_step_with_the_zoom() {
        let zone = Zone::of("Asia/Shanghai");
        // Hourly bars 20 points apart: 6-hour steps, the day at midnight.
        let hourly = bars(at(zone, 2026, 10, 25, 20), 12, HOUR);
        let got = time_ticks(&hourly, 0, 11, HOUR, 20.0, zone, false);
        assert_eq!(texts(&got), ["26日", "06:00"]);
        assert_eq!((got[0].i, got[0].level), (4, 2));
        // Zoomed far out, hourly bars still get a label every few days.
        let week = bars(at(zone, 2026, 10, 18, 0), 200, HOUR);
        let got = time_ticks(&week, 0, 199, HOUR, 2.5, zone, false);
        assert!(got.len() >= 3, "8 days of hourly bars got {got:?}");
        // Daily bars, opening at 08:00 here, 6 points apart: half months.
        let daily = bars(at(zone, 2026, 9, 20, 8), 60, 24 * HOUR);
        let got = time_ticks(&daily, 0, 59, 24 * HOUR, 6.0, zone, false);
        assert_eq!(texts(&got), ["10月", "16日", "11月", "16日"]);
    }

    #[test]
    fn days_begin_where_midnight_falls() {
        let (utc, sh) = (Zone::of("UTC"), Zone::of("Asia/Shanghai"));
        let hour = bars(at(utc, 2026, 10, 27, 20), 30, HOUR);
        let twelve = bars(at(utc, 2026, 10, 27, 0), 5, 12 * HOUR);
        let gap: Vec<Bar> = [bars(at(utc, 2026, 10, 27, 20), 2, HOUR), bars(at(utc, 2026, 10, 28, 3), 2, HOUR)].concat();
        let b = |i, frac| DayBreak { i, frac };
        for (name, bars, from, to, iv, zone, want) in [
            ("hourly, UTC", &hour, 0, 29, HOUR, utc, vec![b(4, 0.0), b(28, 0.0)]),
            ("hourly, Shanghai", &hour, 0, 29, HOUR, sh, vec![b(20, 0.0)]),
            ("12 hours, Shanghai", &twelve, 0, 4, 12 * HOUR, sh, vec![b(1, 1.0 / 3.0), b(3, 1.0 / 3.0)]),
            ("in sight", &hour, 5, 27, HOUR, utc, vec![b(28, 0.0)]),
            ("the last bar in sight", &hour, 0, 3, HOUR, utc, vec![b(4, 0.0)]),
            ("gap", &gap, 0, 3, HOUR, utc, vec![b(2, 0.0)]),
        ] {
            let got = day_breaks(bars, from, to, iv, midnights(zone));
            assert_eq!(got.len(), want.len(), "{name}: {got:?}");
            for (g, w) in got.iter().zip(&want) {
                assert!(g.i == w.i && (g.frac - w.frac).abs() < 1e-4, "{name}: {got:?}");
            }
        }
    }
}
