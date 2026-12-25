//! What the two panels right of the charts share: the header, and the words
//! shown in place of their rows.

use egui::{Align2, Color32, Rect, Ui, UiBuilder, pos2, vec2};
use rb_core::style::Palette;
use rb_ui::kit::{Button, Icon, IconButton, icons, text};

use crate::util::col;

pub const HEADER_H: f32 = 36.0;

pub struct Header {
    pub close: bool,
    pub refresh: bool,
}

/// The title, what it is of, and the refresh and close buttons.
pub fn header(ui: &mut Ui, rect: Rect, k: &Palette, title: &str, sub: &str, sub_size: f32, refresh: Option<&str>, close: &str) -> Header {
    let p = ui.painter().clone();
    let y = rect.center().y;
    let close_at = Rect::from_center_size(pos2(rect.max.x - 8.0 - 12.0, y), vec2(24.0, 24.0));
    let close = ui.put(close_at, IconButton::new(icons::CLOSE, close.to_owned()).muted().size(24.0).icon_size(12.0)).clicked();
    let mut right = close_at.min.x - 6.0;
    let refresh = refresh.is_some_and(|name| {
        let at = Rect::from_min_size(pos2(right - 24.0, close_at.min.y), vec2(24.0, 24.0));
        right = at.min.x - 6.0;
        ui.put(at, IconButton::new(icons::REFRESH, name.to_owned()).muted().size(24.0).icon_size(13.0)).clicked()
    });
    let title = text::paint(&p, pos2(rect.min.x + 12.0, y), Align2::LEFT_CENTER, title, 13.0, 600, col(k.text));
    if !sub.is_empty() {
        let room = Rect::from_min_max(pos2(title.max.x + 6.0, rect.min.y), pos2(right, rect.max.y));
        text::paint_in(&p, room, sub, sub_size, 400, col(k.muted));
    }
    line(ui, k, rect.x_range(), rect.max.y - 0.5);
    Header { close, refresh }
}

pub fn line(ui: &Ui, k: &Palette, x: egui::Rangef, y: f32) {
    ui.painter().hline(x, y, egui::Stroke::new(1.0, col(k.line)));
}

/// A state's words, one under another in the middle of `rect`, with its icon
/// and button; whether the button was pressed.
pub fn message(ui: &mut Ui, rect: Rect, icon: Option<(Icon, Color32)>, lines: &[(&str, f32, u16, Color32)], button: Option<&str>) -> bool {
    let inner = rect.shrink2(vec2(18.0, 24.0));
    let mut pressed = false;
    let galleys: Vec<_> = lines
        .iter()
        .map(|&(words, size, weight, ink)| {
            let mut job = egui::text::LayoutJob::simple(words.to_owned(), text::font(size, weight), ink, inner.width());
            job.halign = egui::Align::Center;
            (words, ui.painter().layout_job(job), ink)
        })
        .collect();
    let gap = 10.0;
    let mut h: f32 = galleys.iter().map(|g| g.1.size().y + gap).sum::<f32>() - gap;
    if icon.is_some() {
        h += 28.0 + gap;
    }
    if button.is_some() {
        h += 28.0 + gap;
    }
    let mut y = inner.center().y - h / 2.0;
    if let Some((icon, ink)) = icon {
        icon.paint(ui.painter(), Rect::from_min_size(pos2(inner.center().x - 14.0, y), vec2(28.0, 28.0)), ink);
        y += 28.0 + gap;
    }
    for (words, galley, ink) in galleys {
        let at = Rect::from_min_size(pos2(inner.min.x, y), vec2(inner.width(), galley.size().y));
        ui.painter().galley(pos2(inner.center().x, y), galley, ink);
        ui.interact(at, ui.scope_id().with(("state", words)), egui::Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words));
        y = at.max.y + gap;
    }
    if let Some(label) = button {
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(pos2(inner.min.x, y), vec2(inner.width(), 32.0))), |ui| {
            ui.vertical_centered(|ui| pressed = ui.add(Button::new(label.to_owned())).clicked());
        });
    }
    pressed
}
