//! What a Pine script draws (script_draw.go's painting): plots, levels, fills,
//! backgrounds, bar colors, shapes, drawing objects, tables and a strategy's
//! trades.

use egui::{Color32, Pos2, Rect, pos2, vec2};
use rb_core::{
    indicator::{IndKind, Indicator, Series},
    script_draw::{self as draw, TABLE_MARGIN, TABLE_PAD_X, TABLE_PAD_Y},
};
use rb_pine as pine;
use rb_ui::{
    canvas::{
        Align, BandPoint, Bubble, Canvas, FillEdge, Gradient, HAlign, LineStyle, Marker, VAlign, flatten_curve, on_color,
    },
    kit::text,
};

use crate::chart::Frame;

/// Whether plot `j` belongs to the candles' pane.
pub(super) fn over_candles(k: &IndKind, j: usize) -> bool {
    !k.pane || k.script.as_ref().and_then(|s| s.plots.get(j)).is_some_and(|p| p.force_overlay)
}

pub(super) use draw::plot_shift as shift;

fn rgba(c: (u8, u8, u8, u8)) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0, c.1, c.2, c.3)
}

/// A packed color that draws something.
fn solid(v: f64) -> Option<Color32> {
    draw::solid(v).map(rgba)
}

/// A packed color; transparent for na.
fn packed(v: f64) -> Color32 {
    solid(v).unwrap_or(Color32::TRANSPARENT)
}

/// Plot `j`'s color at bar `i`: as the settings have it, unless it changes from
/// bar to bar, else as the script has it. Transparent for none.
pub(super) fn plot_color(ind: &Indicator, k: &IndKind, s: &Series, j: usize, i: usize) -> Color32 {
    if !k.plots.get(j).is_some_and(|p| p.dynamic)
        && let Some(h) = ind.colors.get(j).filter(|h| h.set)
    {
        return Color32::from_rgba_unmultiplied(h.r, h.g, h.b, h.a);
    }
    s.vm.as_ref().and_then(|v| v.plot_colors.get(j)).and_then(|c| c.get(i)).map_or(Color32::TRANSPARENT, |&c| packed(c))
}

fn line_style(v: i64) -> LineStyle {
    match v {
        pine::LINE_DASHED => LineStyle::Dashed,
        pine::LINE_DOTTED => LineStyle::Dotted,
        _ => LineStyle::Solid,
    }
}

fn layer_hidden(ind: &Indicator, s: &Series, key: &str) -> bool {
    ind.item_hidden(key) || draw::off(s, key)
}

/// Backgrounds, fills, line fills and levels.
#[allow(clippy::too_many_arguments)]
pub(super) fn under(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    let (Some(script), Some(vm)) = (&k.script, &s.vm) else { return };
    if vm.err.is_some() {
        return;
    }
    let here = |forced: bool| draw::on_candles(k.pane, forced) == main;
    let half = f.view.spacing / 2.0;
    for (n, col) in vm.bg_colors.iter().enumerate() {
        let key = format!("bg:{n}");
        if layer_hidden(ind, s, &key) || !here(script.bgs.get(n).is_some_and(|b| b.force_overlay)) {
            continue;
        }
        let off = vm.bg_off.get(n).copied().unwrap_or(0);
        let i0 = (f.from as i64 - off).max(draw::first_shown(vm, &key));
        for i in i0..=(f.to as i64 - off).min(col.len() as i64 - 1) {
            let c = packed(draw::draw_color_of(ind, &key, col[i as usize]));
            if c != Color32::TRANSPARENT {
                let x = f.x(i + off) - half;
                cv.fill(Rect::from_min_max(pos2(x, rect.min.y), pos2(x + f.view.spacing, rect.max.y)), c);
            }
        }
    }
    for (n, fill) in script.fills.iter().enumerate() {
        let key = format!("fill:{n}");
        let forced = !fill.levels && script.plots.get(fill.a).is_some_and(|p| p.force_overlay);
        if fill.hidden || layer_hidden(ind, s, &key) || !here(forced) {
            continue;
        }
        if fill.gradient {
            gradient_fill(cv, f, ind, vm, n, fill, y, rect);
        } else {
            flat_fill(cv, f, ind, vm, n, fill, y, rect);
        }
    }
    if !ind.item_hidden("linefills") {
        line_fills(cv, f, ind, k, s, y, rect, main);
    }
    for (n, level) in script.hlines.iter().enumerate() {
        let key = format!("hline:{n}");
        if layer_hidden(ind, s, &key) || !here(false) {
            continue;
        }
        let Some(&price) = vm.hline_price.get(n).filter(|p| p.is_finite()) else { continue };
        let c = packed(draw::draw_color_of(ind, &key, vm.hline_color.get(n).copied().unwrap_or(f64::NAN)));
        if c == Color32::TRANSPARENT {
            continue;
        }
        let yy = cv.mid(y(price));
        cv.dash(pos2(rect.min.x, yy), pos2(rect.max.x, yy), level.width.max(1.0) as f32 * f.px, c, line_style(level.style));
    }
}

/// Shades between two plots, or two levels, in the colors the script gives
/// each bar.
#[allow(clippy::too_many_arguments)]
fn flat_fill(cv: &mut Canvas, f: &Frame, ind: &Indicator, vm: &pine::Machine, n: usize, fill: &pine::Fill, y: &dyn Fn(f64) -> f32, rect: Rect) {
    let Some(colors) = vm.fill_colors.get(n) else { return };
    let key = format!("fill:{n}");
    let color_at = |i: usize| colors.get(i).map_or(f64::NAN, |&v| draw::draw_color_of(ind, &key, v));
    if fill.levels {
        let (Some(&a), Some(&b)) = (vm.hline_price.get(fill.a), vm.hline_price.get(fill.b)) else { return };
        if !a.is_finite() || !b.is_finite() {
            return;
        }
        // its color now
        let Some(c) = (0..colors.len()).rev().find(|&i| !colors[i].is_nan()).and_then(|i| solid(color_at(i))) else { return };
        cv.fill(Rect::from_two_pos(pos2(rect.min.x, y(a)), pos2(rect.max.x, y(b))), c);
        return;
    }
    let (Some(top), Some(bottom)) = (vm.plots.get(fill.a), vm.plots.get(fill.b)) else { return };
    let off = vm.plot_offset.get(fill.a).copied().unwrap_or(0);
    let span = draw::bar_span(top.len().min(bottom.len()), f.from, f.to, off);
    let i0 = span.start.max(draw::first_shown(vm, &key));
    // A segment takes the color of the bar it ends at; into a bar with no
    // color, the one before it.
    let mut before = None;
    let points: Vec<BandPoint> = (i0..span.end)
        .map(|i| {
            let at = i as usize;
            let c = solid(color_at(at));
            let shown = c.or(before).unwrap_or(Color32::TRANSPARENT);
            before = c;
            BandPoint { x: f.x(i + off), top: y(top[at]), bottom: y(bottom[at]), color: shown }
        })
        .collect();
    cv.band(points);
}

/// A gradient fill's colors at a bar, and the two prices they run between.
fn gradient_at(ind: &Indicator, vm: &pine::Machine, n: usize, i: usize, a: f64, b: f64) -> Option<(f64, f64, Color32, Color32)> {
    let value = |v: &[pine::Column]| v.get(n).and_then(|c| c.get(i)).copied().unwrap_or(f64::NAN);
    let (mut top, mut bottom) = (value(&vm.fill_top_val), value(&vm.fill_bot_val));
    if !top.is_finite() || !bottom.is_finite() {
        (top, bottom) = (a.max(b), a.min(b));
    }
    let (tc, bc) = (pine::unpack(value(&vm.fill_top_col)), pine::unpack(value(&vm.fill_bot_col)));
    let faded = |c: Option<(u8, u8, u8, u8)>| c.map_or((0, 0, 0, 0), |c| (c.0, c.1, c.2, 0));
    let mut ends = (tc.unwrap_or(faded(bc)), bc.unwrap_or(faded(tc)));
    if let Some(h) = ind.draw_color(&format!("fill:{n}"))
        && (tc.is_some() || bc.is_some())
    {
        ends = ((h.r, h.g, h.b, h.a), (h.r, h.g, h.b, h.a));
    }
    (top != bottom && (ends.0.3 != 0 || ends.1.3 != 0)).then(|| (top, bottom, rgba(ends.0), rgba(ends.1)))
}

#[allow(clippy::too_many_arguments)]
fn gradient_fill(cv: &mut Canvas, f: &Frame, ind: &Indicator, vm: &pine::Machine, n: usize, fill: &pine::Fill, y: &dyn Fn(f64) -> f32, rect: Rect) {
    if fill.levels {
        let (Some(&a), Some(&b)) = (vm.hline_price.get(fill.a), vm.hline_price.get(fill.b)) else { return };
        let Some(i) = vm.fill_top_val.get(n).and_then(|v| v.len().checked_sub(1)) else { return };
        if !a.is_finite() || !b.is_finite() {
            return;
        }
        let Some((top, bottom, top_color, bottom_color)) = gradient_at(ind, vm, n, i, a, b) else { return };
        let (lo, hi) = (a.min(b).max(top.min(bottom)), a.max(b).min(top.max(bottom)));
        if lo < hi {
            let area = Rect::from_min_max(pos2(rect.min.x, y(hi)), pos2(rect.max.x, y(lo)));
            cv.gradient_rect(area, Gradient { top_y: y(top), bottom_y: y(bottom), top: top_color, bottom: bottom_color });
        }
        return;
    }
    let (Some(a), Some(b)) = (vm.plots.get(fill.a), vm.plots.get(fill.b)) else { return };
    let off = vm.plot_offset.get(fill.a).copied().unwrap_or(0);
    let span = draw::bar_span(a.len().min(b.len()), f.from, f.to, off);
    let i0 = span.start.max(draw::first_shown(vm, &format!("fill:{n}")));
    for i in i0 + 1..span.end {
        let at = i as usize;
        let (a0, a1, b0, b1) = (a[at - 1], a[at], b[at - 1], b[at]);
        if ![a0, a1, b0, b1].iter().all(|v| v.is_finite()) {
            continue;
        }
        let Some((top, bottom, top_color, bottom_color)) = gradient_at(ind, vm, n, at, a1, b1) else { continue };
        let g = Gradient { top_y: y(top), bottom_y: y(bottom), top: top_color, bottom: bottom_color };
        cv.gradient_strip(f.x(i - 1 + off), f.x(i + off), [y(a0), y(a1)], [y(b0), y(b1)], g);
    }
}

#[allow(clippy::too_many_arguments)]
fn line_fills(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    let edge = |l: &pine::Segment| {
        FillEdge::new(pos2(f.x(l.x1), y(l.y1)), pos2(f.x(l.x2), y(l.y2)), draw::extends_left(l.extend), draw::extends_right(l.extend))
    };
    for fill in &s.objects.fills {
        let (a, b) = (fill.first, fill.second);
        if draw::on_candles(k.pane, a.overlay) != main || !a.has_endpoints() || !b.has_endpoints() {
            continue;
        }
        if let Some(c) = solid(draw::draw_color_of(ind, "linefills", fill.color)) {
            cv.line_fill(rect, edge(&a), edge(&b), c);
        }
    }
}

/// Bar colors, plots, shapes and drawing objects.
#[allow(clippy::too_many_arguments)]
pub(super) fn over(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    let (Some(script), Some(vm)) = (&k.script, &s.vm) else { return };
    if vm.err.is_some() {
        return;
    }
    let here = |forced: bool| draw::on_candles(k.pane, forced) == main;
    if main {
        bar_colors(cv, f, ind, s);
    }
    // The bars and areas first, behind the lines, which they would cut.
    for pass in 0..2 {
        for (j, p) in script.plots.iter().enumerate() {
            let filled = matches!(p.style, pine::STYLE_COLUMNS | pine::STYLE_HISTOGRAM | pine::STYLE_AREA | pine::STYLE_AREA_BR) || p.ohlc();
            if filled != (pass == 0) || draw::plot_not_in(ind, k, s, j, pine::DISPLAY_PANE) || !here(p.force_overlay) {
                continue;
            }
            plot(cv, f, ind, k, s, j, p, y);
        }
    }
    for (m, sh) in script.shapes.iter().enumerate() {
        if !layer_hidden(ind, s, &format!("shape:{m}")) && here(sh.force_overlay) {
            shapes(cv, f, ind, s, m, sh, y, rect, main);
        }
    }
    // The objects, boxes under lines under labels, as TradingView stacks them.
    if !ind.item_hidden("polylines") {
        polylines(cv, f, ind, k, s, y, main);
    }
    if !ind.item_hidden("boxes") {
        boxes(cv, f, ind, k, s, y, rect, main);
    }
    if !ind.item_hidden("lines") {
        lines(cv, f, ind, k, s, y, rect, main);
    }
    if !ind.item_hidden("labels") {
        labels(cv, f, ind, k, s, y, rect, main);
    }
    if !ind.item_hidden("tables") {
        tables(cv, ind, k, s, rect, main);
    }
}

fn bar_colors(cv: &mut Canvas, f: &Frame, ind: &Indicator, s: &Series) {
    let Some(vm) = &s.vm else { return };
    for (b, colors) in vm.bar_colors.iter().enumerate() {
        let key = format!("barcolor:{b}");
        if layer_hidden(ind, s, &key) {
            continue;
        }
        let off = vm.bar_color_off.get(b).copied().unwrap_or(0);
        let i0 = (f.from as i64 - off).max(draw::first_shown(vm, &key));
        for i in i0..=(f.to as i64 - off).min(colors.len() as i64 - 1) {
            let Some(mut c) = solid(colors[i as usize]) else { continue };
            if let Some(h) = ind.draw_color(&key) {
                c = Color32::from_rgba_unmultiplied(h.r, h.g, h.b, h.a);
            }
            let Some(bar) = usize::try_from(i + off).ok().and_then(|i| f.bars.get(i)) else { continue };
            let at = cv.mid(f.x(i + off));
            cv.vline(at, f.y(bar.h), f.y(bar.l), f.px, c);
            let (a, z) = (f.y(bar.o.max(bar.c)), f.y(bar.o.min(bar.c)));
            cv.fill(Rect::from_min_max(pos2(at - f.bw / 2.0, a), pos2(at + f.bw / 2.0, z.max(a + f.px))), c);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plot(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, j: usize, p: &pine::Plot, y: &dyn Fn(f64) -> f32) {
    let (Some(vm), Some(vals)) = (&s.vm, s.out.get(j)) else { return };
    let off = shift(s, j);
    let span = draw::bar_span(vals.len(), f.from, f.to, off);
    let first = draw::first_shown(vm, &format!("plot:{j}"));
    let (i0, i1) = (span.start.max(first), span.end - 1);
    let w = match ind.widths.get(j) {
        Some(&w) if w >= 1.0 => w as f32,
        _ => (vm.plot_width.get(j).copied().unwrap_or(1.0) as f32).clamp(1.0, 4.0),
    };
    let base = y(p.histbase);
    let color = |i: i64| plot_color(ind, k, s, j, i.max(0) as usize);
    let value = |i: i64| vals.get(i as usize).copied().unwrap_or(f64::NAN);
    let bars = (i0..=i1).filter(|&i| value(i).is_finite());
    match p.style {
        pine::STYLE_CANDLES | pine::STYLE_BARS => {
            let Some(cs) = vm.plot_candles.get(j) else { return };
            let at = |v: &[f64], i: i64| v.get(i as usize).copied().unwrap_or(f64::NAN);
            for i in bars {
                let xc = cv.mid(f.x(i + off));
                let ohlc = [y(at(&cs.open, i)), y(at(&cs.high, i)), y(at(&cs.low, i)), y(value(i))];
                let body = Some(color(i)).filter(|c| *c != Color32::TRANSPARENT);
                if p.style == pine::STYLE_CANDLES {
                    cv.script_candle(xc, f.bw, ohlc, body, solid(at(&cs.wick, i)), solid(at(&cs.border, i)));
                } else if let Some(c) = body {
                    cv.script_bar(xc, f.bw, ohlc, c);
                }
            }
        }
        pine::STYLE_HISTOGRAM | pine::STYLE_COLUMNS => {
            let width = if p.style == pine::STYLE_COLUMNS { f.bw } else { (w * f.px).max(f.px) };
            for i in bars {
                let (xc, yy) = (cv.mid(f.x(i + off)), y(value(i)));
                let top = yy.min(base);
                cv.fill(Rect::from_min_size(pos2(xc - width / 2.0, top), vec2(width, (yy - base).abs().max(f.px))), color(i));
            }
        }
        pine::STYLE_CIRCLES | pine::STYLE_CROSS => {
            let r = 1.5 + w;
            for i in bars {
                let (xc, yy, c) = (f.x(i + off), y(value(i)), color(i));
                if p.style == pine::STYLE_CIRCLES {
                    cv.circle(pos2(xc, yy), r, c);
                } else {
                    let thick = f.px * (w / 2.0).max(1.0);
                    cv.segment(pos2(xc - r - 1.0, yy), pos2(xc + r + 1.0, yy), thick, c);
                    cv.segment(pos2(xc, yy - r - 1.0), pos2(xc, yy + r + 1.0), thick, c);
                }
            }
        }
        style => {
            let breaks = matches!(style, pine::STYLE_LINE_BR | pine::STYLE_STEP_BR | pine::STYLE_AREA_BR);
            if matches!(style, pine::STYLE_AREA | pine::STYLE_AREA_BR) {
                let mut last: Option<(f32, f32)> = None;
                let mut points = Vec::new();
                for i in i0..=i1 {
                    let v = value(i);
                    if !v.is_finite() {
                        if breaks {
                            points.push(BandPoint { x: f32::NAN, top: f32::NAN, bottom: f32::NAN, color: Color32::TRANSPARENT });
                            last = None;
                        }
                        continue;
                    }
                    let (x, yy) = (f.x(i + off), y(v));
                    let c = color(i);
                    let c = c.gamma_multiply(0.25);
                    if points.is_empty() && let Some((px, py)) = last {
                        points.push(BandPoint { x: px, top: py, bottom: base, color: c });
                    }
                    points.push(BandPoint { x, top: yy, bottom: base, color: c });
                    last = Some((x, yy));
                }
                cv.band(points);
            }
            let step = matches!(style, pine::STYLE_STEP | pine::STYLE_STEP_BR);
            let dashed = match ind.line_style(j) {
                1 => LineStyle::Dashed,
                2 => LineStyle::Dotted,
                _ => LineStyle::Solid,
            };
            // Start from the last value before the span, so the line comes in,
            // but not from before the bars show_last keeps it to.
            let mut prev: Option<(i64, Pos2)> = None;
            if !breaks {
                prev = (first..i0).rev().find(|&i| value(i).is_finite()).map(|i| (i, pos2(f.x(i + off), y(value(i)))));
            }
            let mut pen = cv.liner(w, Color32::TRANSPARENT).style(dashed);
            let mut open: Option<Color32> = None;
            for i in i0..=i1 {
                let v = value(i);
                if !v.is_finite() {
                    if breaks {
                        (prev, open) = (None, None);
                        pen.lift();
                    }
                    continue;
                }
                let (to, c) = (pos2(f.x(i + off), y(v)), color(i));
                match prev {
                    // A bar without a color draws nothing into it.
                    Some((pi, from)) if c != Color32::TRANSPARENT && (!breaks || pi == i - 1) => {
                        if open != Some(c) {
                            pen.lift();
                            pen.set_color(c);
                            pen.move_to(from.x, from.y);
                            open = Some(c);
                        }
                        if step {
                            pen.line_to(to.x, from.y);
                        }
                        pen.line_to(to.x, to.y);
                    }
                    _ => {
                        pen.lift();
                        open = None;
                    }
                }
                prev = Some((i, to));
            }
            drop(pen);
            if i0 == i1 && value(i0).is_finite() {
                // a lone value: a dot
                cv.circle(pos2(f.x(i0 + off), y(value(i0))), w, color(i0));
            }
        }
    }
}

fn marker_of(style: i64, ch: &str) -> Marker {
    match style {
        pine::SHAPE_TRIANGLE_UP => Marker::TriangleUp,
        pine::SHAPE_FLAG => Marker::Flag,
        pine::SHAPE_TRIANGLE_DOWN => Marker::TriangleDown,
        pine::SHAPE_ARROW_UP => Marker::ArrowUp,
        pine::SHAPE_ARROW_DOWN => Marker::ArrowDown,
        pine::SHAPE_CIRCLE => Marker::Circle,
        pine::SHAPE_SQUARE => Marker::Square,
        pine::SHAPE_DIAMOND => Marker::Diamond,
        pine::SHAPE_CROSS => Marker::Cross,
        pine::SHAPE_LABEL_UP => Marker::LabelUp,
        pine::SHAPE_LABEL_DOWN => Marker::LabelDown,
        pine::SHAPE_CHAR => Marker::Char(ch.chars().next().unwrap_or(' ')),
        _ => Marker::XCross,
    }
}

/// Marks the bars where shape `m`'s series holds.
#[allow(clippy::too_many_arguments)]
fn shapes(cv: &mut Canvas, f: &Frame, ind: &Indicator, s: &Series, m: usize, sh: &pine::Shape, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    let Some(vm) = &s.vm else { return };
    let Some(vals) = vm.shape_vals.get(m) else { return };
    let off = vm.shape_off.get(m).copied().unwrap_or(0);
    let size = draw::shape_size(sh.size);
    let span = draw::bar_span(vals.len(), f.from, f.to, off);
    for i in span.start.max(draw::first_shown(vm, &format!("shape:{m}")))..span.end {
        let at = i as usize;
        let v = vals[at];
        let show = if sh.arrow { !v.is_nan() && v != 0.0 } else { pine::is_true(v) };
        // na color: the script leaves this bar unmarked
        let Some(mut c) = vm.shape_cols.get(m).and_then(|c| c.get(at)).and_then(|&c| solid(c)).filter(|_| show) else { continue };
        if let Some(h) = ind.shape_colors.get(m).filter(|h| h.set) {
            c = Color32::from_rgba_unmultiplied(h.r, h.g, h.b, h.a);
        }
        let ink = vm
            .shape_text_cols
            .get(m)
            .and_then(|c| c.get(at))
            .and_then(|&c| solid(c))
            .unwrap_or_else(|| solid(pine_color(sh.text_color)).unwrap_or(Color32::TRANSPARENT));
        let (mut loc, mut style) = (sh.location, sh.style);
        if sh.arrow {
            (loc, style) = if v < 0.0 { (pine::LOC_ABOVE_BAR, pine::SHAPE_ARROW_DOWN) } else { (pine::LOC_BELOW_BAR, pine::SHAPE_ARROW_UP) };
        } else {
            loc = ind.shape_loc(m, sh);
        }
        if !main && loc == pine::LOC_ABOVE_BAR {
            loc = pine::LOC_TOP;
        } else if !main && loc == pine::LOC_BELOW_BAR {
            loc = pine::LOC_BOTTOM;
        }
        let Some(bar) = bar_at(f, i + off) else { continue };
        let yy = match loc {
            pine::LOC_ABOVE_BAR => y(bar.h) - 6.0 - size / 2.0,
            pine::LOC_BELOW_BAR => y(bar.l) + 6.0 + size / 2.0,
            pine::LOC_TOP => rect.min.y + 6.0 + size / 2.0,
            pine::LOC_BOTTOM => rect.max.y - 6.0 - size / 2.0,
            _ => y(v),
        };
        if yy.is_nan() {
            continue;
        }
        let xc = f.x(i + off);
        let marker = marker_of(style, &sh.char);
        let font = text::font(11.0, 600);
        cv.marker(marker, pos2(xc, yy), size, c, &sh.text, &font, ink);
        if !sh.text.is_empty() && !matches!(marker, Marker::LabelUp | Marker::LabelDown) {
            let below = loc == pine::LOC_BELOW_BAR || loc == pine::LOC_BOTTOM;
            let ty = yy + if below { size / 2.0 + 8.0 } else { -size / 2.0 - 8.0 };
            cv.label(xc, ty, &sh.text, &text::font(11.0, 400), ink, Align::Center);
        }
    }
}

/// A script's fixed color (0xRRGGBBAA) as a packed value.
fn pine_color(c: u32) -> f64 {
    let [r, g, b, a] = c.to_be_bytes();
    if c == 0 { f64::NAN } else { pine::pack(r, g, b, a) }
}

/// Bar `i`, past the newest the newest.
fn bar_at(f: &Frame, i: i64) -> Option<rb_market::Bar> {
    f.bars.get(i.clamp(0, f.bars.len() as i64 - 1) as usize).copied()
}

#[allow(clippy::too_many_arguments)]
fn polylines(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, main: bool) {
    for pl in &s.objects.polylines {
        if draw::on_candles(k.pane, pl.overlay) != main {
            continue;
        }
        let pts: Vec<Pos2> = pl.points.iter().map(|p| pos2(f.x(p.bar), y(p.price))).filter(|p| p.y.is_finite()).collect();
        let n = pts.len();
        if n < 2 {
            continue;
        }
        let path = flatten_curve(&pts, pl.closed, pl.curved);
        if let Some(mut c) = solid(pl.fill_color) {
            if let Some(h) = ind.draw_color("polylines-fill") {
                c = Color32::from_rgba_unmultiplied(h.r, h.g, h.b, h.a);
            }
            cv.polygon(&path, c);
        }
        if let Some(c) = solid(draw::draw_color_of(ind, "polylines", pl.line_color)) {
            let w = pl.line_width.clamp(1.0, 10.0) as f32;
            let mut stroked = path;
            if pl.closed {
                stroked.push(stroked[0]);
            }
            cv.polyline(&stroked, w, c, line_style(pl.line_style));
            if pl.line_style == pine::LINE_ARROW_LEFT || pl.line_style == pine::LINE_ARROW_BOTH {
                cv.arrow_head(pts[1], pts[0], w, c);
            }
            if pl.line_style == pine::LINE_ARROW_RIGHT || pl.line_style == pine::LINE_ARROW_BOTH {
                cv.arrow_head(pts[n - 2], pts[n - 1], w, c);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn lines(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    for l in &s.objects.lines {
        if draw::on_candles(k.pane, l.overlay) != main || !l.has_endpoints() {
            continue;
        }
        let Some(c) = solid(draw::draw_color_of(ind, "lines", l.color)) else { continue };
        let (p0, p1) = (pos2(f.x(l.x1), y(l.y1)), pos2(f.x(l.x2), y(l.y2)));
        if !p0.y.is_finite() || !p1.y.is_finite() {
            continue;
        }
        let w = l.width.clamp(1.0, 10.0) as f32;
        let (left, right) = (draw::extends_left(l.extend), draw::extends_right(l.extend));
        let (mut a, mut b) = (p0, p1);
        if (left || right) && a.x != b.x {
            let slope = (b.y - a.y) / (b.x - a.x);
            let (lo, hi) = if a.x < b.x { (&mut a, &mut b) } else { (&mut b, &mut a) };
            if left {
                let x = (rect.min.x - 4.0).min(lo.x);
                *lo = pos2(x, lo.y + slope * (x - lo.x));
            }
            if right {
                let x = (rect.max.x + 4.0).max(hi.x);
                *hi = pos2(x, hi.y + slope * (x - hi.x));
            }
        } else if (left || right) && a.y != b.y {
            let (lo, hi) = if a.y < b.y { (&mut a, &mut b) } else { (&mut b, &mut a) };
            if left {
                lo.y = rect.min.y - 4.0;
            }
            if right {
                hi.y = rect.max.y + 4.0;
            }
        }
        cv.stroke(a, b, w, c, line_style(l.style));
        if l.style == pine::LINE_ARROW_LEFT || l.style == pine::LINE_ARROW_BOTH {
            cv.arrow_head(p1, p0, w, c);
        }
        if l.style == pine::LINE_ARROW_RIGHT || l.style == pine::LINE_ARROW_BOTH {
            cv.arrow_head(p0, p1, w, c);
        }
    }
}

fn h_align(v: i64) -> HAlign {
    match v {
        pine::ALIGN_LEFT => HAlign::Left,
        pine::ALIGN_RIGHT => HAlign::Right,
        _ => HAlign::Center,
    }
}

fn v_align(v: i64) -> VAlign {
    match v {
        pine::ALIGN_TOP => VAlign::Top,
        pine::ALIGN_BOTTOM => VAlign::Bottom,
        _ => VAlign::Middle,
    }
}

/// The boxes the script left: the background, the border, and the text where
/// its alignment puts it.
#[allow(clippy::too_many_arguments)]
fn boxes(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    for b in &s.objects.boxes {
        if draw::on_candles(k.pane, b.overlay) != main {
            continue;
        }
        let (mut x0, mut x1) = (f.x(b.left.min(b.right)), f.x(b.left.max(b.right)));
        if draw::extends_left(b.extend) {
            x0 = rect.min.x - 4.0;
        }
        if draw::extends_right(b.extend) {
            x1 = rect.max.x + 4.0;
        }
        let (y0, y1) = (y(b.top.max(b.bottom)), y(b.top.min(b.bottom)));
        if x1 < x0 || !y0.is_finite() || !y1.is_finite() {
            continue;
        }
        let area = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        if let Some(c) = solid(draw::draw_color_of(ind, "boxes", b.bg)) {
            cv.fill(area, c);
        }
        if let Some(c) = solid(draw::draw_color_of(ind, "boxes", b.border))
            && b.border_width > 0.0
        {
            cv.stroke_box(area, b.border_width.min(10.0) as f32, c, line_style(b.border_style));
        }
        // Text wider than the box runs past its edges, so it can be in sight
        // when the box is not.
        if let Some(c) = solid(b.text_color) {
            let font = text::font(draw::label_font_size(b.text_size), 400);
            cv.text_in(area, &b.text, &font, c, h_align(b.h_align), v_align(b.v_align), vec2(4.0, 4.0));
        }
    }
}

/// The labels the script left, as TradingView does: the label styles a box
/// pointing at the point, the shapes a shape there with the text above,
/// style_none the text alone.
#[allow(clippy::too_many_arguments)]
fn labels(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series, y: &dyn Fn(f64) -> f32, rect: Rect, main: bool) {
    for lb in &s.objects.labels {
        if draw::on_candles(k.pane, lb.overlay) != main || lb.x == pine::NO_BAR {
            continue;
        }
        let mut lb = lb.clone();
        draw::label_color_of(ind, &mut lb);
        let mut loc = lb.yloc;
        if !main && loc == pine::LOC_ABOVE_BAR {
            loc = pine::LOC_TOP;
        } else if !main && loc == pine::LOC_BELOW_BAR {
            loc = pine::LOC_BOTTOM;
        }
        let bar = bar_at(f, lb.x);
        let mut yy = match (loc, bar) {
            (pine::LOC_ABOVE_BAR, Some(b)) => y(b.h) - 4.0,
            (pine::LOC_BELOW_BAR, Some(b)) => y(b.l) + 4.0,
            (pine::LOC_TOP, _) => rect.min.y + 4.0,
            (pine::LOC_BOTTOM, _) => rect.max.y - 4.0,
            _ => y(lb.y),
        };
        if yy.is_nan() {
            continue;
        }
        let fs = draw::label_font_size(lb.size);
        let font = text::font(fs, 500);
        let bubble = match lb.style {
            pine::SHAPE_LABEL_DOWN => Bubble::Down,
            pine::SHAPE_LABEL_UP => Bubble::Up,
            pine::LABEL_LEFT => Bubble::Left,
            pine::LABEL_RIGHT => Bubble::Right,
            pine::LABEL_CENTER => Bubble::Center,
            pine::LABEL_NONE => Bubble::Text,
            style => Bubble::Marker(marker_of(style, "")),
        };
        // Plain text in a pane ends at its price.
        if !main && is_pane_text(&lb) {
            yy -= cv.text_size(&lb.text, &font).y / 2.0;
        }
        let ink = solid(lb.text_color).unwrap_or(Color32::TRANSPARENT);
        cv.bubble(rect, pos2(f.x(lb.x), yy), bubble, &lb.text, &font, solid(lb.color), ink, draw::shape_size(lb.size));
    }
}

fn is_pane_text(lb: &pine::Label) -> bool {
    !lb.overlay && lb.yloc == pine::LOC_ABSOLUTE && lb.style == pine::LABEL_NONE
}

/// Plain text ends at its price. Fit the anchors first, then leave enough room
/// above each one for the text, even in a short pane.
pub(super) fn pane_text_range(cv: &mut Canvas, f: &Frame, s: &Series, height: f32, top: f32, bottom: f32, mut lo: f64, mut hi: f64) -> (f64, f64) {
    let mut tall = Vec::new();
    for lb in &s.objects.labels {
        if !is_pane_text(lb) || lb.x < f.from as i64 || lb.x > f.to as i64 || lb.text.is_empty() || !lb.y.is_finite() || solid(lb.text_color).is_none() {
            continue;
        }
        (lo, hi) = (lo.min(lb.y), hi.max(lb.y));
        let h = cv.text_size(&lb.text, &text::font(draw::label_font_size(lb.size), 500)).y;
        if h > height * top {
            tall.push((lb.y, h));
        }
    }
    for (anchor, h) in tall {
        // The distance from lo to the anchor must fit below the text.
        let room = height * bottom - h;
        if room > 0.0 {
            hi = hi.max(lo + (anchor - lo) * f64::from(height * (bottom - top) / room));
        }
    }
    (lo, hi)
}

/// The tables the script left, over everything else of it: at each place on the
/// pane the newest, which would cover the others, as a script making one on
/// every bar has them.
fn tables(cv: &mut Canvas, ind: &Indicator, k: &IndKind, s: &Series, rect: Rect, main: bool) {
    let mut drawn = [false; 9];
    for t in s.objects.tables.iter().rev() {
        let at = t.position.clamp(0, 8) as usize;
        if draw::on_candles(k.pane, t.overlay) == main && !drawn[at] {
            drawn[at] = true;
            table(cv, rect, t, ind);
        }
    }
}

/// `t` on pane `r`: its columns as wide and its rows as high as their widest
/// and highest cell, those of merged cells widening the last they span when
/// they need more; a cell given a width or a height takes that percent of the
/// pane.
fn table(cv: &mut Canvas, r: Rect, t: &pine::Table, ind: &Indicator) {
    let (cols, rows) = (t.cols.max(0) as usize, t.rows.max(0) as usize);
    if cols == 0 || rows == 0 || t.cells.len() < cols * rows {
        return;
    }
    let tint = |v: f64| draw::draw_color_of(ind, "tables", v);
    let frame_color = solid(tint(t.frame));
    let frame = if frame_color.is_some() && t.frame_width > 0.0 { t.frame_width.min(10.0) as f32 } else { 0.0 };
    let border_color = solid(tint(t.border));
    let border = if border_color.is_some() && t.border_width > 0.0 { t.border_width.min(10.0) as f32 } else { 0.0 };
    // by cell, the merge it is in
    let mut merged: Vec<Option<usize>> = vec![None; cols * rows];
    for (m, g) in t.merges.iter().enumerate() {
        for row in g.row0..=g.row1 {
            for col in g.col0..=g.col1 {
                if let Some(slot) = merged.get_mut(row as usize * cols + col as usize) {
                    *slot = Some(m);
                }
            }
        }
    }
    let font = |c: &pine::TableCell| text::font(draw::label_font_size(c.text_size), 400);
    let size_of = |cv: &mut Canvas, c: &pine::TableCell| -> (f32, f32) {
        if !c.set {
            return (0.0, 0.0);
        }
        let words = if solid(c.text_color).is_some() && !c.text.is_empty() { cv.lines_size(&c.text, &font(c)) } else { vec2(0.0, 0.0) };
        let w = if c.width > 0.0 { c.width as f32 / 100.0 * r.width() } else { words.x + 2.0 * TABLE_PAD_X };
        let h = if c.height > 0.0 { c.height as f32 / 100.0 * r.height() } else { words.y + 2.0 * TABLE_PAD_Y };
        (w, h)
    };
    let (mut col_w, mut row_h) = (vec![0.0f32; cols], vec![0.0f32; rows]);
    for (i, c) in t.cells.iter().take(cols * rows).enumerate() {
        if merged[i].is_none() {
            let (w, h) = size_of(cv, c);
            col_w[i % cols] = col_w[i % cols].max(w);
            row_h[i / cols] = row_h[i / cols].max(h);
        }
    }
    let span_of = |sizes: &[f32], from: usize, to: usize| sizes[from..=to].iter().sum::<f32>() + border * (to - from) as f32;
    for g in &t.merges {
        let (c0, r0, c1, r1) = (g.col0 as usize, g.row0 as usize, g.col1 as usize, g.row1 as usize);
        let Some(first) = t.cells.get(r0 * cols + c0) else { continue };
        let (w, h) = size_of(cv, first);
        col_w[c1] += (w - span_of(&col_w, c0, c1)).max(0.0);
        row_h[r1] += (h - span_of(&row_h, r0, r1)).max(0.0);
    }
    let (in_w, in_h) = (span_of(&col_w, 0, cols - 1), span_of(&row_h, 0, rows - 1));
    if in_w <= border * (cols - 1) as f32 || in_h <= border * (rows - 1) as f32 {
        return; // no cell set
    }
    let (w, h) = (in_w + 2.0 * frame, in_h + 2.0 * frame);
    let at = t.position.clamp(0, 8) as usize;
    let x = [r.min.x + TABLE_MARGIN, r.min.x + (r.width() - w) / 2.0, r.max.x - w - TABLE_MARGIN][at % 3];
    let y = [r.min.y + TABLE_MARGIN, r.min.y + (r.height() - h) / 2.0, r.max.y - h - TABLE_MARGIN][at / 3];
    let starts = |from: f32, sizes: &[f32]| {
        sizes
            .iter()
            .scan(from + frame, |at, s| {
                let here = *at;
                *at += s + border;
                Some(here)
            })
            .collect::<Vec<_>>()
    };
    let (col_x, row_y) = (starts(x, &col_w), starts(y, &row_h));
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
    cv.clip(r, |cv| {
        if let Some(c) = solid(tint(t.bg)) {
            cv.fill(rect(x, y, w, h), c);
        }
        if let Some(c) = frame_color.filter(|_| frame > 0.0) {
            cv.fill(rect(x, y, w, frame), c);
            cv.fill(rect(x, y + h - frame, w, frame), c);
            cv.fill(rect(x, y, frame, h), c);
            cv.fill(rect(x + w - frame, y, frame, h), c);
        }
        for (i, c) in t.cells.iter().take(cols * rows).enumerate() {
            let (col, row) = (i % cols, i / cols);
            let (mut last_col, mut last_row) = (col, row);
            if let Some(g) = merged[i].and_then(|m| t.merges.get(m)) {
                if (g.col0 as usize, g.row0 as usize) != (col, row) {
                    continue; // drawn with the merge's first cell
                }
                (last_col, last_row) = (g.col1 as usize, g.row1 as usize);
            }
            let cell = rect(col_x[col], row_y[row], span_of(&col_w, col, last_col), span_of(&row_h, row, last_row));
            if let Some(bg) = solid(tint(c.bg)).filter(|_| c.set) {
                cv.fill(cell, bg);
            }
            if let Some(ink) = solid(c.text_color).filter(|_| c.set && !c.text.is_empty()) {
                let pad = vec2(TABLE_PAD_X, TABLE_PAD_Y);
                cv.clip(cell, |cv| cv.text_in(cell, &c.text, &font(c), ink, h_align(c.h_align), v_align(c.v_align), pad));
            }
            if let Some(line) = border_color.filter(|_| border > 0.0) {
                if last_col < cols - 1 {
                    let bh = cell.height() + if last_row < rows - 1 { border } else { 0.0 };
                    cv.fill(rect(cell.max.x, cell.min.y, border, bh), line);
                }
                if last_row < rows - 1 {
                    let bw = cell.width() + if last_col < cols - 1 { border } else { 0.0 };
                    cv.fill(rect(cell.min.x, cell.max.y, bw, border), line);
                }
            }
        }
    });
}

/// The colors and words a strategy's trades are marked with.
pub(super) struct TradeLook<'a> {
    pub up: Color32,
    pub down: Color32,
    pub halo: Color32,
    pub price: &'a dyn Fn(f64) -> String,
}

/// A quantity as written beside a mark.
fn qty_text(qty: f64) -> String {
    let s = format!("{:.4}", qty.abs());
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A strategy's entries and exits, the dotted lines between them, and the open
/// position's line.
pub(super) fn trades(cv: &mut Canvas, f: &Frame, res: &pine::StrategyResult, look: &TradeLook) {
    if res.trades.is_empty() && res.pos_side == 0 {
        return;
    }
    let r = f.plot;
    let (from, to) = (f.from, f.to);
    let y = |p: f64| f.y(p);
    let font = text::font(10.0, 500);
    // The bars with marks: a quantity is written only where no other mark is
    // closer than it is wide.
    let mut marked: Vec<usize> = res.trades.iter().flat_map(|t| [t.entry_bar, t.exit_bar]).collect();
    if res.pos_side != 0 {
        marked.push(res.pos_entry_bar);
    }
    marked.sort_unstable();
    marked.dedup();
    let room = |cv: &mut Canvas, bar: usize, words: &str| {
        let (i, w) = (marked.partition_point(|&b| b < bar), cv.text_size(words, &font).x);
        let near = |j: usize| marked.get(j).is_some_and(|&b| (f.x(b as i64) - f.x(bar as i64)).abs() < w);
        !(i > 0 && near(i - 1) || near(i + 1))
    };
    let entry = |cv: &mut Canvas, bar: usize, side: i64, qty: f64| {
        let (Some(b), x) = (bar_at(f, bar as i64), cv.mid(f.x(bar as i64))) else { return };
        let (tip, up, ink, word) = if side > 0 {
            ((f.y(b.l) + 4.0).min(r.max.y - 11.0), true, look.up, "+")
        } else {
            ((f.y(b.h) - 4.0).max(r.min.y + 11.0), false, look.down, "-")
        };
        cv.execution_triangle(pos2(x, tip), up, ink, look.halo);
        let words = format!("{word}{}", qty_text(qty));
        if qty.is_finite() && room(cv, bar, &words) {
            let ty = if up { tip + 15.0 } else { tip - 15.0 };
            cv.label(x, ty, &words, &font, ink, Align::Center);
        }
    };
    for tr in &res.trades {
        let ink = if tr.pnl < 0.0 { look.down } else { look.up };
        let (ex, xx) = (cv.mid(f.x(tr.entry_bar as i64)), cv.mid(f.x(tr.exit_bar as i64)));
        let (ey, xy) = (cv.mid(y(tr.entry)), cv.mid(y(tr.exit)));
        if tr.entry_bar <= to && tr.exit_bar >= from {
            cv.stroke(pos2(ex, ey), pos2(xx, xy), f.px.max(1.25), ink.gamma_multiply(0.55), LineStyle::Dotted);
        }
        if tr.entry_bar >= from && tr.entry_bar <= to {
            entry(cv, tr.entry_bar, tr.side, tr.qty);
        }
        if tr.exit_bar >= from && tr.exit_bar <= to && xy >= r.min.y - 4.0 && xy <= r.max.y + 4.0 {
            cv.trade_diamond(pos2(xx, xy), ink, look.halo);
            // an exit takes the quantity away
            let words = format!("{}{}", if tr.side > 0 { "-" } else { "+" }, qty_text(tr.qty));
            if tr.qty.is_finite() && room(cv, tr.exit_bar, &words) {
                cv.label(xx, xy - 11.0, &words, &font, ink, Align::Center);
            }
        }
    }
    if res.pos_side == 0 {
        return;
    }
    let (ink, side) = if res.pos_side > 0 { (look.up, "多") } else { (look.down, "空") };
    if res.pos_entry_bar >= from && res.pos_entry_bar <= to {
        entry(cv, res.pos_entry_bar, res.pos_side, res.pos_size.abs());
    }
    let ey = cv.mid(y(res.pos_avg_price));
    if ey >= r.min.y && ey <= r.max.y {
        let x0 = r.min.x.max(f.x(res.pos_entry_bar as i64));
        if x0 < r.max.x {
            cv.hline(x0, r.max.x, ey, f.px.max(1.25), ink.gamma_multiply(0.85));
        }
        let words = format!("{} {} {}", rb_lang::t(side), (look.price)(res.pos_avg_price), qty_text(res.pos_size));
        let font = text::font(11.0, 600);
        let pw = cv.text_size(&words, &font).x + 12.0;
        let ph = 19.0;
        let rx = (r.max.x - pw - 8.0).max(r.min.x + 8.0);
        let ry = (ey - ph / 2.0).max(r.min.y + 4.0).min(r.max.y - ph - 4.0);
        cv.fill_rounded(Rect::from_min_size(pos2(rx, ry), vec2(pw, ph)), ink, 3.0);
        cv.label(rx + 6.0, ry + ph / 2.0, &words, &font, on_color(ink), Align::Start);
    }
}
