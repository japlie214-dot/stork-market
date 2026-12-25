//! drawing.go's painting: the drawings, their grips and axis labels, and the
//! measure. Owner: drawings.

use egui::{Color32, Pos2, Rect, pos2, vec2};
use rb_core::{
    chart::{AXIS_W, TIME_H, format_price, format_signed, format_volume},
    drawing::{Drawing, HANDLE_RADIUS, Mapper, Point, channel_offset, extended, grip_xy, grips, shape_outline},
    drawing_style::*,
    geom,
    measure::RulerState,
    position::{position_size, qty_text, ratio_text},
    style::HexColor,
};
use rb_lang::{t, tf};
use rb_ui::{
    canvas::{Align, BandPoint, Canvas, LineStyle, on_color, with_alpha},
    kit::text,
};

use crate::{
    app::App,
    chart::Frame,
    indicators::{ProfileLook, paint_profile},
    util::col,
};

struct Ink {
    accent: Color32,
    up: Color32,
    down: Color32,
    bg: Color32,
    text: Color32,
    muted: Color32,
}

fn ink(f: &Frame) -> Ink {
    let k = &f.palette;
    Ink { accent: col(k.accent), up: col(k.up), down: col(k.down), bg: col(k.bg), text: col(k.text), muted: col(k.muted) }
}

fn set_or(c: HexColor, def: Color32) -> Color32 {
    if c.is_set() { col(c.color()) } else { def }
}

/// The arrowheads at a path's ends, each as barb, tip and barb, pointing on
/// from the nearest point before it elsewhere. Past the grip on its tip.
fn path_heads(p: &[Pos2], w: f32, start: bool, end: bool) -> Vec<[Pos2; 3]> {
    let size = (4.0 * w).max(14.0);
    let head = |tip: Pos2, mut others: &mut dyn Iterator<Item = &Pos2>| {
        let &from = (&mut others).find(|&&q| (tip - q).length() >= 1.0)?;
        let u = (tip - from).normalized();
        // Back along the line and out to either side, 30° off it.
        let back = tip - u * size * 0.87;
        let side = vec2(-u.y, u.x) * (size / 2.0);
        Some([back + side, tip, back - side])
    };
    let mut heads = Vec::new();
    if let (Some(&first), Some(&last)) = (p.first(), p.last()) {
        if start {
            heads.extend(head(first, &mut p.iter().skip(1)));
        }
        if end {
            heads.extend(head(last, &mut p.iter().rev().skip(1)));
        }
    }
    heads
}

/// The drawing's color as set, else its kind's.
fn draw_color(d: &Drawing, k: &Ink) -> Color32 {
    set_or(d.color, match d.kind.as_str() {
        "arrow_up" => k.up,
        "arrow_down" => k.down,
        _ => k.accent,
    })
}

fn back_color(d: &Drawing, line: Color32) -> Color32 {
    set_or(d.fill, with_alpha(line, if matches!(d.kind.as_str(), "rect" | "rotrect" | "circle" | "ellipse" | "triangle" | "text") { 0.15 } else { 0.1 }))
}

fn style_of_line(s: i64) -> LineStyle {
    match s {
        LINE_DASHED => LineStyle::Dashed,
        LINE_DOTTED => LineStyle::Dotted,
        _ => LineStyle::Solid,
    }
}

fn level_name(d: &Drawing, v: f64) -> String {
    match d.level_text {
        0 => rb_lang::go::format_float(v, 'f', -1),
        1 => rb_lang::go::format_float(v * 100.0, 'f', -1) + "%",
        _ => String::new(),
    }
}

fn fib_text(d: &Drawing, v: f64, price: f64, dec: i64) -> String {
    let mut s = level_name(d, v);
    if stats_on(d) {
        if !s.is_empty() {
            s.push(' ');
        }
        s += &format!("({})", format_price(price, dec));
    }
    s
}

/// A stretch of time, as the price range reads it.
pub fn span_text(ms: i64) -> String {
    let s = (ms / 1000).abs();
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    match (d, h, m) {
        (d, h, _) if d > 0 && h > 0 => tf!("%d天%d小时", d, h),
        (d, ..) if d > 0 => tf!("%d天", d),
        (_, h, m) if h > 0 && m > 0 => tf!("%d小时%d分", h, m),
        (_, h, _) if h > 0 => tf!("%d小时", h),
        _ => tf!("%d分", m),
    }
}

/// A box of lines with its near corner or center at `at`, kept in the plot.
fn text_box(cv: &mut Canvas, plot: Rect, lines: &[String], at: Pos2, fill: Color32, color: Color32, border: Color32) {
    let font = text::font(11.5, 500);
    let w = lines.iter().map(|l| cv.text_size(l, &font).x).fold(0.0, f32::max) + 14.0;
    let h = lines.len() as f32 * 15.0 + 8.0;
    let x = (at.x - w / 2.0).clamp(plot.min.x + 2.0, (plot.max.x - w - 2.0).max(plot.min.x + 2.0));
    let y = at.y.clamp(plot.min.y + 2.0, (plot.max.y - h - 2.0).max(plot.min.y + 2.0));
    let r = Rect::from_min_size(pos2(x, y), vec2(w, h));
    cv.fill_rounded(r, fill, 4.0);
    cv.border(r, 1.0, border);
    for (i, l) in lines.iter().enumerate() {
        cv.label(r.center().x, y + 11.5 + i as f32 * 15.0, l, &font, color, Align::Center);
    }
}

struct Ctx<'a> {
    m: &'a Mapper,
    plot: Rect,
    k: Ink,
    dec: i64,
    bg: Color32,
}

impl Ctx<'_> {
    fn at(&self, p: Point) -> Pos2 {
        let (x, y) = self.m.xy(p);
        self.plot.min + vec2(x, y)
    }
}

/// The anchored VWAP: its curve, the bands a multiple of the deviation above
/// and below with their fill, and the anchor's ring.
fn avwap(cv: &mut Canvas, c: &Ctx, d: &Drawing) {
    let m = c.m;
    let Some((first, pts)) = d.pts.first().and_then(|p| rb_core::avwap::compute_anchored_vwap(&m.bars, p.t)) else { return };
    let (color, w) = (draw_color(d, &c.k), line_width(d));
    let n = m.bars.len();
    let x = |p: &rb_core::avwap::AvwapPoint| c.plot.min.x + m.v.x(p.idx as i64, m.w, n);
    let y = |price: f64| c.at(Point { t: m.bars[0].t, p: price }).y;
    // Only the bars in sight, and one on each side.
    let from = pts.partition_point(|p| x(p) < c.plot.min.x).saturating_sub(1);
    let to = (pts.partition_point(|p| x(p) <= c.plot.max.x) + 1).min(pts.len());
    let shown = &pts[from.min(to)..to];
    let curve = |offset: f64| shown.iter().map(|p| pos2(x(p), y(p.vwap + offset * p.stdev))).collect::<Vec<_>>();
    if d.band_mult > 0.0 && shown.len() > 1 {
        let band = set_or(d.color2, color);
        let (upper, lower) = (curve(d.band_mult), curve(-d.band_mult));
        if back_on(d) {
            let shade = with_alpha(band, fib_opacity(d));
            cv.band(upper.iter().zip(&lower).map(|(a, b)| BandPoint { x: a.x, top: a.y, bottom: b.y, color: shade }));
        }
        for points in [&upper, &lower] {
            cv.polyline(points, (w - 0.5).max(1.0), with_alpha(band, 0.75), LineStyle::Dashed);
        }
    }
    cv.polyline(&curve(0.0), w, color, style_of_line(d.style));
    // The anchor's mark, so that its candle shows unselected too.
    debug_assert_eq!(pts[0].idx, first);
    let at = pos2(x(&pts[0]), y(pts[0].vwap));
    if c.plot.expand(8.0).contains(at) {
        cv.circle(at, 4.5, c.bg);
        cv.ring(at, 4.5, 1.5, color);
        cv.circle(at, 2.0, color);
    }
}

/// The fixed range volume profile: that of the bars between its two points'
/// times, standing on the range's left edge, its POC in the drawing's color
/// and line.
fn fixed_range(cv: &mut Canvas, c: &Ctx, d: &Drawing) {
    use rb_core::vpvr::{FRVP_ROWS, FRVP_VALUE_AREA, FRVP_WIDTH};

    let m = c.m;
    let (Some(a), Some(b)) = (d.pts.first(), d.pts.get(1)) else { return };
    if m.bars.is_empty() {
        return;
    }
    let (t0, t1) = (a.t.min(b.t), a.t.max(b.t));
    let i0 = (m.idx(t0) - 1e-9).ceil().max(0.0) as usize;
    let i1 = ((m.idx(t1) + 1e-9).floor() as i64).min(m.bars.len() as i64 - 1);
    if i1 < i0 as i64 {
        return;
    }
    let prof = rb_core::vpvr::compute_vpvr(&m.bars[i0..=i1 as usize], FRVP_ROWS, FRVP_VALUE_AREA);
    if prof.bins.is_empty() {
        return;
    }
    let half = m.v.spacing / 2.0;
    let x = |i: usize| c.plot.min.x + m.v.x(i as i64, m.w, m.bars.len());
    let area = Rect::from_min_max(pos2(x(i0) - half, c.plot.min.y), pos2(x(i1 as usize) + half, c.plot.max.y));
    let hex = |s: &str| col(HexColor::parse(s).unwrap_or_default().color());
    let look = ProfileLook {
        up: hex(rb_core::indicator::BAR_UP),
        down: hex(rb_core::indicator::BAR_DOWN),
        poc: draw_color(d, &c.k),
        va: hex("#2962ff"),
        poc_w: line_width(d),
        va_w: 1.0,
        width_pct: FRVP_WIDTH,
        show_va: true,
        right: false,
        poc_style: style_of_line(d.style),
    };
    paint_profile(cv, &prof, area, &|price| c.at(Point { t: m.bars[0].t, p: price }).y, &look);
}

/// Writes `d`'s text along the line from `a` to `b`: at its start, middle or
/// end, above, on or below it, turned with it so as to read left to right.
fn line_text(cv: &mut Canvas, d: &Drawing, mut a: Pos2, mut b: Pos2, color: Color32) {
    if d.text.is_empty() {
        return;
    }
    if b.x < a.x || b.x == a.x && b.y > a.y {
        (a, b) = (b, a);
    }
    let font = text::font(text_size(d) as f32, if d.bold { 700 } else { 400 });
    let sz = cv.text_size(&d.text, &font);
    let (f, tx) = match text_h(d) {
        TEXT_LEFT => (0.0, 4.0),
        TEXT_RIGHT => (1.0, -sz.x - 4.0),
        _ => (0.5, -sz.x / 2.0),
    };
    let ty = match text_v(d) {
        TEXT_MIDDLE => -sz.y / 2.0,
        TEXT_BELOW => 3.0,
        _ => -sz.y - 3.0,
    };
    let at = a + (b - a) * f;
    let angle = (b.y - a.y).atan2(b.x - a.x);
    if text_v(d) == TEXT_MIDDLE {
        // over the line: the chart's background behind it
        cv.fill_rotated(at, Rect::from_min_size(pos2(tx - 3.0, ty), vec2(sz.x + 6.0, sz.y)), angle, with_alpha(color, 0.12));
    }
    cv.text_rotated(at, vec2(tx, ty), angle, &d.text, &font, color);
}

/// Writes `d`'s text in the box `r`, as its alignment has it.
fn box_text(cv: &mut Canvas, d: &Drawing, r: Rect, color: Color32) {
    if d.text.is_empty() {
        return;
    }
    let font = text::font(text_size(d) as f32, if d.bold { 700 } else { 400 });
    let sz = cv.text_size(&d.text, &font);
    let x = match text_h(d) {
        TEXT_LEFT => r.min.x + 4.0,
        TEXT_RIGHT => r.max.x - sz.x - 4.0,
        _ => r.center().x - sz.x / 2.0,
    };
    let y = match text_v(d) {
        TEXT_ABOVE => r.min.y + 4.0,
        TEXT_BELOW => r.max.y - sz.y - 4.0,
        _ => r.center().y - sz.y / 2.0,
    };
    cv.label(x, y + sz.y / 2.0, &d.text, &font, color, Align::Start);
}

/// Draws `d`; the box it covers, from the plot's top left, for texts and
/// arrows to take clicks.
fn draw_one(cv: &mut Canvas, c: &Ctx, d: &Drawing) -> Option<geom::Rect> {
    let (color, w, st) = (draw_color(d, &c.k), line_width(d), style_of_line(d.style));
    let plot = c.plot;
    let rel = |r: Rect| geom::Rect::new(r.min.x - plot.min.x, r.min.y - plot.min.y, r.width(), r.height());
    let p: Vec<Pos2> = d.pts.iter().map(|&p| c.at(p)).collect();
    let p0 = *p.first()?;
    let text_color = set_or(d.text_color, color);
    let size = if d.size > 0.0 { d.size as f32 } else { 14.0 };
    let line = |cv: &mut Canvas, a: Pos2, b: Pos2| cv.stroke(a, b, w, color, st);
    let own_text = |cv: &mut Canvas, at: Pos2, align: Align| {
        if !d.text.is_empty() {
            let font = text::font(size, if d.bold { 700 } else { 400 });
            cv.label(at.x, at.y, &d.text, &font, text_color, align);
        }
    };
    match d.kind.as_str() {
        "hline" | "hray" => {
            let left = if d.kind == "hray" { p0.x } else { plot.min.x };
            line(cv, pos2(left, p0.y), pos2(plot.max.x, p0.y));
            line_text(cv, d, pos2(left, p0.y), pos2(plot.max.x, p0.y), text_color);
            return None;
        }
        "avwap" => {
            avwap(cv, c, d);
            return None;
        }
        "vline" => {
            line(cv, pos2(p0.x, plot.min.y), pos2(p0.x, plot.max.y));
            line_text(cv, d, pos2(p0.x, plot.max.y), pos2(p0.x, plot.min.y), text_color);
            return None;
        }
        "text" => {
            let font = text::font(size, if d.bold { 700 } else { 500 });
            let t = cv.text_size(&d.text, &font);
            let pad = if back_on(d) || d.border { vec2(6.0, 4.0) } else { vec2(2.0, 2.0) };
            let r = Rect::from_min_size(pos2(p0.x - pad.x, p0.y - t.y / 2.0 - pad.y), t + pad * 2.0);
            if back_on(d) {
                cv.fill_rounded(r, back_color(d, color), 4.0);
            }
            if d.border {
                cv.border(r, 1.0, set_or(d.color2, color));
            }
            cv.label(p0.x, p0.y, &d.text, &font, text_color, Align::Start);
            return Some(rel(r));
        }
        "arrow_up" | "arrow_down" => {
            let h = if d.size > 0.0 { d.size as f32 } else { 18.0 };
            let (wd, sw, head) = (h * 0.8, h * 0.36, h * 0.5);
            let dir = if d.kind == "arrow_up" { 1.0 } else { -1.0 };
            cv.triangle(p0, p0 + vec2(wd / 2.0, dir * head), p0 + vec2(-wd / 2.0, dir * head), color);
            cv.fill(Rect::from_two_pos(p0 + vec2(-sw / 2.0, dir * head), p0 + vec2(sw / 2.0, dir * h)), color);
            own_text(cv, p0 + vec2(0.0, dir * (h + 10.0)), Align::Center);
            return Some(rel(Rect::from_two_pos(p0 + vec2(-wd / 2.0, 0.0), p0 + vec2(wd / 2.0, dir * h))));
        }
        "brush" => {
            for s in p.windows(2) {
                line(cv, s[0], s[1]);
            }
            return None;
        }
        _ => {}
    }
    let p1 = *p.get(1)?;
    let span = || {
        (if d.ext_l { plot.min.x } else { p0.x.min(p1.x) }, if d.ext_r { plot.max.x } else { p0.x.max(p1.x) })
    };
    let ext = || {
        let (a, b) = extended(d, plot.width(), (p0.x - plot.min.x, p0.y - plot.min.y), (p1.x - plot.min.x, p1.y - plot.min.y));
        (plot.min + vec2(a.0, a.1), plot.min + vec2(b.0, b.1))
    };
    match d.kind.as_str() {
        "callout" => {
            let shown = if d.text.is_empty() { t("标注") } else { d.text.clone() };
            let font = text::font(size, 500);
            let ts = cv.text_size(&shown, &font);
            let r = Rect::from_center_size(p1, vec2(ts.x.max(16.0) + 20.0, ts.y.max(size * 1.2) + 12.0));
            cv.segment(p0, p1, 1.5, color);
            cv.circle(p0, 3.5, color);
            cv.fill_rounded(r, set_or(d.fill, c.bg), 6.0);
            cv.border(r, 1.5, color);
            cv.label(p1.x, p1.y, &shown, &font, set_or(d.text_color, c.k.text), Align::Center);
            return Some(rel(r));
        }
        "trend" | "ray" => {
            let (a, b) = ext();
            line(cv, a, b);
            line_text(cv, d, p0, p1, text_color);
            if stats_on(d) {
                let (from, to) = (d.pts[0], d.pts[1]);
                let pct = if from.p != 0.0 { (to.p - from.p) / from.p * 100.0 } else { 0.0 };
                let bars = (c.m.idx(to.t) - c.m.idx(from.t)).round() as i64;
                let angle = -(p1.y - p0.y).atan2(p1.x - p0.x).to_degrees();
                let lines = [
                    format!("{} ({pct:+.2}%)", format_signed(to.p - from.p, c.dec)),
                    format!("{} · {angle:.1}°", tf!("%d 根K线 · %s", bars, span_text(to.t - from.t))),
                ];
                text_box(cv, plot, &lines, p1 + vec2(70.0, 10.0), with_alpha(c.bg, 0.92), c.k.text, color);
            }
        }
        "channel" | "fib_channel" => {
            let off = channel_offset(c.m, d);
            let (a, b) = ext();
            let levels: Vec<(f32, Color32)> = if d.kind == "channel" {
                vec![(0.0, color), (1.0, color)]
            } else {
                shown_levels(d).iter().map(|l| (level_share(d, l.v), if d.one_color || d.levels.is_empty() { color } else { set_or(l.c, color) })).collect()
            };
            if back_on(d) {
                for s in levels.windows(2) {
                    let (oa, ob) = (vec2(0.0, s[0].0 * off), vec2(0.0, s[1].0 * off));
                    let fill = if d.kind == "channel" { back_color(d, color) } else { with_alpha(s[1].1, fib_opacity(d)) };
                    cv.quad([a + oa, b + oa, b + ob, a + ob], fill);
                }
            }
            for &(share, lc) in &levels {
                let o = vec2(0.0, share * off);
                cv.stroke(a + o, b + o, w, lc, st);
            }
            if d.kind == "channel" && mid_on(d) {
                let o = vec2(0.0, off / 2.0);
                cv.stroke(a + o, b + o, 1.0, with_alpha(color, 0.5), LineStyle::Dashed);
            }
        }
        "rect" => {
            let (l, r) = span();
            let b = Rect::from_min_max(pos2(l, p0.y.min(p1.y)), pos2(r, p0.y.max(p1.y)));
            if back_on(d) {
                cv.fill(b, back_color(d, color));
            }
            cv.stroke_box(b, w, color, st);
            if mid_on(d) {
                cv.stroke(b.left_center(), b.right_center(), 1.0, with_alpha(color, 0.6), LineStyle::Dashed);
            }
            box_text(cv, d, b, text_color);
        }
        "rotrect" | "circle" | "ellipse" | "triangle" | "curve" | "double_curve" => {
            let (pts, closed) = shape_outline(
                |q| {
                    let v = c.at(q);
                    (v.x, v.y)
                },
                d,
            );
            let pts: Vec<Pos2> = pts.into_iter().map(|(x, y)| pos2(x, y)).collect();
            if closed && back_on(d) {
                cv.polygon(&pts, back_color(d, color));
            }
            cv.polyline(&pts, w, color, st);
        }
        "fib" => {
            let (l, r) = span();
            let on = shown_levels(d);
            let lc = |v: HexColor| if d.one_color || d.levels.is_empty() { color } else { set_or(v, color) };
            let y = |v: f64| plot.min.y + c.m.y(fib_price(d, v));
            if back_on(d) {
                for s in on.windows(2) {
                    cv.fill(Rect::from_two_pos(pos2(l, y(s[0].v)), pos2(r, y(s[1].v))), with_alpha(lc(s[1].c), fib_opacity(d)));
                }
            }
            if d.trend.on(true) {
                cv.stroke(p0, p1, 1.0, with_alpha(color, 0.6), LineStyle::Dashed);
            }
            let font = text::font(if d.size > 0.0 { d.size as f32 } else { 11.0 }, 400);
            for lv in &on {
                let ly = y(lv.v);
                cv.stroke(pos2(l, ly), pos2(r, ly), w, lc(lv.c), st);
                let s = fib_text(d, lv.v, fib_price(d, lv.v), c.dec);
                let (x, align) = if d.label_side == 1 { (r - 4.0, Align::End) } else { (l + 4.0, Align::Start) };
                cv.label(x, ly - 8.0, &s, &font, lc(lv.c), align);
            }
        }
        "gann_box" => {
            let b = Rect::from_two_pos(p0, p1);
            if back_on(d) {
                cv.fill(b, back_color(d, color));
            }
            let (prices, times) = (d.price_levels.on(true), d.time_levels.on(true));
            let font = text::font(11.0, 400);
            for lv in shown_levels(d) {
                let share = level_share(d, lv.v);
                let lc = if d.one_color || d.levels.is_empty() { color } else { set_or(lv.c, color) };
                let g = p0 + (p1 - p0) * share;
                if times {
                    cv.stroke(pos2(g.x, b.min.y), pos2(g.x, b.max.y), 1.0, lc, st);
                    cv.label(g.x, b.min.y - 8.0, &level_name(d, lv.v), &font, lc, Align::Center);
                }
                if prices {
                    cv.stroke(pos2(b.min.x, g.y), pos2(b.max.x, g.y), 1.0, lc, st);
                    cv.label(b.min.x - 4.0, g.y, &fib_text(d, lv.v, c.m.sc.at(g.y - plot.min.y, c.m.ax), c.dec), &font, lc, Align::End);
                }
            }
            if d.diagonals.on(true) {
                cv.stroke(p0, p1, 1.0, with_alpha(color, 0.7), st);
                cv.stroke(pos2(p0.x, p1.y), pos2(p1.x, p0.y), 1.0, with_alpha(color, 0.7), st);
            }
        }
        "path" => {
            for s in p.windows(2) {
                line(cv, s[0], s[1]);
            }
            for [a, tip, b] in path_heads(&p, w, d.start_head.on(false), d.end_head.on(true)) {
                cv.stroke(a, tip, w, color, LineStyle::Solid);
                cv.stroke(b, tip, w, color, LineStyle::Solid);
            }
        }
        "range" | "vprange" => {
            if d.kind == "vprange" {
                fixed_range(cv, c, d);
                return None;
            }
            let (from, to) = (d.pts[0], d.pts[1]);
            let color = if to.p < from.p {
                set_or(d.color2, c.k.down)
            } else {
                set_or(d.color, c.k.up)
            };
            let b = Rect::from_two_pos(p0, p1);
            if back_on(d) {
                cv.fill(b, with_alpha(color, 0.15));
            }
            let cx = b.center().x;
            cv.segment(pos2(cx, p0.y), pos2(cx, p1.y), 1.5, color);
            cv.arrow_head(pos2(cx, p0.y), pos2(cx, p1.y), 1.5, color);
            if stats_on(d) {
                let pct = if from.p != 0.0 { (to.p - from.p) / from.p * 100.0 } else { 0.0 };
                let bars = (c.m.idx(to.t) - c.m.idx(from.t)).round() as i64;
                let lines = [format!("{} ({pct:+.2}%)", format_signed(to.p - from.p, c.dec)), tf!("%d 根K线 · %s", bars, span_text(to.t - from.t))];
                let y = if to.p >= from.p { b.min.y - 44.0 } else { b.max.y + 6.0 };
                text_box(cv, plot, &lines, pos2(cx, y), color, on_color(color), color);
            }
        }
        "long" | "short" => {
            let (ye, yt, ys, x1) = (p0.y, p1.y, p.get(2)?.y, p.get(3)?.x);
            let (l, r) = (p0.x.min(x1), p0.x.max(x1));
            let (profit, loss) = (set_or(d.color, c.k.up), set_or(d.color2, c.k.down));
            cv.fill(Rect::from_two_pos(pos2(l, ye), pos2(r, yt)), with_alpha(profit, 0.2));
            cv.fill(Rect::from_two_pos(pos2(l, ye), pos2(r, ys)), with_alpha(loss, 0.2));
            cv.segment(pos2(l, ye), pos2(r, ye), 1.0, c.k.muted);
            if !stats_on(d) {
                return None;
            }
            let entry = d.pts[0].p;
            let qty = position_size(d);
            let moved = |v: f64| {
                let mut s = format_price(v, c.dec);
                if entry != 0.0 {
                    s += &format!(" ({:+.2}%)", (v / entry - 1.0) * 100.0);
                }
                if let Some(q) = qty {
                    let gain = (v - entry) * q * if d.kind == "short" { -1.0 } else { 1.0 };
                    s += &format!("  {gain:+.2}");
                }
                s
            };
            let cx = (l + r) / 2.0;
            let above = |y: f32| if y < ye { y - 27.0 } else { y + 4.0 };
            text_box(cv, plot, &[tf!("止盈 %s", moved(d.pts[1].p))], pos2(cx, above(yt)), profit, on_color(profit), profit);
            text_box(cv, plot, &[tf!("止损 %s", moved(d.pts[2].p))], pos2(cx, above(ys)), loss, on_color(loss), loss);
            let mut s = ratio_text(d);
            if let Some(q) = qty {
                s += &tf!("  数量 %s", qty_text(q));
            }
            text_box(cv, plot, &[s], pos2(cx, ye - 11.0), c.k.text, c.bg, c.k.text);
        }
        _ => {}
    }
    None
}

fn fib_opacity(d: &Drawing) -> f32 {
    if d.opacity > 0.0 { d.opacity.min(1.0) as f32 } else { 0.1 }
}

/// A mapper over the frame just laid out.
fn mapper(f: &Frame) -> Mapper {
    Mapper { v: f.view, w: f.plot.width(), h: f.plot.height(), bars: f.bars.clone(), iv: f.iv_ms, sc: f.scale, ax: f.axis }
}

/// The drawings under (`behind`) or over the bars, the one being drawn and
/// the grips.
pub fn paint(app: &mut App, cv: &mut Canvas, f: &Frame, behind: bool) {
    if f.bars.is_empty() || app.m.set.hide_drawings {
        return;
    }
    let m = mapper(f);
    let k = ink(f);
    let dec = app.m.chart_decimals(f.bars[f.bars.len() - 1].c);
    let c = Ctx { m: &m, plot: f.plot, bg: k.bg, k, dec };
    let list: Vec<Drawing> = app.m.drawings().iter().filter(|d| d.behind == behind && app.m.drawing_visible(d)).cloned().collect();
    let mut boxes = Vec::new();
    let creating = app.m.c().and_then(|c| c.draw.creating.clone()).filter(|_| !behind);
    let sel = app.m.selected_drawing().filter(|d| !app.m.drawing_locked(d) && app.m.drawing_visible(d)).cloned();
    let hover = f.pointer.filter(|p| !behind && f.plot.contains(*p) && app.m.draw.tool.is_empty()).and_then(|p| {
        let at = p - f.plot.min;
        app.m.hit_drawing(&m, at.x, at.y)
    });
    let hov = hover.and_then(|(id, g)| app.m.drawing_by_id(id).filter(|d| !app.m.drawing_locked(d)).cloned().map(|d| (d, g)));
    cv.clip(f.plot, |cv| {
        for d in &list {
            if let Some(b) = draw_one(cv, &c, d) {
                boxes.push((d.id, b));
            }
        }
        if behind {
            return;
        }
        let grip = |cv: &mut Canvas, d: &Drawing, lit: i32| {
            let color = draw_color(d, &c.k);
            for (i, g) in grips(d).into_iter().enumerate() {
                let (x, y) = grip_xy(g, c.m, d);
                let at = c.plot.min + vec2(x, y);
                let fill = if i as i32 == lit { color } else { c.bg };
                if g.t < 0 || g.p < 0 {
                    let r = Rect::from_center_size(at, vec2(2.0, 2.0) * HANDLE_RADIUS);
                    cv.fill(r, fill);
                    cv.border(r, 1.5, color);
                } else {
                    cv.circle(at, HANDLE_RADIUS, fill);
                    cv.ring(at, HANDLE_RADIUS, 1.5, color);
                }
            }
        };
        if let Some(d) = &creating {
            draw_one(cv, &c, d);
            if d.kind != "brush" {
                grip(cv, d, -1);
            }
            return;
        }
        if let Some(d) = &sel
            && hov.as_ref().is_none_or(|(h, _)| h.id != d.id)
        {
            grip(cv, d, -1);
        }
        if let Some((d, g)) = &hov {
            grip(cv, d, *g);
        }
    });
    if let Some(cell) = app.m.c_mut() {
        if behind {
            cell.draw.text_box.clear();
        }
        cell.draw.text_box.extend(boxes);
    }
}

/// Where drawings are on the price and time axes.
pub fn paint_labels(app: &mut App, cv: &mut Canvas, f: &Frame) {
    if f.bars.is_empty() || app.m.set.hide_drawings {
        return;
    }
    let m = mapper(f);
    let k = ink(f);
    let font = text::font(12.0, 500);
    let plot = f.plot;
    let bottom = f.rect.max.y - TIME_H;
    for d in app.m.drawings() {
        if !labels_on(d) || !app.m.drawing_visible(d) || !has_labels(&d.kind) {
            continue;
        }
        let color = draw_color(d, &k);
        let one = matches!(d.kind.as_str(), "hline" | "hray" | "vline" | "avwap");
        for &pt in d.pts.iter().take(if one { 1 } else { d.pts.len() }) {
            let y = m.y(pt.p);
            if d.kind != "vline" && d.kind != "avwap" && y >= 0.0 && y <= plot.height() {
                let y = plot.min.y + y;
                cv.fill_rounded(Rect::from_min_size(pos2(plot.max.x, y - 10.0), vec2(AXIS_W, 20.0)), color, 2.0);
                cv.label(plot.max.x + 8.0, y, &f.price_text(pt.p), &font, on_color(color), Align::Start);
            }
            // the anchored VWAP's newest value
            if d.kind == "avwap"
                && let Some(last) = rb_core::avwap::compute_anchored_vwap(&m.bars, pt.t).and_then(|v| v.1.last().copied())
            {
                let y = m.y(last.vwap);
                if y >= 0.0 && y <= plot.height() {
                    let y = plot.min.y + y;
                    cv.fill_rounded(Rect::from_min_size(pos2(plot.max.x, y - 10.0), vec2(AXIS_W, 20.0)), color, 2.0);
                    cv.label(plot.max.x + 8.0, y, &f.price_text(last.vwap), &font, on_color(color), Align::Start);
                }
            }
            let x = m.x(pt.t);
            if d.kind == "hline" || d.kind == "hray" || x < 0.0 || x > plot.width() {
                continue;
            }
            let s = app.m.set.chart.cross_time(pt.t, f.iv_ms);
            let w = cv.text_size(&s, &font).x + 16.0;
            let bx = (plot.min.x + x - w / 2.0).clamp(plot.min.x, (plot.max.x - w).max(plot.min.x));
            let r = Rect::from_min_size(pos2(bx, bottom + 3.0), vec2(w, TIME_H - 6.0));
            cv.fill_rounded(r, color, 2.0);
            cv.label(bx + 8.0, r.center().y, &s, &font, on_color(color), Align::Start);
        }
    }
}

/// The measure across the chart.
pub fn paint_measure(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let Some(r) = app.m.c().map(|c| c.ruler).filter(|r| r.state != RulerState::Off && !f.bars.is_empty()) else { return };
    let m = mapper(f);
    let k = ink(f);
    let a = f.plot.min + vec2(m.x(r.from.t), m.y(r.from.p));
    let b = f.plot.min + vec2(m.x(r.to.t), m.y(r.to.p));
    let color = if r.to.p < r.from.p { k.down } else { k.accent };
    let dec = app.m.chart_decimals(r.from.p);
    let pct = if r.from.p != 0.0 { (r.to.p - r.from.p) / r.from.p * 100.0 } else { 0.0 };
    let (i0, i1) = (m.idx(r.from.t), m.idx(r.to.t));
    let mut lines = vec![
        format!("{} ({pct:+.2}%)", crate::util::commas(&format_signed(r.to.p - r.from.p, dec))),
        tf!("%d 根K线 · %s", (i1 - i0).round() as i64, span_text(r.to.t - r.from.t)),
    ];
    if rb_core::app::has_volume(&app.m.draw_symbol()) {
        let lo = (i0.min(i1).round() as i64).max(0) as usize;
        let hi = (i0.max(i1).round() as i64).min(f.bars.len() as i64 - 1);
        let vol: f64 = (lo as i64..=hi).map(|i| f.bars[i as usize].v).sum();
        lines.push(tf!("成交量 %s", format_volume(vol)));
    }
    let plot = f.plot;
    cv.clip(plot, |cv| {
        let bx = Rect::from_two_pos(a, b);
        cv.fill(bx, with_alpha(color, 0.16));
        let c = bx.center();
        cv.stroke(pos2(c.x, a.y), pos2(c.x, b.y), 1.5, color, LineStyle::Dashed);
        cv.stroke(pos2(a.x, c.y), pos2(b.x, c.y), 1.5, color, LineStyle::Dashed);
        if a.y != b.y {
            cv.arrow_head(pos2(c.x, a.y), pos2(c.x, b.y), 1.5, color);
        }
        if a.x != b.x {
            cv.arrow_head(pos2(a.x, c.y), pos2(b.x, c.y), 1.5, color);
        }
        let h = lines.len() as f32 * 15.0 + 8.0;
        let y = if r.to.p >= r.from.p && bx.min.y - 6.0 - h >= plot.min.y { bx.min.y - 6.0 - h } else { bx.max.y + 6.0 };
        text_box(cv, plot, &lines, pos2(c.x, y), color, on_color(color), color);
    });
}


// drawing_endpoints_test.go: Go checks the pixels of the arrowheads; here the
// barbs are checked where Go looks for their ink.
#[cfg(test)]
mod endpoint_tests {
    use super::*;

    fn pts(l: &[(f32, f32)]) -> Vec<Pos2> {
        l.iter().map(|&(x, y)| pos2(x, y)).collect()
    }

    /// Whether a barb of `heads` passes within 2 of `at`.
    fn ink(heads: &[[Pos2; 3]], at: (f32, f32)) -> bool {
        let at = pos2(at.0, at.1);
        heads.iter().any(|&[a, tip, b]| {
            [a, b].iter().any(|&end| {
                let d = tip - end;
                let k = ((at - end).dot(d) / d.length_sq()).clamp(0.0, 1.0);
                (at - (end + d * k)).length() <= 2.0
            })
        })
    }

    const BASE: [(f32, f32); 4] = [(60.0, 120.0), (60.0, 60.0), (140.0, 60.0), (260.0, 60.0)];

    #[test]
    fn a_paths_arrowheads_show_at_the_ends_asked_for() {
        for (start, end) in [(false, false), (false, true), (true, false), (true, true)] {
            let h = path_heads(&pts(&BASE), 2.0, start, end);
            let want = [
                ((54.0, 110.0), start),
                ((66.0, 110.0), start),
                ((250.0, 54.0), end),
                ((250.0, 66.0), end),
                ((54.0, 130.0), false),
                ((66.0, 130.0), false),
                ((270.0, 54.0), false),
                ((270.0, 66.0), false),
            ];
            for (at, on) in want {
                assert_eq!(ink(&h, at), on, "start {start} end {end} at {at:?}");
            }
        }
    }

    #[test]
    fn repeated_points_at_the_ends_do_not_hide_the_arrowheads() {
        for near in [0.0, 1e-9, 0.25] {
            let [a, b, c, d] = BASE;
            let p = pts(&[a, (a.0, a.1 + near), b, c, (d.0, d.1 + near), d]);
            let h = path_heads(&p, 2.0, true, true);
            for at in [(54.0, 110.0), (66.0, 110.0), (250.0, 54.0), (250.0, 66.0)] {
                assert!(ink(&h, at), "{near} at {at:?}");
            }
        }
    }

    #[test]
    fn a_path_with_no_segment_to_point_along_has_no_arrowheads() {
        for l in [[(160.0, 80.0); 3], [(160.0, 80.0), (160.0, 80.25), (160.0, 80.5)]] {
            assert!(path_heads(&pts(&l), 2.0, true, true).is_empty(), "{l:?}");
        }
    }
}
