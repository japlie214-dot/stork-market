//! A value dragged along a track.

use egui::{
    Key, Painter, Rect, Response, Sense, Stroke, Ui, Widget, WidgetInfo, accesskit, pos2, vec2,
};

use super::{keep_arrows, take_key};
use crate::kit::theme;

const KNOB: f32 = 7.0;

/// `ui.add(Slider::new(&mut opacity, 0.0..=100.0, "不透明度").step(1.0))`.
/// Drag or click; ← → ↑ ↓ step, Page Up and Down ten steps, Home and End go
/// to the ends.
#[must_use = "add it to a Ui"]
pub struct Slider<'a> {
    value: &'a mut f64,
    min: f64,
    max: f64,
    step: f64,
    name: String,
    width: Option<f32>,
    track: Option<Box<dyn FnOnce(&Painter, Rect) + 'a>>,
}

impl<'a> Slider<'a> {
    pub fn new(
        value: &'a mut f64,
        range: std::ops::RangeInclusive<f64>,
        name: impl Into<String>,
    ) -> Slider<'a> {
        let (min, max) = range.into_inner();
        Slider {
            value,
            min,
            max,
            step: 0.0,
            name: name.into(),
            width: None,
            track: None,
        }
    }

    /// Values go in steps from the low end; unset, any value, keys moving a
    /// hundredth of the range.
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Draws the track itself, as the opacity slider's checks and fade.
    pub fn track(mut self, paint: impl FnOnce(&Painter, Rect) + 'a) -> Self {
        self.track = Some(Box::new(paint));
        self
    }
}

/// `v` on the steps from `min`, within the range.
fn snapped(v: f64, min: f64, max: f64, step: f64) -> f64 {
    let v = if step > 0.0 {
        let on = min + ((v - min) / step).round() * step;
        (on * 1e10).round() / 1e10
    } else {
        v
    };
    v.clamp(min, max)
}

impl Widget for Slider<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let width = self.width.unwrap_or_else(|| ui.available_width().min(200.0));
        let (rect, mut response) =
            ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
        let (min, max, step) = (self.min, self.max, self.step);
        let span = (max - min).max(f64::MIN_POSITIVE);
        let left = rect.left() + KNOB;
        let right = rect.right() - KNOB;
        let mut value = *self.value;
        if let Some(at) = response.interact_pointer_pos()
            && (response.is_pointer_button_down_on() || response.clicked() || response.dragged())
        {
            let t = f64::from(((at.x - left) / (right - left)).clamp(0.0, 1.0));
            value = snapped(min + t * span, min, max, step);
            response.request_focus();
        }
        keep_arrows(ui, &response, true, true);
        let small = if step > 0.0 { step } else { span / 100.0 };
        if response.has_focus() {
            for (key, by) in [
                (Key::ArrowLeft, -small),
                (Key::ArrowDown, -small),
                (Key::ArrowRight, small),
                (Key::ArrowUp, small),
                (Key::PageDown, -10.0 * small),
                (Key::PageUp, 10.0 * small),
                (Key::Home, -span),
                (Key::End, span),
            ] {
                if take_key(ui, key) {
                    value = snapped(value + by, min, max, step);
                }
            }
        }
        ui.input(|i| {
            let id = response.id;
            let up = i.num_accesskit_action_requests(id, accesskit::Action::Increment);
            let down = i.num_accesskit_action_requests(id, accesskit::Action::Decrement);
            if up + down > 0 {
                value = snapped(value + (up as f64 - down as f64) * small, min, max, step);
            }
            for request in i.accesskit_action_requests(id, accesskit::Action::SetValue) {
                if let Some(accesskit::ActionData::NumericValue(v)) = request.data {
                    value = snapped(v, min, max, step);
                }
            }
        });
        if value != *self.value {
            *self.value = value;
            response.mark_changed();
            ui.ctx().request_repaint();
        }
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::slider(enabled, value, &self.name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_min_numeric_value(min);
            node.set_max_numeric_value(max);
            node.add_action(accesskit::Action::SetValue);
            node.add_action(accesskit::Action::Increment);
            node.add_action(accesskit::Action::Decrement);
        });
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let y = rect.center().y;
            let x = left + (right - left) * ((value - min) / span).clamp(0.0, 1.0) as f32;
            match self.track {
                Some(paint) => paint(
                    painter,
                    Rect::from_min_max(pos2(rect.left(), y - 5.0), pos2(rect.right(), y + 5.0)),
                ),
                None => {
                    let rail = Rect::from_min_max(pos2(left, y - 2.0), pos2(right, y + 2.0));
                    painter.rect_filled(rail, 2.0, k.chip.to32());
                    let filled = Rect::from_min_max(rail.min, pos2(x, rail.max.y));
                    painter.rect_filled(filled, 2.0, k.accent.to32());
                }
            }
            let ring = if response.has_focus() || response.dragged() {
                painter.circle_filled(pos2(x, y), KNOB + 4.0, k.accent.alpha(0.25).to32());
                k.accent
            } else if response.hovered() && enabled {
                k.accent_hover()
            } else {
                k.accent
            };
            painter.circle(
                pos2(x, y),
                KNOB - 1.0,
                k.surface().to32(),
                Stroke::new(2.0, ring.to32()),
            );
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_land_on_steps_inside_the_range() {
        assert_eq!(snapped(41.3, 0.0, 100.0, 5.0), 40.0);
        assert_eq!(snapped(0.30000000000000004, 0.0, 1.0, 0.1), 0.3);
        assert_eq!(snapped(140.0, 0.0, 100.0, 1.0), 100.0);
        assert_eq!(snapped(2.5, 1.0, 10.0, 0.0), 2.5);
    }
}
