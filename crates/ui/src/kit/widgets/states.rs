//! What a place shows while it loads, has nothing, or could not load.

use std::time::Duration;

use egui::{CornerRadius, Pos2, Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, vec2};

use super::button::Button;
use crate::kit::svg::Icon;
use crate::kit::text;
use crate::kit::theme::{self, SMALL, TEXT};

/// A frame of the loading animations: often enough to move, seldom enough to
/// cost little.
const TICK: Duration = Duration::from_millis(50);

/// A grey bar where something will be, breathing.
pub fn skeleton(ui: &mut Ui, size: Vec2) -> Response {
    let k = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let t = ui.input(|i| i.time);
        let breath = 0.5 + 0.5 * (t * 3.0 - f64::from(rect.top()) * 0.02).sin() as f32;
        let fill = k.chip.mix(k.bg, 0.15 + 0.45 * breath);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), fill.to32());
        ui.ctx().request_repaint_after(TICK);
    }
    response
}

/// Rows of bars, as a list still loading. Named "加载中…".
pub fn skeleton_rows(ui: &mut Ui, rows: usize, row_height: f32) -> Response {
    let label = rb_lang::t("加载中…");
    let response = ui
        .vertical(|ui| {
            let width = ui.available_width();
            for i in 0..rows {
                ui.allocate_ui(vec2(width, row_height), |ui| {
                    ui.horizontal_centered(|ui| {
                        // Uneven, as names and numbers are.
                        let share = [0.34, 0.46, 0.28, 0.4][i % 4];
                        skeleton(ui, vec2(width * share, 10.0));
                        ui.add_space((width - width * share - 90.0).max(8.0));
                        skeleton(ui, vec2(56.0, 10.0));
                    });
                });
            }
        })
        .response;
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &label));
    response
}

/// A turning arc. Named "加载中…".
pub fn spinner(ui: &mut Ui, size: f32) -> Response {
    let k = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let label = rb_lang::t("加载中…");
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &label));
    if ui.is_rect_visible(rect) {
        let t = ui.input(|i| i.time) as f32;
        let radius = size / 2.0 - 1.5;
        let points: Vec<Pos2> = (0..=24)
            .map(|i| {
                let a = t * 6.0 + i as f32 / 24.0 * 4.4;
                rect.center() + radius * vec2(a.cos(), a.sin())
            })
            .collect();
        ui.painter().add(egui::Shape::line(
            points,
            Stroke::new(2.0, k.accent.to32()),
        ));
        ui.ctx().request_repaint_after(TICK);
    }
    response
}

/// Nothing to show: why, and what to do about it, in the middle of the room.
///
/// ```ignore
/// if EmptyState::new("没有找到").hint("换个词试试").show(ui).is_some() { retry() }
/// ```
#[must_use = "show it"]
pub struct EmptyState {
    title: String,
    hint: String,
    icon: Option<Icon>,
    action: String,
}

impl EmptyState {
    pub fn new(title: impl Into<String>) -> EmptyState {
        EmptyState {
            title: title.into(),
            hint: String::new(),
            icon: None,
            action: String::new(),
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A button under the words, as "重试".
    pub fn action(mut self, label: impl Into<String>) -> Self {
        self.action = label.into();
        self
    }

    /// Returns the button's response when it was pressed.
    pub fn show(self, ui: &mut Ui) -> Option<Response> {
        let k = theme::palette(ui.ctx());
        let mut pressed = None;
        ui.vertical_centered(|ui| {
            let wide = ui.available_width().min(360.0);
            ui.add_space(24.0);
            if let Some(icon) = self.icon {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                icon.fine().paint(ui.painter(), rect, k.muted);
                ui.add_space(10.0);
            }
            for (words, size, weight, ink) in [
                (&self.title, TEXT + 1.0, 600, k.text),
                (&self.hint, SMALL, 400, k.muted),
            ] {
                if words.is_empty() {
                    continue;
                }
                let mut job = egui::text::LayoutJob::simple(
                    words.clone(),
                    text::font(size, weight),
                    ink.to32(),
                    wide,
                );
                job.halign = egui::Align::Center;
                let galley = ui.painter().layout_job(job);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(wide, galley.size().y), Sense::hover());
                response.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
                ui.painter()
                    .galley(egui::pos2(rect.center().x, rect.top()), galley, ink.to32());
            }
            if !self.action.is_empty() {
                ui.add_space(12.0);
                let response = ui.add(Button::new(self.action.clone()));
                if response.clicked() {
                    pressed = Some(response);
                }
            }
            ui.add_space(24.0);
        });
        pressed
    }
}
