//! A few choices side by side, one of them on.

use egui::{
    Align2, Color32, CornerRadius, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};

use super::{arrow_step, focus_ring, hand, keep_arrows, part};
use crate::kit::text;
use crate::kit::theme::{self, CONTROL_H, RADIUS, TEXT};

/// `Segmented::new(&mut unit, &["分", "时", "日"], "周期单位").show(ui)`.
/// Returns a response marked changed when the choice changes. Each choice's
/// accessible name is its label.
#[must_use = "show it"]
pub struct Segmented<'a> {
    chosen: &'a mut usize,
    labels: &'a [&'a str],
    name: &'a str,
    width: Option<f32>,
}

impl<'a> Segmented<'a> {
    pub fn new(chosen: &'a mut usize, labels: &'a [&'a str], name: &'a str) -> Segmented<'a> {
        Segmented {
            chosen,
            labels,
            name,
            width: None,
        }
    }

    /// Spreads the choices over this width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let galleys: Vec<_> = self
            .labels
            .iter()
            .map(|l| text::layout(ui.painter(), *l, TEXT, 500, Color32::WHITE))
            .collect();
        let natural: Vec<f32> = galleys.iter().map(|g| g.size().x + 20.0).collect();
        let total: f32 = natural.iter().sum();
        let width = self.width.map_or(total + 4.0, |w| w.max(total + 4.0));
        let extra = (width - 4.0 - total) / self.labels.len().max(1) as f32;
        let (rect, mut group) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::hover());
        let id: Id = group.id;
        let enabled = ui.is_enabled();
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::accesskit::Role::RadioGroup);
            node.set_label(self.name);
        });
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS as u8), k.field.to32());
        let mut x = rect.left() + 2.0;
        let mut moved = None;
        for (i, label) in self.labels.iter().enumerate() {
            let w = natural[i] + extra;
            let cell = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, CONTROL_H - 4.0));
            x += w;
            let response = ui.interact(cell, part(id, i), Sense::click());
            let on = *self.chosen == i;
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, on, *label));
            keep_arrows(ui, &response, true, false);
            if let Some(next) = arrow_step(ui, &response, i, self.labels.len()) {
                moved = Some(next);
                ui.memory_mut(|m| m.request_focus(part(id, next)));
            }
            if response.clicked() {
                moved = Some(i);
            }
            let response = hand(response);
            let painter = ui.painter();
            let radius = CornerRadius::same(RADIUS as u8 - 2);
            if on {
                let fill = if k.dark { k.chip } else { k.bg };
                painter.rect(
                    cell,
                    radius,
                    fill.to32(),
                    Stroke::new(1.0, k.line.to32()),
                    StrokeKind::Inside,
                );
            } else if response.hovered() && enabled {
                painter.rect_filled(cell, radius, k.hover.to32());
            }
            let ink = if on || response.hovered() {
                k.text
            } else {
                k.muted
            };
            let weight = if on { 600 } else { 400 };
            text::paint(
                painter,
                cell.center(),
                Align2::CENTER_CENTER,
                *label,
                TEXT,
                weight,
                ink,
            );
            if response.has_focus() {
                focus_ring(painter, cell, RADIUS - 2.0, &k);
            }
        }
        if let Some(next) = moved
            && next != *self.chosen
        {
            *self.chosen = next;
            group.mark_changed();
            ui.ctx().request_repaint();
        }
        group
    }
}
