//! Small shapes: Pine's plot shapes and label bubbles, arrow heads, trade
//! marks and the pointer's dot.

use eframe::egui::{Color32, FontId, Pos2, Rect, Vec2, pos2, vec2};

use super::{Align, Canvas};

/// The sizes of a shape by Pine's size: auto, tiny … huge.
pub const SHAPE_SIZES: [f32; 6] = [9.0, 6.0, 9.0, 13.0, 18.0, 26.0];

/// A shape marking a bar, as Pine's `plotshape` and `plotchar` have them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    TriangleUp,
    TriangleDown,
    ArrowUp,
    ArrowDown,
    Circle,
    Square,
    Diamond,
    Cross,
    XCross,
    /// Drawn as a triangle pointing up.
    Flag,
    /// A box with its text, a tip above it or below it.
    LabelUp,
    LabelDown,
    Char(char),
}

/// The form of a label a script left at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bubble {
    /// Above the point, pointing down at it.
    Down,
    /// Below the point, pointing up at it.
    Up,
    /// Right of the point, pointing left at it.
    Left,
    /// Left of the point, pointing right at it.
    Right,
    /// The box on the point.
    Center,
    /// The text alone, centred on the point.
    Text,
    /// A shape at the point, the text above it.
    Marker(Marker),
}

impl Canvas {
    /// Draws `marker` `size` across about `at`. `text`, in `font` and
    /// `text_color`, is written only by the label shapes; a character shape
    /// takes `font`'s family.
    #[allow(clippy::too_many_arguments)]
    pub fn marker(
        &mut self,
        marker: Marker,
        at: Pos2,
        size: f32,
        color: Color32,
        text: &str,
        font: &FontId,
        text_color: Color32,
    ) {
        let (x, y, h) = (at.x, at.y, size / 2.0);
        match marker {
            Marker::TriangleUp | Marker::Flag => {
                self.triangle(pos2(x, y - h), pos2(x + h, y + h), pos2(x - h, y + h), color);
            }
            Marker::TriangleDown => {
                self.triangle(pos2(x - h, y - h), pos2(x + h, y - h), pos2(x, y + h), color);
            }
            Marker::ArrowUp => {
                self.triangle(
                    pos2(x, y - h),
                    pos2(x + h * 0.8, y),
                    pos2(x - h * 0.8, y),
                    color,
                );
                self.line(pos2(x, y), pos2(x, y + h), (h * 0.45).max(1.5), color);
            }
            Marker::ArrowDown => {
                self.triangle(
                    pos2(x, y + h),
                    pos2(x + h * 0.8, y),
                    pos2(x - h * 0.8, y),
                    color,
                );
                self.line(pos2(x, y - h), pos2(x, y), (h * 0.45).max(1.5), color);
            }
            Marker::Circle => self.circle(at, h, color),
            Marker::Square => {
                self.fill_rounded(Rect::from_center_size(at, Vec2::splat(size)), color, 1.0);
            }
            Marker::Diamond => self.convex(
                &[pos2(x, y - h), pos2(x + h, y), pos2(x, y + h), pos2(x - h, y)],
                color,
            ),
            Marker::Cross => {
                let w = (size / 6.0).max(1.5);
                self.line(pos2(x - h, y), pos2(x + h, y), w, color);
                self.line(pos2(x, y - h), pos2(x, y + h), w, color);
            }
            Marker::XCross => {
                let w = (size / 6.0).max(1.5);
                self.line(pos2(x - h, y - h), pos2(x + h, y + h), w, color);
                self.line(pos2(x - h, y + h), pos2(x + h, y - h), w, color);
            }
            Marker::LabelUp | Marker::LabelDown => {
                let t = self.text_size(text, font);
                let (bw, bh) = ((t.x + 10.0).max(size), t.y + 6.0);
                let top = y - bh / 2.0;
                self.fill_rounded(
                    Rect::from_min_size(pos2(x - bw / 2.0, top), vec2(bw, bh)),
                    color,
                    3.0,
                );
                if marker == Marker::LabelUp {
                    self.triangle(
                        pos2(x, top - 4.0),
                        pos2(x + 4.0, top),
                        pos2(x - 4.0, top),
                        color,
                    );
                } else {
                    let base = top + bh;
                    self.triangle(
                        pos2(x, base + 4.0),
                        pos2(x + 4.0, base),
                        pos2(x - 4.0, base),
                        color,
                    );
                }
                if !text.is_empty() {
                    self.label(x, y, text, font, text_color, Align::Center);
                }
            }
            Marker::Char(c) => {
                let font = FontId::new(size + 3.0, font.family.clone());
                let mut buf = [0; 4];
                self.label(x, y, c.encode_utf8(&mut buf), &font, color, Align::Center);
            }
        }
    }

    /// Draws a script's label at `at`, unless all of it is to a side of
    /// `pane`. `font` has the label's size; `marker_size` is its
    /// [`SHAPE_SIZES`] entry.
    #[allow(clippy::too_many_arguments)]
    pub fn bubble(
        &mut self,
        pane: Rect,
        at: Pos2,
        bubble: Bubble,
        text: &str,
        font: &FontId,
        fill: Option<Color32>,
        text_color: Color32,
        marker_size: f32,
    ) {
        const TIP: f32 = 5.0;
        let fs = font.size;
        let t = self.text_size(text, font);
        let (bw, bh) = (t.x + fs, t.y + fs * 0.6);
        // By the label's font, as TradingView: 22 at size.tiny.
        let size = if bubble == Bubble::Marker(Marker::Circle) {
            2.0 * fs + 4.0
        } else {
            marker_size
        };
        // A label reaches at most its box, its tip and its shape from its point.
        let reach = bw + TIP + size;
        let (x, y) = (at.x, at.y);
        if x + reach < pane.min.x || x - reach > pane.max.x {
            return;
        }
        // The tip's two other corners, and the box's middle.
        let (tip, middle) = match bubble {
            Bubble::Down => (
                Some([vec2(TIP, -TIP), vec2(-TIP, -TIP)]),
                pos2(x, y - TIP - bh / 2.0),
            ),
            Bubble::Up => (
                Some([vec2(TIP, TIP), vec2(-TIP, TIP)]),
                pos2(x, y + TIP + bh / 2.0),
            ),
            Bubble::Left => (
                Some([vec2(TIP, -TIP), vec2(TIP, TIP)]),
                pos2(x + TIP + bw / 2.0, y),
            ),
            Bubble::Right => (
                Some([vec2(-TIP, -TIP), vec2(-TIP, TIP)]),
                pos2(x - TIP - bw / 2.0, y),
            ),
            Bubble::Center => (None, at),
            Bubble::Text => {
                if !text.is_empty() {
                    self.label(x, y, text, font, text_color, Align::Center);
                }
                return;
            }
            Bubble::Marker(m) => {
                if let Some(fill) = fill {
                    self.marker(m, at, size, fill, "", font, text_color);
                }
                if !text.is_empty() {
                    let above = y - size / 2.0 - t.y / 2.0 - 2.0;
                    self.label(x, above, text, font, text_color, Align::Center);
                }
                return;
            }
        };
        if let Some(fill) = fill {
            if let Some([a, b]) = tip {
                self.triangle(at, at + a, at + b, fill);
            }
            self.fill_rounded(Rect::from_center_size(middle, vec2(bw, bh)), fill, 3.0);
        }
        if !text.is_empty() {
            self.label(middle.x, middle.y, text, font, text_color, Align::Center);
        }
    }

    /// An arrow's head at `to`, pointing on from `from`, for a line `w` wide.
    pub fn arrow_head(&mut self, from: Pos2, to: Pos2, w: f32, color: Color32) {
        let d = to - from;
        let n = d.length();
        if !(n > 0.0) {
            return;
        }
        let d = d / n;
        let size = 6.0 + 2.0 * w;
        let base = to - d * size;
        let side = vec2(-d.y, d.x) * (size / 2.0);
        self.triangle(to, base + side, base - side, color);
    }

    /// A trade's execution mark with its tip at `at`: pointing up (below a
    /// candle's low) or down (above its high), ringed in `halo`.
    pub fn execution_triangle(&mut self, at: Pos2, up: bool, fill: Color32, halo: Color32) {
        const HALF: f32 = 5.5;
        const H: f32 = 8.5;
        let dir = if up { 1.0 } else { -1.0 };
        let (x, y) = (at.x, at.y);
        self.triangle(
            pos2(x, y - dir * 1.2),
            pos2(x - HALF - 1.2, y + dir * (H + 1.0)),
            pos2(x + HALF + 1.2, y + dir * (H + 1.0)),
            halo,
        );
        self.triangle(
            at,
            pos2(x - HALF, y + dir * H),
            pos2(x + HALF, y + dir * H),
            fill,
        );
    }

    /// The diamond where a trade closed, ringed in `halo`.
    pub fn trade_diamond(&mut self, at: Pos2, color: Color32, halo: Color32) {
        for (r, c) in [(4.5, halo), (3.5, color)] {
            self.convex(
                &[
                    at + vec2(0.0, -r),
                    at + vec2(r, 0.0),
                    at + vec2(0.0, r),
                    at + vec2(-r, 0.0),
                ],
                c,
            );
        }
    }

    /// The pointer where it hides over the chart: a small dot in `color`,
    /// ringed in the background to show on lines and candles.
    pub fn pointer_dot(&mut self, at: Pos2, background: Color32, color: Color32) {
        self.circle(at, 4.0, background);
        self.circle(at, 2.75, color);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Shape;

    use super::super::testing::*;
    use super::*;

    const C: Color32 = Color32::from_rgb(41, 98, 255);

    fn font() -> FontId {
        FontId::proportional(11.0)
    }

    #[test]
    fn every_marker_stays_about_its_point() {
        let all = [
            Marker::TriangleUp,
            Marker::TriangleDown,
            Marker::ArrowUp,
            Marker::ArrowDown,
            Marker::Circle,
            Marker::Diamond,
            Marker::Cross,
            Marker::XCross,
            Marker::Flag,
        ];
        for m in all {
            with_canvas(1.0, |cv| {
                cv.marker(m, pos2(50.0, 50.0), 18.0, C, "", &font(), C);
                let b = cv.pending().calc_bounds();
                assert!(b.center().distance(pos2(50.0, 50.0)) < 2.0, "{m:?} {b:?}");
                assert!(b.width() >= 14.0 && b.width() <= 22.0, "{m:?} {b:?}");
            });
        }
    }

    #[test]
    fn triangles_point_the_way_they_are_named() {
        for (m, tip_y) in [(Marker::TriangleUp, 41), (Marker::TriangleDown, 58)] {
            with_canvas(1.0, |cv| {
                cv.marker(m, pos2(50.0, 50.0), 18.0, C, "", &font(), C);
                let img = raster(cv.pending(), 1.0, 100, 100);
                let base_y = 99 - tip_y;
                assert!(img.at(44, base_y).a() > 0, "{m:?}");
                assert_eq!(img.at(44, tip_y).a(), 0, "{m:?}");
            });
        }
    }

    #[test]
    fn a_label_bubble_points_at_its_point() {
        let pane = Rect::from_min_max(Pos2::ZERO, pos2(400.0, 300.0));
        let at = pos2(200.0, 150.0);
        for bubble in [
            Bubble::Down,
            Bubble::Up,
            Bubble::Left,
            Bubble::Right,
            Bubble::Center,
        ] {
            let shapes = shapes_of(1.0, |cv| {
                cv.bubble(pane, at, bubble, "Buy", &font(), Some(C), Color32::WHITE, 9.0);
            });
            let body = shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Rect(r) => Some(r.rect),
                    _ => None,
                })
                .unwrap();
            let c = body.center();
            match bubble {
                Bubble::Down => assert!((body.max.y - (at.y - 5.0)).abs() < 1e-3),
                Bubble::Up => assert!((body.min.y - (at.y + 5.0)).abs() < 1e-3),
                Bubble::Left => assert!((body.min.x - (at.x + 5.0)).abs() < 1e-3),
                Bubble::Right => assert!((body.max.x - (at.x - 5.0)).abs() < 1e-3),
                _ => assert!(c.distance(at) < 1e-3),
            }
            assert!(shapes.iter().any(|s| matches!(s.shape, Shape::Text(_))));
        }
    }

    #[test]
    fn a_label_all_to_one_side_of_its_pane_is_left_out() {
        let pane = Rect::from_min_max(Pos2::ZERO, pos2(400.0, 300.0));
        let shapes = shapes_of(1.0, |cv| {
            cv.bubble(
                pane,
                pos2(900.0, 100.0),
                Bubble::Down,
                "Buy",
                &font(),
                Some(C),
                Color32::WHITE,
                9.0,
            );
        });
        assert!(shapes.is_empty());
    }

    #[test]
    fn a_circle_label_is_sized_by_its_font() {
        let pane = Rect::from_min_max(Pos2::ZERO, pos2(400.0, 300.0));
        with_canvas(1.0, |cv| {
            cv.bubble(
                pane,
                pos2(100.0, 100.0),
                Bubble::Marker(Marker::Circle),
                "",
                &FontId::proportional(9.0),
                Some(C),
                Color32::WHITE,
                6.0,
            );
            let b = cv.pending().calc_bounds();
            assert!((b.width() - 22.0).abs() < 1.5, "{b:?}");
        });
    }

    #[test]
    fn marks_and_heads() {
        with_canvas(1.0, |cv| {
            cv.arrow_head(pos2(0.0, 50.0), pos2(50.0, 50.0), 1.0, C);
            let solid = bounds_of(cv.pending(), |v| v.color == C);
            assert!((solid.max.x - 50.0).abs() < 1.5 && (solid.min.x - 42.0).abs() < 1.0);
        });
        with_canvas(1.0, |cv| {
            cv.execution_triangle(pos2(50.0, 50.0), true, C, Color32::WHITE);
            cv.trade_diamond(pos2(20.0, 20.0), C, Color32::WHITE);
            cv.pointer_dot(pos2(80.0, 80.0), Color32::WHITE, C);
            let img = raster(cv.pending(), 1.0, 100, 100);
            assert_eq!(img.at(50, 55), C);
            assert_eq!(img.at(20, 20), C);
            assert_eq!(img.at(80, 80), C);
            // the ring, its edge feathered: the background's white, not the dot's color
            let ring = img.at(80, 76);
            assert!(ring.r() == ring.b() && ring.a() > 128, "{ring:?}");
        });
    }
}
