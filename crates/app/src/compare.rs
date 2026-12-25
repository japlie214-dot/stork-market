//! compare.go: compared markets on the chart, counted from the first bar in
//! sight: their lines, axis tags and legend rows. Owner: chart math.

use egui::{Sense, Ui, vec2};
use rb_core::compare::{CompareSeries, Projected, project_compare};
use rb_lang::{t, tf};
use rb_market::Bar;
use rb_ui::{
    canvas::{AxisTag, Canvas, LineStyle},
    kit::{IconButton, icons, text},
};

use crate::{
    app::App,
    chart::{Frame, pct_text},
    util::col,
};

/// The comparisons shown, over the window [from, to] of `bars`.
fn projected<'a>(list: &'a [CompareSeries], bars: &[Bar], from: usize, to: usize, percent: bool) -> Vec<(&'a CompareSeries, Projected)> {
    list.iter()
        .filter(|cs| !cs.hidden && !cs.bars.is_empty())
        .map(|cs| (cs, project_compare(bars, &cs.bars, from, to, percent)))
        .filter(|(_, p)| p.ok())
        .collect()
}

fn percent(app: &App, bars: &[Bar], from: usize) -> bool {
    app.m.set.chart.scale == "percent" && bars.get(from).is_some_and(|b| b.c > 0.0)
}

/// The auto scale widened by the comparisons in sight.
pub fn range(app: &mut App, from: usize, to: usize, mut lo: f64, mut hi: f64, log: bool) -> (f64, f64) {
    let (bars, _) = app.m.display_bars();
    let pct = percent(app, &bars, from);
    let Some(c) = app.m.c() else { return (lo, hi) };
    for (_, p) in projected(&c.compares, &bars, from, to, pct) {
        for i in from..=to.min(p.prices.len().saturating_sub(1)) {
            let v = p.prices[i];
            if !v.is_nan() && (!log || v > 0.0) {
                (lo, hi) = (lo.min(v), hi.max(v));
            }
        }
    }
    (lo, hi)
}

pub fn paint(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let Some(c) = app.m.c() else { return };
    for (cs, p) in projected(&c.compares, &f.bars, f.from, f.to, f.percent) {
        cv.series(|i| f.x(i as i64), |v| f.y(v), &p.prices, f.from, f.to, 0, 1.8, col(cs.color()), LineStyle::Solid);
    }
}

/// Each line's newest value in sight, on the price axis.
pub fn tags(app: &mut App, f: &Frame) -> Vec<AxisTag> {
    let Some(c) = app.m.c() else { return Vec::new() };
    let mut out = Vec::new();
    for (cs, p) in projected(&c.compares, &f.bars, f.from, f.to, f.percent) {
        let Some(i) = (f.from..=f.to.min(p.prices.len() - 1)).rev().find(|&i| !p.prices[i].is_nan()) else { continue };
        let y = f.y(p.prices[i]);
        if y < f.plot.min.y || y > f.plot.max.y {
            continue;
        }
        let text = if f.percent { pct_text(p.changes[i], 2) } else { f.price_text(p.prices[i]) };
        out.push(AxisTag { y, text, color: col(cs.color()) });
    }
    out
}

/// A row per comparison in the legend: its dot, its name, its move at bar
/// `bar`, and the buttons to hide and remove it.
pub fn legend_rows(app: &mut App, ui: &mut Ui, bar: i64) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let (bars, _) = app.m.display_bars();
    let Some(c) = app.m.c() else { return };
    if c.compares.is_empty() {
        return;
    }
    let (mut v, w) = (c.view, c.plot_w);
    app.m.clamp_view(&mut v, w, bars.len());
    let (from, to) = v.span(w, bars.len());
    let (from, to) = (from.max(0) as usize, to.max(0) as usize);
    let pct = percent(app, &bars, from);
    let Some(c) = app.m.c() else { return };
    let rows: Vec<_> = c
        .compares
        .iter()
        .map(|cs| {
            let value = (!bars.is_empty() && !cs.bars.is_empty())
                .then(|| project_compare(&bars, &cs.bars, from, to, pct))
                .filter(Projected::ok)
                .and_then(|p| {
                    let at = (bar.max(0) as usize).min(p.changes.len() - 1);
                    Some(p.changes[at])
                        .filter(|v| !v.is_nan())
                        .or_else(|| p.changes[from..=to.min(p.changes.len() - 1)].iter().rev().copied().find(|v| !v.is_nan()))
                });
            (cs.symbol.clone(), col(cs.color()), cs.hidden, cs.loading, cs.err.clone(), value)
        })
        .collect();
    for (sym, color, hidden, loading, err, value) in rows {
        let name = app.m.compare_display_name(&sym);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, if hidden { color.gamma_multiply(0.35) } else { color });
            let label = ui.label(text::rich(&name, 12.0, 500, if hidden { k.muted } else { k.text }));
            let said = tf!("对比 %s", name);
            label.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, &said));
            if !hidden {
                if loading {
                    ui.label(text::rich(t("加载中…"), 12.0, 400, k.muted));
                } else if !err.is_empty() {
                    ui.label(text::rich(t("对比没加载上"), 12.0, 400, k.down)).on_hover_text(&err);
                } else {
                    match value {
                        Some(v) => ui.label(text::rich(pct_text(v, 2), 12.0, 600, color)),
                        None => ui.label(text::rich("—", 12.0, 600, k.muted)),
                    };
                }
            }
            let (icon, tip) = if hidden { (icons::EYE_OFF, "显示对比") } else { (icons::EYE, "隐藏对比") };
            if ui.add(IconButton::new(icon, t(tip)).muted().size(18.0).icon_size(12.0)).clicked() {
                app.m.toggle_compare(&sym);
            }
            if ui.add(IconButton::new(icons::TRASH, t("移除对比")).muted().size(18.0).icon_size(12.0)).clicked() {
                app.m.remove_compare(&sym);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::Harness;

    #[test]
    fn a_comparison_has_a_legend_row_to_hide_and_remove_it() {
        let mut h = Harness::new();
        h.app_mut().m.add_compare("ETHUSDT");
        h.run();
        assert_eq!(h.app().m.set.chart.scale, "percent");
        h.click("隐藏对比");
        assert!(h.app().m.c().is_some_and(|c| c.compares[0].hidden));
        h.click("显示对比");
        h.click("移除对比");
        assert_eq!(h.app().m.set.chart.scale, "");
        assert!(!h.has("移除对比"));
    }
}
