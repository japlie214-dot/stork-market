//! 分时 on the chart: a line through the closes with the session's 均价 over
//! it, in place of the candles. Owner: chart math.

use egui::pos2;
use rb_core::intraday_period::{INTRADAY_KEY, intraday_avgs};
use rb_ui::canvas::{Canvas, LineStyle};

use crate::{app::App, chart::Frame, util::col};

/// Draws the bars as 分时 has them; false on a chart of another bar size.
pub fn paint(app: &mut App, cv: &mut Canvas, f: &Frame) -> bool {
    let Some(c) = app.m.c() else { return false };
    if c.interval != INTRADAY_KEY {
        return false;
    }
    let (reference, color) = (c.iv_ref, col(app.m.set.chart.line.or(f.palette.accent)));
    let (i0, i1) = (f.from.saturating_sub(1), (f.to + 1).min(f.bars.len() - 1));
    if reference > 0.0 {
        // the close before the session: what the prices are spread around
        let y = f.y(reference);
        cv.dash(pos2(f.plot.min.x, y), pos2(f.plot.max.x, y), f.px, col(f.palette.muted.alpha(0.8)), LineStyle::Dashed);
    }
    let points: Vec<egui::Pos2> = (i0..=i1).map(|i| pos2(f.x(i as i64), f.y(f.bars[i].c))).collect();
    cv.polyline(&points, 1.5, color, LineStyle::Solid);

    // the average counts from the first bar of the session at the left edge
    let day = app.m.day_of();
    let s = day(f.bars[i0].t);
    let mut first = i0;
    while first > 0 && day(f.bars[first - 1].t) == s {
        first -= 1;
    }
    let avg = intraday_avgs(&f.bars[first..=i1], &day);
    let mut line = cv.liner(1.2, col(f.palette.amber));
    for i in i0..=i1 {
        if i > i0 && day(f.bars[i].t) != day(f.bars[i - 1].t) {
            line.lift(); // a session ends: the next starts its own
        }
        line.line_to(f.x(i as i64), f.y(avg[i - first]));
    }
    true
}
