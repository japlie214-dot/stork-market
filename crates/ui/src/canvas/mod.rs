//! The chart's painting primitives, ported from OpenBar's `draw.go`, `pane.go`
//! and `script_draw.go`: a [`Canvas`] over an `egui::Painter`.
//!
//! Everything is in screen points. Shapes are collected into one mesh, which
//! is handed to egui when text, a clip or an image has to come in between, and
//! when the canvas is dropped, so thousands of candles and lines cost one
//! shape. Nothing here knows about the model or the theme: colours and fonts
//! come in with each call.
//!
//! ```ignore
//! let mut cv = Canvas::new(ui.painter_at(rect));
//! cv.clip(plot, |cv| {
//!     cv.candles(&bars, &style, |_| None);
//!     cv.series(x, y, &ma, from, to, 0, 1.0, orange, LineStyle::Solid);
//! });
//! cv.draw_tags(plot.right(), 60.0, &tags, &font);
//! ```

// The chart code that calls these is ported after them.
#![allow(dead_code, unused_imports)]

mod bars;
mod color;
mod fill;
mod image;
mod line;
mod marker;
mod pixel;
mod tags;
mod text;

#[cfg(test)]
mod testing;

use eframe::egui::epaint::Mesh;
use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Vec2, pos2};

pub use bars::{BarColors, Bars, CandleStyle, Ohlc, pixel_columns, volume_cap};
pub use color::{luma, on_color, with_alpha};
pub use fill::{BandPoint, FillEdge, Gradient, flatten_curve};
pub use image::HeatMap;
pub use line::{Liner, dash_of};
pub use marker::{Bubble, Marker, SHAPE_SIZES};
pub use pixel::{
    LineStyle, bar_stroke, bar_width, clip_line, clip_seg, mid_pixel, run_on, snap_pixel,
    stroke_center,
};
pub use tags::{
    AxisTag, FixedLabel, TAG_HEIGHT, covered, place_tags, spread_tags, tag_spans,
};
pub use text::{Align, HAlign, TextCache, VAlign, align_x};

/// A painter for the chart, batching what it draws into one mesh.
pub struct Canvas {
    painter: Painter,
    ppp: f32,
    mesh: Mesh,
    clip: Rect,
    text: TextCache,
    /// The points of the line being stroked, kept to save allocations.
    scratch: Vec<(Pos2, Color32)>,
}

impl Canvas {
    pub fn new(painter: Painter) -> Self {
        let ppp = painter.pixels_per_point();
        let clip = painter.clip_rect();
        let text = TextCache::of(&painter);
        Self {
            painter,
            ppp,
            mesh: Mesh::default(),
            clip,
            text,
            scratch: Vec::new(),
        }
    }

    /// Device pixels per point.
    pub fn scale(&self) -> f32 {
        self.ppp
    }

    /// One device pixel in points.
    pub fn px(&self) -> f32 {
        1.0 / self.ppp
    }

    /// The middle of the device pixel holding `v`, where a one-pixel line is
    /// sharp.
    pub fn mid(&self, v: f32) -> f32 {
        mid_pixel(v, self.ppp)
    }

    /// The device pixel edge nearest `v`.
    pub fn snap(&self, v: f32) -> f32 {
        snap_pixel(v, self.ppp)
    }

    /// What of the screen shows: the current clip.
    pub fn visible(&self) -> Rect {
        self.clip
    }

    /// The painter underneath, after everything drawn so far: for shapes and
    /// widgets the canvas does not draw.
    pub fn painter(&mut self) -> &Painter {
        self.flush();
        &self.painter
    }

    /// Adds a shape of egui's own, over everything drawn so far.
    pub fn add(&mut self, shape: impl Into<Shape>) {
        self.flush();
        self.painter.add(shape);
    }

    /// Hands the mesh collected so far to egui.
    pub fn flush(&mut self) {
        if self.mesh.indices.is_empty() {
            self.mesh.vertices.clear();
            return;
        }
        let mesh = std::mem::take(&mut self.mesh);
        self.painter.add(Shape::mesh(mesh));
    }

    /// The mesh not yet handed to egui.
    pub fn pending(&self) -> &Mesh {
        &self.mesh
    }

    /// Makes room for about this many more rectangles, or line points.
    pub fn reserve(&mut self, quads: usize) {
        self.mesh.vertices.reserve(quads * 4);
        self.mesh.indices.reserve(quads * 6);
    }

    /// Runs `f` with drawing clipped to `r` as well as to the current clip, as
    /// a pane's is.
    pub fn clip<R>(&mut self, r: Rect, f: impl FnOnce(&mut Canvas) -> R) -> R {
        self.flush();
        let outer = self.painter.clone();
        let clip = self.clip;
        self.painter = outer.with_clip_rect(r);
        self.clip = self.painter.clip_rect();
        let out = f(self);
        self.flush();
        self.painter = outer;
        self.clip = clip;
        out
    }

    /// Whether anything of `r` would show.
    pub fn shows(&self, r: Rect) -> bool {
        r.max.x >= self.clip.min.x
            && r.min.x <= self.clip.max.x
            && r.max.y >= self.clip.min.y
            && r.min.y <= self.clip.max.y
    }

    /// Fills `r`, its edges where they are: snap them first for a sharp one.
    /// An empty or inverted rectangle draws nothing.
    #[inline]
    pub fn fill(&mut self, r: Rect, color: Color32) {
        // Written so that a NaN edge draws nothing.
        if !(r.max.x > r.min.x && r.max.y > r.min.y) || color == Color32::TRANSPARENT {
            return;
        }
        if self.shows(r) {
            self.mesh.add_colored_rect(r, color);
        }
    }

    /// Fills `r` with rounded corners, through egui's anti-aliased shape.
    pub fn fill_rounded(&mut self, r: Rect, color: Color32, radius: f32) {
        if radius <= 0.0 {
            self.fill(r, color);
        } else if self.shows(r) {
            self.add(Shape::rect_filled(
                r,
                CornerRadius::same(radius.round().min(255.0) as u8),
                color,
            ));
        }
    }

    /// Draws the edges of `r`, `w` wide, inside it. The sides stop short of the
    /// top and bottom, so a translucent border has no darker corners.
    pub fn border(&mut self, r: Rect, w: f32, color: Color32) {
        if r.width() <= 2.0 * w || r.height() <= 2.0 * w {
            self.fill(r, color);
            return;
        }
        let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
        self.fill(Rect::from_min_max(r.min, pos2(x1, y0 + w)), color);
        self.fill(Rect::from_min_max(pos2(x0, y1 - w), r.max), color);
        self.fill(
            Rect::from_min_max(pos2(x0, y0 + w), pos2(x0 + w, y1 - w)),
            color,
        );
        self.fill(
            Rect::from_min_max(pos2(x1 - w, y0 + w), pos2(x1, y1 - w)),
            color,
        );
    }

    /// Draws `r`'s edges one device pixel wide, inside it.
    pub fn outline(&mut self, r: Rect, color: Color32) {
        self.border(r, self.px(), color);
    }

    /// A horizontal line from `x0` to `x1`, `w` wide about `y`.
    #[inline]
    pub fn hline(&mut self, x0: f32, x1: f32, y: f32, w: f32, color: Color32) {
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        self.fill(
            Rect::from_min_max(pos2(x0, y - w / 2.0), pos2(x1, y + w / 2.0)),
            color,
        );
    }

    /// A vertical line from `y0` to `y1`, `w` wide about `x`.
    #[inline]
    pub fn vline(&mut self, x: f32, y0: f32, y1: f32, w: f32, color: Color32) {
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        self.fill(
            Rect::from_min_max(pos2(x - w / 2.0, y0), pos2(x + w / 2.0, y1)),
            color,
        );
    }

    /// A straight line, `w` wide: across or down a rectangle, crisp on the
    /// pixel grid, else anti-aliased.
    pub fn line(&mut self, a: Pos2, b: Pos2, w: f32, color: Color32) {
        if a.y == b.y {
            self.hline(a.x, b.x, a.y, w, color);
        } else if a.x == b.x {
            self.vline(a.x, a.y, b.y, w, color);
        } else {
            self.segment(a, b, w, color);
        }
    }

    /// Fills four corners, taken in order round the shape.
    pub fn quad(&mut self, q: [Pos2; 4], color: Color32) {
        if !q.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return;
        }
        let i = self.mesh.vertices.len() as u32;
        for p in q {
            self.mesh.colored_vertex(p, color);
        }
        self.mesh.add_triangle(i, i + 1, i + 2);
        self.mesh.add_triangle(i, i + 2, i + 3);
    }

    /// Fills `r` shading from `top` to `bottom`.
    pub fn gradient_v(&mut self, r: Rect, top: Color32, bottom: Color32) {
        if !(r.max.x > r.min.x && r.max.y > r.min.y) || !self.shows(r) {
            return;
        }
        let i = self.mesh.vertices.len() as u32;
        self.mesh.colored_vertex(r.left_top(), top);
        self.mesh.colored_vertex(r.right_top(), top);
        self.mesh.colored_vertex(r.right_bottom(), bottom);
        self.mesh.colored_vertex(r.left_bottom(), bottom);
        self.mesh.add_triangle(i, i + 1, i + 2);
        self.mesh.add_triangle(i, i + 2, i + 3);
    }

    /// Fills a convex shape, its edges anti-aliased: triangles, arrows,
    /// diamonds, circles.
    pub fn convex(&mut self, points: &[Pos2], color: Color32) {
        let n = points.len();
        if n < 3
            || color == Color32::TRANSPARENT
            || !points.iter().all(|p| p.x.is_finite() && p.y.is_finite())
        {
            return;
        }
        // Which way round the points go decides which side is outward.
        let mut area = 0.0;
        for i in 0..n {
            let (a, b) = (points[i], points[(i + 1) % n]);
            area += a.x * b.y - b.x * a.y;
        }
        let turn = if area < 0.0 { -1.0 } else { 1.0 };
        let normal = |i: usize| {
            let d = points[(i + 1) % n] - points[i];
            let len = d.length();
            if len > 0.0 {
                Vec2::new(d.y, -d.x) * (turn / len)
            } else {
                Vec2::ZERO
            }
        };
        let half = 0.5 / self.ppp;
        let base = self.mesh.vertices.len() as u32;
        let mut before = normal(n - 1);
        for (i, &p) in points.iter().enumerate() {
            let after = normal(i);
            // The corner moved out so that both edges move out by half a pixel,
            // but no farther than four times that at a sharp one.
            let m = (before + after) / (1.0 + before.dot(after)).max(0.25);
            before = after;
            self.mesh.colored_vertex(p - m * half, color);
            self.mesh.colored_vertex(p + m * half, Color32::TRANSPARENT);
        }
        let n = n as u32;
        for i in 2..n {
            self.mesh
                .add_triangle(base, base + 2 * (i - 1), base + 2 * i);
        }
        for i in 0..n {
            let (a, b) = (base + 2 * i, base + 2 * ((i + 1) % n));
            self.mesh.add_triangle(a, a + 1, b + 1);
            self.mesh.add_triangle(a, b + 1, b);
        }
    }

    pub fn triangle(&mut self, a: Pos2, b: Pos2, c: Pos2, color: Color32) {
        self.convex(&[a, b, c], color);
    }

    /// A filled circle of radius `r`.
    pub fn circle(&mut self, center: Pos2, r: f32, color: Color32) {
        if !(r > 0.0) || !self.shows(Rect::from_center_size(center, Vec2::splat(2.0 * r))) {
            return;
        }
        let mut points = [Pos2::ZERO; 64];
        let n = circle_points(r * self.ppp);
        for (i, p) in points[..n].iter_mut().enumerate() {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            *p = center + Vec2::new(a.cos(), a.sin()) * r;
        }
        self.convex(&points[..n], color);
    }

    /// A circle's line, `w` wide about radius `r`.
    pub fn ring(&mut self, center: Pos2, r: f32, w: f32, color: Color32) {
        if !(r > 0.0) || !(w > 0.0) {
            return;
        }
        let n = circle_points(r * self.ppp);
        let mut points = Vec::with_capacity(n + 2);
        // One step past the start, so the last corner joins like the others.
        for i in 0..n + 2 {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            points.push(center + Vec2::new(a.cos(), a.sin()) * r);
        }
        let mut liner = self.liner(w, color);
        for p in points {
            liner.line_to(p.x, p.y);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.flush();
    }
}

/// How many sides a circle of `radius` device pixels takes to read as round.
fn circle_points(radius: f32) -> usize {
    ((radius * 3.0) as usize).clamp(12, 64)
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use eframe::egui::vec2;

    const C: Color32 = Color32::from_rgb(41, 98, 255);

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
    }

    #[test]
    fn fill_is_one_quad_and_empty_ones_are_none() {
        with_canvas(1.0, |cv| {
            cv.fill(rect(1.0, 2.0, 5.0, 9.0), C);
            assert_eq!(cv.pending().vertices.len(), 4);
            assert_eq!(cv.pending().indices.len(), 6);
            assert_eq!(cv.pending().calc_bounds(), rect(1.0, 2.0, 5.0, 9.0));
            cv.fill(rect(5.0, 2.0, 1.0, 9.0), C);
            cv.fill(rect(1.0, f32::NAN, 5.0, 9.0), C);
            cv.fill(rect(1.0, 2.0, 5.0, 2.0), C);
            cv.fill(rect(1.0, 2.0, 5.0, 9.0), Color32::TRANSPARENT);
            cv.fill(rect(5000.0, 2.0, 5005.0, 9.0), C);
            assert_eq!(cv.pending().vertices.len(), 4);
        });
    }

    #[test]
    fn border_does_not_overlap_itself() {
        let half = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
        with_canvas(1.0, |cv| {
            cv.border(rect(10.0, 10.0, 20.0, 20.0), 2.0, half);
            let img = raster(cv.pending(), 1.0, 40, 40);
            assert_eq!(img.at(10, 10), half);
            assert_eq!(img.at(19, 19), half);
            assert_eq!(img.at(15, 11), half);
            assert_eq!(img.at(15, 15), Color32::TRANSPARENT);
        });
    }

    #[test]
    fn one_pixel_line_covers_one_pixel_at_any_scale() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            with_canvas(s, |cv| {
                let y = cv.mid(20.3);
                let px = cv.px();
                cv.hline(0.0, 50.0, y, px, C);
                let img = raster(cv.pending(), s, 80, 80);
                assert_eq!(img.rows_of(10, C).len(), 1, "scale {s}");
                assert_eq!(img.rows_of(10, C)[0], (20.3 * s).floor() as usize);
            });
        }
    }

    #[test]
    fn clip_splits_the_mesh_and_narrows_the_clip() {
        let shapes = shapes_of(1.0, |cv| {
            cv.fill(rect(0.0, 0.0, 10.0, 10.0), C);
            cv.clip(rect(20.0, 20.0, 60.0, 60.0), |cv| {
                assert_eq!(cv.visible(), rect(20.0, 20.0, 60.0, 60.0));
                cv.clip(rect(0.0, 0.0, 40.0, 40.0), |cv| {
                    assert_eq!(cv.visible(), rect(20.0, 20.0, 40.0, 40.0));
                    cv.fill(rect(25.0, 25.0, 30.0, 30.0), C);
                });
                cv.fill(rect(45.0, 45.0, 50.0, 50.0), C);
            });
            cv.fill(rect(0.0, 0.0, 10.0, 10.0), C);
        });
        let clips: Vec<Rect> = shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Mesh(_)))
            .map(|s| s.clip_rect)
            .collect();
        assert_eq!(clips.len(), 4);
        assert_eq!(clips[1], rect(20.0, 20.0, 40.0, 40.0));
        assert_eq!(clips[2], rect(20.0, 20.0, 60.0, 60.0));
        assert_eq!(clips[0], clips[3]);
    }

    #[test]
    fn convex_is_filled_inside_and_feathered_outside_either_way_round() {
        let a = [pos2(10.0, 10.0), pos2(30.0, 10.0), pos2(20.0, 30.0)];
        let b = [a[2], a[1], a[0]];
        for points in [a, b] {
            with_canvas(1.0, |cv| {
                cv.convex(&points, C);
                let m = cv.pending();
                assert_eq!(m.vertices.len(), 6);
                assert!(m.is_valid());
                // The clear ring is outside the solid one.
                let solid = bounds_of(m, |v| v.color == C);
                let clear = bounds_of(m, |v| v.color == Color32::TRANSPARENT);
                assert!(clear.contains_rect(solid));
                assert!(clear.width() > solid.width());
                let img = raster(m, 1.0, 40, 40);
                assert_eq!(img.at(20, 15), C);
                assert_eq!(img.at(20, 35), Color32::TRANSPARENT);
                assert_eq!(img.at(8, 25), Color32::TRANSPARENT);
            });
        }
    }

    #[test]
    fn circle_is_round() {
        with_canvas(2.0, |cv| {
            cv.circle(pos2(20.0, 20.0), 8.0, C);
            let b = cv.pending().calc_bounds();
            assert!((b.size() - vec2(16.5, 16.5)).length() < 0.2, "{b:?}");
            for v in &cv.pending().vertices {
                let d = v.pos.distance(pos2(20.0, 20.0));
                assert!((d - 8.0).abs() < 0.4, "{d}");
            }
        });
    }

    #[test]
    fn ring_leaves_its_middle_clear() {
        with_canvas(1.0, |cv| {
            cv.ring(pos2(30.0, 30.0), 12.0, 3.0, C);
            let img = raster(cv.pending(), 1.0, 60, 60);
            assert_eq!(img.at(30, 30), Color32::TRANSPARENT);
            assert_eq!(img.at(42, 30), C);
            assert_eq!(img.at(30, 18), C);
            assert_eq!(img.at(18, 30), C);
        });
    }

    #[test]
    fn gradient_shades_top_to_bottom() {
        with_canvas(1.0, |cv| {
            cv.gradient_v(rect(0.0, 0.0, 10.0, 100.0), Color32::WHITE, Color32::BLACK);
            let img = raster(cv.pending(), 1.0, 20, 100);
            assert!(img.at(5, 0).r() > 250);
            assert!(img.at(5, 99).r() < 5);
            assert!((img.at(5, 50).r() as i32 - 126).abs() < 3);
        });
    }
}
