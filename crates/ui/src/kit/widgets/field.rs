//! Text fields: plain, search and number. The caret, selection, clipboard and
//! IME are egui's own `TextEdit`, in the kit's frame.

use egui::{
    Align, CornerRadius, Frame, Id, Key, Layout, Margin, Rect, Response, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, Vec2, Widget, pos2, vec2,
};

use super::button::IconButton;
use super::take_key;
use crate::kit::svg::Icon;
use crate::kit::theme::{self, CONTROL_H, RADIUS, TEXT};
use crate::kit::{icons, text};

/// What a field did this frame.
pub struct FieldOutput {
    /// The text edit's: `changed()` when the text did, `has_focus()`,
    /// `lost_focus()`.
    pub response: Response,
    /// Enter was pressed in it.
    pub submitted: bool,
    /// Its text was wiped, by its × or Esc.
    pub cleared: bool,
}

/// `TextField::new(&mut name, "名称").hint("…").show(ui)`. `name` is the
/// accessible name.
#[must_use = "show it or add it to a Ui"]
pub struct TextField<'a> {
    text: &'a mut String,
    name: String,
    hint: String,
    width: Option<f32>,
    height: f32,
    icon: Option<Icon>,
    suffix: String,
    password: bool,
    clearable: bool,
    autofocus: bool,
    mono: bool,
    rows: usize,
    limit: usize,
    id: Option<Id>,
}

impl<'a> TextField<'a> {
    pub fn new(text: &'a mut String, name: impl Into<String>) -> TextField<'a> {
        TextField {
            text,
            name: name.into(),
            hint: String::new(),
            width: None,
            height: CONTROL_H,
            icon: None,
            suffix: String::new(),
            password: false,
            clearable: false,
            autofocus: false,
            mono: false,
            rows: 0,
            limit: usize::MAX,
            id: None,
        }
    }

    /// The search field: a glass, a × while there is text, and Esc to clear.
    pub fn search(text: &'a mut String, name: impl Into<String>) -> TextField<'a> {
        let mut field = TextField::new(text, name);
        field.icon = Some(icons::SEARCH);
        field.clearable = true;
        field.height = 32.0;
        field
    }

    /// Greyed words while it is empty.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// Its width; unset, what is left of the line up to 240.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A unit after the text, as "%".
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = suffix.into();
        self
    }

    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    pub fn clearable(mut self) -> Self {
        self.clearable = true;
        self
    }

    /// Takes the keyboard when it first appears.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    pub fn monospace(mut self) -> Self {
        self.mono = true;
        self
    }

    /// Several lines, this many tall: Enter starts a new one.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    pub fn char_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// A fixed id, to focus it from elsewhere.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn show(self, ui: &mut Ui) -> FieldOutput {
        let k = theme::palette(ui.ctx());
        let multi = self.rows > 1;
        let width = self
            .width
            .unwrap_or_else(|| ui.available_width().min(240.0));
        let height = if multi {
            self.rows as f32 * 18.0 + 12.0
        } else {
            self.height
        };
        let (rect, outer) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let id = self.id.unwrap_or_else(|| outer.id.with("text"));
        let enabled = ui.is_enabled();
        let focused = ui.memory(|m| m.has_focus(id));
        let radius = CornerRadius::same(RADIUS as u8);
        ui.painter().rect_filled(rect, radius, k.field.to32());

        let mut inner = rect.shrink2(vec2(10.0, if multi { 6.0 } else { 0.0 }));
        if let Some(icon) = self.icon {
            let at = Rect::from_center_size(
                pos2(inner.left() + 7.0, rect.center().y),
                Vec2::splat(14.0),
            );
            icon.paint(ui.painter(), at, k.muted);
            inner.min.x += 22.0;
        }
        let mut cleared = false;
        let mut clear_at = None;
        if self.clearable && !self.text.is_empty() {
            inner.max.x -= 18.0;
            clear_at = Some(Rect::from_center_size(
                pos2(inner.right() + 11.0, rect.center().y),
                Vec2::splat(20.0),
            ));
        }
        if !self.suffix.is_empty() {
            let drawn = text::paint(
                ui.painter(),
                pos2(inner.right(), rect.center().y),
                egui::Align2::RIGHT_CENTER,
                &self.suffix,
                12.0,
                400,
                k.muted,
            );
            inner.max.x = drawn.left() - 6.0;
        }

        let font = if self.mono {
            egui::FontId::monospace(TEXT)
        } else {
            text::font(TEXT, 400)
        };
        // Only a field that was not on screen last frame takes the focus.
        let appeared = self.autofocus && ui.ctx().read_response(id).is_none();
        let layout = if multi {
            Layout::top_down(Align::Min)
        } else {
            Layout::left_to_right(Align::Center)
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(layout));
        child.set_clip_rect(inner.expand2(vec2(1.0, 0.0)).intersect(ui.clip_rect()));
        let edit = if multi {
            TextEdit::multiline(self.text).desired_rows(self.rows)
        } else {
            TextEdit::singleline(self.text).align(egui::Align2::LEFT_CENTER)
        };
        let mut response = child.add(
            edit.id(id)
                .font(font)
                .text_color(k.text.to32())
                .hint_text(text::rich(self.hint.clone(), TEXT, 400, k.muted))
                .frame(Frame::NONE)
                .margin(Margin::ZERO)
                .password(self.password)
                .char_limit(self.limit)
                .desired_width(inner.width())
                .min_size(vec2(inner.width(), inner.height())),
        );
        response = response.accessible_name(self.name.clone());
        if appeared {
            response.request_focus();
            // what is typed next goes after what is already there
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let end = egui::text::CCursor::new(self.text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
        }

        let mut submitted = false;
        if response.lost_focus() {
            if !multi && ui.input(|i| i.key_pressed(Key::Enter)) {
                submitted = true;
            }
            // Esc clears what was typed first; a second one reaches the dialog.
            if self.clearable && !self.text.is_empty() && take_key(ui, Key::Escape) {
                self.text.clear();
                cleared = true;
                response.mark_changed();
                response.request_focus();
            }
        }
        if let Some(at) = clear_at {
            let button = IconButton::new(icons::CLEAR, rb_lang::t("清空搜索"))
                .size(20.0)
                .icon_size(12.0)
                .radius(10.0)
                .muted()
                .tooltip("");
            if ui.put(at, button).clicked() {
                self.text.clear();
                cleared = true;
                response.mark_changed();
                response.request_focus();
            }
        }

        let border = if focused || response.has_focus() {
            k.accent
        } else if enabled && ui.rect_contains_pointer(rect) {
            k.line.mix(k.muted, 0.5)
        } else {
            k.line
        };
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, border.to32()),
            StrokeKind::Inside,
        );
        // A press on the frame's padding is a press on the field.
        if outer.interact(Sense::click()).clicked() {
            response.request_focus();
        }
        FieldOutput {
            response,
            submitted,
            cleared,
        }
    }
}

impl Widget for TextField<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        self.show(ui).response
    }
}

/// A number typed, or stepped with −, + and the up and down arrows.
/// `ui.add(NumberField::new(&mut risk, "风险%").step(0.5).range(0.0..=100.0))`.
/// The response is marked changed when the value does.
#[must_use = "add it to a Ui"]
pub struct NumberField<'a> {
    value: &'a mut f64,
    name: String,
    step: f64,
    min: f64,
    max: f64,
    decimals: Option<usize>,
    width: f32,
    buttons: bool,
    suffix: String,
}

impl<'a> NumberField<'a> {
    pub fn new(value: &'a mut f64, name: impl Into<String>) -> NumberField<'a> {
        NumberField {
            value,
            name: name.into(),
            step: 1.0,
            min: f64::MIN,
            max: f64::MAX,
            decimals: None,
            width: 80.0,
            buttons: true,
            suffix: String::new(),
        }
    }

    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    pub fn range(mut self, range: std::ops::RangeInclusive<f64>) -> Self {
        (self.min, self.max) = range.into_inner();
        self
    }

    /// Shows this many decimals; unset, as few as the value needs.
    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = Some(decimals);
        self
    }

    /// The text box's width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// No − and + beside it.
    pub fn no_buttons(mut self) -> Self {
        self.buttons = false;
        self
    }

    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = suffix.into();
        self
    }
}

fn shown(value: f64, decimals: Option<usize>) -> String {
    match decimals {
        Some(d) => format!("{value:.d$}"),
        None => format!("{value}"),
    }
}

/// One step up or down, without the digits a float sum trails (0.1 + 0.2).
fn stepped(value: f64, step: f64, min: f64, max: f64) -> f64 {
    let v = value + step;
    let scale = 1e10;
    let tidy = (v * scale).round() / scale;
    if tidy.is_finite() { tidy } else { v }.clamp(min, max)
}

impl Widget for NumberField<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let NumberField {
            value,
            name,
            step,
            min,
            max,
            decimals,
            width,
            buttons,
            suffix,
        } = self;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let buffer_id = ui.next_auto_id().with("number");
            let id = buffer_id.with("edit");
            let focused = ui.memory(|m| m.has_focus(id));
            let before = *value;
            let mut typed: Option<String> = ui.data(|d| d.get_temp(buffer_id));
            let mut by = 0.0;
            if focused {
                // Taken before the text edit, which would move its caret.
                if take_key(ui, Key::ArrowUp) {
                    by += step;
                }
                if take_key(ui, Key::ArrowDown) {
                    by -= step;
                }
            }
            if by != 0.0 {
                *value = stepped(*value, by, min, max);
                typed = None;
            }
            let mut buffer = match typed {
                Some(text) if focused => text,
                _ => shown(*value, decimals),
            };
            let mut field = TextField::new(&mut buffer, name.clone())
                .width(width)
                .id(id);
            field.suffix = suffix;
            let out = field.show(ui);
            let mut response = out.response;
            if response.changed()
                && let Ok(v) = buffer.trim().parse::<f64>()
                && v.is_finite()
                && v >= min
                && v <= max
            {
                *value = v;
            }
            if response.lost_focus() {
                // What was typed and not taken is put within range.
                if let Ok(v) = buffer.trim().parse::<f64>()
                    && v.is_finite()
                {
                    *value = v.clamp(min, max);
                }
            }
            if response.has_focus() {
                ui.data_mut(|d| d.insert_temp(buffer_id, buffer));
            } else {
                ui.data_mut(|d| d.remove::<String>(buffer_id));
            }
            if buttons {
                for (icon, sign, mark) in [(icons::MINUS, -1.0, "−"), (icons::PLUS, 1.0, "+")] {
                    let button = IconButton::new(icon, format!("{name} {mark}"))
                        .size(CONTROL_H)
                        .icon_size(12.0)
                        .muted()
                        .tooltip("");
                    if ui.add(button).clicked() {
                        *value = stepped(*value, sign * step, min, max);
                        ui.data_mut(|d| d.remove::<String>(buffer_id));
                    }
                }
            }
            // The edit's own "changed" is about its text, not the value.
            response.flags.remove(egui::response::Flags::CHANGED);
            if *value != before {
                response.mark_changed();
                ui.ctx().request_repaint();
            }
            response
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_do_not_trail_float_noise_and_stay_in_range() {
        assert_eq!(stepped(0.1, 0.2, f64::MIN, f64::MAX), 0.3);
        assert_eq!(stepped(99.0, 5.0, 0.0, 100.0), 100.0);
        assert_eq!(stepped(0.0, -1.0, 0.0, 100.0), 0.0);
        assert_eq!(shown(1.0, Some(1)), "1.0");
        assert_eq!(shown(10000.0, None), "10000");
    }
}
