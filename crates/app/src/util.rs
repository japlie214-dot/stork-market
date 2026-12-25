//! Small things the screens share: colors and how prices read.

use egui::Color32;
use rb_core::{
    Model,
    chart::{decimals, format_price},
    style::Color,
};

/// A settings or palette color as egui paints it.
pub fn col(c: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Puts a comma between each three digits of a number's whole part.
pub fn commas(s: &str) -> String {
    let (sign, s) = match s.as_bytes().first() {
        Some(b'-' | b'+') => s.split_at(1),
        _ => ("", s),
    };
    let (whole, frac) = s.split_once('.').map_or((s, None), |(w, f)| (w, Some(f)));
    if whole.len() <= 3 || whole.contains(['e', 'E']) || !whole.is_ascii() {
        return format!("{sign}{s}");
    }
    let mut out = String::from(sign);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(frac) = frac {
        out.push('.');
        out += frac;
    }
    out
}

/// A price of `sym` at its own step.
pub fn price_text(m: &Model, sym: &str, p: f64) -> String {
    let tick = m.tick(sym);
    if tick > 0.0 {
        return format_price(p, decimals(tick));
    }
    rb_lang::go::format_float(p, 'f', -1)
}

/// [`price_text`] with its thousands apart, as the watchlist and the top bar
/// read: 80,076.68.
pub fn comma_price(m: &Model, sym: &str, p: f64) -> String {
    commas(&price_text(m, sym, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commas_split_the_whole_part() {
        for (given, want) in [("80076.68", "80,076.68"), ("-1234567", "-1,234,567"), ("999.5", "999.5"), ("+1000", "+1,000"), ("1e+06", "1e+06"), ("", "")] {
            assert_eq!(commas(given), want);
        }
    }
}
