//! Menus: drop-down and context menus with icons, check marks, shortcuts,
//! separators and sub-menus. The opening, closing, sub-menus and arrow keys
//! are egui's; the rows are the kit's.
//!
//! ```ignore
//! menu::context_menu(&response, |ui| {
//!     if ui.add(MenuItem::new("复制").icon(icons::COPY).shortcut("Ctrl+C")).clicked() { .. }
//!     menu::separator(ui);
//!     menu::submenu(ui, "周期", None, |ui| { .. });
//! });
//! ```

use egui::containers::menu::SubMenu;
use egui::{
    Align2, CornerRadius, Id, InnerResponse, Key, Modifiers, Popup, Response, Role,
    Sense, Shape, Ui, Vec2, Widget, WidgetInfo, pos2, vec2,
};

use crate::kit::svg::Icon;
use crate::kit::theme::{self, MENU_ROW_H, SMALL, TEXT};
use crate::kit::{icons, text};

const PAD: f32 = 10.0;
const SLOT: f32 = 26.0;
const MIN_WIDTH: f32 = 168.0;

/// One row of a menu. A click closes the menu unless [`MenuItem::keep_open`].
/// The label is its accessible name.
#[must_use = "add it to a Ui"]
pub struct MenuItem {
    label: String,
    icon: Option<Icon>,
    shortcut: String,
    checked: Option<bool>,
    danger: bool,
    keep_open: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            shortcut: String::new(),
            checked: None,
            danger: false,
            keep_open: false,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The keys that do the same, shown greyed on the right.
    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = keys.into();
        self
    }

    /// A check mark while `on`, and the room for it while not.
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// In falling's color, for what deletes.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// The menu stays up after a click, as for a list of switches.
    pub fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }
}

impl Widget for MenuItem {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let ink = if self.danger { k.down } else { k.text };
        let label = text::layout(ui.painter(), &self.label, TEXT, 400, ink);
        let keys = (!self.shortcut.is_empty())
            .then(|| text::layout(ui.painter(), &self.shortcut, SMALL, 400, k.muted));
        let slot = if self.icon.is_some() || self.checked.is_some() {
            SLOT
        } else {
            0.0
        };
        // An icon takes the slot, so a check mark goes on the right.
        let mark_right = self.icon.is_some() && self.checked == Some(true);
        let width = PAD * 2.0
            + slot
            + label.size().x
            + keys.as_ref().map_or(0.0, |g| 28.0 + g.size().x)
            + if mark_right { 24.0 } else { 0.0 };
        let (rect, response) =
            ui.allocate_at_least(vec2(width.max(MIN_WIDTH), MENU_ROW_H), Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.checked {
            Some(on) => WidgetInfo::selected(Role::MenuItemCheckBox, enabled, on, &self.label),
            None => WidgetInfo::labeled(Role::MenuItem, enabled, &self.label),
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if enabled && (response.hovered() || response.has_focus()) {
                painter.rect_filled(rect, CornerRadius::same(4), k.hover.to32());
            }
            let y = rect.center().y;
            let mark = egui::Rect::from_center_size(
                pos2(rect.left() + PAD + 8.0, y),
                Vec2::splat(16.0),
            );
            match (self.icon, self.checked) {
                (Some(icon), _) => icon.paint(painter, mark, ink),
                (None, Some(true)) => icons::CHECK.paint(painter, mark, k.accent),
                _ => {}
            }
            if mark_right {
                let at = egui::Rect::from_center_size(
                    pos2(rect.right() - PAD - 7.0, y),
                    Vec2::splat(14.0),
                );
                icons::CHECK.paint(painter, at, k.accent);
            }
            text::galley(
                painter,
                pos2(rect.left() + PAD + slot, y),
                Align2::LEFT_CENTER,
                label,
                ink,
            );
            if let Some(keys) = keys {
                text::galley(
                    painter,
                    pos2(
                        rect.right() - PAD - if mark_right { 24.0 } else { 0.0 },
                        y,
                    ),
                    Align2::RIGHT_CENTER,
                    keys,
                    k.muted,
                );
            }
        }
        if response.clicked() && !self.keep_open {
            ui.close();
        }
        response
    }
}

/// A row that opens a menu beside it, under the pointer or by → and Enter.
pub fn submenu<R>(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    content: impl FnOnce(&mut Ui) -> R,
) -> Response {
    let k = theme::palette(ui.ctx());
    let laid = text::layout(ui.painter(), label, TEXT, 400, k.text);
    let slot = if icon.is_some() { SLOT } else { 0.0 };
    let width = PAD * 2.0 + slot + laid.size().x + 28.0;
    let (rect, response) =
        ui.allocate_at_least(vec2(width.max(MIN_WIDTH), MENU_ROW_H), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::MenuItem, enabled, label));
    let back = ui.painter().add(Shape::Noop);
    let painter = ui.painter();
    let y = rect.center().y;
    if let Some(icon) = icon {
        let at = egui::Rect::from_center_size(pos2(rect.left() + PAD + 8.0, y), Vec2::splat(16.0));
        icon.paint(painter, at, k.text);
    }
    text::galley(
        painter,
        pos2(rect.left() + PAD + slot, y),
        Align2::LEFT_CENTER,
        laid,
        k.text,
    );
    let chevron = egui::Rect::from_center_size(pos2(rect.right() - PAD - 6.0, y), Vec2::splat(12.0));
    icons::CHEVRON.paint(painter, chevron, k.muted);
    let open = SubMenu::new().show(ui, &response, content).is_some();
    if enabled && (response.hovered() || response.has_focus() || open) {
        ui.painter().set(
            back,
            Shape::rect_filled(rect, CornerRadius::same(4), k.hover.to32()),
        );
    }
    response
}

/// A line between groups of rows.
pub fn separator(ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_at_least(vec2(1.0, 7.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(4.0),
        rect.center().y,
        egui::Stroke::new(1.0, k.line.to32()),
    );
}

/// A group's name over its rows.
pub fn header(ui: &mut Ui, label: &str) {
    let k = theme::palette(ui.ctx());
    let laid = text::layout(ui.painter(), label, SMALL, 600, k.muted);
    let (rect, response) = ui.allocate_at_least(vec2(laid.size().x + PAD * 2.0, 24.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label));
    text::galley(
        ui.painter(),
        pos2(rect.left() + PAD, rect.center().y),
        Align2::LEFT_CENTER,
        laid,
        k.muted,
    );
}

/// A menu dropped under `button`, opened by its click. `name` is the menu's
/// accessible name.
pub fn menu<R>(
    button: &Response,
    name: &str,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<InnerResponse<R>> {
    Popup::menu(button)
        .accessible_name(name)
        .gap(4.0)
        .show(content)
}

/// The menu of a right click on `response`, or of Shift+F10 while it has the
/// keyboard.
pub fn context_menu<R>(
    response: &Response,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<InnerResponse<R>> {
    let ctx = response.ctx.clone();
    let id: Id = Popup::default_response_id(response);
    let flag = id.with("by-keyboard");
    let mut keyboard: bool = ctx.data(|d| d.get_temp(flag)).unwrap_or(false);
    if response.has_focus() && ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10)) {
        keyboard = true;
        Popup::open_id(&ctx, id);
    }
    if response.secondary_clicked() || !Popup::is_id_open(&ctx, id) {
        keyboard = false;
    }
    ctx.data_mut(|d| d.insert_temp(flag, keyboard));
    let popup = if keyboard {
        // By the keyboard it opens at the control, not at the pointer.
        Popup::menu(response)
            .open_memory(None)
            .at_position(response.rect.left_bottom())
    } else {
        Popup::context_menu(response)
    };
    popup.show(content)
}

