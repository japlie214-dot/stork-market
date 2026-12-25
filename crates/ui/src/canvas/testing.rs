//! What the canvas's tests share: a canvas on an egui context without a
//! window, and a small rasterizer, so that tests can ask what a mesh covers as
//! OpenBar's asked of a snapshot.

use eframe::egui::epaint::{ClippedShape, Mesh, Vertex};
use eframe::egui::{Color32, Context, Pos2, RawInput, Rect, ViewportId, ViewportInfo, pos2};

use super::Canvas;

fn input(ppp: f32) -> RawInput {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_max(Pos2::ZERO, pos2(1000.0, 800.0))),
        ..Default::default()
    };
    input.viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(ppp),
            ..Default::default()
        },
    );
    input
}

/// Runs `f` with a canvas over a 1000 by 800 window at `ppp` device pixels a
/// point, and returns the shapes it left.
pub fn shapes_of(ppp: f32, mut f: impl FnMut(&mut Canvas)) -> Vec<ClippedShape> {
    frame(&Context::default(), ppp, &mut f)
}

/// One frame on `ctx`, for tests that need more than one.
pub fn frame(ctx: &Context, ppp: f32, f: &mut dyn FnMut(&mut Canvas)) -> Vec<ClippedShape> {
    let mut done = false;
    let mut out = ctx.run_ui(input(ppp), |ui| {
        if done {
            return;
        }
        done = true;
        let painter = ui.ctx().layer_painter(eframe::egui::LayerId::background());
        let mut cv = Canvas::new(painter);
        f(&mut cv);
    });
    out.textures_delta.clear();
    out.shapes
}

/// [`shapes_of`] for a test that looks at the canvas itself.
pub fn with_canvas(ppp: f32, f: impl FnMut(&mut Canvas)) {
    shapes_of(ppp, f);
}

/// The bounds of the vertices `keep` takes.
pub fn bounds_of(mesh: &Mesh, keep: impl Fn(&Vertex) -> bool) -> Rect {
    let mut r = Rect::NOTHING;
    for v in mesh.vertices.iter().filter(|v| keep(v)) {
        r.extend_with(v.pos);
    }
    r
}

pub struct Image {
    pub w: usize,
    pub h: usize,
    pixels: Vec<Color32>,
}

impl Image {
    pub fn at(&self, x: usize, y: usize) -> Color32 {
        self.pixels[y * self.w + x]
    }

    /// The rows of column `x` painted exactly `c`.
    pub fn rows_of(&self, x: usize, c: Color32) -> Vec<usize> {
        (0..self.h).filter(|&y| self.at(x, y) == c).collect()
    }

    /// Whether anything at all of column `x` is painted.
    pub fn column(&self, x: usize) -> bool {
        (0..self.h).any(|y| self.at(x, y).a() > 64)
    }
}

/// Paints `mesh` into pixels as a GPU without multisampling does: a pixel is a
/// triangle's when its centre is inside, shared edges going to one of the two,
/// colours premultiplied and blended in gamma space.
pub fn raster(mesh: &Mesh, ppp: f32, w: usize, h: usize) -> Image {
    let mut pixels = vec![Color32::TRANSPARENT; w * h];
    for tri in mesh.indices.chunks_exact(3) {
        let mut v = [
            mesh.vertices[tri[0] as usize],
            mesh.vertices[tri[1] as usize],
            mesh.vertices[tri[2] as usize],
        ];
        let p = |v: &Vertex| (v.pos.x as f64 * ppp as f64, v.pos.y as f64 * ppp as f64);
        let edge = |a: (f64, f64), b: (f64, f64), q: (f64, f64)| {
            (b.0 - a.0) * (q.1 - a.1) - (b.1 - a.1) * (q.0 - a.0)
        };
        let mut area = edge(p(&v[0]), p(&v[1]), p(&v[2]));
        if area.abs() < 1e-9 {
            continue;
        }
        if area < 0.0 {
            v.swap(1, 2);
            area = -area;
        }
        let [a, b, c] = [p(&v[0]), p(&v[1]), p(&v[2])];
        // The top-left rule.
        let owns = |a: (f64, f64), b: (f64, f64)| (a.1 == b.1 && b.0 > a.0) || b.1 < a.1;
        let lo = |m: f64| m.floor().max(0.0) as usize;
        let (x0, x1) = (lo(a.0.min(b.0).min(c.0)), a.0.max(b.0).max(c.0).ceil());
        let (y0, y1) = (lo(a.1.min(b.1).min(c.1)), a.1.max(b.1).max(c.1).ceil());
        for y in y0..(y1.max(0.0) as usize).min(h) {
            for x in x0..(x1.max(0.0) as usize).min(w) {
                let q = (x as f64 + 0.5, y as f64 + 0.5);
                let e = [edge(b, c, q), edge(c, a, q), edge(a, b, q)];
                let ends = [(b, c), (c, a), (a, b)];
                let inside = e
                    .iter()
                    .zip(ends)
                    .all(|(&e, (s, t))| e > 1e-7 || (e >= -1e-7 && owns(s, t)));
                if !inside {
                    continue;
                }
                let mut rgba = [0.0f64; 4];
                for (k, vertex) in v.iter().enumerate() {
                    let weight = e[k] / area;
                    for (i, out) in rgba.iter_mut().enumerate() {
                        *out += weight * vertex.color.to_array()[i] as f64;
                    }
                }
                let [r, g, b, al] = rgba.map(|v| v.round().clamp(0.0, 255.0) as u8);
                let over = Color32::from_rgba_premultiplied(r, g, b, al);
                pixels[y * w + x] = pixels[y * w + x].blend(over);
            }
        }
    }
    Image { w, h, pixels }
}
