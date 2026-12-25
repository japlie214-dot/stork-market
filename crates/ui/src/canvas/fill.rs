//! Fills: under a line, between two series, between two lines, shaded by
//! height, and any polygon or curve.

use eframe::egui::{Color32, Pos2, Rect, pos2};

use super::{Canvas, LineStyle, with_alpha};

/// One bar of a band between two series. `color` is that of the segment which
/// ends here; a transparent one leaves a gap, as does a value that is not
/// finite.
#[derive(Clone, Copy, Debug)]
pub struct BandPoint {
    pub x: f32,
    pub top: f32,
    pub bottom: f32,
    pub color: Color32,
}

/// An edge of a fill between two lines, as they stand on screen.
#[derive(Clone, Copy, Debug)]
pub struct FillEdge {
    pub start: Pos2,
    pub end: Pos2,
    /// Whether the line runs on past its left or right end.
    pub left: bool,
    pub right: bool,
}

impl FillEdge {
    /// The edge of a line from `a` to `b`, which extends past `a` (`left`) and
    /// past `b` (`right`), turned so that it reads left to right.
    pub fn new(a: Pos2, b: Pos2, left: bool, right: bool) -> Self {
        let mut e = Self {
            start: a,
            end: b,
            left,
            right,
        };
        if a.x > b.x || a.x == b.x && a.y > b.y {
            if a.x == b.x {
                (e.left, e.right) = (e.right, e.left);
            }
            (e.start, e.end) = (e.end, e.start);
        }
        e
    }

    /// The edge carried on to `x`, or to `y` when it is vertical.
    fn at(&self, x: f32, y: f32) -> Pos2 {
        if self.start.x == self.end.x {
            return pos2(self.start.x, y);
        }
        let t = (x - self.start.x) / (self.end.x - self.start.x);
        pos2(x, self.start.y + t * (self.end.y - self.start.y))
    }
}

/// Colours by height: `top` at `top_y` to `bottom` at `bottom_y`, nothing
/// drawn above or below the two.
#[derive(Clone, Copy, Debug)]
pub struct Gradient {
    pub top_y: f32,
    pub bottom_y: f32,
    pub top: Color32,
    pub bottom: Color32,
}

impl Gradient {
    fn at(&self, y: f32) -> Color32 {
        let t = ((y - self.top_y) / (self.bottom_y - self.top_y)).clamp(0.0, 1.0);
        self.top.lerp_to_gamma(self.bottom, t)
    }

    fn range(&self) -> (f32, f32) {
        (self.top_y.min(self.bottom_y), self.top_y.max(self.bottom_y))
    }

    fn drawable(&self) -> bool {
        self.top_y.is_finite()
            && self.bottom_y.is_finite()
            && self.top_y != self.bottom_y
            && (self.top.a() != 0 || self.bottom.a() != 0)
    }
}

impl Canvas {
    /// Fills between a top and a bottom series. The two may cross.
    pub fn band(&mut self, points: impl IntoIterator<Item = BandPoint>) {
        let v = self.clip;
        let mut prev: Option<BandPoint> = None;
        // The last quad's right side, for the next one to start from.
        let mut side: Option<(u32, Color32)> = None;
        for p in points {
            if !(p.x.is_finite() && p.top.is_finite() && p.bottom.is_finite()) {
                (prev, side) = (None, None);
                continue;
            }
            let Some(a) = prev.replace(p) else {
                continue;
            };
            let color = p.color;
            if color == Color32::TRANSPARENT
                || a.x.max(p.x) < v.min.x
                || a.x.min(p.x) > v.max.x
            {
                side = None;
                continue;
            }
            let (da, db) = (a.top - a.bottom, p.top - p.bottom);
            let mesh = &mut self.mesh;
            if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
                let t = da / (da - db);
                let cross = pos2(a.x + (p.x - a.x) * t, a.top + (p.top - a.top) * t);
                let i = mesh.vertices.len() as u32;
                for q in [
                    pos2(a.x, a.top),
                    pos2(a.x, a.bottom),
                    cross,
                    pos2(p.x, p.top),
                    pos2(p.x, p.bottom),
                ] {
                    mesh.colored_vertex(q, color);
                }
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 2, i + 3, i + 4);
                side = None;
                continue;
            }
            let left = match side {
                Some((i, c)) if c == color => i,
                _ => {
                    let i = mesh.vertices.len() as u32;
                    mesh.colored_vertex(pos2(a.x, a.top), color);
                    mesh.colored_vertex(pos2(a.x, a.bottom), color);
                    i
                }
            };
            let right = mesh.vertices.len() as u32;
            mesh.colored_vertex(pos2(p.x, p.top), color);
            mesh.colored_vertex(pos2(p.x, p.bottom), color);
            mesh.add_triangle(left, right, right + 1);
            mesh.add_triangle(left, right + 1, left + 1);
            side = Some((right, color));
        }
    }

    /// Fills between two series where they land on bars `from` to `to`, `off`
    /// bars to the right, one bar past each end, where both have values.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_between(
        &mut self,
        x: impl Fn(isize) -> f32,
        y: impl Fn(f64) -> f32,
        top: &[f64],
        bottom: &[f64],
        from: usize,
        to: usize,
        off: isize,
        color: Color32,
    ) {
        let n = top.len().min(bottom.len()) as isize;
        let first = (from as isize - 1 - off).max(0);
        let last = (to as isize + 1 - off).min(n - 1);
        self.band((first..=last).map(|i| BandPoint {
            x: x(i + off),
            top: y(top[i as usize]),
            bottom: y(bottom[i as usize]),
            color,
        }));
    }

    /// Fills between a line and the height `base`.
    pub fn area(&mut self, points: &[Pos2], base: f32, color: Color32) {
        self.band(points.iter().map(|p| BandPoint {
            x: p.x,
            top: p.y,
            bottom: base,
            color,
        }));
    }

    /// The area chart's fill: between a line and `base`, shading from `top` at
    /// the highest point of the whole to `bottom` at the lowest.
    pub fn area_gradient(
        &mut self,
        points: &[Pos2],
        base: f32,
        top: Color32,
        bottom: Color32,
    ) {
        let (mut lo, mut hi) = (base, base);
        for p in points.iter().filter(|p| p.y.is_finite()) {
            (lo, hi) = (lo.min(p.y), hi.max(p.y));
        }
        if !(hi > lo) || !lo.is_finite() {
            return;
        }
        let shade = Gradient {
            top_y: lo,
            bottom_y: hi,
            top,
            bottom,
        };
        let mut prev: Option<u32> = None;
        for p in points {
            if !(p.x.is_finite() && p.y.is_finite()) {
                prev = None;
                continue;
            }
            let i = self.mesh.vertices.len() as u32;
            self.mesh.colored_vertex(*p, shade.at(p.y));
            self.mesh.colored_vertex(pos2(p.x, base), shade.at(base));
            if let Some(a) = prev {
                self.mesh.add_triangle(a, i, i + 1);
                self.mesh.add_triangle(a, i + 1, a + 1);
            }
            prev = Some(i);
        }
    }

    /// TradingView's baseline chart: a line split where it crosses `base`,
    /// `up` above and `down` below, each side shaded toward the baseline, which
    /// is dashed across `plot` in `guide`.
    pub fn baseline(
        &mut self,
        points: &[Pos2],
        base: f32,
        up: Color32,
        down: Color32,
        guide: Color32,
        plot: Rect,
    ) {
        struct Seg {
            a: Pos2,
            b: Pos2,
            above: bool,
        }
        let mut segs = Vec::with_capacity(points.len() + 8);
        for pair in points.windows(2) {
            let (p, q) = (pair[0], pair[1]);
            let mut push = |a, b, above| segs.push(Seg { a, b, above });
            let cross = || pos2(p.x + (q.x - p.x) * ((base - p.y) / (q.y - p.y)), base);
            if p.y < base && q.y > base {
                push(p, cross(), true);
                push(cross(), q, false);
            } else if p.y > base && q.y < base {
                push(p, cross(), false);
                push(cross(), q, true);
            } else {
                push(p, q, !(p.y > base || q.y > base));
            }
        }

        // The fills, one for each stretch on one side.
        let mut run: Vec<Pos2> = Vec::new();
        for (i, s) in segs.iter().enumerate() {
            if run.is_empty() {
                run.push(s.a);
            }
            run.push(s.b);
            if segs.get(i + 1).is_none_or(|next| next.above != s.above) {
                let (top, bottom) = if s.above {
                    (with_alpha(up, 0.28), with_alpha(up, 0.04))
                } else {
                    (with_alpha(down, 0.04), with_alpha(down, 0.28))
                };
                self.area_gradient(&run, base, top, bottom);
                run.clear();
            }
        }

        let by = self.mid(base);
        if by >= plot.min.y && by <= plot.max.y {
            let px = self.px();
            self.dash(
                pos2(plot.min.x, by),
                pos2(plot.max.x, by),
                px,
                guide,
                LineStyle::Dashed,
            );
        }

        for (above, color) in [(true, up), (false, down)] {
            let mut line = self.liner(2.0, color);
            for s in segs.iter().filter(|s| s.above == above) {
                if line.at() != Some(s.a) {
                    line.move_to(s.a.x, s.a.y);
                }
                line.line_to(s.b.x, s.b.y);
            }
        }
    }

    /// Fills between two lines within `r`, each carried on as far as both
    /// extend.
    pub fn line_fill(&mut self, r: Rect, mut a: FillEdge, mut b: FillEdge, color: Color32) {
        let (left, right) = (a.left && b.left, a.right && b.right);
        if !left && a.end.x.max(b.end.x) < r.min.x || !right && a.start.x.min(b.start.x) > r.max.x {
            return;
        }
        if left {
            let x = r.min.x.min(a.start.x).min(b.start.x);
            a.start = a.at(x, r.min.y.min(a.start.y));
            b.start = b.at(x, r.min.y.min(b.start.y));
        }
        if right {
            let x = r.max.x.max(a.end.x).max(b.end.x);
            a.end = a.at(x, r.max.y.max(a.end.y));
            b.end = b.at(x, r.max.y.max(b.end.y));
        }
        self.polygon(&[a.start, a.end, b.end, b.start], color);
    }

    /// `r` shaded by `g`, as far as the gradient's two heights reach.
    pub fn gradient_rect(&mut self, r: Rect, g: Gradient) {
        if !g.drawable() {
            return;
        }
        let (lo, hi) = g.range();
        let (y0, y1) = (r.min.y.max(lo), r.max.y.min(hi));
        if y1 > y0 {
            self.gradient_v(
                Rect::from_min_max(pos2(r.min.x, y0), pos2(r.max.x, y1)),
                g.at(y0),
                g.at(y1),
            );
        }
    }

    /// One bar's step of a gradient fill between two plots, from `x0` to `x1`:
    /// one plot goes from `a[0]` to `a[1]`, the other from `b[0]` to `b[1]`.
    pub fn gradient_strip(&mut self, x0: f32, x1: f32, a: [f32; 2], b: [f32; 2], g: Gradient) {
        let finite = [x0, x1, a[0], a[1], b[0], b[1]]
            .iter()
            .all(|v| v.is_finite());
        if !finite || !g.drawable() || x0 == x1 || (a[0] == b[0] && a[1] == b[1]) {
            return;
        }
        let (d0, d1) = (a[0] - b[0], a[1] - b[1]);
        if d0 > 0.0 && d1 < 0.0 || d0 < 0.0 && d1 > 0.0 {
            let t = d0 / (d0 - d1);
            let (x, y) = (x0 + t * (x1 - x0), a[0] + t * (a[1] - a[0]));
            self.gradient_piece([x0, x], [a[0], y], [b[0], y], g);
            self.gradient_piece([x, x1], [y, a[1]], [y, b[1]], g);
        } else {
            self.gradient_piece([x0, x1], a, b, g);
        }
    }

    fn gradient_piece(&mut self, x: [f32; 2], a: [f32; 2], b: [f32; 2], g: Gradient) {
        let quad = [
            pos2(x[0], a[0].min(b[0])),
            pos2(x[1], a[1].min(b[1])),
            pos2(x[1], a[1].max(b[1])),
            pos2(x[0], a[0].max(b[0])),
        ];
        let (lo, hi) = g.range();
        let mut first = [Pos2::ZERO; 8];
        let n = clip_at(&quad, lo, true, &mut first);
        let mut second = [Pos2::ZERO; 8];
        let n = clip_at(&first[..n], hi, false, &mut second);
        if n < 3 {
            return;
        }
        let i = self.mesh.vertices.len() as u32;
        for p in &second[..n] {
            self.mesh.colored_vertex(*p, g.at(p.y));
        }
        for k in 2..n as u32 {
            self.mesh.add_triangle(i, i + k - 1, i + k);
        }
    }

    /// Fills any polygon, concave or crossing itself, by the nonzero rule.
    /// A convex one is anti-aliased.
    pub fn polygon(&mut self, points: &[Pos2], color: Color32) {
        if points.len() < 3
            || color == Color32::TRANSPARENT
            || !points.iter().all(|p| p.x.is_finite() && p.y.is_finite())
        {
            return;
        }
        if is_convex(points) {
            self.convex(points, color);
            return;
        }
        for [a, b, c, d] in trapezoids(points) {
            self.quad([a, b, c, d], color);
        }
    }
}

/// Clips a polygon against the height `bound`, keeping what is below it on
/// screen (`below`: larger y) or above it.
fn clip_at(poly: &[Pos2], bound: f32, below: bool, out: &mut [Pos2; 8]) -> usize {
    let Some(&last) = poly.last() else {
        return 0;
    };
    let inside = |p: Pos2| p.y == bound || (p.y > bound) == below;
    let mut n = 0;
    let mut prev = last;
    for &p in poly {
        if inside(p) != inside(prev) {
            let t = (bound - prev.y) / (p.y - prev.y);
            out[n] = pos2(prev.x + t * (p.x - prev.x), bound);
            n += 1;
        }
        if inside(p) {
            out[n] = p;
            n += 1;
        }
        prev = p;
    }
    n
}

/// Whether the points go once round a convex shape.
fn is_convex(points: &[Pos2]) -> bool {
    let n = points.len();
    let (mut turned, mut sign) = (0.0f32, 0.0f32);
    for i in 0..n {
        let a = points[(i + 1) % n] - points[i];
        let b = points[(i + 2) % n] - points[(i + 1) % n];
        let cross = a.x * b.y - a.y * b.x;
        if cross.abs() > 1e-6 {
            if sign != 0.0 && sign != cross.signum() {
                return false;
            }
            sign = cross.signum();
        }
        turned += cross.atan2(a.dot(b)).abs();
    }
    // A star turns one way too, but twice round.
    sign != 0.0 && turned < 7.0
}

/// The polygon cut into trapezoids with level tops and bottoms: every corner
/// and every crossing of two edges starts a new band, and each band is filled
/// where the edges wind round it.
fn trapezoids(points: &[Pos2]) -> Vec<[Pos2; 4]> {
    struct Edge {
        y0: f32,
        y1: f32,
        x0: f32,
        slope: f32,
        winds: i32,
    }
    impl Edge {
        fn x(&self, y: f32) -> f32 {
            self.x0 + (y - self.y0) * self.slope
        }
    }
    let n = points.len();
    let mut edges: Vec<Edge> = (0..n)
        .filter_map(|i| {
            let (p, q) = (points[i], points[(i + 1) % n]);
            if p.y == q.y {
                return None;
            }
            let (top, bottom, winds) = if p.y < q.y { (p, q, 1) } else { (q, p, -1) };
            Some(Edge {
                y0: top.y,
                y1: bottom.y,
                x0: top.x,
                slope: (bottom.x - top.x) / (bottom.y - top.y),
                winds,
            })
        })
        .collect();
    edges.sort_by(|a, b| a.y0.total_cmp(&b.y0));

    let mut cuts: Vec<f32> = edges.iter().flat_map(|e| [e.y0, e.y1]).collect();
    for (i, a) in edges.iter().enumerate() {
        for b in edges[i + 1..].iter().take_while(|b| b.y0 < a.y1) {
            let (lo, hi) = (b.y0, a.y1.min(b.y1));
            let (at_lo, at_hi) = (a.x(lo) - b.x(lo), a.x(hi) - b.x(hi));
            if at_lo * at_hi < 0.0 {
                cuts.push(lo + (hi - lo) * at_lo / (at_lo - at_hi));
            }
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-3);

    let mut out = Vec::new();
    let (mut next, mut active) = (0, Vec::<usize>::new());
    for band in cuts.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        let middle = (top + bottom) / 2.0;
        while next < edges.len() && edges[next].y0 <= middle {
            active.push(next);
            next += 1;
        }
        active.retain(|&i| edges[i].y1 > middle);
        active.sort_by(|&a, &b| edges[a].x(middle).total_cmp(&edges[b].x(middle)));
        let (mut winding, mut left) = (0, 0);
        for &i in &active {
            if winding == 0 {
                left = i;
            }
            winding += edges[i].winds;
            if winding == 0 {
                let (l, r) = (&edges[left], &edges[i]);
                out.push([
                    pos2(l.x(top), top),
                    pos2(r.x(top), top),
                    pos2(r.x(bottom), bottom),
                    pos2(l.x(bottom), bottom),
                ]);
            }
        }
    }
    out
}

/// The points of a polyline, or of the smooth curve through them
/// (Catmull-Rom, as Pine's `curved` polylines). A closed one does not repeat
/// its first point.
pub fn flatten_curve(points: &[Pos2], closed: bool, curved: bool) -> Vec<Pos2> {
    let n = points.len();
    if n < 3 || !curved {
        return points.to_vec();
    }
    let at = |i: isize| {
        if closed {
            points[i.rem_euclid(n as isize) as usize]
        } else {
            points[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let mut out = vec![points[0]];
    let end = if closed { n } else { n - 1 } as isize;
    for i in 0..end {
        let (prev, a, b, next) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        // This Catmull-Rom segment as a cubic Bézier.
        let c1 = a + (b - prev) / 6.0;
        let c2 = b - (next - a) / 6.0;
        let length = (c1 - a).length() + (c2 - c1).length() + (b - c2).length();
        let steps = ((length / 4.0).ceil() as usize).clamp(2, 32);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let u = 1.0 - t;
            let p = a.to_vec2() * (u * u * u)
                + c1.to_vec2() * (3.0 * u * u * t)
                + c2.to_vec2() * (3.0 * u * t * t)
                + b.to_vec2() * (t * t * t);
            out.push(p.to_pos2());
        }
    }
    if closed {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;

    const C: Color32 = Color32::from_rgb(0, 230, 118);
    const D: Color32 = Color32::from_rgb(255, 109, 0);

    fn band(x: f32, top: f32, bottom: f32, color: Color32) -> BandPoint {
        BandPoint {
            x,
            top,
            bottom,
            color,
        }
    }

    /// Go's TestFillPiecesShowNoSeam: inside an opaque fill, every pixel is its
    /// colour, at a fractional scale too.
    #[test]
    fn a_band_shows_no_seam() {
        with_canvas(1.5, |cv| {
            cv.band((0..=200).map(|i| {
                band(10.3 + i as f32 * 2.7, 20.0 + (i % 7) as f32, 180.0, C)
            }));
            let img = raster(cv.pending(), 1.5, 900, 300);
            for x in 30..750 {
                assert_eq!(img.at(x, 150), C, "a seam at x={x}");
            }
        });
    }

    /// Go's TestCrossingFillAndZoomedOutGradientShowNoGaps.
    #[test]
    fn a_crossing_band_is_filled_on_both_sides() {
        with_canvas(1.0, |cv| {
            cv.band([band(20.0, 20.0, 100.0, C), band(180.0, 100.0, 20.0, C)]);
            let img = raster(cv.pending(), 1.0, 200, 120);
            assert_eq!(img.at(40, 60), C);
            assert_eq!(img.at(160, 60), C);
            // Not the bowtie's other two quarters.
            assert_eq!(img.at(100, 30), Color32::TRANSPARENT);
            assert_eq!(img.at(100, 90), Color32::TRANSPARENT);
        });
    }

    #[test]
    fn a_band_breaks_at_nan_and_changes_colour_by_segment() {
        with_canvas(1.0, |cv| {
            cv.band([
                band(0.0, 10.0, 20.0, C),
                band(10.0, 10.0, 20.0, C),
                band(20.0, 10.0, 20.0, D),
                band(30.0, f32::NAN, 20.0, D),
                band(40.0, 10.0, 20.0, D),
                band(50.0, 10.0, 20.0, D),
                band(60.0, 10.0, 20.0, Color32::TRANSPARENT),
                band(70.0, 10.0, 20.0, C),
            ]);
            let img = raster(cv.pending(), 1.0, 80, 30);
            assert_eq!(img.at(5, 15), C);
            assert_eq!(img.at(15, 15), D);
            assert_eq!(img.at(25, 15), Color32::TRANSPARENT);
            assert_eq!(img.at(35, 15), Color32::TRANSPARENT);
            assert_eq!(img.at(45, 15), D);
            assert_eq!(img.at(55, 15), Color32::TRANSPARENT);
            assert_eq!(img.at(65, 15), C);
        });
    }

    #[test]
    fn fill_between_reaches_one_bar_past_each_end() {
        with_canvas(1.0, |cv| {
            let top = [f64::NAN, 3.0, 3.0, 3.0, 3.0, 3.0];
            let bottom = [1.0; 6];
            cv.fill_between(
                |i| i as f32 * 10.0,
                |v| 100.0 - 10.0 * v as f32,
                &top,
                &bottom,
                3,
                3,
                0,
                C,
            );
            let b = cv.pending().calc_bounds();
            assert_eq!((b.min, b.max), (pos2(20.0, 70.0), pos2(40.0, 90.0)));
        });
    }

    #[test]
    fn an_area_shades_from_its_highest_point_down() {
        let (top, bottom) = (with_alpha(C, 0.28), with_alpha(C, 0.02));
        with_canvas(1.0, |cv| {
            let points = [pos2(0.0, 40.0), pos2(10.0, 20.0), pos2(20.0, 60.0)];
            cv.area_gradient(&points, 100.0, top, bottom);
            let m = cv.pending();
            assert_eq!(m.vertices.len(), 6);
            let color_at = |p: Pos2| m.vertices.iter().find(|v| v.pos == p).unwrap().color;
            assert_eq!(color_at(pos2(10.0, 20.0)), top);
            assert_eq!(color_at(pos2(0.0, 100.0)), bottom);
            assert!(color_at(pos2(0.0, 40.0)).a() < top.a());
            assert!(color_at(pos2(0.0, 40.0)).a() > color_at(pos2(20.0, 60.0)).a());
        });
    }

    #[test]
    fn a_baseline_is_split_where_it_crosses() {
        with_canvas(1.0, |cv| {
            let points = [pos2(0.0, 20.0), pos2(50.0, 80.0), pos2(100.0, 20.0)];
            let plot = Rect::from_min_max(Pos2::ZERO, pos2(100.0, 100.0));
            cv.baseline(&points, 50.0, C, D, Color32::WHITE, plot);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert_eq!(img.at(12, 34).to_opaque(), C);
            assert_eq!(img.at(49, 79).to_opaque(), D);
            // Shaded above on the left, below in the middle, nothing opposite.
            assert!(img.at(5, 40).g() > img.at(5, 40).r());
            assert!(img.at(50, 60).r() > img.at(50, 60).g());
            assert_eq!(img.at(50, 30), Color32::TRANSPARENT);
        });
    }

    #[test]
    fn a_line_fill_runs_on_as_far_as_both_lines_do() {
        let r = Rect::from_min_max(Pos2::ZERO, pos2(100.0, 100.0));
        let a = FillEdge::new(pos2(60.0, 20.0), pos2(40.0, 20.0), false, false);
        let b = FillEdge::new(pos2(40.0, 60.0), pos2(60.0, 60.0), false, false);
        assert_eq!(a.start.x, 40.0);
        for (extend, left_edge) in [(false, 40.0), (true, 0.0)] {
            with_canvas(1.0, |cv| {
                let (mut a, mut b) = (a, b);
                (a.left, b.left) = (extend, true);
                cv.line_fill(r, a, b, C);
                let solid = bounds_of(cv.pending(), |v| v.color == C);
                assert!((solid.min.x - left_edge).abs() <= 0.5, "{solid:?}");
                assert!((solid.max.x - 60.0).abs() <= 0.5, "{solid:?}");
            });
        }
    }

    #[test]
    fn concave_and_crossing_polygons_fill_as_they_wind() {
        // An L, whose notch must stay clear.
        let l = [
            pos2(10.0, 10.0),
            pos2(30.0, 10.0),
            pos2(30.0, 60.0),
            pos2(80.0, 60.0),
            pos2(80.0, 80.0),
            pos2(10.0, 80.0),
        ];
        with_canvas(1.0, |cv| {
            cv.polygon(&l, C);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert_eq!(img.at(20, 30), C);
            assert_eq!(img.at(60, 70), C);
            assert_eq!(img.at(60, 30), Color32::TRANSPARENT);
        });
        // A bowtie: both wings, nothing above or below the knot.
        let bow = [
            pos2(10.0, 10.0),
            pos2(90.0, 90.0),
            pos2(90.0, 10.0),
            pos2(10.0, 90.0),
        ];
        with_canvas(1.0, |cv| {
            cv.polygon(&bow, C);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert_eq!(img.at(20, 50), C);
            assert_eq!(img.at(80, 50), C);
            assert_eq!(img.at(50, 20), Color32::TRANSPARENT);
            assert_eq!(img.at(50, 80), Color32::TRANSPARENT);
        });
        // A five-pointed star winds twice round its middle, which fills.
        let star: Vec<Pos2> = (0..5)
            .map(|i| {
                let a = (i * 2) as f32 / 5.0 * std::f32::consts::TAU;
                pos2(50.0 + 40.0 * a.sin(), 50.0 - 40.0 * a.cos())
            })
            .collect();
        assert!(!is_convex(&star));
        with_canvas(1.0, |cv| {
            cv.polygon(&star, C);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert_eq!(img.at(50, 50), C);
            assert_eq!(img.at(50, 85), Color32::TRANSPARENT);
        });
    }

    #[test]
    fn a_gradient_strip_stops_at_its_two_values() {
        let g = Gradient {
            top_y: 30.0,
            bottom_y: 70.0,
            top: C,
            bottom: D,
        };
        with_canvas(1.0, |cv| {
            cv.gradient_strip(10.0, 90.0, [10.0, 10.0], [90.0, 90.0], g);
            assert_eq!(cv.pending().calc_bounds().y_range(), 30.0..=70.0);
            let color_at = |p: Pos2| {
                let m = cv.pending();
                m.vertices.iter().find(|v| v.pos == p).unwrap().color
            };
            assert_eq!(color_at(pos2(10.0, 30.0)), C);
            assert_eq!(color_at(pos2(90.0, 70.0)), D);
        });
        with_canvas(1.0, |cv| {
            // Crossing plots: two wedges meeting in the middle.
            cv.gradient_strip(10.0, 90.0, [30.0, 70.0], [70.0, 30.0], g);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert!(img.at(20, 50).a() > 0 && img.at(80, 50).a() > 0);
            assert_eq!(img.at(50, 35), Color32::TRANSPARENT);
        });
        with_canvas(1.0, |cv| {
            cv.gradient_rect(Rect::from_min_max(Pos2::ZERO, pos2(100.0, 100.0)), g);
            assert_eq!(cv.pending().calc_bounds().y_range(), 30.0..=70.0);
        });
    }

    #[test]
    fn a_curve_passes_through_its_points() {
        let points = [pos2(0.0, 0.0), pos2(40.0, 30.0), pos2(80.0, 0.0)];
        let open = flatten_curve(&points, false, true);
        assert!(open.len() > 10);
        for p in points {
            assert!(open.iter().any(|q| q.distance(p) < 1e-3), "{p:?}");
        }
        let closed = flatten_curve(&points, true, true);
        assert!(closed.last().unwrap().distance(points[0]) > 1e-3);
        assert_eq!(flatten_curve(&points, true, false), points);
    }
}
