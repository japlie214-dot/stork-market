//! A checkbox with its words, which may wrap onto more lines.

use egui::{
    Align2, Color32, CornerRadius, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    Widget, WidgetInfo, pos2, vec2,
};

use super::{focus_ring, hand};
use crate::kit::theme::{self, TEXT};
use crate::kit::{icons, text};

const BOX: f32 = 16.0;
const GAP: f32 = 8.0;

/// `ui.add(Checkbox::new(&mut on, "开盘价线"))`. A click or Space toggles it.
#[must_use = "add it to a Ui"]
pub struct Checkbox<'a> {
    on: &'a mut bool,
    label: String,
    name: Option<String>,
    width: Option<f32>,
}

impl<'a> Checkbox<'a> {
    pub fn new(on: &'a mut bool, label: impl Into<String>) -> Checkbox<'a> {
        Checkbox {
            on,
            label: label.into(),
            name: None,
            width: None,
        }
    }

    /// The accessible name, when the words beside it do not say it all.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Wraps the words at this width.
    pub fn wrap(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

impl Widget for Checkbox<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let limit = self
            .width
            .unwrap_or_else(|| ui.available_width())
            .max(BOX + GAP + 40.0);
        let galley = (!self.label.is_empty()).then(|| {
            text::layout_clipped(
                ui.painter(),
                &self.label,
                TEXT,
                400,
                k.text,
                limit - BOX - GAP,
                4,
            )
        });
        let text_size = galley.as_ref().map_or(Vec2::ZERO, |g| g.size());
        let size = vec2(
            BOX + if galley.is_some() {
                GAP + text_size.x
            } else {
                0.0
            },
            text_size.y.max(22.0),
        );
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        let enabled = ui.is_enabled();
        let on = *self.on;
        let name = self.name.as_deref().unwrap_or(&self.label);
        response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, name));
        let response = hand(response);
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let square =
                Rect::from_center_size(pos2(rect.left() + BOX / 2.0, rect.center().y), Vec2::splat(BOX));
            let over = response.hovered() && enabled;
            let (fill, border) = if on {
                let fill = if over { k.accent_hover() } else { k.accent };
                (fill.to32(), fill.to32())
            } else {
                let border = if over { k.accent } else { k.muted };
                (Color32::TRANSPARENT, border.to32())
            };
            painter.rect(
                square,
                CornerRadius::same(4),
                fill,
                Stroke::new(1.5, border),
                StrokeKind::Inside,
            );
            if on {
                icons::CHECK.paint(painter, square.shrink(1.0), Color32::WHITE);
            }
            if let Some(galley) = galley {
                text::galley(
                    painter,
                    pos2(square.right() + GAP, rect.center().y),
                    Align2::LEFT_CENTER,
                    galley,
                    k.text,
                );
            }
            if response.has_focus() {
                focus_ring(painter, square.expand(3.0), 6.0, &k);
            }
        }
        response
    }
}
