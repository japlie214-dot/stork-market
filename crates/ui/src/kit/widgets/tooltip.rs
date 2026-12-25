//! Tooltips and popovers.

use egui::{Frame, InnerResponse, Margin, Popup, PopupCloseBehavior, Response, Ui};

use crate::kit::theme::{self, PANEL_RADIUS, SMALL};
use crate::kit::text;

/// Says `tip` by the control when the pointer rests on it, or while it has
/// the keyboard. Also on a disabled control, where the why is wanted.
pub fn tooltip(response: Response, tip: &str) -> Response {
    let k = theme::palette(&response.ctx);
    let tip = tip.to_owned();
    let show = move |ui: &mut Ui| {
        ui.label(text::rich(tip.clone(), SMALL, 400, k.text));
    };
    response.on_hover_ui(show.clone()).on_disabled_hover_ui(show)
}

/// A tooltip with a keyboard shortcut after the words.
pub fn tooltip_with_shortcut(response: Response, tip: &str, shortcut: &str) -> Response {
    let k = theme::palette(&response.ctx);
    let (tip, shortcut) = (tip.to_owned(), shortcut.to_owned());
    response.on_hover_ui(move |ui| {
        ui.horizontal(|ui| {
            ui.label(text::rich(tip.clone(), SMALL, 400, k.text));
            ui.label(text::rich(shortcut.clone(), SMALL, 400, k.muted));
        });
    })
}

/// The frame of a popover or a menu.
pub fn surface_frame(ctx: &egui::Context, padding: i8) -> Frame {
    let k = theme::palette(ctx);
    let style = ctx.global_style();
    Frame::new()
        .fill(k.surface().to32())
        .stroke(egui::Stroke::new(1.0, k.line.to32()))
        .corner_radius(PANEL_RADIUS as u8)
        .shadow(style.visuals.popup_shadow)
        .inner_margin(Margin::same(padding))
}

/// A panel under `button`, opened and closed by its click, closed also by a
/// click outside and Esc. `name` is its accessible name.
pub fn popover<R>(
    button: &Response,
    name: &str,
    width: f32,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<InnerResponse<R>> {
    Popup::from_toggle_button_response(button)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(name)
        .frame(surface_frame(&button.ctx, 12))
        .width(width)
        .gap(4.0)
        .show(|ui| {
            ui.set_width(width);
            content(ui)
        })
}
