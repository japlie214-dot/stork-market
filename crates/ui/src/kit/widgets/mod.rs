//! The controls. Nobody styles by hand what is here.
//!
//! All take the palette [`theme::apply`](super::theme::apply) gave the
//! window, have an accessible name, work by keyboard (Tab to reach, Enter or
//! Space to press, arrows within), and show hover, press, focus and, inside a
//! disabled `Ui`, disabled states (egui fades a disabled `Ui`'s painting).

pub mod badge;
pub mod button;
pub mod calendar;
pub mod checkbox;
pub mod color_picker;
pub mod dialog;
pub mod field;
pub mod list;
pub mod menu;
pub mod reorder;
pub mod segmented;
pub mod select;
pub mod slider;
pub mod splitter;
pub mod states;
pub mod table;
pub mod tabs;
pub mod toast;
pub mod tooltip;

use egui::{
    Color32, CornerRadius, CursorIcon, EventFilter, Id, Key, Modifiers, Painter, Rect, Response,
    Stroke, StrokeKind, Ui,
};

use super::color::Color;
use super::palette::Palette;

/// The ring round the control that has the keyboard.
pub fn focus_ring(painter: &Painter, rect: Rect, radius: f32, k: &Palette) {
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius as u8),
        Stroke::new(1.5, k.accent.to32()),
        StrokeKind::Inside,
    );
}

/// The wash under the pointer and, stronger, while pressed, over whatever
/// the control sits on.
pub fn wash(response: &Response, k: &Palette) -> Color32 {
    if !response.enabled() {
        Color32::TRANSPARENT
    } else if response.is_pointer_button_down_on() {
        Color {
            a: k.hover.a.saturating_mul(2),
            ..k.hover
        }
        .to32()
    } else if response.hovered() {
        k.hover.to32()
    } else {
        Color32::TRANSPARENT
    }
}

/// The pointing hand over what can be pressed.
pub fn hand(response: Response) -> Response {
    if response.enabled() {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// While `response` has the keyboard, keeps the arrows it names from moving
/// the focus away, so the control can use them.
pub fn keep_arrows(ui: &Ui, response: &Response, horizontal: bool, vertical: bool) {
    if response.has_focus() {
        ui.memory_mut(|mem| {
            mem.set_focus_lock_filter(
                response.id,
                EventFilter {
                    horizontal_arrows: horizontal,
                    vertical_arrows: vertical,
                    ..Default::default()
                },
            );
        });
    }
}

/// Takes a press of `key` without modifiers, so nothing else acts on it.
pub fn take_key(ui: &Ui, key: Key) -> bool {
    ui.input_mut(|i| i.consume_key(Modifiers::NONE, key))
}

/// A step along a row of choices by the left and right arrows: the new index
/// while `response` has the keyboard and one was pressed.
pub fn arrow_step(ui: &Ui, response: &Response, at: usize, len: usize) -> Option<usize> {
    if !response.has_focus() || len == 0 {
        return None;
    }
    let next = if take_key(ui, Key::ArrowLeft) {
        (at + len - 1) % len
    } else if take_key(ui, Key::ArrowRight) {
        (at + 1) % len
    } else if take_key(ui, Key::Home) {
        0
    } else if take_key(ui, Key::End) {
        len - 1
    } else {
        return None;
    };
    Some(next)
}

/// An id for part `n` of the control `id`.
pub fn part(id: Id, n: impl std::hash::Hash + std::fmt::Debug) -> Id {
    id.with(n)
}
