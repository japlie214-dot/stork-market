//! The palette applied to egui, so that nothing of egui's own look is left:
//! colors, the radius of 6, spacing, selection, scroll bars and text styles.

use egui::style::{ScrollStyle, Selection, WidgetVisuals};
use egui::{
    Color32, CornerRadius, FontFamily, FontId, Id, Margin, Shadow, Stroke, TextStyle, Theme, vec2,
};

use super::fonts;
use super::palette::{Palette, palette_for};

/// The radius of buttons, fields and menu rows.
pub const RADIUS: f32 = 6.0;
/// The radius of menus, popovers and dialogs, and of the window's panels.
pub const PANEL_RADIUS: f32 = 8.0;
/// The height of a button, field or select.
pub const CONTROL_H: f32 = 28.0;
/// The height of a menu's row.
pub const MENU_ROW_H: f32 = 30.0;
/// The toolbar's height (`titleBarHeight`), under the tabs.
pub const TOOLBAR_H: f32 = 44.0;
/// The tabs' strip on the window's top (`tabBarHeight`).
pub const TAB_BAR_H: f32 = 40.0;
/// The strip's grey between the toolbar and the panels, and between two of
/// them (`panelGap`).
pub const PANEL_GAP: f32 = 4.0;
/// The size of most text.
pub const TEXT: f32 = 13.0;
/// The size of notes, captions and section headings.
pub const SMALL: f32 = 12.0;

fn palette_id() -> Id {
    Id::unique("rustbar.palette")
}

/// The palette the window was last given; the dark theme's before any.
pub fn palette(ctx: &egui::Context) -> Palette {
    ctx.data(|d| d.get_temp(palette_id()))
        .unwrap_or_else(|| palette_for(true))
}

/// Gives egui the palette and the fonts. Cheap to call every frame: it does
/// nothing unless the palette changed. Call it before anything is drawn.
pub fn apply(ctx: &egui::Context, k: &Palette) {
    let current: Option<Palette> = ctx.data(|d| d.get_temp(palette_id()));
    if current == Some(*k) {
        return;
    }
    if current.is_none() {
        ctx.set_fonts(fonts::definitions());
    }
    ctx.data_mut(|d| d.insert_temp(palette_id(), *k));
    let theme = if k.dark { Theme::Dark } else { Theme::Light };
    ctx.style_mut_of(theme, |style| style_of(k, style));
    ctx.set_theme(theme);
}

fn widget(fill: Color32, stroke: Stroke, fg: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: stroke,
        corner_radius: CornerRadius::same(RADIUS as u8),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    }
}

fn style_of(k: &Palette, style: &mut egui::Style) {
    let text = k.text.to32();
    let line = Stroke::new(1.0, k.line.to32());
    let font = |size: f32, weight: u16| FontId::new(size, fonts::family(weight));
    style.text_styles = [
        (TextStyle::Small, font(11.0, 400)),
        (TextStyle::Body, font(TEXT, 400)),
        (TextStyle::Button, font(TEXT, 400)),
        (TextStyle::Heading, font(17.0, 600)),
        (TextStyle::Monospace, FontId::new(SMALL, FontFamily::Monospace)),
    ]
    .into();
    style.animation_time = 0.08;

    let s = &mut style.spacing;
    s.item_spacing = vec2(8.0, 6.0);
    s.button_padding = vec2(12.0, 4.0);
    s.interact_size = vec2(CONTROL_H, CONTROL_H);
    s.menu_margin = Margin::same(6);
    s.window_margin = Margin::same(16);
    s.icon_width = 16.0;
    s.icon_width_inner = 10.0;
    s.icon_spacing = 8.0;
    s.tooltip_width = 320.0;
    s.scroll = ScrollStyle {
        floating: true,
        bar_width: 9.0,
        floating_width: 5.0,
        floating_allocated_width: 0.0,
        handle_min_length: 28.0,
        bar_inner_margin: 2.0,
        bar_outer_margin: 2.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.0,
        active_handle_opacity: 0.22,
        interact_handle_opacity: 0.42,
        ..ScrollStyle::floating()
    };

    let i = &mut style.interaction;
    i.selectable_labels = false;
    i.multi_widget_text_select = false;
    i.tooltip_delay = 0.4;
    i.show_tooltips_only_when_still = false;

    let v = &mut style.visuals;
    v.dark_mode = k.dark;
    v.override_text_color = None;
    v.weak_text_color = Some(k.muted.to32());
    v.widgets.noninteractive = widget(k.bg.to32(), line, text);
    v.widgets.inactive = widget(k.field.to32(), Stroke::NONE, text);
    let over = if k.dark {
        k.chip.to32()
    } else {
        k.line.to32()
    };
    v.widgets.hovered = widget(over, Stroke::NONE, text);
    v.widgets.active = widget(over, Stroke::new(1.0, k.accent.to32()), text);
    v.widgets.open = widget(over, Stroke::NONE, text);
    v.selection = Selection {
        bg_fill: k.selection().to32(),
        stroke: Stroke::new(1.0, k.accent.to32()),
    };
    v.hyperlink_color = k.accent.to32();
    v.faint_bg_color = k.hover.to32();
    v.extreme_bg_color = k.field.to32();
    v.text_edit_bg_color = Some(k.field.to32());
    v.code.bg_color = k.field.to32();
    v.warn_fg_color = k.amber.to32();
    v.error_fg_color = k.down.to32();
    v.window_corner_radius = CornerRadius::same(PANEL_RADIUS as u8);
    v.menu_corner_radius = CornerRadius::same(PANEL_RADIUS as u8);
    let shade = |alpha: u8| Color32::from_black_alpha(alpha);
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 34,
        spread: 0,
        color: shade(if k.dark { 140 } else { 60 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: shade(if k.dark { 110 } else { 40 }),
    };
    v.window_fill = k.surface().to32();
    v.window_stroke = line;
    v.window_highlight_topmost = false;
    v.panel_fill = k.bg.to32();
    v.text_cursor.stroke = Stroke::new(1.5, text);
    v.button_frame = true;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.disabled_alpha = 0.4;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egui_takes_the_palette_of_the_theme_shown() {
        let ctx = egui::Context::default();
        for dark in [true, false, true] {
            let k = palette_for(dark);
            apply(&ctx, &k);
            assert_eq!(palette(&ctx), k);
            assert_eq!(ctx.theme() == Theme::Dark, dark);
            let style = ctx.global_style();
            assert_eq!(style.visuals.panel_fill, k.bg.to32());
            assert_eq!(style.visuals.selection.bg_fill, k.accent.alpha(0.3).to32());
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                CornerRadius::same(6)
            );
        }
    }
}
