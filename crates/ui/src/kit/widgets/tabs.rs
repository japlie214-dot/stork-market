//! Pages of a panel or a dialog, the one shown underlined.

use egui::{
    Align2, Color32, Id, Rect, Response, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};

use super::{arrow_step, focus_ring, hand, keep_arrows, part};
use crate::kit::text;
use crate::kit::theme::{self, TEXT};

const HEIGHT: f32 = 34.0;
const GAP: f32 = 18.0;

/// `tabs(ui, &mut page, &["设置", "样式"])`: marked changed when another is
/// picked. Each tab's accessible name is its label.
pub fn tabs(ui: &mut Ui, chosen: &mut usize, labels: &[&str]) -> Response {
    let k = theme::palette(ui.ctx());
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| {
            text::layout(ui.painter(), *l, TEXT, 600, Color32::WHITE)
                .size()
                .x
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + GAP * labels.len().saturating_sub(1) as f32;
    let width = total.max(ui.available_width());
    let (rect, mut strip) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let id: Id = strip.id;
    let enabled = ui.is_enabled();
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::TabList);
    });
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, k.line.to32()),
    );
    let mut x = rect.left();
    let mut moved = None;
    for (i, label) in labels.iter().enumerate() {
        let tab = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[i], HEIGHT));
        x += widths[i] + GAP;
        let response = ui.interact(tab.expand2(vec2(GAP / 2.0, 0.0)), part(id, i), Sense::click());
        let on = *chosen == i;
        response.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, on, *label));
        keep_arrows(ui, &response, true, false);
        if let Some(next) = arrow_step(ui, &response, i, labels.len()) {
            moved = Some(next);
            ui.memory_mut(|m| m.request_focus(part(id, next)));
        }
        if response.clicked() {
            moved = Some(i);
        }
        let response = hand(response);
        let ink = if on || response.hovered() {
            k.text
        } else {
            k.muted
        };
        let painter = ui.painter();
        text::paint(
            painter,
            tab.center(),
            Align2::CENTER_CENTER,
            *label,
            TEXT,
            if on { 600 } else { 400 },
            ink,
        );
        if on {
            let line = Rect::from_min_max(pos2(tab.left(), tab.bottom() - 2.0), tab.max);
            painter.rect_filled(line, 1.0, k.accent.to32());
        }
        if response.has_focus() {
            focus_ring(painter, tab.expand2(vec2(6.0, -4.0)), 4.0, &k);
        }
    }
    if let Some(next) = moved
        && next != *chosen
    {
        *chosen = next;
        strip.mark_changed();
        ui.ctx().request_repaint();
    }
    strip
}
