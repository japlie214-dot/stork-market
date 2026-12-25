//! A choice from a list that drops down.

use egui::{
    CornerRadius, Popup, Rect, Response, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    Vec2, Widget, WidgetInfo, pos2, vec2,
};

use super::menu::MenuItem;
use super::{focus_ring, hand};
use crate::kit::theme::{self, CONTROL_H, RADIUS, TEXT};
use crate::kit::{icons, text};

/// `ui.add(Select::new(&mut mode, &names, "坐标类型"))`: marked changed when
/// another is picked. `name` is the accessible name.
#[must_use = "add it to a Ui"]
pub struct Select<'a> {
    chosen: &'a mut usize,
    options: &'a [String],
    name: String,
    width: Option<f32>,
}

impl<'a> Select<'a> {
    pub fn new(
        chosen: &'a mut usize,
        options: &'a [String],
        name: impl Into<String>,
    ) -> Select<'a> {
        Select {
            chosen,
            options,
            name: name.into(),
            width: None,
        }
    }

    /// Its width; unset, its longest option's.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

impl Widget for Select<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let longest = || {
            self.options
                .iter()
                .map(|o| text::width(ui.painter(), o, TEXT, 400))
                .fold(0.0f32, f32::max)
        };
        let width = self.width.unwrap_or_else(|| longest() + 44.0);
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::click());
        let enabled = ui.is_enabled();
        let current = self.options.get(*self.chosen).cloned().unwrap_or_default();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ComboBox, enabled, &self.name);
            info.current_text_value = Some(current.clone());
            info
        });
        response = hand(response);
        let id = Popup::default_response_id(&response);
        let was_open = Popup::is_id_open(ui.ctx(), id);
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let radius = CornerRadius::same(RADIUS as u8);
            let over = response.hovered() && enabled || was_open;
            let fill = if over {
                k.field.mix(k.text.opaque(), 0.06)
            } else {
                k.field
            };
            painter.rect(
                rect,
                radius,
                fill.to32(),
                Stroke::new(1.0, k.line.to32()),
                StrokeKind::Inside,
            );
            let inside = Rect::from_min_max(
                pos2(rect.left() + 12.0, rect.top()),
                pos2(rect.right() - 28.0, rect.bottom()),
            );
            text::paint_in(painter, inside, &current, TEXT, 400, k.text);
            let chevron = Rect::from_center_size(
                pos2(rect.right() - 15.0, rect.center().y + 0.5),
                Vec2::splat(12.0),
            );
            icons::MORE_CHEVRON.paint(painter, chevron, k.muted);
            if response.has_focus() {
                focus_ring(painter, rect, RADIUS, &k);
            }
        }

        // The chosen row takes the keyboard when the list opens.
        let fresh = id.with("fresh");
        if response.clicked() && !was_open {
            ui.data_mut(|d| d.insert_temp(fresh, true));
        }
        let mut picked = None;
        Popup::menu(&response)
            .accessible_name(&self.name)
            .gap(4.0)
            .show(|ui| {
                ui.set_min_width(width - 12.0);
                let pending: bool = ui.data(|d| d.get_temp(fresh)).unwrap_or(false);
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (i, option) in self.options.iter().enumerate() {
                        let on = i == *self.chosen;
                        let row = ui.add(MenuItem::new(option.clone()).checked(on));
                        if on && pending && !ui.is_sizing_pass() {
                            row.request_focus();
                            row.scroll_to_me(Some(egui::Align::Center));
                            ui.data_mut(|d| d.remove::<bool>(fresh));
                        }
                        if row.clicked() {
                            picked = Some(i);
                        }
                    }
                });
            });
        if let Some(i) = picked {
            response.request_focus();
            if i != *self.chosen {
                *self.chosen = i;
                response.mark_changed();
                ui.ctx().request_repaint();
            }
        }
        response
    }
}
