//! The analysts' price targets as lines on a US stock's chart. The chart is
//! not stretched for them: one out of sight is named at the edge it is past.

use egui::{Align2, Shape, Stroke, Ui, pos2};
use rb_lang::t;
use rb_market::analyst::Slot;
use rb_ui::kit::text;

use crate::{app::App, chart::Frame, util::col};

/// The drawing tools float over the top of the chart, where they start out.
const UNDER_TOOLS: f32 = 54.0;

pub fn show(app: &mut App, ui: &mut Ui, frame: Option<&Frame>) {
    let Some(f) = frame else { return };
    if !app.m.set.analyst_lines {
        return;
    }
    let symbol = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
    if !symbol.starts_with("US:") {
        return;
    }
    app.m.want_analysts(&symbol, false);
    let Some(Slot::Ready(a)) = app.m.analysts.get(&symbol) else { return };
    let k = f.palette;
    let painter = ui.painter_at(f.plot);
    let (mut above, mut below) = (0.0, 0.0);
    let lines = [(a.target.high, t("最高目标"), k.up), (a.target.mean, t("平均目标"), k.accent), (a.target.low, t("最低目标"), k.down)];
    for (price, name, color) in lines {
        let Some(price) = price else { continue };
        let (y, ink) = (f.y(price), col(color));
        let words = format!("{name} {}", f.price_text(price));
        let right = f.plot.max.x - 6.0;
        if (f.plot.min.y..=f.plot.max.y).contains(&y) {
            let ends = [pos2(f.plot.min.x, y), pos2(f.plot.max.x, y)];
            painter.extend(Shape::dashed_line(&ends, Stroke::new(1.0, ink), 6.0, 4.0));
            text::paint(&painter, pos2(right, y - 2.0), Align2::RIGHT_BOTTOM, words, 11.0, 500, ink);
        } else if y < f.plot.min.y {
            text::paint(&painter, pos2(right, f.plot.min.y + UNDER_TOOLS + above), Align2::RIGHT_TOP, format!("↑ {words}"), 11.0, 500, ink);
            above += 16.0;
        } else {
            text::paint(&painter, pos2(right, f.plot.max.y - 6.0 - below), Align2::RIGHT_BOTTOM, format!("↓ {words}"), 11.0, 500, ink);
            below += 16.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rb_market::analyst::{Analysts, Slot, Target};

    use crate::testing::Harness;

    #[test]
    fn targets_are_drawn_when_switched_on_and_named_when_out_of_sight() {
        let mut h = Harness::new();
        let m = &mut h.app_mut().m;
        let c = m.c_mut().unwrap();
        (c.symbol, c.interval) = ("US:AAPL".into(), "1d".into());
        c.bars = Arc::new((0..60).map(|i| rb_market::Bar { t: 1_704_067_200_000 + i * 86_400_000, o: 10.0, h: 12.0, l: 8.0, c: 10.0, v: 1.0, ..Default::default() }).collect());
        let target = Target { low: Some(1.0), mean: Some(11.0), high: Some(90.0), ..Default::default() };
        let now = m.now();
        m.analysts.put("US:AAPL", now, Slot::Ready(Arc::new(Analysts { target, ..Default::default() })));
        h.run();
        assert!(!h.painted().iter().any(|p| p.contains("平均目标")), "off until asked for");
        h.app_mut().m.set.analyst_lines = true;
        h.run();
        assert!(["平均目标 11.00", "↑ 最高目标 90.00", "↓ 最低目标 1.00"].iter().all(|w| h.painted().iter().any(|p| p == w)), "{:?}", h.painted());
    }
}
