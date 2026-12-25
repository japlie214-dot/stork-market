//! icons.go's drawing: a coin's picture, a stock's logo, a future's badge, a
//! Gate leveraged token's tracked market with its leverage, or until a picture
//! is in, or with none to be had, the first letter of its code on a disc.

use std::{collections::HashMap, sync::Arc};

use egui::{Align2, Color32, CornerRadius, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, epaint::RectShape, pos2, vec2};
use rb_core::icons::{IconImage, IconKind, disc_color, initial};
use rb_lang::t;
use rb_ui::kit::{Color, text, theme};

use crate::app::App;

#[derive(Default)]
pub struct IconUi {
    /// The textures made of the icons, and which picture each was made of.
    textures: HashMap<String, (Arc<IconImage>, TextureHandle)>,
}

fn texture(app: &mut App, ui: &Ui, key: &str) -> Option<TextureHandle> {
    let image = app.m.icon(key)?;
    if let Some((of, texture)) = app.icons.textures.get(key)
        && Arc::ptr_eq(of, &image)
    {
        return Some(texture.clone());
    }
    let pixels = egui::ColorImage::from_rgba_unmultiplied([image.w, image.h], &image.rgba);
    let texture = ui.ctx().load_texture(format!("icon-{key}"), pixels, TextureOptions::LINEAR);
    // the ones the cache dropped go with their textures
    app.icons.textures.retain(|k, _| app.m.icons.bitmaps.contains_key(k));
    app.icons.textures.insert(key.into(), (image, texture.clone()));
    Some(texture)
}

/// Black or white, whichever reads on `bg`.
fn on(bg: Color32) -> Color32 {
    let light = 299 * u32::from(bg.r()) + 587 * u32::from(bg.g()) + 114 * u32::from(bg.b()) > 160_000;
    if light { Color32::from_rgb(0x1e, 0x22, 0x2d) } else { Color32::WHITE }
}

fn words(ui: &Ui, at: egui::Pos2, s: &str, size: f32, color: Color32) {
    text::paint(ui.painter(), at, Align2::CENTER_CENTER, s, size, 700, Color::from32(color));
}

fn disc(ui: &Ui, rect: Rect, color: Color32, s: &str, font: f32) {
    ui.painter().circle_filled(rect.center(), rect.width() / 2.0, color);
    words(ui, rect.center(), s, font, on(color));
}

fn letter(ui: &Ui, rect: Rect, coin: &str) {
    let c = disc_color(coin);
    disc(ui, rect, Color32::from_rgb(c.r, c.g, c.b), &initial(coin), (rect.width() * 0.5).floor());
}

fn picture(ui: &Ui, rect: Rect, texture: &TextureHandle, ring: bool) {
    let round = CornerRadius::same((rect.width() / 2.0).round().min(255.0) as u8);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().add(RectShape::filled(rect, round, Color32::WHITE).with_texture(texture.id(), uv));
    if ring {
        let dark = theme::palette(ui.ctx()).dark;
        let edge = if dark { Color32::from_white_alpha(41) } else { Color32::from_black_alpha(20) };
        ui.painter().rect_stroke(rect, round, Stroke::new(1.0, edge), StrokeKind::Inside);
    }
}

/// `sym`'s icon, `size` across, its middle at `center`.
pub fn paint(app: &mut App, ui: &Ui, center: egui::Pos2, size: f32, sym: &str) {
    let rect = Rect::from_center_size(center, vec2(size, size));
    if sym.is_empty() || !ui.is_rect_visible(rect) {
        return;
    }
    let spec = app.m.icon_spec(sym);
    match spec.kind {
        IconKind::Letter => letter(ui, rect, &spec.key),
        IconKind::Badge => {
            let color = egui::Color32::from_hex(&spec.color).unwrap_or(Color32::GRAY);
            let words = t(&spec.text);
            let font = size * match words.chars().count() {
                1 => 0.5,
                2 => 0.4,
                _ => 0.34,
            };
            disc(ui, rect, color, &words, (font * 2.0).round() / 2.0);
        }
        IconKind::Logo => match texture(app, ui, &spec.key) {
            Some(tex) => picture(ui, rect, &tex, spec.ring),
            None => letter(ui, rect, &spec.fallback),
        },
        IconKind::Leveraged => {
            match texture(app, ui, &spec.key) {
                Some(tex) => picture(ui, rect, &tex, false),
                None => letter(ui, rect, &spec.fallback),
            }
            // its leverage on a tag in the corner, rising's color for a long one
            let k = theme::palette(ui.ctx());
            let color = if spec.tag.ends_with('S') { k.down } else { k.up }.to32();
            let h = (size * 0.52).max(11.0);
            let font = (size * 0.3).floor().max(8.0);
            let w = h.max(spec.tag.len() as f32 * font * 0.6 + 4.0);
            let tag = Rect::from_min_max(rect.max + vec2(1.0 - w, 1.0 - h), rect.max + vec2(1.0, 1.0));
            ui.painter().rect_filled(tag, h / 2.0, color);
            words(ui, tag.center(), &spec.tag, font, on(color));
        }
    }
}
