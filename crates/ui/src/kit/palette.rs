//! The window's colors, after TradingView's (`draw.go`).

use super::color::{Color, readable};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Whether this is the dark theme's.
    pub dark: bool,
    pub bg: Color,
    pub line: Color,
    pub grid: Color,
    pub field: Color,
    pub chip: Color,
    pub hover: Color,
    pub chosen: Color,
    /// The market shown, in the watchlist: a grey, not the accent.
    pub sel: Color,
    /// The tabs' strip, the tab shown cut out of it in `bg`.
    pub strip: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    /// Up and down for text, lines and labels, set by [`Palette::with_ink`].
    pub up: Color,
    pub down: Color,
    pub amber: Color,
    /// The candles' bodies, rising and falling.
    pub body_up: Color,
    pub body_down: Color,
    pub cross: Color,
    pub label: Color,
    pub on_label: Color,
}

/// What the chart's style says up and down are written in (`style.Ink`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    /// The bodies' colors unless lost on the background, then the border's.
    #[default]
    Auto,
    /// The bodies' colors, however they read.
    Body,
    /// `ink_up` and `ink_down`.
    Custom,
}

impl Ink {
    /// The setting's value: "", "body" or "custom".
    pub fn from_key(key: &str) -> Ink {
        match key {
            "body" => Ink::Body,
            "custom" => Ink::Custom,
            _ => Ink::Auto,
        }
    }
}

/// The colors of the chart's style that the palette follows; `None` is unset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChartColors {
    pub up: Option<Color>,
    pub down: Option<Color>,
    pub background: Option<Color>,
    pub border_up: Option<Color>,
    pub border_down: Option<Color>,
    pub ink: Ink,
    pub ink_up: Option<Color>,
    pub ink_down: Option<Color>,
}

/// The theme's palette.
pub fn palette_for(dark: bool) -> Palette {
    let mut k = theme_palette(dark);
    (k.body_up, k.body_down) = (k.up, k.down);
    k
}

/// The theme's palette as the chart's style colors it: its candles, and up
/// and down as text and lines read them on its background.
pub fn chart_palette(dark: bool, st: &ChartColors) -> Palette {
    let mut k = palette_for(dark);
    (k.body_up, k.body_down) = (st.up.unwrap_or(k.up), st.down.unwrap_or(k.down));
    k.with_ink(st, st.background.unwrap_or(k.bg))
}

fn theme_palette(dark: bool) -> Palette {
    let h = Color::hex;
    if dark {
        return Palette {
            dark,
            bg: h(0x131722),
            sel: h(0x1e222d),
            strip: h(0x0b0e14),
            line: h(0x2a2e39),
            grid: Color::rgba(255, 255, 255, 0.045),
            field: h(0x1e222d),
            chip: h(0x2a2e39),
            hover: Color::rgba(255, 255, 255, 0.05),
            chosen: Color::rgba(41, 98, 255, 0.2),
            text: h(0xd1d4dc),
            muted: h(0x787b86),
            accent: h(0x2962ff),
            up: h(0x26a69a),
            down: h(0xef5350),
            amber: h(0xf0b90b),
            body_up: h(0x26a69a),
            body_down: h(0xef5350),
            cross: h(0x9598a1),
            label: h(0x363a45),
            on_label: h(0xffffff),
        };
    }
    Palette {
        dark,
        bg: h(0xffffff),
        sel: h(0xf0f1f4),
        strip: h(0xe9ecf2),
        line: h(0xe0e3eb),
        grid: Color::rgba(0, 0, 0, 0.05),
        field: h(0xf0f3fa),
        chip: h(0xf0f3fa),
        hover: Color::rgba(0, 0, 0, 0.04),
        chosen: Color::rgba(41, 98, 255, 0.1),
        text: h(0x131722),
        muted: h(0x787b86),
        accent: h(0x2962ff),
        up: h(0x089981),
        down: h(0xf23645),
        amber: h(0xd39e00),
        body_up: h(0x089981),
        body_down: h(0xf23645),
        cross: h(0x9598a1),
        label: h(0x131722),
        on_label: h(0xffffff),
    }
}

impl Palette {
    /// The day lines' color unless the settings say otherwise.
    pub fn breaks(&self) -> Color {
        self.accent.alpha(0.55)
    }

    /// The color of text telling a move up or down.
    pub fn move_color(&self, v: f64) -> Color {
        if v >= 0.0 { self.up } else { self.down }
    }

    /// The colors labels, text and lines take for up and down, as `st.ink`
    /// says. Automatic, they are up and down, unless one is lost on the
    /// background `bg`: then its border's, then the text's.
    pub fn with_ink(mut self, st: &ChartColors, bg: Color) -> Palette {
        let mut up = readable(
            self.body_up,
            st.border_up.unwrap_or(self.body_up),
            bg,
            self.text,
        );
        let mut down = readable(
            self.body_down,
            st.border_down.unwrap_or(self.body_down),
            bg,
            self.text,
        );
        match st.ink {
            Ink::Body => (up, down) = (self.body_up, self.body_down),
            Ink::Custom => (up, down) = (st.ink_up.unwrap_or(up), st.ink_down.unwrap_or(down)),
            Ink::Auto => {}
        }
        (self.up, self.down) = (up, down);
        self
    }

    /// The accent under the pointer and pressed, as the controls take it.
    pub fn accent_hover(&self) -> Color {
        self.accent.mix(Color::WHITE, 0.12)
    }

    pub fn accent_pressed(&self) -> Color {
        self.accent.mix(Color::BLACK, 0.12)
    }

    /// Selected text's background.
    pub fn selection(&self) -> Color {
        self.accent.alpha(0.3)
    }

    /// Menus, popovers, dialogs and tooltips: the background lifted a step in
    /// the dark, where a shadow alone does not set them apart.
    pub fn surface(&self) -> Color {
        if self.dark { self.field } else { self.bg }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_colors_are_draw_gos() {
        let d = palette_for(true);
        assert_eq!(d.bg, Color::hex(0x131722));
        assert_eq!((d.body_up, d.body_down), (d.up, d.down));
        assert_eq!(d.hover, Color::from_rgba8(255, 255, 255, 13));
        let l = palette_for(false);
        assert_eq!(l.up, Color::hex(0x089981));
        assert_eq!(l.down, Color::hex(0xf23645));
        assert_eq!(chart_palette(false, &ChartColors::default()), l);
    }

    #[test]
    fn a_body_lost_on_the_background_gives_way() {
        let white = Color::WHITE;
        let mut st = ChartColors {
            up: Some(white),
            border_up: Some(Color::hex(0x089981)),
            ..Default::default()
        };
        let k = chart_palette(false, &st);
        assert_eq!(k.body_up, white);
        assert_eq!(k.up, Color::hex(0x089981));
        // Its border as light as the background too: the text's color.
        st.border_up = Some(white);
        assert_eq!(chart_palette(false, &st).up, palette_for(false).text);
        // "body" keeps it whatever it reads like.
        st.ink = Ink::Body;
        assert_eq!(chart_palette(false, &st).up, white);
        st.ink = Ink::Custom;
        st.ink_down = Some(Color::hex(0x0000ff));
        let k = chart_palette(false, &st);
        assert_eq!(k.down, Color::hex(0x0000ff));
        assert_eq!(k.up, palette_for(false).text, "unset ink is as automatic");
    }

    #[test]
    fn the_charts_background_decides_what_reads() {
        let st = ChartColors {
            up: Some(Color::hex(0x000000)),
            background: Some(Color::hex(0x000000)),
            border_up: Some(Color::hex(0x26a69a)),
            ..Default::default()
        };
        assert_eq!(chart_palette(false, &st).up, Color::hex(0x26a69a));
    }
}
