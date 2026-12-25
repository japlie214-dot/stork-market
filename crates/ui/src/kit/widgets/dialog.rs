//! A dialog over a scrim. Esc, its × or a click outside close it, and the
//! keyboard stays inside it while it is up.

use egui::{
    Color32, Id, InnerResponse, Layout, Margin, Modal, Stroke, Ui, UiBuilder, pos2, vec2,
};

use super::button::IconButton;
use super::tooltip::surface_frame;
use crate::kit::theme;
use crate::kit::{icons, text};

/// ```ignore
/// if open {
///     let out = Dialog::new("goto", "转到日期").width(320.0).show(ctx, |ui| { .. });
///     if out.close { open = false }
/// }
/// ```
#[must_use = "show it"]
pub struct Dialog {
    id: Id,
    title: String,
    width: f32,
    outside_closes: bool,
}

pub struct DialogOutput<R> {
    pub inner: R,
    /// Esc, the ×, a click outside or `ui.close()`: stop showing it.
    pub close: bool,
}

impl Dialog {
    pub fn new(id: impl egui::AsIdSalt, title: impl Into<String>) -> Dialog {
        Dialog {
            id: Id::unique(("dialog", id)),
            title: title.into(),
            width: 420.0,
            outside_closes: true,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// A click on the scrim does nothing, for forms a slip must not lose.
    pub fn stays_on_outside_click(mut self) -> Self {
        self.outside_closes = false;
        self
    }

    pub fn show<R>(self, ctx: &egui::Context, body: impl FnOnce(&mut Ui) -> R) -> DialogOutput<R> {
        let k = theme::palette(ctx);
        // Who had the keyboard before, to give it back.
        let previous = self.id.with("previous");
        let seen = self.id.with("pass");
        let pass = ctx.cumulative_pass_nr();
        let fresh = ctx
            .data(|d| d.get_temp::<u64>(seen))
            .is_none_or(|last| last + 1 < pass);
        ctx.data_mut(|d| d.insert_temp(seen, pass));
        if fresh {
            let focused = ctx.memory(|m| m.focused());
            ctx.data_mut(|d| d.insert_temp(previous, focused));
            if let Some(id) = focused {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
        }
        let scrim = Color32::from_black_alpha(if k.dark { 120 } else { 70 });
        let screen = ctx.content_rect();
        let width = self.width.min(screen.width() - 32.0);
        let mut closed = false;
        let title = self.title.clone();
        // Where its header dragged it from the middle; centred as it opens.
        let place = self.id.with("moved");
        if fresh {
            ctx.data_mut(|d| d.remove::<egui::Vec2>(place));
        }
        let moved = ctx.data(|d| d.get_temp::<egui::Vec2>(place)).unwrap_or_default();
        let mut dragged = egui::Vec2::ZERO;
        let modal = Modal::new(self.id)
            .backdrop_color(scrim)
            .area(Modal::default_area(self.id).anchor(egui::Align2::CENTER_CENTER, moved).accessible_name(title.clone()))
            .frame(surface_frame(ctx, 0))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_max_height(screen.height() - 48.0);
                let (bar, header) = ui.allocate_exact_size(vec2(width, 52.0), egui::Sense::drag());
                dragged = header.drag_delta();
                text::paint(
                    ui.painter(),
                    pos2(bar.left() + 20.0, bar.center().y),
                    egui::Align2::LEFT_CENTER,
                    title.clone(),
                    17.0,
                    600,
                    k.text,
                );
                let at = egui::Rect::from_center_size(
                    pos2(bar.right() - 26.0, bar.center().y),
                    vec2(28.0, 28.0),
                );
                let x = IconButton::new(icons::CLOSE, rb_lang::t("关闭"))
                    .muted()
                    .tooltip("");
                let close = ui
                    .new_child(UiBuilder::new().max_rect(at).id_salt("close"))
                    .add(x);
                closed = close.clicked();
                egui::Frame::new()
                    .inner_margin(Margin {
                        left: 20,
                        right: 20,
                        top: 0,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        ui.set_width(width - 40.0);
                        body(ui)
                    })
                    .inner
            });
        if dragged != egui::Vec2::ZERO {
            // the dialog stays within the window
            let room = ((screen.size() - modal.response.rect.size()) / 2.0).max(egui::Vec2::ZERO);
            ctx.data_mut(|d| d.insert_temp(place, (moved + dragged).clamp(-room, room)));
            ctx.request_repaint();
        }
        let close = closed || {
            if self.outside_closes {
                modal.should_close()
            } else {
                let esc = modal.is_top_modal
                    && !modal.any_popup_open
                    && ctx.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    });
                esc || modal.response.should_close()
            }
        };
        if close {
            ctx.data_mut(|d| d.remove::<u64>(seen));
            if let Some(Some(id)) = ctx.data(|d| d.get_temp::<Option<Id>>(previous)) {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            ctx.request_repaint();
        }
        DialogOutput {
            inner: modal.inner,
            close,
        }
    }
}

/// The row of buttons at a dialog's foot, under a line: `left` at its start
/// (as "恢复默认"), `right` at its end, the last added leftmost.
pub fn footer(
    ui: &mut Ui,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) -> InnerResponse<()> {
    let k = theme::palette(ui.ctx());
    ui.add_space(12.0);
    let top = ui.cursor().top();
    let across = ui.max_rect().x_range().expand(20.0);
    ui.painter()
        .hline(across, top, Stroke::new(1.0, k.line.to32()));
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        left(ui);
        ui.with_layout(Layout::right_to_left(egui::Align::Center), right);
    })
}

