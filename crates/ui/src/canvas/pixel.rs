//! Where things land on the device's pixels, and clipping of segments.

use eframe::egui::{Pos2, Rect, pos2};

/// The middle of the device pixel holding `v`, at `s` device pixels a point:
/// where a one-pixel line at `v` comes out sharp.
pub fn mid_pixel(v: f32, s: f32) -> f32 {
    ((v * s).floor() + 0.5) / s
}

/// The device pixel edge nearest `v`.
pub fn snap_pixel(v: f32, s: f32) -> f32 {
    (v * s).round() / s
}

/// How wide a wick and a bar's lines are drawn, as TradingView draws them: a
/// point in whole device pixels, two on a Retina screen, where one device pixel
/// read faint beside other charts (#76). `px` is a device pixel in points.
pub fn bar_stroke(px: f32) -> f32 {
    px.max((1.0 / px).floor() * px)
}

/// Where a stroke `w` wide is sharp about the pixel middle `xc`: there for an
/// odd count of device pixels, on its left edge for an even one.
pub fn stroke_center(xc: f32, w: f32, px: f32) -> f32 {
    if (w / px).round() as i64 % 2 == 0 {
        xc - px / 2.0
    } else {
        xc
    }
}

/// A candle body's width for bars `spacing` points apart: whole device pixels,
/// and odd when more than one, so the wick runs down its middle.
pub fn bar_width(spacing: f32, s: f32) -> f32 {
    let px = 1.0 / s;
    let mut bw = px.max((spacing * 0.72 * s).floor() / s);
    let w = (bw * s).round() as i64;
    if w > 1 && w % 2 == 0 {
        bw -= px;
    }
    bw
}

/// How a line is broken: the styles of indicator lines, drawings and Pine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// The part of the segment from `a` to `b` inside `r`, as fractions of it
/// (Liang–Barsky); `t1 <= t0` for none.
pub fn clip_seg(a: Pos2, b: Pos2, r: Rect) -> (f32, f32) {
    clip_line(a, b, r, 0.0, 1.0)
}

/// [`clip_seg`] for the part of the segment's line from `t0` to `t1`.
pub fn clip_line(a: Pos2, b: Pos2, r: Rect, mut t0: f32, mut t1: f32) -> (f32, f32) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    for (p, q) in [
        (-dx, a.x - r.min.x),
        (dx, r.max.x - a.x),
        (-dy, a.y - r.min.y),
        (dy, r.max.y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return (1.0, 0.0);
            }
            continue;
        }
        let u = q / p;
        if p < 0.0 {
            t0 = t0.max(u);
        } else {
            t1 = t1.min(u);
        }
    }
    (t0, t1)
}

/// The segment from `a` to `b` run on past its start, its end or both to just
/// outside `r`, and no farther: a line that goes on and on is dropped or costs
/// without showing. An end already past the box stays where it is.
pub fn run_on(r: Rect, a: Pos2, b: Pos2, start: bool, end: bool) -> (Pos2, Pos2) {
    let inf = f32::INFINITY;
    let (t0, t1) = clip_line(a, b, r.expand(4.0), -inf, inf);
    if (a.x == b.x && a.y == b.y) || t1 <= t0 {
        return (a, b);
    }
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut from, mut to) = (a, b);
    if start && t0 < 0.0 {
        from = pos2(a.x + dx * t0, a.y + dy * t0);
    }
    if end && t1 > 1.0 {
        to = pos2(a.x + dx * t1, a.y + dy * t1);
    }
    (from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapping_at_fractional_scales() {
        assert_eq!(mid_pixel(10.3, 1.0), 10.5);
        assert_eq!(mid_pixel(10.3, 2.0), 10.25);
        assert_eq!(snap_pixel(10.3, 2.0), 10.5);
        assert!((snap_pixel(10.3, 1.25) - 10.4).abs() < 1e-5);
    }

    #[test]
    fn strokes_are_a_point_in_whole_pixels() {
        assert_eq!(bar_stroke(1.0), 1.0);
        assert_eq!(bar_stroke(0.5), 1.0);
        assert_eq!(bar_stroke(1.0 / 1.5), 1.0 / 1.5);
        assert_eq!(bar_stroke(2.0), 2.0);
        assert_eq!(stroke_center(10.25, 1.0, 0.5), 10.0);
        assert_eq!(stroke_center(10.5, 1.0, 1.0), 10.5);
    }

    #[test]
    fn body_width_is_odd_in_pixels() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            for i in 1..400 {
                let bw = bar_width(i as f32 * 0.25, s);
                let px = (bw * s).round() as i64;
                assert!(px == 1 || px % 2 == 1, "spacing {i} scale {s}: {px}");
            }
        }
        assert_eq!(bar_width(8.0, 1.0), 5.0);
        assert_eq!(bar_width(0.2, 1.0), 1.0);
    }

    #[test]
    fn clipping_and_running_on() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let (t0, t1) = clip_seg(pos2(-100.0, 50.0), pos2(300.0, 50.0), r);
        assert_eq!((t0, t1), (0.25, 0.5));
        let (t0, t1) = clip_seg(pos2(-10.0, 200.0), pos2(300.0, 200.0), r);
        assert!(t1 <= t0);
        let (a, b) = run_on(r, pos2(10.0, 10.0), pos2(20.0, 20.0), false, true);
        assert_eq!(a, pos2(10.0, 10.0));
        assert_eq!(b, pos2(104.0, 104.0));
        let (a, b) = run_on(r, pos2(10.0, 10.0), pos2(20.0, 20.0), true, false);
        assert_eq!((a, b), (pos2(-4.0, -4.0), pos2(20.0, 20.0)));
    }
}
