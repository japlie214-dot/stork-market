//! The price's usual range and its expected move as lines on the chart. One out
//! of sight is left out: the window has them all.

use egui::{Align2, Shape, Stroke, Ui, pos2};
use rb_lang::tf;
use rb_ui::kit::text;

use crate::{app::App, chart::Frame, util::col};

pub fn show(app: &mut App, ui: &mut Ui, frame: Option<&Frame>) {
    let Some(f) = frame else { return };
    if !app.m.set.outlook.lines {
        return;
    }
    let symbol = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
    app.m.want_daily(&symbol);
    let Some(r) = app.m.outlook_of(&symbol) else { return };
    let k = f.palette;
    let mut lines = Vec::new();
    if let Some(b) = r.band {
        lines.push((b.mean, tf!("%d 年平均", app.m.set.outlook.years()), k.accent));
        for (z, name) in [(1.0, "+1σ"), (2.0, "+2σ"), (-1.0, "−1σ"), (-2.0, "−2σ")] {
            lines.push((b.at(z), name.to_string(), k.muted));
        }
    }
    if let Some(m) = &r.moves {
        lines.push((m.price(r.price, 1.0), tf!("%d 天预期上沿", m.days), k.up));
        lines.push((m.price(r.price, -1.0), tf!("%d 天预期下沿", m.days), k.down));
    }
    let painter = ui.painter_at(f.plot);
    for (price, name, color) in lines {
        let (y, ink) = (f.y(price), col(color));
        if price <= 0.0 || !(f.plot.min.y..=f.plot.max.y).contains(&y) {
            continue;
        }
        painter.extend(Shape::dashed_line(&[pos2(f.plot.min.x, y), pos2(f.plot.max.x, y)], Stroke::new(1.0, ink), 2.0, 4.0));
        // the analysts' names are on the right
        text::paint(&painter, pos2(f.plot.min.x + 60.0, y - 2.0), Align2::LEFT_BOTTOM, format!("{name} {}", f.price_text(price)), 11.0, 500, ink);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rb_core::outlook::{DAY, Daily};
    use rb_market::Bar;

    use crate::testing::Harness;

    #[test]
    fn the_range_is_drawn_when_switched_on() {
        let mut h = Harness::new();
        let m = &mut h.app_mut().m;
        let now = m.now();
        let near = m.c().unwrap().bars.last().unwrap().c;
        let bars = (0..1200).map(|i| {
            let c = near * (1.0 + 0.001 * (i % 2) as f64);
            Bar { t: now - (1200 - i) * DAY, o: c, h: c, l: c, c, v: 1.0, ..Default::default() }
        });
        m.outlook.daily.insert("BTCUSDT".into(), (now, Daily::Ready(Arc::new(bars.collect()))));
        h.run();
        let drawn = |h: &Harness| h.painted().iter().any(|p| p.starts_with("3 年平均"));
        assert!(!drawn(&h), "off until asked for");
        h.app_mut().m.set.outlook.lines = true;
        h.run();
        assert!(drawn(&h) && h.painted().iter().any(|p| p.starts_with("30 天预期上沿")), "{:?}", h.painted());
    }
}
