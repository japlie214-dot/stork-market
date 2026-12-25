//! The strip between two panels that drags them larger and smaller.

use egui::{
    CursorIcon, Key, Rect, Response, Sense, Ui, Vec2, WidgetInfo, accesskit,
};

use super::{keep_arrows, take_key};
use crate::kit::theme;

/// `Splitter::columns(&mut watch_width, 280.0..=640.0, "自选宽度").after().show_at(ui, gap)`.
#[must_use = "show it"]
pub struct Splitter<'a> {
    size: &'a mut f32,
    range: std::ops::RangeInclusive<f32>,
    name: String,
    columns: bool,
    after: bool,
}

impl<'a> Splitter<'a> {
    /// Between a left and a right panel: it drags sideways.
    pub fn columns(
        size: &'a mut f32,
        range: std::ops::RangeInclusive<f32>,
        name: impl Into<String>,
    ) -> Splitter<'a> {
        Splitter {
            size,
            range,
            name: name.into(),
            columns: true,
            after: false,
        }
    }

    /// Between an upper and a lower panel: it drags up and down.
    pub fn rows(
        size: &'a mut f32,
        range: std::ops::RangeInclusive<f32>,
        name: impl Into<String>,
    ) -> Splitter<'a> {
        Splitter {
            columns: false,
            ..Splitter::columns(size, range, name)
        }
    }

    /// The panel sized is after the strip, right of it or below it, so
    /// dragging towards the start makes it larger.
    pub fn after(mut self) -> Self {
        self.after = true;
        self
    }

    /// Takes `rect` for the strip. The response is marked changed when the
    /// size is; `double_clicked()` is the caller's, to put it back.
    pub fn show_at(self, ui: &mut Ui, rect: Rect) -> Response {
        let k = theme::palette(ui.ctx());
        let id = ui.make_persistent_id(("splitter", &self.name));
        // A little wider to the pointer than to the eye.
        let grab = if self.columns {
            rect.expand2(Vec2::new(2.0, 0.0))
        } else {
            rect.expand2(Vec2::new(0.0, 2.0))
        };
        let mut response = ui.interact(grab, id, Sense::click_and_drag());
        let cursor = if self.columns {
            CursorIcon::ResizeHorizontal
        } else {
            CursorIcon::ResizeVertical
        };
        let (min, max) = (*self.range.start(), *self.range.end());
        let max = max.max(min);
        let start = id.with("start");
        let sign = if self.after { -1.0 } else { 1.0 };
        let before = *self.size;
        if response.drag_started()
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            ui.data_mut(|d| d.insert_temp(start, (before, at)));
        }
        if response.dragged()
            && let Some((size, from)) = ui.data(|d| d.get_temp::<(f32, egui::Pos2)>(start))
            && let Some(at) = response.interact_pointer_pos()
        {
            let by = if self.columns {
                at.x - from.x
            } else {
                at.y - from.y
            };
            *self.size = (size + sign * by).clamp(min, max);
        }
        keep_arrows(ui, &response, self.columns, !self.columns);
        if response.has_focus() {
            let (less, more) = if self.columns {
                (Key::ArrowLeft, Key::ArrowRight)
            } else {
                (Key::ArrowUp, Key::ArrowDown)
            };
            for (key, by) in [(less, -8.0), (more, 8.0)] {
                if take_key(ui, key) {
                    *self.size = (*self.size + sign * by).clamp(min, max);
                }
            }
        }
        if *self.size != before {
            response.mark_changed();
            ui.ctx().request_repaint();
        }
        let enabled = ui.is_enabled();
        let value = f64::from(*self.size);
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(accesskit::Role::Splitter, enabled, &self.name);
            info.value = Some(value);
            info
        });
        if enabled && (response.hovered() || response.dragged()) {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.dragged() || response.has_focus() || response.hovered() && enabled {
            let line = if self.columns {
                Rect::from_center_size(rect.center(), Vec2::new(2.0, rect.height()))
            } else {
                Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 2.0))
            };
            ui.painter().rect_filled(line, 1.0, k.accent.to32());
        }
        response
    }
}
