//! Text on the chart: labels placed by their start, middle or end, price tags
//! and rotated text, with a layout cache of the canvas's own.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::epaint::TextShape;
use eframe::egui::mutex::Mutex;
use eframe::egui::{
    Color32, FontFamily, FontId, Galley, Id, Painter, Pos2, Rect, Vec2, pos2, vec2,
};

use super::{Canvas, on_color};

/// Where a label's `x` is: its start, middle or end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// Where text stands across a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// Where text stands down a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// Where a line `w` wide starts in `r`, `pad` in from its edges.
pub fn align_x(r: Rect, w: f32, align: HAlign, pad: f32) -> f32 {
    match align {
        HAlign::Left => r.min.x + pad,
        HAlign::Right => r.max.x - pad - w,
        HAlign::Center => r.min.x + (r.width() - w) / 2.0,
    }
}

/// Past this many texts the cache starts over: prices change all the time.
const CACHE_LIMIT: usize = 1024;

type Fonts = HashMap<(u32, FontFamily), HashMap<Box<str>, Arc<Galley>>>;

#[derive(Default)]
struct Cache {
    /// A galley egui keeps for as long as its own cache, and so the glyphs in
    /// the font atlas, stay as they were.
    sentinel: Option<Arc<Galley>>,
    fonts: Fonts,
    len: usize,
}

/// Laid-out labels, kept from frame to frame, so that drawing one costs a
/// lookup: egui's own cache takes a `String` and a layout job for each.
///
/// Laid out in [`Color32::PLACEHOLDER`], a text serves every colour. There is
/// one for each egui context; [`Canvas::new`] finds it.
#[derive(Clone, Default)]
pub struct TextCache(Arc<Mutex<Cache>>);

impl TextCache {
    /// The context's cache, emptied if the fonts' atlas has been rebuilt since
    /// it was filled.
    pub fn of(painter: &Painter) -> Self {
        let cache = painter.ctx().data_mut(|d| {
            d.get_temp_mut_or_default::<TextCache>(Id::unique("canvas-text"))
                .clone()
        });
        // egui drops its galleys when the atlas, the fonts or the scale
        // change, so the sentinel then comes back as a new one.
        let sentinel = painter.layout_no_wrap(
            "0".to_owned(),
            FontId::proportional(10.0),
            Color32::PLACEHOLDER,
        );
        {
            let mut c = cache.0.lock();
            if c.sentinel
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &sentinel))
            {
                c.fonts.clear();
                c.len = 0;
                c.sentinel = Some(sentinel);
            }
        }
        cache
    }

    fn galley(&self, painter: &Painter, text: &str, font: &FontId) -> Arc<Galley> {
        let key = (font.size.to_bits(), font.family.clone());
        if let Some(g) = self.0.lock().fonts.get(&key).and_then(|m| m.get(text)) {
            return g.clone();
        }
        let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
        let mut c = self.0.lock();
        if c.len >= CACHE_LIMIT {
            c.fonts.clear();
            c.len = 0;
        }
        c.len += 1;
        c.fonts
            .entry(key)
            .or_default()
            .insert(text.into(), galley.clone());
        galley
    }

    /// How many texts are kept.
    pub fn len(&self) -> usize {
        self.0.lock().len
    }
}

impl Canvas {
    /// `text` laid out in `font`, without a colour of its own.
    pub fn galley(&mut self, text: &str, font: &FontId) -> Arc<Galley> {
        self.text.galley(&self.painter, text, font)
    }

    /// How much room `text` takes.
    pub fn text_size(&mut self, text: &str, font: &FontId) -> Vec2 {
        self.galley(text, font).size()
    }

    /// Writes `text` with its top left corner at `pos`.
    pub fn text_at(&mut self, pos: Pos2, text: &str, font: &FontId, color: Color32) -> Vec2 {
        let galley = self.galley(text, font);
        let size = galley.size();
        if !text.is_empty() && self.shows(Rect::from_min_size(pos, size)) {
            self.add(TextShape::new(pos, galley, color));
        }
        size
    }

    /// Writes `text` with its middle at `y` and `x` at its start, centre or
    /// end. Returns its width.
    pub fn label(
        &mut self,
        x: f32,
        y: f32,
        text: &str,
        font: &FontId,
        color: Color32,
        align: Align,
    ) -> f32 {
        let size = self.text_size(text, font);
        let x = match align {
            Align::Start => x,
            Align::Center => x - size.x / 2.0,
            Align::End => x - size.x,
        };
        self.text_at(pos2(x, y - size.y / 2.0), text, font, color);
        size.x
    }

    /// Writes `text` turned by `angle` radians clockwise about `pivot`, its top
    /// left corner at `offset` from the pivot in the turned frame: text along a
    /// drawn line. Returns its size.
    pub fn text_rotated(
        &mut self,
        pivot: Pos2,
        offset: Vec2,
        angle: f32,
        text: &str,
        font: &FontId,
        color: Color32,
    ) -> Vec2 {
        let galley = self.galley(text, font);
        let size = galley.size();
        if !text.is_empty() && angle.is_finite() {
            let pos = pivot + turn(offset, angle);
            self.add(TextShape::new(pos, galley, color).with_angle(angle));
        }
        size
    }

    /// Fills `r` turned by `angle` about `pivot`, `r` given in the turned frame
    /// relative to the pivot: what lies behind rotated text.
    pub fn fill_rotated(&mut self, pivot: Pos2, r: Rect, angle: f32, color: Color32) {
        let q = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
        .map(|p| pivot + turn(p.to_vec2(), angle));
        self.convex(&q, color);
    }

    /// A tag: `r` filled, rounded by 2, with `text` 8 in from its left at the
    /// height `y`, in a colour that reads on the fill.
    pub fn tag(&mut self, r: Rect, y: f32, text: &str, font: &FontId, fill: Color32) {
        self.fill_rounded(r, fill, 2.0);
        self.label(r.min.x + 8.0, y, text, font, on_color(fill), Align::Start);
    }

    /// Writes `text`, which may run to several lines, in `r`: each line aligned
    /// across on its own, the block down as `valign` has it, `pad` in from the
    /// edges.
    pub fn text_in(
        &mut self,
        r: Rect,
        text: &str,
        font: &FontId,
        color: Color32,
        halign: HAlign,
        valign: VAlign,
        pad: Vec2,
    ) {
        if text.is_empty() {
            return;
        }
        let total = self.lines_size(text, font).y;
        let mut y = match valign {
            VAlign::Top => r.min.y + pad.y,
            VAlign::Bottom => r.max.y - pad.y - total,
            VAlign::Middle => r.min.y + (r.height() - total) / 2.0,
        };
        for line in text.split('\n') {
            let size = self.text_size(line, font);
            self.text_at(
                pos2(align_x(r, size.x, halign, pad.x), y),
                line,
                font,
                color,
            );
            y += size.y;
        }
    }

    /// The widest line of `text` and the height of all of them.
    pub fn lines_size(&mut self, text: &str, font: &FontId) -> Vec2 {
        text.split('\n').fold(Vec2::ZERO, |all, line| {
            let size = self.text_size(line, font);
            vec2(all.x.max(size.x), all.y + size.y)
        })
    }

    /// Labels a wick's tip with `text`, on the right of it or, where that would
    /// run off the plot, on the left, a short arrow pointing back at the tip. A
    /// label that would lie on the legend, `avoid`, goes to the other side or,
    /// there too, down below it. Off the plot, as on a scale held by hand, it
    /// is left out.
    #[allow(clippy::too_many_arguments)]
    pub fn extreme_mark(
        &mut self,
        plot: Rect,
        tip: Pos2,
        text: &str,
        font: &FontId,
        color: Color32,
        line: Color32,
        avoid: Rect,
    ) {
        if tip.y < plot.min.y || tip.y > plot.max.y {
            return;
        }
        // From the tip to the arrow, the arrow, the arrow to the text.
        const GAP: f32 = 3.0;
        const LEAD: f32 = 14.0;
        const PAD: f32 = 4.0;
        let size = self.text_size(text, font);
        let (w, h) = (size.x, size.y);
        let reach = GAP + LEAD + PAD + w;
        let fits = |dir: f32| {
            if dir > 0.0 {
                tip.x + reach <= plot.max.x - 2.0
            } else {
                tip.x - reach >= plot.min.x + 2.0
            }
        };
        let mut dir = if !fits(1.0) && fits(-1.0) { -1.0 } else { 1.0 };
        // A tip by the edge keeps its text whole.
        let mut ty = tip.y.max(plot.min.y + h / 2.0 + 1.0).min(plot.max.y - h / 2.0 - 1.0);
        let start = |dir: f32| {
            let x1 = tip.x + dir * (GAP + LEAD);
            if dir > 0.0 {
                (x1 + PAD).min(plot.max.x - 2.0 - w)
            } else {
                x1 - PAD - w
            }
        };
        let covers = |dir: f32, ty: f32| {
            let r = Rect::from_min_size(pos2(start(dir), ty - h / 2.0), vec2(w, h));
            r.min.x < avoid.max.x
                && avoid.min.x < r.max.x
                && r.min.y < avoid.max.y
                && avoid.min.y < r.max.y
        };
        if covers(dir, ty) {
            let below = avoid.max.y + h / 2.0 + 2.0;
            if fits(-dir) && !covers(-dir, ty) {
                dir = -dir;
            } else if below <= plot.max.y - h / 2.0 - 1.0 {
                ty = below;
            }
        }
        let (x0, x1) = (tip.x + dir * GAP, tip.x + dir * (GAP + LEAD));
        self.triangle(
            pos2(x0, tip.y),
            pos2(x0 + dir * 6.0, tip.y - 3.5),
            pos2(x0 + dir * 6.0, tip.y + 3.5),
            line,
        );
        let px = self.px();
        self.line(pos2(x0 + dir * 5.0, tip.y), pos2(x1, ty), px, line);
        self.text_at(pos2(start(dir), ty - h / 2.0), text, font, color);
    }
}

fn turn(v: Vec2, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    vec2(cos * v.x - sin * v.y, sin * v.x + cos * v.y)
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Shape};

    use super::super::testing::*;
    use super::*;

    fn font() -> FontId {
        FontId::proportional(12.0)
    }

    fn texts(shapes: &[eframe::egui::epaint::ClippedShape]) -> Vec<TextShape> {
        shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_label_is_placed_by_its_start_middle_or_end() {
        let mut width = 0.0;
        let shapes = shapes_of(1.0, |cv| {
            for align in [Align::Start, Align::Center, Align::End] {
                width = cv.label(200.0, 100.0, "80076.68", &font(), Color32::WHITE, align);
            }
        });
        let t = texts(&shapes);
        assert!(width > 20.0);
        assert_eq!(t[0].pos.x, 200.0);
        assert!((t[1].pos.x - (200.0 - width / 2.0)).abs() < 1e-3);
        assert!((t[2].pos.x - (200.0 - width)).abs() < 1e-3);
        let h = t[0].galley.size().y;
        assert!((t[0].pos.y + h / 2.0 - 100.0).abs() < 1e-3);
        assert_eq!(t[0].fallback_color, Color32::WHITE);
    }

    #[test]
    fn a_label_is_laid_out_once_across_frames_and_colours() {
        let ctx = Context::default();
        let mut seen: Vec<Arc<Galley>> = Vec::new();
        let mut kept = 0;
        for color in [Color32::WHITE, Color32::BLACK] {
            frame(&ctx, 1.0, &mut |cv| {
                seen.push(cv.galley("1.5K", &font()));
                cv.label(0.0, 10.0, "1.5K", &font(), color, Align::Start);
                kept = cv.text.len();
            });
        }
        assert!(Arc::ptr_eq(&seen[0], &seen[1]));
        assert_eq!(kept, 1);
        // Another scale lays it out again.
        frame(&ctx, 2.0, &mut |cv| seen.push(cv.galley("1.5K", &font())));
        frame(&ctx, 2.0, &mut |cv| seen.push(cv.galley("1.5K", &font())));
        assert!(!Arc::ptr_eq(&seen[1], seen.last().unwrap()));
    }

    #[test]
    fn the_cache_does_not_grow_without_end() {
        with_canvas(1.0, |cv| {
            for i in 0..CACHE_LIMIT + 10 {
                cv.galley(&i.to_string(), &font());
            }
            assert_eq!(cv.text.len(), 10);
        });
    }

    #[test]
    fn text_keeps_its_place_among_the_shapes() {
        let shapes = shapes_of(1.0, |cv| {
            cv.fill(Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0)), Color32::RED);
            cv.label(0.0, 5.0, "a", &font(), Color32::WHITE, Align::Start);
            cv.fill(Rect::from_min_size(Pos2::ZERO, vec2(5.0, 5.0)), Color32::RED);
        });
        let kinds: Vec<bool> = shapes
            .iter()
            .map(|s| matches!(s.shape, Shape::Mesh(_)))
            .collect();
        assert_eq!(kinds, [true, false, true]);
    }

    #[test]
    fn rotated_text_turns_about_its_pivot() {
        let angle = std::f32::consts::FRAC_PI_2;
        let shapes = shapes_of(1.0, |cv| {
            cv.text_rotated(
                pos2(100.0, 100.0),
                vec2(10.0, -4.0),
                angle,
                "abc",
                &font(),
                Color32::WHITE,
            );
        });
        let t = &texts(&shapes)[0];
        assert!((t.pos - pos2(104.0, 110.0)).length() < 1e-3, "{:?}", t.pos);
        assert_eq!(t.angle, angle);
    }

    #[test]
    fn lines_in_a_box_are_aligned_each_on_its_own() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 100.0));
        let shapes = shapes_of(1.0, |cv| {
            cv.text_in(
                r,
                "wide line here\nx",
                &font(),
                Color32::WHITE,
                HAlign::Right,
                VAlign::Bottom,
                vec2(4.0, 4.0),
            );
        });
        let t = texts(&shapes);
        assert_eq!(t.len(), 2);
        for line in &t {
            assert!((line.pos.x + line.galley.size().x - 296.0).abs() < 1.0);
        }
        assert!((t[1].pos.y + t[1].galley.size().y - 96.0).abs() < 1.0);
    }

    #[test]
    fn a_wicks_label_keeps_to_the_plot_and_clear_of_the_legend() {
        let plot = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
        let none = Rect::NOTHING;
        let legend = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 60.0));
        for (tip, avoid, left, below) in [
            (pos2(100.0, 100.0), none, false, false),
            (pos2(390.0, 100.0), none, true, false),
            (pos2(20.0, 30.0), legend, false, true),
            (pos2(190.0, 30.0), legend, false, false),
        ] {
            let shapes = shapes_of(1.0, |cv| {
                cv.extreme_mark(plot, tip, "84101.96", &font(), Color32::WHITE, Color32::GRAY, avoid);
            });
            let t = &texts(&shapes)[0];
            assert_eq!(t.pos.x < tip.x, left, "{tip:?}");
            assert_eq!(t.pos.y > avoid.max.y && avoid.is_positive(), below, "{tip:?}");
            assert!(t.pos.x >= 0.0 && t.pos.x + t.galley.size().x <= 400.0);
        }
        let shapes = shapes_of(1.0, |cv| {
            let tip = pos2(100.0, 500.0);
            cv.extreme_mark(plot, tip, "1", &font(), Color32::WHITE, Color32::GRAY, none);
        });
        assert!(texts(&shapes).is_empty());
    }
}
