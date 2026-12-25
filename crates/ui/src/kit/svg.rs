//! The little of SVG the icons use (paths, circles, ellipses, rects, round
//! caps and joins, dashes, opacity), drawn as triangles tinted at draw time.
//!
//! A shape is turned into coverage of the device pixels it is drawn on, and
//! that into quads, so it comes out sharp at any scale and its strokes join
//! and overlap without doubling a translucent tint.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;

use egui::{Color32, Mesh, Painter, Rect, Response, Sense, Shape, Ui, Vec2, pos2, vec2};

/// An icon by its SVG body. The default is the icons' of `view.go`: a 16×16
/// box, no fill, a 1.4 stroke with round caps and joins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Icon {
    pub body: &'static str,
    pub view: [f32; 2],
    /// The stroke of the shapes that set none; 0 strokes nothing and fills.
    pub width: f32,
    /// Quarter turns are all the app needs, but any angle draws.
    pub degrees: i16,
}

impl Icon {
    pub const fn stroked(body: &'static str) -> Icon {
        Icon {
            body,
            view: [16.0, 16.0],
            width: 1.4,
            degrees: 0,
        }
    }

    /// A filled shape with no stroke, in a box of its own.
    pub const fn filled(body: &'static str, view: [f32; 2]) -> Icon {
        Icon {
            body,
            view,
            width: 0.0,
            degrees: 0,
        }
    }

    /// The icon with a finer stroke, for drawing it large as the tools'
    /// column does: at 24 points the usual one reads heavy.
    pub const fn fine(self) -> Icon {
        let width = if self.width > 0.0 { 1.0 } else { 0.0 };
        Icon { width, ..self }
    }

    /// The icon turned clockwise about its middle.
    pub const fn rotated(self, degrees: i16) -> Icon {
        Icon { degrees, ..self }
    }

    /// How much of each pixel of a `w`×`h` box the icon covers, row by row.
    pub fn mask(&self, w: u32, h: u32) -> Vec<u8> {
        rasterize(self, w as usize, h as usize)
    }

    /// Draws the icon in `color` as large as fits `rect`, on whole device
    /// pixels.
    pub fn paint(&self, painter: &Painter, rect: Rect, color: impl Into<Color32>) {
        let color = color.into();
        let ppp = painter.pixels_per_point();
        let w = (rect.width() * ppp).round().clamp(0.0, 512.0) as u32;
        let h = (rect.height() * ppp).round().clamp(0.0, 512.0) as u32;
        if w == 0 || h == 0 || color == Color32::TRANSPARENT || !painter.clip_rect().intersects(rect)
        {
            return;
        }
        let quads = quads(self, w, h);
        let left = (rect.center().x * ppp - w as f32 / 2.0).round();
        let top = (rect.center().y * ppp - h as f32 / 2.0).round();
        let mut mesh = Mesh::default();
        for q in quads.iter() {
            let tint = if q.alpha == 255 {
                color
            } else {
                color.gamma_multiply(f32::from(q.alpha) / 255.0)
            };
            mesh.add_colored_rect(
                Rect::from_min_max(
                    pos2((left + f32::from(q.x0)) / ppp, (top + f32::from(q.y0)) / ppp),
                    pos2((left + f32::from(q.x1)) / ppp, (top + f32::from(q.y1)) / ppp),
                ),
                tint,
            );
        }
        painter.add(Shape::mesh(mesh));
    }
}

/// Lays out a `size`×`size` icon in `color`.
pub fn icon(ui: &mut Ui, icon: &Icon, size: f32, color: impl Into<Color32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icon.paint(ui.painter(), rect, color);
    response
}

/// An icon as an [`egui::Atom`], to stand in egui's own buttons and labels.
pub fn atom(icon: Icon, size: f32, color: Color32) -> egui::Atom<'static> {
    egui::AtomKind::closure(move |_ui, _args| egui::IntoSizedResult {
        intrinsic_size: vec2(size, size),
        sized: egui::SizedAtomKind::Paint {
            paint: std::sync::Arc::new(move |ui: &Ui, args: egui::AtomPaintArgs| {
                icon.paint(ui.painter(), args.rect, color);
            }),
            size: vec2(size, size),
        },
    })
    .into()
}

#[derive(Clone, Copy, Debug)]
struct Quad {
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
    alpha: u8,
}

type Key = (usize, usize, u32, u32, u32, i16);

fn quads(icon: &Icon, w: u32, h: u32) -> Rc<Vec<Quad>> {
    thread_local! {
        static CACHE: RefCell<HashMap<Key, Rc<Vec<Quad>>>> = RefCell::default();
    }
    let key = (
        icon.body.as_ptr() as usize,
        icon.body.len(),
        w,
        h,
        icon.width.to_bits(),
        icon.degrees,
    );
    CACHE.with_borrow_mut(|cache| {
        // A window has a few hundred at most; a resized disc could add more.
        if cache.len() > 2048 {
            cache.clear();
        }
        cache
            .entry(key)
            .or_insert_with(|| Rc::new(merge(&icon.mask(w, h), w as usize, h as usize)))
            .clone()
    })
}

/// Runs of equal coverage along the rows, the same run on the next row
/// joined to it.
fn merge(mask: &[u8], w: usize, h: usize) -> Vec<Quad> {
    let mut quads: Vec<Quad> = Vec::new();
    let mut open: HashMap<(u16, u16, u8), usize> = HashMap::new();
    for y in 0..h {
        let row = &mask[y * w..(y + 1) * w];
        let mut next = HashMap::new();
        let mut x = 0;
        while x < w {
            let alpha = row[x];
            let start = x;
            while x < w && row[x] == alpha {
                x += 1;
            }
            if alpha == 0 {
                continue;
            }
            let key = (start as u16, x as u16, alpha);
            let at = match open.get(&key) {
                Some(&at) => {
                    quads[at].y1 = y as u16 + 1;
                    at
                }
                None => {
                    quads.push(Quad {
                        x0: key.0,
                        y0: y as u16,
                        x1: key.1,
                        y1: y as u16 + 1,
                        alpha,
                    });
                    quads.len() - 1
                }
            };
            next.insert(key, at);
        }
        open = next;
    }
    quads
}

type Point = [f32; 2];

#[derive(Clone, Debug, Default)]
struct Sub {
    points: Vec<Point>,
    closed: bool,
}

#[derive(Clone, Debug)]
struct Element {
    subs: Vec<Sub>,
    fill: bool,
    stroke: f32,
    dash: Vec<f32>,
    opacity: f32,
}

fn parse(body: &str, default_width: f32) -> Vec<Element> {
    let filled_by_default = default_width == 0.0;
    body.split('<')
        .filter_map(|tag| {
            let tag = tag.trim();
            let name = tag.split([' ', '/', '>']).next().unwrap_or_default();
            let attr = |key: &str| -> Option<&str> {
                let mut rest = tag;
                loop {
                    let at = rest.find(key)?;
                    let whole = rest[..at].ends_with(' ');
                    rest = &rest[at + key.len()..];
                    if whole && let Some(value) = rest.strip_prefix("='") {
                        return value.split('\'').next();
                    }
                }
            };
            let num = |key: &str| {
                attr(key)
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(0.0)
            };
            let subs = match name {
                "path" => path(attr("d")?),
                "circle" => vec![ellipse(num("cx"), num("cy"), num("r"), num("r"))],
                "ellipse" => vec![ellipse(num("cx"), num("cy"), num("rx"), num("ry"))],
                "rect" => vec![rounded(
                    num("x"),
                    num("y"),
                    num("width"),
                    num("height"),
                    num("rx"),
                )],
                _ => return None,
            };
            let fill = match attr("fill") {
                Some(v) => v != "none",
                None => filled_by_default,
            };
            let stroke = match attr("stroke") {
                Some("none") => 0.0,
                _ => attr("stroke-width")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(default_width),
            };
            Some(Element {
                subs,
                fill,
                stroke,
                dash: attr("stroke-dasharray")
                    .map(|v| v.split([' ', ',']).filter_map(|n| n.parse().ok()).collect())
                    .unwrap_or_default(),
                opacity: attr("opacity")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1.0),
            })
        })
        .collect()
}

fn arc_points(out: &mut Vec<Point>, c: Point, r: Point, turn: f32, from: f32, sweep: f32) {
    let steps = ((sweep.abs() / (PI / 24.0)).ceil() as usize).max(1);
    let (sin, cos) = turn.sin_cos();
    for i in 1..=steps {
        let a = from + sweep * i as f32 / steps as f32;
        let (x, y) = (r[0] * a.cos(), r[1] * a.sin());
        out.push([c[0] + x * cos - y * sin, c[1] + x * sin + y * cos]);
    }
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Sub {
    let mut points = vec![[cx + rx, cy]];
    arc_points(&mut points, [cx, cy], [rx, ry], 0.0, 0.0, TAU);
    Sub {
        points,
        closed: true,
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Sub {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut points = vec![[x + r, y], [x + w - r, y]];
    let corner = |points: &mut Vec<Point>, cx: f32, cy: f32, from: f32| {
        if r > 0.0 {
            arc_points(points, [cx, cy], [r, r], 0.0, from, PI / 2.0);
        }
    };
    corner(&mut points, x + w - r, y + r, -PI / 2.0);
    points.push([x + w, y + h - r]);
    corner(&mut points, x + w - r, y + h - r, 0.0);
    points.push([x + r, y + h]);
    corner(&mut points, x + r, y + h - r, PI / 2.0);
    points.push([x, y + r]);
    corner(&mut points, x + r, y + r, PI);
    Sub {
        points,
        closed: true,
    }
}

/// The numbers and letters of a path's `d`, which runs them together
/// (`-.7.7`).
struct Scan<'a> {
    s: &'a [u8],
    at: usize,
}

impl Scan<'_> {
    fn skip(&mut self) {
        while self
            .s
            .get(self.at)
            .is_some_and(|c| c.is_ascii_whitespace() || *c == b',')
        {
            self.at += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.at)?;
        c.is_ascii_alphabetic().then(|| {
            self.at += 1;
            c
        })
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.at;
        let mut dot = false;
        while let Some(&c) = self.s.get(self.at) {
            let part = match c {
                b'0'..=b'9' => true,
                b'-' | b'+' => self.at == start,
                b'.' => !std::mem::replace(&mut dot, true),
                _ => false,
            };
            if !part {
                break;
            }
            self.at += 1;
        }
        std::str::from_utf8(&self.s[start..self.at])
            .ok()?
            .parse()
            .ok()
    }

    /// An arc's flag is one digit, written against what follows at times.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.at)?;
        self.at += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }

    fn done(&mut self) -> bool {
        self.skip();
        self.at >= self.s.len()
    }
}

fn path(d: &str) -> Vec<Sub> {
    let mut scan = Scan {
        s: d.as_bytes(),
        at: 0,
    };
    let mut subs = Vec::new();
    let mut sub = Sub::default();
    let mut at: Point = [0.0, 0.0];
    let mut start = at;
    // The last control point, for S and T.
    let mut cubic: Option<Point> = None;
    let mut quad: Option<Point> = None;
    let mut command = 0u8;
    while !scan.done() {
        match scan.command() {
            Some(c) => command = c,
            // More of the same; after a move, lines.
            None => match command {
                b'M' => command = b'L',
                b'm' => command = b'l',
                0 | b'z' | b'Z' => break,
                _ => {}
            },
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative { at } else { [0.0, 0.0] };
        let point = |scan: &mut Scan| -> Option<Point> {
            Some([scan.number()? + base[0], scan.number()? + base[1]])
        };
        let (mut next_cubic, mut next_quad) = (None, None);
        let done = (|| -> Option<()> {
            let upper = command.to_ascii_uppercase();
            if upper != b'M' && upper != b'Z' && sub.points.is_empty() {
                sub.points.push(at);
            }
            match upper {
                b'M' => {
                    let p = point(&mut scan)?;
                    if sub.points.len() > 1 {
                        subs.push(std::mem::take(&mut sub));
                    }
                    sub = Sub {
                        points: vec![p],
                        closed: false,
                    };
                    (at, start) = (p, p);
                }
                b'L' => {
                    at = point(&mut scan)?;
                    sub.points.push(at);
                }
                b'H' => {
                    at[0] = scan.number()? + base[0];
                    sub.points.push(at);
                }
                b'V' => {
                    at[1] = scan.number()? + base[1];
                    sub.points.push(at);
                }
                b'C' | b'S' => {
                    let c1 = if upper == b'C' {
                        point(&mut scan)?
                    } else {
                        cubic.map_or(at, |c| [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]])
                    };
                    let c2 = point(&mut scan)?;
                    let end = point(&mut scan)?;
                    for i in 1..=24 {
                        let t = i as f32 / 24.0;
                        let u = 1.0 - t;
                        let mix = |k: usize| {
                            u * u * u * at[k]
                                + 3.0 * u * u * t * c1[k]
                                + 3.0 * u * t * t * c2[k]
                                + t * t * t * end[k]
                        };
                        sub.points.push([mix(0), mix(1)]);
                    }
                    (at, next_cubic) = (end, Some(c2));
                }
                b'Q' | b'T' => {
                    let c = if upper == b'Q' {
                        point(&mut scan)?
                    } else {
                        quad.map_or(at, |c| [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]])
                    };
                    let end = point(&mut scan)?;
                    for i in 1..=24 {
                        let t = i as f32 / 24.0;
                        let u = 1.0 - t;
                        let mix = |k: usize| u * u * at[k] + 2.0 * u * t * c[k] + t * t * end[k];
                        sub.points.push([mix(0), mix(1)]);
                    }
                    (at, next_quad) = (end, Some(c));
                }
                b'A' => {
                    let r = [scan.number()?, scan.number()?];
                    let turn = scan.number()?.to_radians();
                    let large = scan.flag()?;
                    let sweep = scan.flag()?;
                    let end = point(&mut scan)?;
                    arc(&mut sub.points, at, end, r, turn, large, sweep);
                    at = end;
                }
                b'Z' => {
                    if !sub.points.is_empty() {
                        sub.closed = true;
                        subs.push(std::mem::take(&mut sub));
                    }
                    at = start;
                }
                _ => return None,
            }
            Some(())
        })();
        if done.is_none() {
            break;
        }
        (cubic, quad) = (next_cubic, next_quad);
    }
    if sub.points.len() > 1 {
        subs.push(sub);
    }
    subs
}

/// SVG's arc from one point to another, as the specification turns it into a
/// center and two angles.
fn arc(
    out: &mut Vec<Point>,
    from: Point,
    to: Point,
    r: Point,
    turn: f32,
    large: bool,
    sweep: bool,
) {
    let (mut rx, mut ry) = (r[0].abs(), r[1].abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        out.push(to);
        return;
    }
    let (sin, cos) = turn.sin_cos();
    let (dx, dy) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
    let (x, y) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = (x * x) / (rx * rx) + (y * y) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let top = (rx * rx * ry * ry - rx * rx * y * y - ry * ry * x * x).max(0.0);
    let mut k = (top / (rx * rx * y * y + ry * ry * x * x)).sqrt();
    if large == sweep {
        k = -k;
    }
    let (cxr, cyr) = (k * rx * y / ry, -k * ry * x / rx);
    let c = [
        cos * cxr - sin * cyr + (from[0] + to[0]) / 2.0,
        sin * cxr + cos * cyr + (from[1] + to[1]) / 2.0,
    ];
    let angle = |ux: f32, uy: f32| uy.atan2(ux);
    let a0 = angle((x - cxr) / rx, (y - cyr) / ry);
    let a1 = angle((-x - cxr) / rx, (-y - cyr) / ry);
    let mut delta = a1 - a0;
    if sweep && delta < 0.0 {
        delta += TAU;
    } else if !sweep && delta > 0.0 {
        delta -= TAU;
    }
    arc_points(out, c, [rx, ry], turn, a0, delta);
    if let Some(last) = out.last_mut() {
        *last = to;
    }
}

type Segment = [Point; 2];

/// The line segments a stroke covers: the subpaths', cut into their dashes.
fn segments(subs: &[Sub], dash: &[f32], scale: f32) -> Vec<Segment> {
    let mut out = Vec::new();
    let period: f32 = dash.iter().sum();
    for sub in subs {
        let mut points = sub.points.clone();
        if sub.closed && points.len() > 1 {
            points.push(points[0]);
        }
        if points.len() == 1 {
            out.push([points[0], points[0]]);
        }
        let (mut left, mut index, mut on) = (dash.first().map_or(0.0, |d| d * scale), 0, true);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let length = (b[0] - a[0]).hypot(b[1] - a[1]);
            if period <= 0.0 {
                out.push([a, b]);
                continue;
            }
            let lerp = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let mut done = 0.0;
            while done < length {
                let step = left.min(length - done);
                if on {
                    out.push([lerp(done / length), lerp((done + step) / length)]);
                }
                done += step;
                left -= step;
                if left <= 1e-4 {
                    index = (index + 1) % dash.len();
                    left = dash[index] * scale;
                    on = !on;
                }
            }
        }
    }
    out
}

fn near(p: Point, [a, b]: Segment) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Whether `p` is inside the subpaths, filled by the nonzero rule.
fn inside(p: Point, subs: &[Sub]) -> bool {
    let mut winding = 0;
    for sub in subs {
        let n = sub.points.len();
        for i in 0..n {
            let (a, b) = (sub.points[i], sub.points[(i + 1) % n]);
            let side = (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1]);
            if a[1] <= p[1] && b[1] > p[1] && side > 0.0 {
                winding += 1;
            } else if a[1] > p[1] && b[1] <= p[1] && side < 0.0 {
                winding -= 1;
            }
        }
    }
    winding != 0
}

/// Samples a side of each pixel.
const SAMPLES: usize = 5;

fn rasterize(icon: &Icon, w: usize, h: usize) -> Vec<u8> {
    let [vw, vh] = icon.view;
    let scale = (w as f32 / vw).min(h as f32 / vh);
    let offset = [(w as f32 - vw * scale) / 2.0, (h as f32 - vh * scale) / 2.0];
    let (sin, cos) = f32::from(icon.degrees).to_radians().sin_cos();
    let place = |p: Point| -> Point {
        let (x, y) = (p[0] - vw / 2.0, p[1] - vh / 2.0);
        let (x, y) = (x * cos - y * sin + vw / 2.0, x * sin + y * cos + vh / 2.0);
        [x * scale + offset[0], y * scale + offset[1]]
    };
    let mut clear = vec![1.0f32; w * h];
    for element in parse(icon.body, icon.width) {
        let subs: Vec<Sub> = element
            .subs
            .iter()
            .map(|s| Sub {
                points: s.points.iter().map(|&p| place(p)).collect(),
                closed: s.closed,
            })
            .collect();
        let half = element.stroke * scale / 2.0;
        let lines = if half > 0.0 {
            segments(&subs, &element.dash, scale)
        } else {
            Vec::new()
        };
        let mut close = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let center = [x as f32 + 0.5, y as f32 + 0.5];
                close.clear();
                close.extend(
                    lines
                        .iter()
                        .copied()
                        .filter(|&s| near(center, s) <= half + 0.75),
                );
                if close.is_empty() && !element.fill {
                    continue;
                }
                let mut hits = 0;
                for sy in 0..SAMPLES {
                    for sx in 0..SAMPLES {
                        let p = [
                            x as f32 + (sx as f32 + 0.5) / SAMPLES as f32,
                            y as f32 + (sy as f32 + 0.5) / SAMPLES as f32,
                        ];
                        if close.iter().any(|&s| near(p, s) <= half)
                            || element.fill && inside(p, &subs)
                        {
                            hits += 1;
                        }
                    }
                }
                let covered = hits as f32 / (SAMPLES * SAMPLES) as f32;
                clear[y * w + x] *= 1.0 - covered * element.opacity;
            }
        }
    }
    clear
        .into_iter()
        .map(|c| ((1.0 - c) * 255.0).round() as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_run_together_are_told_apart() {
        let subs = path("M10.5 3.5v-.3a.7.7 0 0 0-.7-.7H3.2");
        assert_eq!(subs.len(), 1);
        let last = *subs[0].points.last().expect("points");
        assert!((last[0] - 3.2).abs() < 1e-4 && (last[1] - 2.5).abs() < 1e-4, "{last:?}");
    }

    #[test]
    fn an_arc_ends_where_it_says_and_bulges_the_right_way() {
        // Sweep 1 from the left of a circle to its right goes over the top.
        let subs = path("M4 8a4 4 0 0 1 8 0");
        let points = &subs[0].points;
        assert_eq!(*points.last().expect("points"), [12.0, 8.0]);
        let top = points.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!((top - 4.0).abs() < 0.01, "{top}");
    }

    #[test]
    fn a_line_on_pixel_bounds_is_solid_and_as_wide_as_its_stroke() {
        const LINE: Icon = Icon {
            body: "<path d='M8 2v12'/>",
            view: [16.0, 16.0],
            width: 2.0,
            degrees: 0,
        };
        let mask = LINE.mask(16, 16);
        let row = &mask[8 * 16..9 * 16];
        assert_eq!(row[7], 255);
        assert_eq!(row[8], 255);
        assert_eq!(row[6], 0);
        assert_eq!(row[9], 0);
        // Twice the size, twice the width.
        let mask = LINE.mask(32, 32);
        let row = &mask[16 * 32..17 * 32];
        assert_eq!(row.iter().filter(|&&a| a == 255).count(), 4);
        // Turned a quarter, it lies flat.
        let mask = LINE.rotated(90).mask(16, 16);
        assert_eq!(mask[8 * 16 + 3], 255);
        assert_eq!(mask[3 * 16 + 8], 0);
    }

    #[test]
    fn dashes_leave_gaps_and_opacity_fades() {
        const DASH: Icon = Icon::stroked("<path d='M0 8h16' stroke-dasharray='4 4'/>");
        let mask = DASH.mask(16, 16);
        assert!(mask[8 * 16 + 2] > 0);
        assert_eq!(mask[8 * 16 + 6], 0);
        const FAINT: Icon = Icon::stroked(
            "<rect x='0' y='0' width='16' height='16' fill='currentColor' opacity='.25' stroke='none'/>",
        );
        assert_eq!(FAINT.mask(8, 8)[20], 64);
    }

    #[test]
    fn fine_thins_only_the_stroke() {
        let fill = |icon: Icon| icon.mask(64, 64).iter().map(|&a| u32::from(a)).sum::<u32>();
        let icon = Icon::stroked("<circle cx='8' cy='8' r='5'/>");
        assert!(fill(icon.fine()) < fill(icon));
        let flag = Icon::filled("<path d='M0 0h10L7 7l3 7H0z' fill='currentColor'/>", [10.0, 14.0]);
        assert_eq!(flag.fine(), flag);
    }

    #[test]
    fn quads_cover_exactly_the_mask() {
        let icon = Icon::stroked("<circle cx='8' cy='8' r='5.5'/><path d='M2 2 14 14'/>");
        let (w, h) = (24usize, 24usize);
        let mask = icon.mask(24, 24);
        let mut drawn = vec![0u8; w * h];
        for q in merge(&mask, w, h) {
            for y in q.y0..q.y1 {
                for x in q.x0..q.x1 {
                    let at = usize::from(y) * w + usize::from(x);
                    assert_eq!(drawn[at], 0, "quads overlap");
                    drawn[at] = q.alpha;
                }
            }
        }
        assert_eq!(drawn, mask);
    }
}
