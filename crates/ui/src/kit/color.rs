//! Colors as MyGo had them: eight bits a channel, the alpha apart from the
//! others. egui's [`Color32`] is premultiplied, which `luma` and settings must
//! not be, so the palette keeps these and converts at paint time.

use egui::Color32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

fn channel(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

impl Color {
    pub const TRANSPARENT: Color = Color::from_rgba8(0, 0, 0, 0);
    pub const WHITE: Color = Color::from_rgb(255, 255, 255);
    pub const BLACK: Color = Color::from_rgb(0, 0, 0);

    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    pub const fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    /// `0xRRGGBB`, opaque.
    pub const fn hex(v: u32) -> Color {
        Color::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Red, green and blue with an opacity of 0 to 1.
    pub fn rgba(r: u8, g: u8, b: u8, alpha: f32) -> Color {
        Color {
            r,
            g,
            b,
            a: channel(alpha * 255.0),
        }
    }

    /// `#rrggbb` or `#rrggbbaa`, as settings.json keeps a color; `None` for
    /// anything else, the unset `""` included.
    pub fn parse(s: &str) -> Option<Color> {
        let s = s.strip_prefix('#').unwrap_or(s);
        if (s.len() != 6 && s.len() != 8) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        Some(if s.len() == 6 {
            Color::hex(v)
        } else {
            Color::from_rgba8((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8)
        })
    }

    /// The color as settings.json keeps it: "#rrggbb", or "#rrggbbaa" when
    /// not opaque.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    /// The color at opacity `alpha`, 0 to 1.
    pub fn alpha(self, alpha: f32) -> Color {
        Color {
            a: channel(alpha * 255.0),
            ..self
        }
    }

    /// The color without its opacity.
    pub fn opaque(self) -> Color {
        Color { a: 255, ..self }
    }

    /// The color `t` of the way to `other`, channel by channel.
    pub fn mix(self, other: Color, t: f32) -> Color {
        let lerp = |a: u8, b: u8| channel(a as f32 + (b as f32 - a as f32) * t);
        Color {
            r: lerp(self.r, other.r),
            g: lerp(self.g, other.g),
            b: lerp(self.b, other.b),
            a: lerp(self.a, other.a),
        }
    }

    /// Whether it is a color at all: the zero value stands for "unset".
    pub fn is_set(self) -> bool {
        self != Color::TRANSPARENT
    }

    /// The color, or `def` while it is unset.
    pub fn or(self, def: Color) -> Color {
        if self.is_set() { self } else { def }
    }

    pub fn to32(self) -> Color32 {
        Color32::from_rgba_unmultiplied(self.r, self.g, self.b, self.a)
    }

    pub fn from32(c: Color32) -> Color {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        Color { r, g, b, a }
    }
}

impl From<Color> for Color32 {
    fn from(c: Color) -> Color32 {
        c.to32()
    }
}

/// A color's lightness, 0 black to 1 white.
pub fn luma(c: Color) -> f64 {
    (0.2126 * f64::from(c.r) + 0.7152 * f64::from(c.g) + 0.0722 * f64::from(c.b)) / 255.0
}

/// Text that reads on a label filled with `c`.
pub fn on_color(c: Color) -> Color {
    if luma(c) > 0.62 {
        Color::hex(0x131722)
    } else {
        Color::WHITE
    }
}

/// `c` unless it is lost on `bg`; then `border`, unless that is lost too;
/// then `text`.
pub fn readable(c: Color, border: Color, bg: Color, text: Color) -> Color {
    let near = |c: Color| {
        let d = luma(c) - luma(bg);
        d < 0.12 && d > -0.12
    };
    if !near(c) {
        c
    } else if !near(border) {
        border
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_as_settings_keep_it() {
        assert_eq!(Color::parse("#26a69a"), Some(Color::hex(0x26a69a)));
        assert_eq!(
            Color::parse("#26a69a80"),
            Some(Color::from_rgba8(0x26, 0xa6, 0x9a, 0x80))
        );
        assert_eq!(Color::parse(""), None);
        assert_eq!(Color::parse("#12345"), None);
        assert_eq!(Color::parse("#+2345a"), None);
        assert_eq!(Color::hex(0x26a69a).to_hex(), "#26a69a");
        assert_eq!(
            Color::from_rgba8(0x26, 0xa6, 0x9a, 0x80).to_hex(),
            "#26a69a80"
        );
    }

    #[test]
    fn labels_take_dark_text_only_on_light_fills() {
        assert_eq!(on_color(Color::hex(0xf0b90b)), Color::hex(0x131722));
        assert_eq!(on_color(Color::hex(0x2962ff)), Color::WHITE);
        assert!((luma(Color::WHITE) - 1.0).abs() < 1e-12);
        assert_eq!(luma(Color::BLACK), 0.0);
    }

    #[test]
    fn readable_falls_back_to_border_then_text() {
        let (white, black, grey) = (Color::WHITE, Color::BLACK, Color::hex(0x777777));
        assert_eq!(readable(grey, black, white, black), grey);
        assert_eq!(readable(white, grey, white, black), grey);
        assert_eq!(readable(white, white, white, black), black);
    }
}
