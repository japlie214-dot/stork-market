//! Lines: polylines stroked into one mesh with mitred joins, dash patterns,
//! a colour per segment and breaks at NaN.

use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};

use super::{Canvas, LineStyle, clip_seg};

/// How long a dash and the gap after it are in a line `w` wide of `style`:
/// 0, 0 for a solid one.
pub fn dash_of(style: LineStyle, w: f32) -> (f32, f32) {
    match style {
        LineStyle::Dashed => (4f32.max(3.0 * w), 3f32.max(2.0 * w)),
        LineStyle::Dotted => (w, 2f32.max(1.6 * w)),
        LineStyle::Solid => (0.0, 0.0),
    }
}

/// A line being drawn point by point. It is stroked when lifted, broken or
/// dropped. With a dash pattern, the pattern runs on over the line's bends.
pub struct Liner<'a> {
    cv: &'a mut Canvas,
    width: f32,
    color: Color32,
    /// The dash and the gap after it; `on` 0, solid.
    on: f32,
    off: f32,
    /// How far into the pattern the line has come.
    phase: f32,
    /// Where to go on from.
    at: Option<Pos2>,
    /// The run being collected: each point with the colour of the segment that
    /// ends at it.
    pts: Vec<(Pos2, Color32)>,
}

impl<'a> Liner<'a> {
    fn new(cv: &'a mut Canvas, width: f32, color: Color32) -> Self {
        let mut pts = std::mem::take(&mut cv.scratch);
        pts.clear();
        Self {
            cv,
            width,
            color,
            on: 0.0,
            off: 0.0,
            phase: 0.0,
            at: None,
            pts,
        }
    }

    /// Dashes or dots the line as `style` has it at this width.
    pub fn style(mut self, style: LineStyle) -> Self {
        (self.on, self.off) = dash_of(style, self.width);
        self
    }

    /// The colour of the segments from here on. A transparent one draws
    /// nothing.
    pub fn set_color(&mut self, color: Color32) {
        self.color = color;
    }

    /// Where the line has come to.
    pub fn at(&self) -> Option<Pos2> {
        self.at
    }

    /// Starts again at `x`, `y`, not joined to what came before.
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        self.at = (x.is_finite() && y.is_finite()).then(|| pos2(x, y));
    }

    /// Breaks the line: the next point starts it again.
    pub fn lift(&mut self) {
        self.finish();
        self.at = None;
    }

    /// Draws on to `x`, `y`; a NaN breaks the line.
    pub fn line_to(&mut self, x: f32, y: f32) {
        if !(x.is_finite() && y.is_finite()) {
            self.lift();
            return;
        }
        let Some(from) = self.at else {
            self.move_to(x, y);
            return;
        };
        let to = pos2(x, y);
        if self.on <= 0.0 {
            self.solid_to(to);
            return;
        }
        let n = (to - from).length();
        if !(n < 1e5) {
            // Off at infinity: no dashes to count.
            self.move_to(x, y);
            return;
        }
        let period = self.on + self.off;
        let mut d = 0.0;
        while d < n {
            let drawn = self.phase < self.on;
            let end = if drawn { self.on } else { period };
            let step = (end - self.phase).min(n - d);
            d += step;
            self.phase += step;
            if self.phase >= period {
                self.phase -= period;
            }
            let p = from + (to - from) * d / n;
            if drawn {
                self.solid_to(p);
            } else {
                self.move_to(p.x, p.y);
            }
        }
    }

    /// Across at the last value, then up or down to this one: a step line.
    pub fn step_to(&mut self, x: f32, y: f32) {
        if let Some(from) = self.at
            && y.is_finite()
        {
            self.line_to(x, from.y);
        }
        self.line_to(x, y);
    }

    fn solid_to(&mut self, to: Pos2) {
        let Some(from) = self.at else {
            self.at = Some(to);
            return;
        };
        // Less than half a point on is no new segment: thousands of bars in a
        // few hundred points are drawn no oftener than they can show.
        if (to.x - from.x).abs() < 0.5 && (to.y - from.y).abs() < 0.5 {
            return;
        }
        let m = self.width / 2.0 + 1.0;
        let v = self.cv.clip;
        let out = from.x.max(to.x) + m < v.min.x
            || from.x.min(to.x) - m > v.max.x
            || from.y.max(to.y) + m < v.min.y
            || from.y.min(to.y) - m > v.max.y;
        if out || self.color == Color32::TRANSPARENT {
            self.finish();
        } else {
            if self.pts.is_empty() {
                self.pts.push((from, self.color));
            }
            self.pts.push((to, self.color));
        }
        self.at = Some(to);
    }

    fn finish(&mut self) {
        if self.pts.len() > 1 {
            let feather = 1.0 / self.cv.ppp;
            stroke_mesh(&mut self.cv.mesh, &self.pts, self.width, feather);
        }
        self.pts.clear();
    }
}

impl Drop for Liner<'_> {
    fn drop(&mut self) {
        self.finish();
        self.cv.scratch = std::mem::take(&mut self.pts);
    }
}

/// Appends a run of at least two distinct points to `mesh`: a solid core with a
/// feather a device pixel wide on each side, corners mitred up to 120 degrees
/// of turn and beveled past it.
fn stroke_mesh(mesh: &mut Mesh, pts: &[(Pos2, Color32)], width: f32, feather: f32) {
    let core = ((width - feather) / 2.0).max(0.0);
    let outer = core + feather;
    // Thinner than a pixel is fainter, not narrower.
    let faint = (width / feather).clamp(0.0, 1.0);
    let n = pts.len();
    mesh.vertices.reserve(n * 4);
    mesh.indices.reserve((n - 1) * 18);

    let section = |mesh: &mut Mesh, p: Pos2, off: Vec2, color: Color32| -> u32 {
        let color = if faint < 1.0 {
            color.gamma_multiply(faint)
        } else {
            color
        };
        let i = mesh.vertices.len() as u32;
        let (o, c) = (off * outer, off * core);
        mesh.vertices.extend_from_slice(&[
            Vertex::untextured(p + o, Color32::TRANSPARENT),
            Vertex::untextured(p + c, color),
            Vertex::untextured(p - c, color),
            Vertex::untextured(p - o, Color32::TRANSPARENT),
        ]);
        i
    };
    let connect = |mesh: &mut Mesh, a: u32, b: u32| {
        mesh.indices.extend_from_slice(&[
            a,
            b,
            b + 1,
            a,
            b + 1,
            a + 1,
            a + 1,
            b + 1,
            b + 2,
            a + 1,
            b + 2,
            a + 2,
            a + 2,
            b + 2,
            b + 3,
            a + 2,
            b + 3,
            a + 3,
        ]);
    };
    let normal = |a: Pos2, b: Pos2| {
        let d = b - a;
        let len = d.length();
        if len > 0.0 {
            vec2(-d.y / len, d.x / len)
        } else {
            vec2(0.0, 1.0)
        }
    };

    let mut before = normal(pts[0].0, pts[1].0);
    let mut last = section(mesh, pts[0].0, before, pts[1].1);
    for i in 1..n - 1 {
        let (p, color) = pts[i];
        let (next, next_color) = pts[i + 1];
        let after = normal(p, next);
        let dot = before.dot(after);
        if dot > -0.5 {
            let m = (before + after) / (1.0 + dot);
            let s = section(mesh, p, m, color);
            connect(mesh, last, s);
            last = if next_color == color {
                s
            } else {
                section(mesh, p, m, next_color)
            };
        } else {
            let s = section(mesh, p, before, color);
            connect(mesh, last, s);
            last = section(mesh, p, after, next_color);
            connect(mesh, s, last);
        }
        before = after;
    }
    let (p, color) = pts[n - 1];
    let s = section(mesh, p, before, color);
    connect(mesh, last, s);
}

impl Canvas {
    /// A line drawn point by point, `w` wide in `color`.
    pub fn liner(&mut self, w: f32, color: Color32) -> Liner<'_> {
        Liner::new(self, w, color)
    }

    /// One straight anti-aliased segment at any slope.
    pub fn segment(&mut self, a: Pos2, b: Pos2, w: f32, color: Color32) {
        if a != b && [a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite()) {
            let feather = self.px();
            stroke_mesh(&mut self.mesh, &[(a, color), (b, color)], w, feather);
        }
    }

    /// A line through `points`, broken at any that is not finite.
    pub fn polyline(&mut self, points: &[Pos2], w: f32, color: Color32, style: LineStyle) {
        let mut l = self.liner(w, color).style(style);
        for p in points {
            l.line_to(p.x, p.y);
        }
    }

    /// Draws `vals` as a line where they land on bars `from` to `to`, each
    /// `off` bars to the right of its own, one bar past each end so that it
    /// runs off the plot; a NaN breaks it.
    #[allow(clippy::too_many_arguments)]
    pub fn series(
        &mut self,
        x: impl Fn(isize) -> f32,
        y: impl Fn(f64) -> f32,
        vals: &[f64],
        from: usize,
        to: usize,
        off: isize,
        w: f32,
        color: Color32,
        style: LineStyle,
    ) {
        let first = (from as isize - 1 - off).max(0);
        let last = (to as isize + 1 - off).min(vals.len() as isize - 1);
        let mut l = self.liner(w, color).style(style);
        for i in first..=last {
            let v = vals[i as usize];
            if v.is_nan() {
                l.lift();
            } else {
                l.line_to(x(i + off), y(v));
            }
        }
    }

    /// A horizontal or vertical guide from `a` to `b`, `w` wide: dashed 4 on 3
    /// off, dotted, or solid.
    pub fn dash(&mut self, a: Pos2, b: Pos2, w: f32, color: Color32, style: LineStyle) {
        let (on, off) = match style {
            LineStyle::Dashed => (4.0, 3.0),
            LineStyle::Dotted => (w, 2.0 * w),
            LineStyle::Solid => {
                self.line(a, b, w, color);
                return;
            }
        };
        let period = on + off;
        if !(period > 0.0) {
            return;
        }
        let across = a.y == b.y;
        let v = self.clip;
        let (start, end, seen_from, seen_to) = if across {
            (a.x, b.x, v.min.x, v.max.x)
        } else {
            (a.y, b.y, v.min.y, v.max.y)
        };
        // Only the dashes that show, in step with those that do not.
        let skipped = ((seen_from - start) / period).floor().max(0.0);
        let mut at = start + skipped * period;
        let stop = end.min(seen_to);
        while at < stop {
            let to = (at + on).min(end);
            if across {
                self.fill(
                    Rect::from_min_max(pos2(at, a.y - w / 2.0), pos2(to, a.y + w / 2.0)),
                    color,
                );
            } else {
                self.fill(
                    Rect::from_min_max(pos2(a.x - w / 2.0, at), pos2(a.x + w / 2.0, to)),
                    color,
                );
            }
            at += period;
        }
    }

    /// A straight line in a line style, as drawings and Pine's lines have it:
    /// across or down, rectangles crisp on the pixel grid.
    pub fn stroke(&mut self, a: Pos2, b: Pos2, w: f32, color: Color32, style: LineStyle) {
        if style == LineStyle::Solid {
            self.line(a, b, w, color);
            return;
        }
        let (on, off) = dash_of(style, w);
        let d = b - a;
        let n = d.length();
        if !(n > 0.0) || !n.is_finite() {
            return;
        }
        // Only where it shows: an extended line runs thousands of points on.
        let (t0, t1) = clip_seg(a, b, self.clip.expand(w));
        if !(t1 > t0) {
            return;
        }
        let period = on + off;
        let mut s = (t0 * n / period).floor() * period;
        while s < t1 * n {
            let (from, to) = (s.max(0.0) / n, (s + on).min(n) / n);
            if to > from {
                self.line(a + d * from, a + d * to, w, color);
            }
            s += period;
        }
    }

    /// The edges of `r` in a line style.
    pub fn stroke_box(&mut self, r: Rect, w: f32, color: Color32, style: LineStyle) {
        if style == LineStyle::Solid {
            self.border(r, w, color);
            return;
        }
        self.stroke(r.left_top(), r.right_top(), w, color, style);
        self.stroke(r.right_top(), r.right_bottom(), w, color, style);
        self.stroke(r.right_bottom(), r.left_bottom(), w, color, style);
        self.stroke(r.left_bottom(), r.left_top(), w, color, style);
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;

    const C: Color32 = Color32::from_rgb(41, 98, 255);
    const D: Color32 = Color32::from_rgb(255, 109, 0);

    #[test]
    fn a_line_is_four_vertices_a_point_and_joins_share_them() {
        with_canvas(1.0, |cv| {
            cv.polyline(
                &[pos2(10.0, 10.0), pos2(20.0, 12.0), pos2(30.0, 10.0)],
                2.0,
                C,
                LineStyle::Solid,
            );
            let m = cv.pending();
            assert_eq!(m.vertices.len(), 12);
            assert_eq!(m.indices.len(), 36);
            assert!(m.is_valid());
        });
    }

    #[test]
    fn a_mitred_corner_keeps_its_width() {
        with_canvas(1.0, |cv| {
            cv.polyline(
                &[pos2(10.0, 50.0), pos2(50.0, 50.0), pos2(50.0, 10.0)],
                4.0,
                C,
                LineStyle::Solid,
            );
            // The outer corner of the solid core, mitred out on both sides.
            let solid = bounds_of(cv.pending(), |v| v.color == C);
            assert_eq!(solid.max, pos2(51.5, 51.5));
            let img = raster(cv.pending(), 1.0, 80, 80);
            assert_eq!(img.at(51, 51), C);
            assert_eq!(img.at(30, 49), C);
            assert_eq!(img.at(30, 44), Color32::TRANSPARENT);
            assert_eq!(img.at(49, 30), C);
        });
    }

    #[test]
    fn a_reversal_is_beveled_not_spiked() {
        with_canvas(1.0, |cv| {
            cv.polyline(
                &[pos2(10.0, 90.0), pos2(20.0, 10.0), pos2(22.0, 90.0)],
                2.0,
                C,
                LineStyle::Solid,
            );
            let b = cv.pending().calc_bounds();
            assert!(b.min.y > 7.0, "a mitre spike: {b:?}");
        });
    }

    #[test]
    fn colours_change_at_the_joint_without_a_gap() {
        with_canvas(1.0, |cv| {
            let mut l = cv.liner(3.0, C);
            l.move_to(5.0, 20.0);
            l.line_to(25.0, 20.0);
            l.set_color(D);
            l.line_to(45.0, 20.0);
            drop(l);
            let img = raster(cv.pending(), 1.0, 60, 40);
            assert_eq!(img.at(10, 20), C);
            assert_eq!(img.at(24, 20), C);
            assert_eq!(img.at(25, 20), D);
            assert_eq!(img.at(40, 20), D);
        });
    }

    #[test]
    fn nan_and_a_transparent_colour_break_the_line() {
        with_canvas(1.0, |cv| {
            let vals = [1.0, 1.0, f64::NAN, 1.0, 1.0];
            cv.series(
                |i| i as f32 * 10.0 + 5.0,
                |_| 20.0,
                &vals,
                0,
                4,
                0,
                3.0,
                C,
                LineStyle::Solid,
            );
            let img = raster(cv.pending(), 1.0, 60, 40);
            assert!(img.column(10));
            assert!(!img.column(20), "the line runs over the NaN");
            assert!(img.column(40));
        });
        with_canvas(1.0, |cv| {
            let mut l = cv.liner(3.0, C);
            l.move_to(5.0, 20.0);
            l.line_to(15.0, 20.0);
            l.set_color(Color32::TRANSPARENT);
            l.line_to(25.0, 20.0);
            l.set_color(C);
            l.line_to(35.0, 20.0);
            drop(l);
            let img = raster(cv.pending(), 1.0, 60, 40);
            assert!(img.column(10) && !img.column(20) && img.column(30));
        });
    }

    #[test]
    fn a_series_shifted_right_lands_on_later_bars() {
        with_canvas(1.0, |cv| {
            let vals = [1.0; 4];
            cv.series(
                |i| i as f32 * 10.0 + 5.0,
                |_| 20.0,
                &vals,
                0,
                9,
                3,
                1.0,
                C,
                LineStyle::Solid,
            );
            let b = cv.pending().calc_bounds();
            assert_eq!((b.min.x, b.max.x), (35.0, 65.0));
        });
    }

    #[test]
    fn short_steps_are_skipped() {
        with_canvas(1.0, |cv| {
            let mut l = cv.liner(1.0, C);
            for i in 0..=1000 {
                l.line_to(10.0 + i as f32 * 0.01, 20.0);
            }
            drop(l);
            assert_eq!(cv.pending().vertices.len(), 4 * 21);
        });
    }

    #[test]
    fn a_step_line_goes_across_then_up() {
        with_canvas(1.0, |cv| {
            let mut l = cv.liner(2.0, C);
            l.step_to(10.0, 30.0);
            l.step_to(30.0, 10.0);
            drop(l);
            let img = raster(cv.pending(), 1.0, 40, 40);
            assert!(img.at(20, 29).a() > 0 && img.at(29, 20).a() > 0);
            assert_eq!(img.at(20, 20), Color32::TRANSPARENT);
        });
    }

    #[test]
    fn what_is_off_the_clip_is_not_drawn() {
        with_canvas(1.0, |cv| {
            cv.polyline(
                &[pos2(-500.0, 10.0), pos2(-400.0, 10.0), pos2(-300.0, 90.0)],
                1.0,
                C,
                LineStyle::Solid,
            );
            assert!(cv.pending().vertices.is_empty());
        });
    }

    /// Go's TestDashedLine: a dashed line has gaps where a solid one has none.
    #[test]
    fn dashed_and_dotted_lines_have_gaps() {
        let count = |style| {
            let mut n = 0;
            with_canvas(1.0, |cv| {
                cv.stroke(pos2(10.0, 20.0), pos2(390.0, 80.0), 2.0, C, style);
                let img = raster(cv.pending(), 1.0, 400, 100);
                n = (20..380).filter(|&x| img.column(x)).count();
            });
            n
        };
        let (solid, dashed, dotted) = (
            count(LineStyle::Solid),
            count(LineStyle::Dashed),
            count(LineStyle::Dotted),
        );
        assert!(solid >= 355, "{solid}");
        assert!(dashed <= solid * 8 / 10 && dashed >= solid * 4 / 10, "{dashed}");
        assert!(dotted <= solid * 7 / 10, "{dotted}");
    }

    #[test]
    fn the_dash_pattern_runs_over_bends() {
        with_canvas(1.0, |cv| {
            // Segments 5 long: a 6 on, 4 off pattern cannot restart at each.
            let points: Vec<Pos2> = (0..20).map(|i| pos2(10.0 + 5.0 * i as f32, 20.0)).collect();
            cv.polyline(&points, 2.0, C, LineStyle::Dashed);
            let img = raster(cv.pending(), 1.0, 120, 40);
            let on: Vec<bool> = (10..100).map(|x| img.column(x)).collect();
            let (dash, gap) = dash_of(LineStyle::Dashed, 2.0);
            assert_eq!((dash, gap), (6.0, 4.0));
            for (i, drawn) in on.iter().enumerate() {
                assert_eq!(*drawn, i % 10 < 6, "at {i}");
            }
        });
    }

    #[test]
    fn guide_dashes_stay_in_step_when_clipped() {
        with_canvas(1.0, |cv| {
            cv.dash(pos2(-70_000.0, 20.0), pos2(70_000.0, 20.0), 1.0, C, LineStyle::Dashed);
            let m = cv.pending();
            assert!(m.vertices.len() <= 4 * 145, "{}", m.vertices.len());
            let first = m.calc_bounds().min.x;
            assert_eq!((first + 70_000.0).rem_euclid(7.0), 0.0);
        });
    }

    #[test]
    fn a_hairline_is_fainter() {
        with_canvas(1.0, |cv| {
            cv.segment(pos2(0.0, 0.0), pos2(10.0, 7.0), 0.5, C);
            let strongest = cv.pending().vertices.iter().map(|v| v.color.a()).max();
            assert_eq!(strongest, Some(128));
        });
    }
}
