//! Small marks: a count, a tag, a dot with a word.

use egui::{Align2, CornerRadius, Response, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::kit::color::{Color, on_color};
use crate::kit::text;
use crate::kit::theme;

/// How a badge is filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    /// The grey chip, as a section's count.
    Neutral,
    /// A solid color with text that reads on it.
    Solid(Color),
    /// The color's wash with text in the color.
    Soft(Color),
}

/// A rounded tag saying `label`, which is its accessible name.
pub fn badge(ui: &mut Ui, label: &str, tone: Tone) -> Response {
    let k = theme::palette(ui.ctx());
    let (fill, ink) = match tone {
        Tone::Neutral => (k.chip, k.muted),
        Tone::Solid(c) => (c, on_color(c)),
        Tone::Soft(c) => (c.alpha(0.14), c),
    };
    let galley = text::layout(ui.painter(), label, 11.0, 600, ink);
    let size = vec2((galley.size().x + 12.0).max(18.0), 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label));
    ui.painter()
        .rect_filled(rect, CornerRadius::same(9), fill.to32());
    text::galley(ui.painter(), rect.center(), Align2::CENTER_CENTER, galley, ink);
    response
}

/// A dot of `color` and a word beside it, as "实时" by the price.
pub fn status(ui: &mut Ui, label: &str, color: Color) -> Response {
    let k = theme::palette(ui.ctx());
    let galley = text::layout(ui.painter(), label, 12.0, 400, k.muted);
    let size = vec2(galley.size().x + 13.0, galley.size().y.max(16.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label));
    ui.painter()
        .circle_filled(pos2(rect.left() + 3.5, rect.center().y), 3.5, color.to32());
    text::galley(
        ui.painter(),
        pos2(rect.left() + 13.0, rect.center().y),
        Align2::LEFT_CENTER,
        galley,
        k.muted,
    );
    response
}
