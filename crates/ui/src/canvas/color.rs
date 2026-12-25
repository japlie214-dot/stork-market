//! The few colour rules painting needs; the palette is the theme's.

use eframe::egui::Color32;

/// `c` with its alpha set to `a` of one (set, not multiplied).
pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// A colour's lightness, 0 black to 1 white.
pub fn luma(c: Color32) -> f64 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    (0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64) / 255.0
}

/// Text that reads on a label filled with `c`.
pub fn on_color(c: Color32) -> Color32 {
    if luma(c) > 0.62 {
        Color32::from_rgb(0x13, 0x17, 0x22)
    } else {
        Color32::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_is_set_not_multiplied() {
        let c = Color32::from_rgb(200, 100, 50);
        let half = with_alpha(c, 0.5);
        assert_eq!(half.a(), 128);
        assert_eq!(with_alpha(half, 1.0).a(), 255);
        let [r, g, b, _] = with_alpha(half, 1.0).to_srgba_unmultiplied();
        assert!(r.abs_diff(200) <= 2 && g.abs_diff(100) <= 2 && b.abs_diff(50) <= 2);
    }

    #[test]
    fn text_reads_on_its_label() {
        assert_eq!(on_color(Color32::from_rgb(0xf0, 0xb9, 0x0b)).r(), 0x13);
        assert_eq!(on_color(Color32::from_rgb(0x26, 0xa6, 0x9a)), Color32::WHITE);
        assert_eq!(on_color(Color32::BLACK), Color32::WHITE);
    }
}
