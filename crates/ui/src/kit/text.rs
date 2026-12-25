//! Text in the kit's weights.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, RichText, TextFormat, pos2};

use super::fonts;

/// The font of `size` and `weight` (400, 500, 600 or 700).
pub fn font(size: f32, weight: u16) -> FontId {
    FontId::new(size, fonts::family(weight))
}

/// Text for egui's own labels.
pub fn rich(text: impl Into<String>, size: f32, weight: u16, color: impl Into<Color32>) -> RichText {
    RichText::new(text).font(font(size, weight)).color(color.into())
}

/// One line of text, not wrapped. egui caches the layout.
pub fn layout(
    painter: &Painter,
    text: impl Into<String>,
    size: f32,
    weight: u16,
    color: impl Into<Color32>,
) -> Arc<Galley> {
    painter.layout_no_wrap(text.into(), font(size, weight), color.into())
}

/// Text in at most `rows` rows of `width`, cut off with an ellipsis.
pub fn layout_clipped(
    painter: &Painter,
    text: &str,
    size: f32,
    weight: u16,
    color: impl Into<Color32>,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat::simple(font(size, weight), color.into()),
    );
    job.wrap = TextWrapping {
        max_width: width.max(0.0),
        max_rows: rows,
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Draws `galley` with `anchor` of it at `pos`, on whole device pixels so it
/// stays sharp, and returns where it went.
pub fn galley(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    galley: Arc<Galley>,
    color: impl Into<Color32>,
) -> Rect {
    let rect = anchor.anchor_size(pos, galley.size());
    let ppp = painter.pixels_per_point();
    let at = pos2(
        (rect.min.x * ppp).round() / ppp,
        (rect.min.y * ppp).round() / ppp,
    );
    painter.galley(at, galley, color.into());
    Rect::from_min_size(at, rect.size())
}

/// Draws one line of text with `anchor` of it at `pos`.
pub fn paint(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    text: impl Into<String>,
    size: f32,
    weight: u16,
    color: impl Into<Color32>,
) -> Rect {
    let color = color.into();
    let laid = layout(painter, text, size, weight, color);
    galley(painter, pos, anchor, laid, color)
}

/// Draws one line from the left of `rect`, middled, cut off with an ellipsis
/// if it does not fit.
pub fn paint_in(
    painter: &Painter,
    rect: Rect,
    text: &str,
    size: f32,
    weight: u16,
    color: impl Into<Color32>,
) -> Rect {
    let color = color.into();
    let laid = layout_clipped(painter, text, size, weight, color, rect.width(), 1);
    galley(painter, rect.left_center(), Align2::LEFT_CENTER, laid, color)
}

/// How wide one line of text is.
pub fn width(painter: &Painter, text: &str, size: f32, weight: u16) -> f32 {
    layout(painter, text, size, weight, Color32::WHITE).size().x
}
