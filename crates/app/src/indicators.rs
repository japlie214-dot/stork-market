//! Indicators and compared markets on the chart: their lines, panes, axis
//! tags, legend rows, the list to add them from and their settings.
//! Owner: indicators.
//!
//! The frame calls every `pub fn` here.

mod dialogs;
mod editor;
#[cfg(test)]
mod editor_tests;
#[cfg(test)]
mod view_tests;
mod script;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use egui::{Color32, Rect, Ui, UiBuilder, pos2, vec2};
use rb_core::{
    chart::{Axis, Prices, nice_step, price_ticks, step_decimals},
    indicator::{IndKind, Indicator, PLOT_HIST, PLOT_LINE, PLOT_MARK, PLOT_VOLUME, Series, kind_of},
    style::HexColor,
};
use rb_lang::{t, tf};
use rb_ui::{
    canvas::{self, Align, AxisTag, Canvas, FixedLabel, LineStyle, with_alpha},
    kit::{Checkbox, IconButton, icons, text},
};

use crate::{
    app::App,
    chart::{Frame, PaneScale, layout},
    chartkinds,
    util::col,
};

pub use dialogs::dialogs;

#[derive(Debug, Default)]
pub struct IndUi {
    /// The scripts' folder is being watched.
    watching: bool,
}

/// Brings the values of every shown indicator of the cell up to date.
pub fn prepare(app: &mut App) {
    if !app.ind_ui.watching {
        app.ind_ui.watching = true;
        app.m.watch_scripts();
    }
    let Some(c) = app.m.c() else { return };
    let shown: Vec<Indicator> = c.indicators.iter().filter(|i| i.shows_on(&c.interval)).cloned().collect();
    for ind in &shown {
        app.m.update_series(ind);
    }
}

/// The shown indicators of the cell with their kinds and values.
fn shown(app: &App) -> impl Iterator<Item = (&Indicator, Arc<IndKind>, &Series)> {
    app.m.c().into_iter().flat_map(|c| {
        c.indicators.iter().filter(|i| i.shows_on(&c.interval)).filter_map(|i| Some((i, kind_of(&i.kind)?, c.series.get(&i.id)?)))
    })
}

fn pick(set: &[HexColor], j: usize, def: &str) -> Color32 {
    let d = HexColor::parse(def).unwrap_or_default().color();
    col(set.get(j).map_or(d, |h| h.or(d)))
}

fn color(ind: &Indicator, k: &IndKind, j: usize) -> Color32 {
    pick(&ind.colors, j, k.plots.get(j).map_or("", |p| &p.color))
}

fn width(ind: &Indicator, j: usize) -> f32 {
    ind.widths.get(j).map_or(1.0, |&w| w.max(1.0) as f32)
}

fn style_of(ind: &Indicator, j: usize) -> LineStyle {
    match ind.styles.get(j) {
        Some(1) => LineStyle::Dashed,
        Some(2) => LineStyle::Dotted,
        _ => LineStyle::Solid,
    }
}

/// The color of bar `i` of a bar plot.
fn bar_color(app: &App, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, j: usize, i: usize) -> Color32 {
    let down = || pick(&ind.downs, j, &k.plots[j].down);
    if k.plots[j].style == PLOT_VOLUME {
        return if chartkinds::rising(&app.m.set.chart, &f.bars, i) { color(ind, k, j) } else { down() };
    }
    let v = s.at(j, i as i64);
    let c = if v < 0.0 { down() } else { color(ind, k, j) };
    if i > 0 && v.abs() < s.at(j, i as i64 - 1).abs() { with_alpha(c, 0.45) } else { c }
}

fn value_of(app: &App, k: &IndKind, precision: i64, v: f64) -> String {
    if v.is_nan() {
        return "—".into();
    }
    if precision >= 0 {
        return rb_core::chart::format_price(v, precision);
    }
    match k.decimals {
        -2 => rb_core::chart::format_volume(v),
        -1 => rb_core::chart::format_price(v, app.m.chart_decimals(v.abs())),
        -3 => rb_core::chart::format_price(v, app.m.chart_decimals(v.abs()).min(8)),
        d => rb_core::chart::format_price(v, d),
    }
}

/// The auto scale widened by the indicators over the candles.
pub fn overlay_range(app: &mut App, from: usize, to: usize, mut lo: f64, mut hi: f64, log: bool) -> (f64, f64) {
    for (ind, k, s) in shown(app) {
        if k.key == "vpvr" || ind.no_scale {
            continue;
        }
        if k.script.is_some() {
            let (l, h) = rb_core::script_draw::script_range(ind, &k, s, from, to, f64::INFINITY, f64::NEG_INFINITY, true);
            if l <= h && (!log || l > 0.0) {
                (lo, hi) = (lo.min(l), hi.max(h));
            }
            continue;
        }
        if k.pane {
            continue;
        }
        let off = ind.offset as i64;
        for (j, vals) in s.out.iter().enumerate().take(k.plots.len()) {
            if ind.plot_hidden(&k, j) || k.plots[j].free {
                continue;
            }
            let (a, b) = ((from as i64 - off).max(0) as usize, ((to as i64 - off + 1).max(0) as usize).min(vals.len()));
            for &v in vals.get(a..b).unwrap_or_default() {
                if v.is_finite() && (!log || v > 0.0) {
                    (lo, hi) = (lo.min(v), hi.max(v));
                }
            }
        }
    }
    (lo, hi)
}

/// The auto scale widened by the compared markets.
pub fn compare_range(_app: &mut App, _from: usize, _to: usize, lo: f64, hi: f64, _log: bool) -> (f64, f64) {
    (lo, hi)
}

/// The newest values of the lines of one indicator, with their colors.
fn newest(app: &App, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, main: bool) -> Vec<(f64, Color32)> {
    let mut out = Vec::new();
    let Some(last) = f.bars.len().checked_sub(1) else { return out };
    // bigtrades: marks, not lines to follow to the axis
    if ind.no_labels || k.key == "vpvr" || k.key == "bigtrades" {
        return out;
    }
    for (j, p) in k.plots.iter().enumerate() {
        if rb_core::script_draw::plot_not_in(ind, k, s, j, rb_pine::DISPLAY_PRICE_SCALE) || p.style == PLOT_MARK || (k.script.is_some() && script::over_candles(k, j) != main) {
            continue;
        }
        let i = last as i64 - ind.offset as i64 - script::shift(s, j);
        let v = s.at(j, i);
        if v.is_finite() {
            let c = if k.script.is_some() {
                script::plot_color(ind, k, s, j, i.max(0) as usize)
            } else if p.style == PLOT_LINE {
                color(ind, k, j)
            } else {
                bar_color(app, f, ind, k, s, j, last)
            };
            if c != Color32::TRANSPARENT {
                out.push((v, c.to_opaque()));
            }
        }
    }
    out
}

/// The indicators' values on the price axis, spread around the fixed labels.
pub fn axis_tags(app: &mut App, f: &Frame, fixed: &[FixedLabel]) -> Vec<AxisTag> {
    let mut tags = Vec::new();
    if !app.m.set.chart.ind_values {
        return tags;
    }
    for (ind, k, s) in shown(app) {
        if k.pane && k.script.is_none() {
            continue;
        }
        for (v, c) in newest(app, f, ind, &k, s, true) {
            let y = f.y(v);
            if y >= f.plot.min.y && y <= f.plot.max.y {
                tags.push(AxisTag { y, text: value_of(app, &k, ind.precision_of(), v), color: c });
            }
        }
    }
    if tags.is_empty() {
        return tags;
    }
    canvas::place_tags(tags, fixed, f.plot.min.y + 10.0, f.plot.max.y - 10.0)
}

/// What goes behind the bars (bands, a script's backgrounds and fills).
pub fn paint_underlays(app: &mut App, cv: &mut Canvas, f: &Frame) {
    for (ind, k, s) in shown(app) {
        if k.script.is_some() {
            script::under(cv, f, ind, &k, s, &|v| f.y(v), f.plot, true);
        } else if !k.pane && k.fill.len() == 2 && !ind.plot_hidden(&k, k.fill[0]) && !ind.plot_hidden(&k, k.fill[1]) {
            let (a, b) = (k.fill[0], k.fill[1]);
            if let (Some(top), Some(bottom)) = (s.out.get(a), s.out.get(b)) {
                let c = with_alpha(color(ind, &k, a), 0.07);
                cv.fill_between(|i| f.x(i as i64), |v| f.y(v), top, bottom, f.from, f.to, ind.offset as isize, c);
            }
        }
    }
}

/// The lines and marks over the bars.
pub fn paint_overlays(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let bg = col(app.m.set.chart.background.or(f.palette.bg));
    let sym = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
    let price = |p: f64| app.m.comma_price(&sym, p);
    let look = script::TradeLook { up: col(f.palette.up), down: col(f.palette.down), halo: bg.gamma_multiply(0.85), price: &price };
    for (ind, k, s) in shown(app) {
        if k.key == "vpvr" {
            vpvr(cv, f, ind, &k);
        } else if k.key == "bigtrades" {
            crate::flow::big_trades(cv, f, ind, &k, s);
        } else if k.key == "micro" {
            crate::flow::micro_marks(app, cv, f);
        } else if k.script.is_some() {
            script::over(cv, f, ind, &k, s, &|v| f.y(v), f.plot, true);
            let forced = k.script.as_ref().is_some_and(|sc| sc.force_overlay);
            if (!k.pane || forced)
                && let Some(res) = s.vm.as_ref().filter(|v| v.err.is_none()).and_then(|v| v.strategy.as_ref())
            {
                script::trades(cv, f, res, &look);
            }
        } else if !k.pane {
            lines(cv, f, ind, &k, s, &|v| f.y(v));
        }
    }
}

/// A built-in kind's line and dot plots.
fn lines(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32) {
    let off = ind.offset as isize;
    for (j, p) in k.plots.iter().enumerate() {
        let Some(vals) = s.out.get(j) else { continue };
        if ind.plot_hidden(k, j) {
            continue;
        }
        let c = color(ind, k, j);
        if p.style == PLOT_LINE {
            cv.series(|i| f.x(i as i64), y, vals, f.from, f.to, off, width(ind, j), c, style_of(ind, j));
        } else if p.style == PLOT_MARK {
            for i in f.from..=f.to {
                let v = s.at(j, i as i64 - off as i64);
                if v.is_finite() {
                    cv.circle(pos2(f.x(i as i64), y(v)), 2.5, c);
                }
            }
        }
    }
}

/// The volume at each price of the bars in sight, from the right edge.
fn vpvr(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind) {
    let p = |j: usize| ind.params.get(j).copied().unwrap_or(k.params[j].def);
    let prof = rb_core::vpvr::compute_vpvr(&f.bars[f.from..=f.to], p(0) as usize, p(1));
    let look = ProfileLook {
        up: color(ind, k, 0),
        down: pick(&ind.downs, 0, &k.plots[0].down),
        poc: color(ind, k, 1),
        va: color(ind, k, 2),
        poc_w: width(ind, 1).max(1.5),
        va_w: width(ind, 2),
        width_pct: p(2),
        show_va: p(3) != 0.0,
        right: true,
        poc_style: LineStyle::Solid,
    };
    paint_profile(cv, &prof, f.plot, &|v| f.y(v), &look);
}

/// How a volume profile is painted: its colors and widths, how wide its
/// longest bar is in percent of its area, whether it marks the Value Area, and
/// whether its bars stand on the area's right edge or its left.
pub(crate) struct ProfileLook {
    pub up: Color32,
    pub down: Color32,
    pub poc: Color32,
    pub va: Color32,
    pub poc_w: f32,
    pub va_w: f32,
    pub width_pct: f64,
    pub show_va: bool,
    pub right: bool,
    pub poc_style: LineStyle,
}

/// Paints `prof` across `area`: the Value Area band, the stacked up and down
/// volume bars, the VAH and VAL dashed lines and the POC line.
pub(crate) fn paint_profile(cv: &mut Canvas, prof: &rb_core::vpvr::VpvrProfile, area: Rect, y: &dyn Fn(f64) -> f32, look: &ProfileLook) {
    if prof.bins.is_empty() || !(prof.max_vol > 0.0) || !(area.width() > 0.0) {
        return;
    }
    let (left, right) = (area.min.x, area.max.x);
    if look.show_va {
        let (a, b) = (y(prof.vah), y(prof.val));
        let (top, bottom) = (a.min(b).max(area.min.y), a.max(b).min(area.max.y));
        if bottom > top {
            cv.fill(Rect::from_min_max(pos2(left, top), pos2(right, bottom)), with_alpha(look.va, 0.05));
        }
    }
    let widest = area.width() * (look.width_pct / 100.0) as f32;
    for (n, bin) in prof.bins.iter().enumerate() {
        if bin.total <= 0.0 {
            continue;
        }
        let (top, bottom) = (cv.snap(y(bin.hi)), cv.snap(y(bin.lo)));
        if bottom < area.min.y || top > area.max.y || bottom <= top {
            continue;
        }
        let gap = if bottom - top > 3.0 { 1.0 } else { 0.0 };
        let h = (bottom - top - gap).max(cv.px());
        let alpha = match look.show_va {
            false => 0.45,
            true if n >= prof.val_idx && n <= prof.vah_idx => 0.55,
            true => 0.22,
        };
        let total = (widest * (bin.total / prof.max_vol) as f32).max(cv.px());
        let up = total * (bin.up / bin.total) as f32;
        // Down then up from the edge the bars stand on: up nearest it.
        let (edge, out) = if look.right { (right, -1.0) } else { (left, 1.0) };
        let (far, mid) = (cv.snap(edge + out * total), cv.snap(edge + out * up));
        let between = |a: f32, b: f32| Rect::from_min_max(pos2(a.min(b), top), pos2(a.max(b), top + h));
        if bin.down > 0.0 && mid != far {
            cv.fill(between(mid, far), with_alpha(look.down, alpha));
        }
        if bin.up > 0.0 && mid != edge {
            cv.fill(between(mid, edge), with_alpha(look.up, alpha));
        }
    }
    let inside = |yy: f32| yy >= area.min.y && yy <= area.max.y;
    if look.show_va {
        for level in [prof.vah, prof.val] {
            let yy = cv.mid(y(level));
            if inside(yy) {
                cv.dash(pos2(left, yy), pos2(right, yy), look.va_w, with_alpha(look.va, 0.85), LineStyle::Dashed);
            }
        }
    }
    let yy = cv.mid(y(prof.poc));
    if inside(yy) {
        cv.stroke(pos2(left, yy), pos2(right, yy), look.poc_w, look.poc, look.poc_style);
    }
}

pub fn paint_compares(_app: &mut App, _cv: &mut Canvas, _f: &Frame) {}

/// The pane of the indicator at place `idx`, in `rect`; how it laid its values
/// out.
pub fn paint_pane(app: &mut App, cv: &mut Canvas, f: &Frame, idx: usize, rect: Rect) -> PaneScale {
    let none = PaneScale::default();
    let Some((ind, iv)) = app.m.c().and_then(|c| Some((c.indicators.get(idx)?.clone(), c.interval.clone()))) else { return none };
    let Some(k) = kind_of(&ind.kind) else { return none };
    let on = ind.shows_on(&iv);
    let s = if on { app.m.c().and_then(|c| c.series.get(&ind.id)) } else { None };
    let mut ax = Axis { h: rect.height(), top: 0.1, bottom: 0.92, log: false };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let levels = ind.levels(&k);
    if let Some(s) = s.filter(|_| k.script.is_some()) {
        (lo, hi) = rb_core::script_draw::script_range(&ind, &k, s, f.from, f.to, lo, hi, false);
    } else if let Some(s) = s {
        for (j, p) in k.plots.iter().enumerate() {
            if ind.plot_hidden(&k, j) {
                continue;
            }
            let mut seen = false;
            for i in f.from..=f.to {
                let v = s.at(j, i as i64 - ind.offset as i64);
                if v.is_finite() {
                    (lo, hi, seen) = (lo.min(v), hi.max(v), true);
                }
            }
            if p.style == PLOT_HIST && seen {
                (lo, hi) = (lo.min(0.0), hi.max(0.0));
            } else if p.style == PLOT_VOLUME {
                (lo, ax.bottom) = (0.0, 1.0);
            }
        }
        for &l in &levels {
            (lo, hi) = (lo.min(l), hi.max(l));
        }
    }
    let manual = app.m.c().and_then(|c| c.pane_views.get(&ind.id)).is_some_and(|pv| pv.scale.manual);
    if !manual
        && !ind.item_hidden("labels")
        && let Some(s) = app.m.c().and_then(|c| c.series.get(&ind.id)).filter(|s| on && s.vm.as_ref().is_some_and(|v| v.err.is_none()))
    {
        (lo, hi) = script::pane_text_range(cv, f, s, ax.h, ax.top, ax.bottom, lo, hi);
    }
    if lo > hi {
        (lo, hi) = (0.0, 1.0);
    } else if lo == hi {
        let d = (hi.abs() * 0.01).max(1e-8);
        (lo, hi) = (lo - d, hi + d);
    }
    let held = app.m.c().and_then(|c| c.pane_views.get(&ind.id)).map(|pv| pv.scale).filter(|p| p.manual);
    let sc = held.unwrap_or(Prices { lo, hi, ..Default::default() });
    if let Some(c) = app.m.c_mut() {
        let pv = c.pane_views.entry(ind.id).or_default();
        (pv.shown, pv.ax) = (sc, ax);
    }
    let y = |v: f64| rect.min.y + sc.y(v, ax);
    let st = app.m.set.chart.clone();
    let pal = f.palette;
    let s = if on { app.m.c().and_then(|c| c.series.get(&ind.id)) } else { None };

    let mut tags = Vec::new();
    if let Some(s) = s
        && st.ind_values
    {
        for (v, c) in newest(app, f, &ind, &k, s, false) {
            let yy = cv.mid(y(v));
            if yy >= rect.min.y && yy <= rect.max.y {
                tags.push(AxisTag { y: yy, text: value_of(app, &k, ind.precision_of(), v), color: c });
            }
        }
        tags = canvas::spread_tags(tags, rect.min.y + 10.0, rect.max.y - 10.0);
    }
    let size = st.text_size as f32;
    let font = text::font(size, 400);
    let taken: Vec<(f32, f32)> = canvas::tag_spans(&tags).collect();
    let count = ((rect.height() / 36.0) as usize).max(2);
    let (top, bottom) = (sc.at(0.0, ax), sc.at(rect.height(), ax));
    let step = nice_step(top - bottom, count);
    for v in price_ticks(bottom, top, count, false) {
        let yy = cv.mid(y(v));
        if yy < rect.min.y + 8.0 || yy > rect.max.y - 8.0 {
            continue;
        }
        if st.horz_grid {
            cv.hline(rect.min.x, rect.max.x, yy, f.px, col(st.horz_color.or(pal.grid)));
        }
        if st.no_overlap && canvas::covered(yy, &taken) {
            continue;
        }
        let words = if k.decimals == -2 { rb_core::chart::format_volume(v) } else { rb_core::chart::format_price(v, step_decimals(step).min(10)) };
        cv.label(rect.max.x + 8.0, yy, &words, &font, col(st.text_color.or(pal.muted)), Align::Start);
    }
    if let Some(s) = s {
        cv.clip(rect, |cv| {
            if k.script.is_some() {
                script::under(cv, f, &ind, &k, s, &y, rect, false);
                script::over(cv, f, &ind, &k, s, &y, rect, false);
                return;
            }
            if k.band && levels.len() == 2 {
                let (a, b) = (y(levels[0]), y(levels[1]));
                cv.fill(Rect::from_min_max(pos2(rect.min.x, a.min(b)), pos2(rect.max.x, a.max(b))), with_alpha(color(&ind, &k, 0), 0.08));
            }
            for &l in &levels {
                let yy = cv.mid(y(l));
                cv.dash(pos2(rect.min.x, yy), pos2(rect.max.x, yy), f.px, with_alpha(col(pal.muted), 0.6), LineStyle::Dashed);
            }
            // The bars first, behind the lines, which they would cut.
            for (j, p) in k.plots.iter().enumerate() {
                if ind.plot_hidden(&k, j) || !matches!(p.style, PLOT_HIST | PLOT_VOLUME) {
                    continue;
                }
                let merge = f.view.spacing < f.px;
                let scale = cv.scale();
                for (xc, first, last) in canvas::pixel_columns(f.from, f.to, merge, |i| canvas::mid_pixel(f.x(i as i64), scale)) {
                    let mut at = first;
                    for i in first..=last {
                        if s.at(j, i as i64).abs() > s.at(j, at as i64).abs() {
                            at = i;
                        }
                    }
                    let v = s.at(j, at as i64);
                    if !v.is_finite() {
                        continue;
                    }
                    let mut c = bar_color(app, f, &ind, &k, s, j, at);
                    let (a, b) = if p.style == PLOT_VOLUME {
                        c = with_alpha(c, 0.5);
                        (y(v).min(rect.max.y - f.px), rect.max.y)
                    } else {
                        let (z, v) = (y(0.0), y(v));
                        (z.min(v), z.max(v).max(z.min(v) + f.px))
                    };
                    cv.fill(Rect::from_min_max(pos2(xc - f.bw / 2.0, a), pos2(xc + f.bw / 2.0, b)), c);
                }
            }
            lines(cv, f, &ind, &k, s, &y);
        });
    }
    cv.draw_tags(rect.max.x, rb_core::chart::AXIS_W, &tags, &text::font(size + 0.5, 400));
    PaneScale { view: rb_core::pane::PaneView { scale: held.unwrap_or_default(), shown: sc, ax }, precision: ind.precision_of() }
}

/// A pane's value under the crosshair.
pub fn value_text(app: &mut App, idx: usize, value: f64, precision: i64) -> String {
    match app.m.c().and_then(|c| c.indicators.get(idx)).and_then(|i| kind_of(&i.kind)) {
        Some(k) => value_of(app, &k, precision, value),
        None => rb_core::chart::format_price(value, app.m.chart_decimals(value.abs())),
    }
}

/// The legend's rows: those over the candles under the values, a pane's at its
/// top.
pub fn legend_rows(app: &mut App, ui: &mut Ui, bar: i64) {
    let Some(c) = app.m.c() else { return };
    let (list, iv, h) = (c.indicators.clone(), c.interval.clone(), c.box_h);
    let n = app.m.display_bars().0.len() as i64;
    let bar = if bar < 0 || bar >= n { n - 1 } else { bar };
    let (_, panes) = layout(&app.m, h - rb_core::chart::TIME_H);
    let origin = ui.clip_rect().min;
    for (idx, ind) in list.iter().enumerate() {
        if ind.hidden_on_interval(&iv) {
            continue;
        }
        let Some(k) = kind_of(&ind.kind) else { continue };
        match panes.iter().find(|p| p.idx == idx) {
            Some(p) => {
                let area = Rect::from_min_size(origin + vec2(10.0, p.y + 3.0), vec2(ui.clip_rect().width() - 90.0, 20.0));
                let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("pane-legend", ind.id)));
                row(app, &mut child, ind, &k, bar);
            }
            None if app.m.c().is_some_and(|c| !c.ind_collapsed) => row(app, ui, ind, &k, bar),
            None => {}
        }
    }
}

/// A script's switches (input.bool) under its legend row, by their groups.
fn switches(app: &mut App, ui: &mut Ui, ind: &Indicator, k: &IndKind) {
    let list = k.switches();
    if list.is_empty() {
        return;
    }
    let pal = rb_ui::kit::theme::palette(ui.ctx());
    let mut set = None;
    egui::Frame::new().fill(pal.bg.to32().gamma_multiply(0.92)).stroke(egui::Stroke::new(1.0, pal.line.to32())).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.vertical(|ui| {
            let mut group = "";
            for p in list {
                let pd = &k.params[p];
                if pd.group != group {
                    group = &pd.group;
                    if !group.is_empty() {
                        ui.label(text::rich(group, 11.0, 400, pal.muted));
                    }
                }
                let mut on = ind.params.get(p).is_some_and(|&v| v != 0.0);
                let words = t(&pd.name);
                let name = tf!("开关 %s %s", k.short, words);
                if ui.add(Checkbox::new(&mut on, words).name(name)).changed() {
                    set = Some((p, f64::from(u8::from(on))));
                }
            }
        });
    });
    if let Some((p, v)) = set {
        if let Some(i) = app.m.c_mut().and_then(|c| c.indicators.iter_mut().find(|i| i.id == ind.id))
            && let Some(slot) = i.params.get_mut(p)
        {
            *slot = v;
        }
        app.m.save();
    }
}

fn row(app: &mut App, ui: &mut Ui, ind: &Indicator, k: &IndKind, bar: i64) {
    let pal = rb_ui::kit::theme::palette(ui.ctx());
    let (titles, inputs, values) = (app.m.set.chart.ind_titles, app.m.set.chart.ind_inputs, app.m.set.chart.ind_legend_values);
    let mut act = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add_space(4.0);
        let mut words = if titles { t(&k.short) } else { String::new() };
        if ind.legend_inputs == "show" || inputs && ind.legend_inputs != "hide" {
            words = format!("{words} {}", crate::chart::legend::shorten(&ind.param_text(), 40));
        }
        let ink = if ind.hidden { pal.muted } else { pal.text };
        ui.label(text::rich(words.trim(), 12.0, 500, ink));
        if !k.broken.is_empty() {
            ui.label(text::rich(crate::chart::legend::shorten(&k.broken, 48), 12.0, 400, pal.down));
        } else if let Some(err) = app.m.c().and_then(|c| c.series.get(&ind.id)).and_then(|s| s.vm.as_ref()).and_then(|v| v.err.as_ref()) {
            let why = rb_lang::tf!("运行出错：%s", err.to_string()); ui.label(text::rich(crate::chart::legend::shorten(&why, 48), 12.0, 400, pal.down)).on_hover_text(why);
        }
        // ahead of the buttons hovering brings, so it stays where it is clicked
        if !ind.hidden
            && let Some(r) = app.m.c().and_then(|c| c.series.get(&ind.id)).and_then(|s| s.vm.as_ref()).and_then(|v| v.strategy.as_ref())
        {
            let ink = if r.net_profit < 0.0 { pal.down } else if r.total_trades == 0 && r.pos_side == 0 { pal.muted } else { pal.up };
            let words = rb_lang::tf!("回测 %s (%d笔)", format!("{:+.1}%", r.net_profit_pct), r.total_trades);
            let pill = egui::Button::new(text::rich(words, 11.0, 600, ink)).fill(ink.to32().gamma_multiply(0.14));
            if ui.add(pill).on_hover_text(t("打开策略回测报告")).clicked() {
                app.m.strategy.id = ind.id;
                app.strategy.open = true;
            }
        }
        let over = crate::chart::legend::over_row(ui, ind.id);
        if (over || ind.toggles) && !k.switches().is_empty() {
            let name = t(if ind.toggles { "开关：收起" } else { "开关：在图例下展开" });
            let button = IconButton::new(if ind.toggles { icons::CHEVRON } else { icons::MORE_CHEVRON }, name.clone()).muted().size(18.0).icon_size(11.0).tooltip(name);
            if ui.add(button).clicked() {
                act = Some(3);
            }
        } let eye = if ind.hidden { (icons::EYE_OFF, "显示指标") } else { (icons::EYE, "隐藏指标") };
        for (what, (icon, name)) in [eye, (icons::GEAR, "指标设置"), (icons::CLOSE, "删除指标")].into_iter().enumerate().filter(|(what, _)| over || *what == 0 && ind.hidden) {
            if ui.add(IconButton::new(icon, t(name)).muted().size(18.0).icon_size(11.0).tooltip(t(name))).clicked() {
                act = Some(what);
            }
        }
        if values
            && !ind.hidden
            && !ind.no_status_values
            && k.key != "vpvr"
            && let Some(s) = app.m.c().and_then(|c| c.series.get(&ind.id))
        {
            for j in 0..k.plots.len().min(s.out.len()) {
                if rb_core::script_draw::plot_not_in(ind, k, s, j, rb_pine::DISPLAY_STATUS_LINE) {
                    continue;
                }
                let i = bar - ind.offset as i64 - script::shift(s, j);
                let v = s.at(j, i);
                if !v.is_finite() {
                    continue;
                }
                let c = if k.script.is_some() {
                    script::plot_color(ind, k, s, j, i.max(0) as usize).to_opaque()
                } else if k.plots[j].color.is_empty() {
                    pal.text.to32()
                } else {
                    color(ind, k, j)
                };
                ui.label(text::rich(value_of(app, k, ind.precision_of(), v), 12.0, 400, rb_ui::kit::Color::from32(c)));
            }
        }
        if let Some(live) = k.live {
            let palette = crate::chart::palette(app);
            let (hint, _) = live.status(&app.m);
            if !hint.is_empty() {
                ui.label(text::rich(hint, 12.0, 400, pal.muted));
            }
            if !ind.hidden {
                for (words, c) in live.legend(&app.m, &palette) {
                    ui.label(text::rich(words.trim(), 12.0, 400, rb_ui::kit::Color::from32(crate::util::col(c))));
                }
            }
        }
        crate::chart::legend::keep_row(ui, ind.id);
    });
    match act {
        Some(0) => {
            if let Some(i) = app.m.c_mut().and_then(|c| c.indicators.iter_mut().find(|i| i.id == ind.id)) {
                i.hidden = !i.hidden;
            }
            app.m.save();
        }
        Some(1) => dialogs::open_settings(app, ind.id),
        Some(2) => app.m.remove_indicator(ind.id),
        Some(3) => {
            if let Some(i) = app.m.c_mut().and_then(|c| c.indicators.iter_mut().find(|i| i.id == ind.id)) {
                i.toggles = !i.toggles;
            }
            app.m.save();
        }
        _ => {}
    }
    if ind.toggles {
        switches(app, ui, ind, k);
    }
}

/// Opens the settings of the chart's indicator `id`.
pub fn open_settings(app: &mut App, id: i64) {
    dialogs::open_settings(app, id);
}

/// Opens the list to add indicators from.
pub fn open_list(app: &mut App) {
    app.m.ind.list = true;
    app.m.ind.query.clear();
    app.m.ind.focus = true;
    app.m.scan_scripts();
    app.m.publish_ui();
}
