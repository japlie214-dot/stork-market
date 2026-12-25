//! The color well of `drawing_color.go`: TradingView's swatches, the colors
//! the user added, a custom mix, and the opacity.

use egui::{
    Color32, CornerRadius, Mesh, Painter, Popup, PopupCloseBehavior, Rect, Response, Role, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::button::{Button, IconButton};
use super::field::TextField;
use super::slider::Slider;
use super::tooltip::{surface_frame, tooltip};
use super::{focus_ring, hand, keep_arrows, take_key};
use crate::kit::color::Color;
use crate::kit::theme::{self, SMALL};
use crate::kit::{icons, text};

/// The swatches, a column per hue (`drawingSwatches`).
pub const SWATCHES: [[u32; 10]; 8] = [
    [
        0xFFFFFF, 0xD1D4DC, 0xB2B5BE, 0x9598A1, 0x787B86, 0x5D606B, 0x434651, 0x2A2E39, 0x131722,
        0x000000,
    ],
    [
        0xF23645, 0xFF9800, 0xFFEB3B, 0x4CAF50, 0x089981, 0x00BCD4, 0x2962FF, 0x673AB7, 0x9C27B0,
        0xE91E63,
    ],
    [
        0xFCCBCE, 0xFFE0B2, 0xFFF9C4, 0xC8E6C9, 0xACE5DC, 0xB2EBF2, 0xBBDEFB, 0xD1C4E9, 0xE1BEE7,
        0xF8BBD0,
    ],
    [
        0xF9A7AD, 0xFFCC80, 0xFFF59D, 0xA5D6A7, 0x70CCBD, 0x80DEEA, 0x90CAF9, 0xB39DDB, 0xCE93D8,
        0xF48FB1,
    ],
    [
        0xF77C85, 0xFFB74D, 0xFFF176, 0x81C784, 0x42BDA8, 0x4DD0E1, 0x64B5F6, 0x9575CD, 0xBA68C8,
        0xF06292,
    ],
    [
        0xF7525F, 0xFFA726, 0xFFEE58, 0x66BB6A, 0x22AB94, 0x26C6DA, 0x42A5F5, 0x7E57C2, 0xAB47BC,
        0xEC407A,
    ],
    [
        0xB22833, 0xF57C00, 0xFBC02D, 0x388E3C, 0x056656, 0x0097A7, 0x1848CC, 0x512DA8, 0x7B1FA2,
        0xC2185B,
    ],
    [
        0x801922, 0xE65100, 0xF57F17, 0x1B5E20, 0x00332A, 0x006064, 0x0C3299, 0x311B92, 0x4A148C,
        0x880E4F,
    ],
];

const SWATCH: f32 = 22.0;
const GAP: f32 = 6.0;
/// Ten swatches and the gaps between them.
const WIDE: f32 = 10.0 * SWATCH + 9.0 * GAP;

/// The custom mix being made, kept while the panel is up.
#[derive(Clone, Copy)]
struct Mixing {
    /// Hue, saturation and value, 0 to 1: the hue is kept where a grey has
    /// none of its own.
    hsv: [f32; 3],
    before: Color,
    /// The pass it was last shown in.
    pass: u64,
}

/// A well showing `color`, opening the panel. The response is marked changed
/// when the color is.
///
/// ```ignore
/// ColorPicker::new(&mut color, "颜色").custom(&mut settings.draw_colors).show(ui);
/// ```
#[must_use = "show it"]
pub struct ColorPicker<'a> {
    color: &'a mut Color,
    name: String,
    custom: Option<&'a mut Vec<Color>>,
    opacity: bool,
    pen: bool,
}

/// What the custom mix did this frame, for a caller whose color may be unset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PanelEvent {
    #[default]
    None,
    /// The custom mix was opened: the color is still as it was.
    CustomOpened,
    /// 取消: the color is back to what it was.
    CustomCancelled,
}

impl<'a> ColorPicker<'a> {
    pub fn new(color: &'a mut Color, name: impl Into<String>) -> ColorPicker<'a> {
        ColorPicker {
            color,
            name: name.into(),
            custom: None,
            opacity: true,
            pen: false,
        }
    }

    /// The colors the user added, shown under the swatches and added to.
    pub fn custom(mut self, colors: &'a mut Vec<Color>) -> Self {
        self.custom = Some(colors);
        self
    }

    /// No opacity slider.
    pub fn opaque(mut self) -> Self {
        self.opacity = false;
        self
    }

    /// A pen over a line of the color (the drawing bar's).
    pub fn pen(mut self) -> Self {
        self.pen = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        self.show_events(ui).0
    }

    /// As [`ColorPicker::show`], telling what the custom mix did.
    pub fn show_events(self, ui: &mut Ui) -> (Response, PanelEvent) {
        let k = theme::palette(ui.ctx());
        let pen = self.pen;
        let size = if pen { vec2(36.0, 32.0) } else { Vec2::splat(28.0) };
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        let enabled = ui.is_enabled();
        let hex = self.color.to_hex();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ColorWell, enabled, &self.name);
            info.current_text_value = Some(hex.clone());
            info
        });
        response = tooltip(hand(response), &self.name);
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if response.hovered() && enabled {
                painter.rect_filled(rect, CornerRadius::same(4), k.hover.to32());
            }
            let chip = if pen {
                let icon = Rect::from_min_size(pos2(rect.center().x - 11.0, rect.top() + 2.0), Vec2::splat(22.0));
                icons::EDIT.paint(painter, icon, k.text.to32());
                Rect::from_min_size(pos2(rect.center().x - 14.0, rect.bottom() - 6.0), vec2(28.0, 4.0))
            } else {
                rect.shrink(4.0)
            };
            checkers(painter, chip, 5.0);
            painter.rect_filled(chip, CornerRadius::same(2), self.color.to32());
            if !pen {
                painter.rect_stroke(
                    chip,
                    CornerRadius::same(2),
                    Stroke::new(1.0, k.line.to32()),
                    StrokeKind::Inside,
                );
            }
            if response.has_focus() {
                focus_ring(painter, rect, 4.0, &k);
            }
        }
        let before = *self.color;
        let (color, custom, opacity) = (self.color, self.custom, self.opacity);
        let mut event = PanelEvent::None;
        Popup::from_toggle_button_response(&response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .accessible_name(&self.name)
            .frame(surface_frame(ui.ctx(), 14))
            .gap(4.0)
            .show(|ui| event = panel(ui, color, custom, opacity));
        if *color != before {
            response.mark_changed();
            ui.ctx().request_repaint();
        }
        (response, event)
    }
}

/// The panel alone, for a button of the app's own (the drawing bar's pen).
pub fn panel(ui: &mut Ui, color: &mut Color, custom: Option<&mut Vec<Color>>, opacity: bool) -> PanelEvent {
    let k = theme::palette(ui.ctx());
    ui.set_width(WIDE);
    ui.spacing_mut().item_spacing = vec2(GAP, 12.0);
    let id = ui.scope_id().with("mixing");
    let pass = ui.ctx().cumulative_pass_nr();
    // A mix left as the panel closed is not taken up again.
    let mixing: Option<Mixing> = ui
        .data(|d| d.get_temp::<Mixing>(id))
        .filter(|m| m.pass + 2 > pass);
    if let Some(mut mix) = mixing {
        let done = custom_mix(ui, color, &mut mix);
        mix.pass = pass;
        match done {
            None => {
                ui.data_mut(|d| d.insert_temp(id, mix));
            }
            Some(add) => {
                if add {
                    if let Some(colors) = custom {
                        let solid = color.opaque();
                        if !colors.contains(&solid) {
                            colors.push(solid);
                        }
                    }
                } else {
                    *color = mix.before;
                }
                ui.data_mut(|d| d.remove::<Mixing>(id));
                if !add {
                    return PanelEvent::CustomCancelled;
                }
            }
        }
        return PanelEvent::None;
    }
    let mut event = PanelEvent::None;
    let alpha = color.a;
    let mut choose = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        for (i, row) in SWATCHES.iter().enumerate() {
            if i == 2 {
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                for &hex in row {
                    if swatch(ui, Color::hex(hex), *color) {
                        choose = Some(Color::hex(hex));
                    }
                }
            });
        }
    });
    line(ui);
    ui.horizontal_wrapped(|ui| {
        if let Some(colors) = custom.as_deref() {
            for &c in colors {
                if swatch(ui, c.opaque(), *color) {
                    choose = Some(c);
                }
            }
        }
        let add = IconButton::new(icons::PLUS, rb_lang::t("自定义颜色"))
            .size(SWATCH)
            .icon_size(18.0)
            .radius(3.0);
        if ui.add(add).clicked() {
            let mix = Mixing {
                hsv: to_hsv(*color),
                before: *color,
                pass,
            };
            event = PanelEvent::CustomOpened;
            ui.data_mut(|d| d.insert_temp(id, mix));
        }
    });
    if let Some(c) = choose {
        *color = Color { a: alpha, ..c };
    }
    if opacity {
        ui.label(text::rich(rb_lang::t("不透明度"), SMALL, 400, k.muted));
        opacity_row(ui, color);
    }
    event
}

fn line(ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(WIDE, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, k.line.to32());
}

/// Returns whether it was picked.
fn swatch(ui: &mut Ui, c: Color, current: Color) -> bool {
    let k = theme::palette(ui.ctx());
    let label = format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(SWATCH), Sense::click());
    let on = current.opaque() == c.opaque();
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, &label));
    let response = tooltip(hand(response), &label);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(2), c.to32());
    // A swatch the color of the panel still shows its edge.
    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0, k.line.alpha(0.5).to32()),
        StrokeKind::Inside,
    );
    if on {
        painter.rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(5),
            Stroke::new(2.0, k.text.to32()),
            StrokeKind::Inside,
        );
    }
    if response.hovered() && !on {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(4),
            Stroke::new(1.0, k.muted.to32()),
            StrokeKind::Inside,
        );
    }
    if response.has_focus() {
        focus_ring(painter, rect.expand(3.0), 5.0, &k);
    }
    response.clicked()
}

/// The checks that show through a translucent color.
pub fn checkers(painter: &Painter, r: Rect, size: f32) {
    painter.rect_filled(r, 0.0, Color32::WHITE);
    let grey = Color32::from_rgb(180, 180, 180);
    let (mut y, mut row) = (r.top(), 0);
    while y < r.bottom() - 0.01 {
        let (mut x, mut col) = (r.left(), 0);
        while x < r.right() - 0.01 {
            if (row + col) % 2 == 0 {
                let cell = Rect::from_min_max(
                    pos2(x, y),
                    pos2((x + size).min(r.right()), (y + size).min(r.bottom())),
                );
                painter.rect_filled(cell, 0.0, grey);
            }
            x += size;
            col += 1;
        }
        y += size;
        row += 1;
    }
}

fn opacity_row(ui: &mut Ui, color: &mut Color) {
    let k = theme::palette(ui.ctx());
    let mut percent = (f64::from(color.a) * 100.0 / 255.0).round();
    let before = percent;
    let solid = color.opaque();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add(
            Slider::new(&mut percent, 0.0..=100.0, rb_lang::t("不透明度"))
                .step(1.0)
                .width(WIDE - 82.0)
                .track(move |painter, track| {
                    checkers(painter, track, 5.0);
                    let mut mesh = Mesh::default();
                    let clear = solid.alpha(0.0).to32();
                    for (pos, c) in [
                        (track.left_top(), clear),
                        (track.right_top(), solid.to32()),
                        (track.right_bottom(), solid.to32()),
                        (track.left_bottom(), clear),
                    ] {
                        mesh.colored_vertex(pos, c);
                    }
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    painter.add(Shape::mesh(mesh));
                    painter.rect_stroke(
                        track,
                        CornerRadius::same(2),
                        Stroke::new(1.0, k.muted.to32()),
                        StrokeKind::Outside,
                    );
                }),
        );
        let id = ui.scope_id().with("percent");
        let mut typed: String = ui
            .data(|d| d.get_temp(id))
            .unwrap_or_else(|| format!("{percent:.0}"));
        let out = TextField::new(&mut typed, rb_lang::t("不透明度百分比"))
            .width(46.0)
            .show(ui);
        if out.response.changed()
            && let Ok(v) = typed.trim().parse::<f64>()
            && (0.0..=100.0).contains(&v)
        {
            percent = v.round();
        }
        if out.response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, typed));
        } else {
            ui.data_mut(|d| d.remove::<String>(id));
        }
        ui.label(text::rich("%", SMALL, 400, k.muted));
    });
    if percent != before {
        *color = solid.alpha((percent / 100.0) as f32);
    }
}

/// The square of saturation and value, the hue bar and the code; `Some(true)`
/// adds the color, `Some(false)` puts the old one back.
fn custom_mix(ui: &mut Ui, color: &mut Color, mix: &mut Mixing) -> Option<bool> {
    let k = theme::palette(ui.ctx());
    let [mut h, mut s, mut v] = mix.hsv;
    let before = [h, s, v];

    // Saturation across, value down.
    let (square, response) = ui.allocate_exact_size(vec2(WIDE, 150.0), Sense::click_and_drag());
    keep_arrows(ui, &response, true, true);
    if let Some(at) = response.interact_pointer_pos() {
        s = ((at.x - square.left()) / square.width()).clamp(0.0, 1.0);
        v = 1.0 - ((at.y - square.top()) / square.height()).clamp(0.0, 1.0);
        response.request_focus();
    }
    if response.has_focus() {
        for (key, ds, dv) in [
            (egui::Key::ArrowLeft, -0.02, 0.0),
            (egui::Key::ArrowRight, 0.02, 0.0),
            (egui::Key::ArrowUp, 0.0, 0.02),
            (egui::Key::ArrowDown, 0.0, -0.02),
        ] {
            if take_key(ui, key) {
                s = (s + ds as f32).clamp(0.0, 1.0);
                v = (v + dv as f32).clamp(0.0, 1.0);
            }
        }
    }
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ColorWell, true, rb_lang::t("自定义颜色"));
        info.current_text_value = Some(color.to_hex());
        info
    });
    const N: u32 = 24;
    let mut mesh = Mesh::default();
    for j in 0..=N {
        for i in 0..=N {
            let (x, y) = (i as f32 / N as f32, j as f32 / N as f32);
            mesh.colored_vertex(
                pos2(
                    square.left() + x * square.width(),
                    square.top() + y * square.height(),
                ),
                from_hsv([h, x, 1.0 - y], 255).to32(),
            );
        }
    }
    for j in 0..N {
        for i in 0..N {
            let a = j * (N + 1) + i;
            mesh.add_triangle(a, a + 1, a + N + 2);
            mesh.add_triangle(a, a + N + 2, a + N + 1);
        }
    }
    let painter = ui.painter();
    painter.add(Shape::mesh(mesh));
    let knob = pos2(
        square.left() + s * square.width(),
        square.top() + (1.0 - v) * square.height(),
    );
    painter.circle_stroke(knob, 6.0, Stroke::new(2.0, Color32::WHITE));
    painter.circle_stroke(knob, 7.5, Stroke::new(1.0, Color32::from_black_alpha(120)));
    if response.has_focus() {
        focus_ring(painter, square.expand(2.0), 2.0, &k);
    }

    // The hue bar.
    let mut hue = f64::from(h) * 360.0;
    let was = hue;
    ui.add(
        Slider::new(&mut hue, 0.0..=360.0, "Hue")
            .step(1.0)
            .width(WIDE)
            .track(|painter, track| {
                let mut mesh = Mesh::default();
                for i in 0..=6u32 {
                    let x = track.left() + track.width() * i as f32 / 6.0;
                    let c = from_hsv([i as f32 / 6.0, 1.0, 1.0], 255).to32();
                    mesh.colored_vertex(pos2(x, track.top()), c);
                    mesh.colored_vertex(pos2(x, track.bottom()), c);
                }
                for i in 0..6u32 {
                    let a = 2 * i;
                    mesh.add_triangle(a, a + 2, a + 3);
                    mesh.add_triangle(a, a + 3, a + 1);
                }
                painter.add(Shape::mesh(mesh));
            }),
    );
    if hue != was {
        h = (hue / 360.0) as f32;
    }
    mix.hsv = [h, s, v];
    if mix.hsv != before {
        *color = from_hsv(mix.hsv, color.a);
    }

    let code_id = ui.scope_id().with("code");
    let mut code: String = ui
        .data(|d| d.get_temp(code_id))
        .unwrap_or_else(|| color.opaque().to_hex());
    let mut done = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let out = TextField::new(&mut code, "Hex")
            .width(90.0)
            .char_limit(7)
            .monospace()
            .show(ui);
        if out.response.changed()
            && let Some(c) = Color::parse(code.trim())
        {
            *color = Color { a: color.a, ..c };
            mix.hsv = to_hsv(*color);
        }
        if out.response.has_focus() {
            ui.data_mut(|d| d.insert_temp(code_id, code.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(code_id));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(Button::new(rb_lang::t("添加颜色")).primary())
                .clicked()
            {
                done = Some(true);
            }
            if ui.add(Button::new(rb_lang::t("取消"))).clicked() {
                done = Some(false);
            }
        });
    });
    done
}

fn to_hsv(c: Color) -> [f32; 3] {
    let (r, g, b) = (
        f32::from(c.r) / 255.0,
        f32::from(c.g) / 255.0,
        f32::from(c.b) / 255.0,
    );
    let max = r.max(g).max(b);
    let span = max - r.min(g).min(b);
    let h = if span == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if max == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    [h / 6.0, if max == 0.0 { 0.0 } else { span / max }, max]
}

fn from_hsv([h, s, v]: [f32; 3], alpha: u8) -> Color {
    let channel = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        let f = v - v * s * k.min(4.0 - k).clamp(0.0, 1.0);
        (f * 255.0).round() as u8
    };
    Color::from_rgba8(channel(5.0), channel(3.0), channel(1.0), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_swatch_survives_the_trip_through_hsv() {
        for &hex in SWATCHES.iter().flatten() {
            let c = Color::hex(hex);
            assert_eq!(from_hsv(to_hsv(c), 255), c, "{hex:06X}");
        }
        assert_eq!(from_hsv([1.0, 1.0, 1.0], 255), Color::hex(0xFF0000));
    }
}
