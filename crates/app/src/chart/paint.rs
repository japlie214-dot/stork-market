//! draw.go's `drawChart`: the grid and the axes, the volume, the bars, what the
//! other features paint among them, the labels on the price axis, the panes
//! and the crosshair.

use egui::{FontId, Pos2, Rect, pos2, vec2};
use rb_core::{
    chart::{AXIS_W, Axis, TIME_H, bar_close, interval_of, nice_step, price_range, price_ticks, step_decimals},
    geom,
};
use rb_ui::{
    canvas::{self, Align, AxisTag, Canvas, FixedLabel, LineStyle, covered, on_color, with_alpha},
    kit::text,
};

use super::{Frame, PaneScale, SEP_GRIP, layout, palette, pct_text, ticks};
use crate::{app::App, chartkinds, util::col};

/// A round step at most this wide apart, in points, of the price labels.
const PRICE_GAP: f32 = 56.0;

/// A line style as the settings name it: "" dashed, "dotted", "solid".
pub fn line_style(key: &str) -> LineStyle {
    match key {
        "dotted" => LineStyle::Dotted,
        "solid" => LineStyle::Solid,
        _ => LineStyle::Dashed,
    }
}

/// Everything under the crosshair. `out` is set once there are bars to lay
/// out.
pub fn base(app: &mut App, cv: &mut Canvas, rect: Rect, hover: Option<Pos2>, out: &mut Option<Frame>) {
    let st = app.m.set.chart.clone();
    let k = palette(app);
    let bottom = rect.max.y - TIME_H; // the top of the time axis
    crate::indicators::prepare(app);
    let (main_h, panes) = layout(&app.m, rect.height() - TIME_H);
    let plot = Rect::from_min_size(rect.min, vec2(rect.width() - AXIS_W, main_h));
    if let Some(c) = app.m.c_mut() {
        (c.plot_w, c.plot_h, c.box_h) = (plot.width(), plot.height(), rect.height());
    }
    let px = cv.px();
    let line = col(k.line);
    cv.fill(rect, col(st.background.or(k.bg)));
    cv.vline(cv.mid(plot.max.x), rect.min.y, rect.max.y, px, line);
    cv.hline(rect.min.x, rect.max.x, cv.mid(bottom), px, line);
    let (drag, sep) = app.m.c().map_or((0, 0), |c| (c.drag, c.sep));
    for (i, pn) in panes.iter().enumerate() {
        let y = cv.mid(rect.min.y + pn.y);
        let held = drag == rb_core::cell::DRAG_SEP && sep == i;
        let near = drag == rb_core::cell::DRAG_NONE && hover.is_some_and(|p| (p.y - pn.y).abs() <= SEP_GRIP);
        if held || near {
            cv.fill(Rect::from_min_size(pos2(rect.min.x, y - 1.5), vec2(rect.width(), 3.0)), col(k.accent.alpha(0.6)));
        } else {
            cv.hline(rect.min.x, rect.max.x, y, px, line);
        }
    }
    let (bars, brick) = app.m.display_bars();
    let n = bars.len();
    if n == 0 || plot.width() <= 0.0 || plot.height() <= 0.0 {
        return;
    }
    let Some(c) = app.m.c() else { return };
    app.m.intraday_fit(plot.width(), &bars);
    let Some(c) = app.m.c() else { return };
    let (mut v, sym, interval, scale, replay) = (c.view, c.symbol.clone(), c.interval.clone(), c.scale, c.replay.active);
    app.m.clamp_view(&mut v, plot.width(), n);
    let (from, to) = v.span(plot.width(), n);
    if to < from {
        return;
    }
    let (from, to) = (from as usize, to as usize);
    // On a percent scale prices read as the move from the first bar in sight.
    let reference = bars[from].c;
    let percent = st.scale == "percent" && reference > 0.0;
    let (band_top, band_bottom) = st.band();
    let ax = Axis { h: plot.height(), top: band_top, bottom: band_bottom, log: st.scale == "log" };
    let mut sc = scale;
    if !sc.manual || sc.hi <= sc.lo {
        // scaling itself, or held but not yet at any prices
        (sc.lo, sc.hi) = price_range(&bars[from..=to]);
        if !st.price_only {
            (sc.lo, sc.hi) = crate::indicators::overlay_range(app, from, to, sc.lo, sc.hi, ax.log);
        }
        (sc.lo, sc.hi) = crate::compare::range(app, from, to, sc.lo, sc.hi, ax.log);
        (sc.lo, sc.hi) = app.m.intraday_scale(&bars, from, to, sc.lo, sc.hi);
        if sc.manual
            && let Some(c) = app.m.c_mut()
        {
            c.scale = sc;
        }
    }
    if let Some(c) = app.m.c_mut() {
        (c.axis, c.shown) = (ax, sc);
    }
    let last = bars[n - 1];
    let decimals = app.m.chart_decimals(last.c);
    let iv_ms = app.m.interval_ms();
    let size = st.text_size as f32;
    let font = text::font(size, 400);
    let bold = text::font(size, 600);
    let tag_font = text::font(size + 0.5, 400);
    let mut bw = (v.spacing * 0.72 * cv.scale()).floor().max(1.0) / cv.scale();
    let w = (bw * cv.scale()).round() as i64;
    if w > 1 && w % 2 == 0 {
        bw -= px; // odd, so the wick runs down its middle
    }
    let frame = Frame {
        rect,
        plot,
        panes: panes.clone(),
        bars: bars.clone(),
        brick,
        view: v,
        from,
        to,
        scale: sc,
        axis: ax,
        iv_ms,
        bw,
        px,
        decimals,
        ref_price: reference,
        percent,
        palette: k,
        pointer: hover.map(|p| rect.min + p.to_vec2()),
    };
    let f = &frame;
    let y = |p: f64| f.y(p);
    let axis_x = plot.max.x + 8.0;
    let text_color = col(st.text_color.or(k.muted));

    // The labels on the price axis, which the round prices make way for.
    let mut taken: Vec<(f32, f32)> = Vec::new();
    let show_value = st.last_price.is_empty() || st.last_price == "value";
    let show_line = st.last_price.is_empty() || st.last_price == "line";
    let last_y = cv.mid(y(last.c)).max(plot.min.y + 10.0).min(plot.min.y + plot.height() - 24.0);
    let now = app.m.now() + app.m.binance_offset;
    let close_at = interval_of(&interval).map_or(0, |iv| bar_close(last.t, &iv));
    // No countdown in a replay or Renko: bricks do not close on a fixed clock.
    let running = show_value && st.countdown && st.kind != "renko" && now >= last.t && now < close_at && app.m.counts_down(iv_ms) && !replay;
    let last_h = if running { 34.0 } else { 20.0 };
    let base_price = if st.kind == "baseline" { chartkinds::baseline_level(&bars, from, to) } else { 0.0 };
    let last_color = chartkinds::last_color(f, &st, base_price);
    let mut fixed: Vec<FixedLabel> = Vec::new();
    let fix = |top: f32, bottom: f32, at: f32, taken: &mut Vec<(f32, f32)>, fixed: &mut Vec<FixedLabel>| {
        taken.push((top, bottom));
        fixed.push(FixedLabel { top, bottom, at });
    };
    if show_value {
        fix(last_y - 10.0, last_y - 10.0 + last_h, last_y, &mut taken, &mut fixed);
    }
    let (mut high, mut low) = (from, from);
    for i in from..=to {
        if bars[i].h > bars[high].h {
            high = i;
        }
        if bars[i].l < bars[low].l {
            low = i;
        }
    }
    let inside = |yy: f32| yy >= plot.min.y && yy <= plot.max.y;
    let mut extremes: Vec<f64> = Vec::new();
    if st.high_low {
        for e in [bars[high].h, bars[low].l] {
            let yy = cv.mid(y(e));
            if inside(yy) {
                extremes.push(e);
                fix(yy - 10.0, yy + 10.0, yy, &mut taken, &mut fixed);
            }
        }
    }
    // The alerts watching, their labels on the axis too.
    let alerts: Vec<f64> = crate::tools::alert_levels(app, &sym).into_iter().filter(|&p| inside(y(p))).collect();
    for &p in &alerts {
        let yy = cv.mid(y(p));
        fix(yy - 10.0, yy + 10.0, yy, &mut taken, &mut fixed);
    }
    let mut tags: Vec<AxisTag> = crate::indicators::axis_tags(app, f, &fixed);
    let compared = crate::compare::tags(app, f);
    if !compared.is_empty() {
        tags.extend(compared);
        tags = canvas::place_tags(tags, &fixed, plot.min.y + 10.0, plot.max.y - 10.0);
    }
    taken.extend(canvas::tag_spans(&tags));

    let count = ((plot.height() / PRICE_GAP) as usize).max(2);
    let (top_price, bottom_price) = (f.price_at(plot.min.y), f.price_at(plot.max.y));
    let marks: Vec<(f32, String)> = if percent {
        let (lo, hi) = ((bottom_price / reference - 1.0) * 100.0, (top_price / reference - 1.0) * 100.0);
        let qd = step_decimals(nice_step(hi - lo, count));
        price_ticks(lo, hi, count, false).into_iter().map(|q| (cv.mid(y(reference * (1.0 + q / 100.0))), pct_text(q, qd))).collect()
    } else {
        price_ticks(bottom_price, top_price, count, ax.log)
            .into_iter()
            .map(|p| (cv.mid(y(p)), rb_core::chart::format_price(p, decimals.max(step_decimals(p)).min(10))))
            .collect()
    };
    let horz = col(st.horz_color.or(k.grid));
    let mut labelled = -1e9_f32;
    for (yy, label) in &marks {
        let yy = *yy;
        if yy < plot.min.y + 8.0 || yy > plot.max.y - 8.0 {
            continue;
        }
        if st.horz_grid {
            cv.hline(plot.min.x, plot.max.x, yy, px, horz);
        }
        if (yy - labelled).abs() < size + 4.0 || st.no_overlap && covered(yy, &taken) {
            continue;
        }
        cv.label(axis_x, yy, label, &font, text_color, Align::Start);
        labelled = yy;
    }
    let vert = col(st.vert_color.or(k.grid));
    for t in ticks::time_ticks(&bars, from, to, iv_ms, v.spacing, st.loc(), st.clock12) {
        let x = cv.mid(f.x(t.i as i64));
        if x < plot.min.x + 24.0 || x > plot.max.x - 24.0 {
            continue;
        }
        if st.vert_grid {
            cv.vline(x, plot.min.y, bottom, px, vert);
        }
        let font = if t.level >= 2 { &bold } else { &font };
        cv.label(x, bottom + TIME_H / 2.0, &t.text, font, text_color, Align::Center);
    }
    // Where each day begins: under a day's bars only, where a day has room to
    // read.
    if st.breaks && iv_ms > 0 && iv_ms < 86_400_000 && v.spacing * (86_400_000 / iv_ms) as f32 >= 24.0 {
        let color = col(st.break_color.or(k.breaks()));
        let width = st.break_width as f32 * px;
        let day_of = app.m.day_of();
        for b in ticks::day_breaks(&bars, from, to, iv_ms, day_of) {
            let at = f.x(b.i as i64) + (b.frac - 0.5) * v.spacing;
            // an even width is sharp on a pixel's edge
            let x = if st.break_width % 2 == 0 { cv.snap(at) } else { cv.mid(at) };
            if x >= plot.min.x && x <= plot.max.x {
                cv.dash(pos2(x, plot.min.y), pos2(x, bottom), width, color, line_style(&st.break_style));
            }
        }
    }
    if st.watermark {
        let (base, quote) = app.m.names(&sym);
        let iv = interval_of(&interval).map(|i| i.name()).unwrap_or_default();
        let size = if st.watermark_size > 0.0 { st.watermark_size } else { rb_core::style::WATERMARK_SIZE } as f32;
        let words = format!("{base}{} · {iv}", rb_core::app::suffix(&quote));
        let color = col(st.watermark_color.or(k.text.alpha(0.07)));
        cv.clip(plot, |cv| {
            cv.label(plot.center().x, plot.center().y, &words, &text::font(size, 700), color, Align::Center);
        });
    }

    let volume_cap = if st.volume { canvas::volume_cap(bars[from..=to].iter().map(|b| b.v).collect()) } else { 0.0 };
    cv.clip(plot, |cv| {
        chartkinds::shade_sessions(app, cv, f);
        if volume_cap > 0.0 {
            volume(app, cv, f, volume_cap);
        }
        crate::flow::paint_under(app, cv, f);
        crate::indicators::paint_underlays(app, cv, f);
        crate::drawings::paint_behind(app, cv, f);
        if !crate::intraday_period::paint(app, cv, f) {
            chartkinds::paint_bars(app, cv, f, base_price);
        }
        crate::indicators::paint_overlays(app, cv, f);
        crate::compare::paint(app, cv, f);
        crate::flow::paint_over(app, cv, f);
        if show_line {
            let yy = cv.mid(f.y(last.c));
            cv.dash(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, last_color, LineStyle::Dashed);
        }
        for &e in &extremes {
            let yy = cv.mid(f.y(e));
            cv.dash(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, col(f.palette.cross), LineStyle::Dotted);
        }
        for &p in &alerts {
            let yy = cv.mid(f.y(p));
            cv.dash(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, col(f.palette.amber), LineStyle::Dashed);
        }
        if st.high_low_marks {
            // clear of the legend: TradingView's own lies on it
            let avoid = app.m.c().map_or(geom::Rect::default(), |c| c.legend_box);
            let avoid = Rect::from_min_size(rect.min + vec2(avoid.x, avoid.y), vec2(avoid.w, avoid.h));
            for (i, price) in [(high, f.bars[high].h), (low, f.bars[low].l)] {
                let tip = pos2(cv.mid(f.x(i as i64)), cv.snap(f.y(price)));
                cv.extreme_mark(plot, tip, &f.price_text(price), &font, col(f.palette.text), col(f.palette.muted), avoid);
            }
        }
        crate::drawings::paint(app, cv, f);
        crate::sim::paint(app, cv, f);
    });

    cv.draw_tags(plot.max.x, AXIS_W, &tags, &tag_font); // under the last price's label
    for &e in &extremes {
        let yy = cv.mid(y(e));
        axis_tag(cv, plot.max.x, yy, &f.price_text(e), &tag_font, col(k.label), col(k.on_label));
    }
    for &p in &alerts {
        let yy = cv.mid(y(p));
        axis_tag(cv, plot.max.x, yy, &f.price_text(p), &tag_font, col(k.amber), egui::Color32::from_rgb(0x13, 0x17, 0x22));
    }
    chartkinds::paint_extended(app, cv, f);
    if show_value {
        cv.fill_rounded(Rect::from_min_size(pos2(plot.max.x, last_y - 10.0), vec2(AXIS_W, last_h)), last_color, 2.0);
        cv.label(axis_x, last_y, &f.price_text(last.c), &text::font(size + 0.5, 600), on_color(last_color), Align::Start);
    }
    crate::drawings::paint_labels(app, cv, f);
    if running {
        let left = close_at - now;
        cv.label(axis_x, last_y + 14.0, &rb_core::chart::countdown(left), &font, with_alpha(on_color(last_color), 0.85), Align::Start);
        cv.painter().ctx().request_repaint_after(std::time::Duration::from_millis(left as u64 % 1000 + 1));
    }
    let mut scales: Vec<PaneScale> = Vec::with_capacity(panes.len());
    for pn in &panes {
        let r = Rect::from_min_size(pos2(plot.min.x, rect.min.y + pn.y), vec2(plot.width(), pn.h));
        scales.push(crate::indicators::paint_pane(app, cv, f, pn.idx, r));
    }
    crate::drawings::paint_measure(app, cv, f);
    app.pane_scales = scales;
    *out = Some(frame);
}

/// The volume takes the candles' colors, but one lost on the background (white
/// rising candles on white) gives way to the bars' own.
fn volume(app: &mut App, cv: &mut Canvas, f: &Frame, cap: f64) {
    let st = &app.m.set.chart;
    let (up, down) = chartkinds::volume_colors(f, st);
    let (bars, px) = (&f.bars, cv.px());
    let merge = f.view.spacing < px;
    let scale = cv.scale();
    for (xc, first, last) in canvas::pixel_columns(f.from, f.to, merge, |i| canvas::mid_pixel(f.x(i as i64), scale)) {
        let vol = bars[first..=last].iter().fold(bars[first].v, |a, b| a.max(b.v));
        let h = (vol / cap).min(1.0) as f32 * f.plot.height() * 0.18;
        let color = if chartkinds::rising(st, bars, last) { up } else { down };
        let r = Rect::from_min_size(pos2(xc - f.bw / 2.0, f.plot.max.y - h), vec2(f.bw, h));
        if vol > cap {
            // past the cap: stood at it, darker and topped in the full color
            cv.fill(r, with_alpha(color, 0.6));
            cv.fill(Rect::from_min_size(r.min, vec2(r.width(), 2.0 * px)), color);
        } else {
            cv.fill(r, with_alpha(color, 0.3));
        }
    }
}

/// A label on the price axis at height `y`.
fn axis_tag(cv: &mut Canvas, x: f32, y: f32, words: &str, font: &FontId, fill: egui::Color32, ink: egui::Color32) {
    cv.fill_rounded(Rect::from_min_size(pos2(x, y - 10.0), vec2(AXIS_W, 20.0)), fill, 2.0);
    cv.label(x + 8.0, y, words, font, ink, Align::Start);
}

/// The time's label under the crosshair at `x`, kept on the axis.
fn time_tag(cv: &mut Canvas, f: &Frame, x: f32, words: &str, font: &FontId) {
    let bottom = f.rect.max.y - TIME_H;
    let w = cv.text_size(words, font).x;
    let left = (x - w / 2.0 - 8.0).max(f.plot.min.x).min(f.plot.max.x - w - 16.0);
    cv.fill_rounded(Rect::from_min_size(pos2(left, bottom + 3.0), vec2(w + 16.0, TIME_H - 6.0)), col(f.palette.label), 2.0);
    cv.label(left + 8.0, bottom + TIME_H / 2.0, words, font, col(f.palette.on_label), Align::Start);
}

/// The crosshair runs down every pane; its line across, and the label on the
/// axis, are in the pane the pointer is in. Without the pointer, the crosshair
/// of another chart of the layout.
pub fn crosshair(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let st = app.m.set.chart.clone();
    let k = f.palette;
    let bottom = f.rect.max.y - TIME_H;
    let tag_font = text::font(st.text_size as f32 + 0.5, 400);
    let style = line_style(&st.cross_style);
    let color = col(st.cross.or(k.cross));
    let px = cv.px();
    let across = |cv: &mut Canvas, y: f32, top: f32, h: f32, words: &str| {
        cv.dash(pos2(f.plot.min.x, y), pos2(f.plot.max.x, y), px, color, style);
        let at = y.max(top + 10.0).min(top + h - 10.0); // the label stays on the axis
        axis_tag(cv, f.plot.max.x, at, words, &tag_font, col(k.label), col(k.on_label));
    };
    let hover = f.pointer.filter(|p| p.x >= f.plot.min.x && p.x < f.plot.max.x && p.y >= f.rect.min.y && p.y < bottom);
    crate::sim::paint_picking(app, cv, f);
    if let Some(p) = hover {
        let (slot, t) = super::input::hover_slot(&mut app.m, p.x - f.rect.min.x);
        let (x, y) = (cv.mid(f.x(slot)), cv.mid(p.y));
        cv.dash(pos2(x, f.plot.min.y), pos2(x, bottom), px, color, style);
        if y < f.plot.max.y {
            let words = f.price_text(f.price_at(y));
            across(cv, y, f.plot.min.y, f.plot.height(), &words);
        }
        for (pn, ps) in f.panes.clone().iter().zip(app.pane_scales.clone()) {
            let top = f.rect.min.y + pn.y;
            if y >= top && y < top + pn.h {
                let value = ps.view.shown.at(y - top, ps.view.ax);
                let words = crate::indicators::value_text(app, pn.idx, value, ps.precision);
                across(cv, y, top, pn.h, &words);
            }
        }
        time_tag(cv, f, x, &st.cross_time(t, f.iv_ms), &tag_font);
        return;
    }
    // The crosshair on another chart of the layout: down this one at its time,
    // and across at its price on the same market.
    let Some(i) = app.m.synced_slot() else { return };
    let x = cv.mid(f.x(i));
    if x < f.plot.min.x || x > f.plot.max.x {
        return;
    }
    cv.dash(pos2(x, f.plot.min.y), pos2(x, bottom), px, color, style);
    let same = app.m.cross.from.and_then(|id| app.m.cell(id)).map(|c| c.symbol.clone()) == app.m.c().map(|c| c.symbol.clone());
    let price = app.m.cross.price;
    if same && !price.is_nan() {
        let y = cv.mid(f.y(price));
        if y >= f.plot.min.y && y <= f.plot.max.y {
            across(cv, y, y - 10.0, 20.0, &f.price_text(price));
        }
    }
    let t = rb_core::layout::time_at(&f.bars, i as f32, f.iv_ms);
    time_tag(cv, f, x, &st.cross_time(t, f.iv_ms), &tag_font);
}
