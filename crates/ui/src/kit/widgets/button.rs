//! Buttons, with text and with an icon alone.

use egui::{
    Align2, Color32, CornerRadius, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, Widget,
    WidgetInfo, pos2, vec2,
};

use super::{focus_ring, hand, tooltip, wash};
use crate::kit::svg::Icon;
use crate::kit::theme::{self, CONTROL_H, RADIUS, TEXT};
use crate::kit::{icons, text};

/// How a button stands out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// A bordered field: the usual button.
    #[default]
    Secondary,
    /// The accent, for what a dialog is there to do.
    Primary,
    /// Nothing until pointed at, as in the toolbar.
    Ghost,
    /// Falling's color, for what deletes.
    Danger,
}

/// `ui.add(Button::new("保存").primary())`. The label is the accessible name.
#[must_use = "add it to a Ui"]
pub struct Button {
    label: String,
    name: Option<String>,
    icon: Option<Icon>,
    chevron: bool,
    kind: Kind,
    selected: Option<bool>,
    min_width: f32,
    height: f32,
    weight: Option<u16>,
    tooltip: Option<String>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            name: None,
            icon: None,
            chevron: false,
            kind: Kind::Secondary,
            selected: None,
            min_width: 0.0,
            height: CONTROL_H,
            weight: None,
            tooltip: None,
        }
    }

    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Self {
        self.kind(Kind::Primary)
    }

    pub fn ghost(self) -> Self {
        self.kind(Kind::Ghost)
    }

    pub fn danger(self) -> Self {
        self.kind(Kind::Danger)
    }

    /// An icon before the text.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A small chevron after the text: a press opens something.
    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }

    /// A button that stays on: tinted with the accent while `on`.
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = Some(on);
        self
    }

    /// The accessible name, when the text alone does not say what it does.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn weight(mut self, weight: u16) -> Self {
        self.weight = Some(weight);
        self
    }

    pub fn tooltip(mut self, tip: impl Into<String>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }
}

impl Widget for Button {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let weight = self.weight.unwrap_or(match self.kind {
            Kind::Primary => 600,
            _ => 400,
        });
        let pad = if self.kind == Kind::Ghost { 8.0 } else { 14.0 };
        let galley = text::layout(ui.painter(), &self.label, TEXT, weight, Color32::WHITE);
        let icon_w = match (&self.icon, self.label.is_empty()) {
            (Some(_), false) => 22.0,
            (Some(_), true) => 16.0,
            (None, _) => 0.0,
        };
        let chevron_w = if self.chevron { 16.0 } else { 0.0 };
        let content = galley.size().x + icon_w + chevron_w;
        let size = vec2((content + 2.0 * pad).max(self.min_width), self.height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let name = self.name.as_deref().unwrap_or(&self.label);
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.selected {
            Some(on) => WidgetInfo::selected(Role::Button, enabled, on, name),
            None => WidgetInfo::labeled(Role::Button, enabled, name),
        });
        let response = hand(response);
        if ui.is_rect_visible(rect) {
            let down = response.is_pointer_button_down_on();
            let over = response.hovered() && enabled;
            let on = self.selected == Some(true);
            let (fill, border, ink) = match self.kind {
                Kind::Primary => {
                    let fill = if down {
                        k.accent_pressed()
                    } else if over {
                        k.accent_hover()
                    } else {
                        k.accent
                    };
                    (fill.to32(), Color32::TRANSPARENT, Color32::WHITE)
                }
                Kind::Danger => {
                    let fill = if down {
                        k.down.mix(crate::kit::color::Color::BLACK, 0.12)
                    } else if over {
                        k.down.mix(crate::kit::color::Color::WHITE, 0.1)
                    } else {
                        k.down
                    };
                    (fill.to32(), Color32::TRANSPARENT, Color32::WHITE)
                }
                Kind::Secondary => {
                    let fill = if down {
                        k.field.mix(k.text.opaque(), 0.12)
                    } else if over {
                        k.field.mix(k.text.opaque(), 0.06)
                    } else {
                        k.field
                    };
                    let ink = if on { k.accent } else { k.text };
                    let fill = if on { k.chosen } else { fill };
                    (fill.to32(), k.line.to32(), ink.to32())
                }
                Kind::Ghost => {
                    let fill = if on {
                        k.chosen.to32()
                    } else {
                        wash(&response, &k)
                    };
                    let ink = if on { k.accent } else { k.text };
                    (fill, Color32::TRANSPARENT, ink.to32())
                }
            };
            let radius = CornerRadius::same(RADIUS as u8);
            let painter = ui.painter();
            painter.rect(
                rect,
                radius,
                fill,
                Stroke::new(1.0, border),
                StrokeKind::Inside,
            );
            let mut x = rect.center().x - content / 2.0;
            if let Some(icon) = self.icon {
                let at = egui::Rect::from_center_size(pos2(x + 8.0, rect.center().y), Vec2::splat(16.0));
                icon.paint(painter, at, ink);
                x += icon_w;
            }
            let w = galley.size().x;
            let laid = text::layout(painter, &self.label, TEXT, weight, ink);
            text::galley(painter, pos2(x, rect.center().y), Align2::LEFT_CENTER, laid, ink);
            if self.chevron {
                let at = egui::Rect::from_center_size(
                    pos2(x + w + 10.0, rect.center().y + 0.5),
                    Vec2::splat(12.0),
                );
                icons::MORE_CHEVRON.paint(painter, at, k.muted);
            }
            if response.has_focus() {
                focus_ring(painter, rect, RADIUS, &k);
            }
        }
        match self.tooltip {
            Some(tip) => tooltip::tooltip(response, &tip),
            None => response,
        }
    }
}

/// A square button that is an icon alone, named `name`, which its tooltip
/// says too unless another is given.
#[must_use = "add it to a Ui"]
pub struct IconButton {
    icon: Icon,
    name: String,
    tooltip: Option<String>,
    size: f32,
    icon_size: f32,
    on: Option<bool>,
    muted: bool,
    color: Option<Color32>,
    radius: f32,
}

impl IconButton {
    pub fn new(icon: Icon, name: impl Into<String>) -> IconButton {
        IconButton {
            icon,
            name: name.into(),
            tooltip: None,
            size: CONTROL_H,
            icon_size: 16.0,
            on: None,
            muted: false,
            color: None,
            radius: RADIUS,
        }
    }

    /// The tooltip, when it says more than the name. "" shows none.
    pub fn tooltip(mut self, tip: impl Into<String>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// The icon's size; above 20 it is drawn fine.
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = size;
        self
    }

    /// A toggle: tinted with the accent while `on`.
    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    /// In the muted text's color until pointed at.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// The icon's color, whatever the state.
    pub fn color(mut self, color: impl Into<Color32>) -> Self {
        self.color = Some(color.into());
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }
}

impl Widget for IconButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = theme::palette(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(self.size), Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.on {
            Some(on) => WidgetInfo::selected(Role::Button, enabled, on, &self.name),
            None => WidgetInfo::labeled(Role::Button, enabled, &self.name),
        });
        let response = hand(response);
        if ui.is_rect_visible(rect) {
            let on = self.on == Some(true);
            let over = response.hovered() && enabled;
            let fill = if on {
                k.chosen.to32()
            } else {
                wash(&response, &k)
            };
            let ink = self.color.unwrap_or_else(|| {
                if on {
                    k.accent.to32()
                } else if self.muted && !over {
                    k.muted.to32()
                } else {
                    k.text.to32()
                }
            });
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(self.radius as u8), fill);
            let icon = if self.icon_size > 20.0 {
                self.icon.fine()
            } else {
                self.icon
            };
            icon.paint(
                painter,
                egui::Rect::from_center_size(rect.center(), Vec2::splat(self.icon_size)),
                ink,
            );
            if response.has_focus() {
                focus_ring(painter, rect, self.radius, &k);
            }
        }
        match self.tooltip.as_deref() {
            Some("") => response,
            Some(tip) => tooltip::tooltip(response, tip),
            None => tooltip::tooltip(response, &self.name),
        }
    }
}
