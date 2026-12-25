//! How values are shown and exported.

use crate::types::{Cell, ColumnType, Dataset};

/// Shown for a missing value.
pub const MISSING: &str = "—";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    /// Negative numbers as `(1.23)` instead of `-1.23`.
    pub parentheses: bool,
    /// Money and share counts as `1.23B`; otherwise every digit.
    pub compact: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions { parentheses: false, compact: true }
    }
}

pub fn cell(value: &Cell, kind: ColumnType, options: &FormatOptions) -> String {
    match value {
        Cell::Null => MISSING.into(),
        Cell::Bool(b) => if *b { "Yes" } else { "No" }.into(),
        Cell::Text(s) if kind == ColumnType::DateTime => date_time(s),
        Cell::Text(s) => s.clone(),
        Cell::Int(_) | Cell::Float(_) => number(value.as_f64().unwrap_or(f64::NAN), kind, options),
    }
}

/// A number by its column's type. Percent is a fraction on the wire.
pub fn number(v: f64, kind: ColumnType, options: &FormatOptions) -> String {
    use ColumnType::*;
    if !v.is_finite() {
        return MISSING.into();
    }
    let a = v.abs();
    let (body, suffix) = match kind {
        Money | Shares if options.compact => (compact(a), ""),
        Money | Shares => (grouped(a, if a.fract() == 0.0 { 0 } else { 2 }), ""),
        Percent => (grouped(a * 100.0, 1), "%"),
        Ratio => (grouped(a, 2), ""),
        // Small per-share amounts would all read 0.00.
        PerShare => (grouped(a, if a != 0.0 && a < 0.01 { 4 } else { 2 }), ""),
        // A year or a count of a few digits reads better without a comma.
        Int if a < 10_000.0 => (format!("{a:.0}"), ""),
        Int => (grouped(a, 0), ""),
        _ => (grouped(a, if a.fract() == 0.0 { 0 } else { 2 }), ""),
    };
    // What rounds to zero is not negative.
    let negative = v < 0.0 && body.bytes().any(|c| c.is_ascii_digit() && c != b'0');
    match (negative, options.parentheses) {
        (false, _) => format!("{body}{suffix}"),
        (true, false) => format!("-{body}{suffix}"),
        (true, true) => format!("({body}{suffix})"),
    }
}

/// `1.23T`, `1.23B`, `4.50M`, `12.30K`, `950`.
fn compact(a: f64) -> String {
    const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")];
    for (i, (size, unit)) in UNITS.iter().enumerate() {
        // 999,999,999 is 1.00B, not 1000.00M.
        if (a / size * 100.0).round() >= 100.0 {
            if i > 0 && (a / size * 100.0).round() >= 100_000.0 {
                continue;
            }
            return format!("{}{unit}", grouped(a / size, 2));
        }
    }
    grouped(a, if a.fract() == 0.0 { 0 } else { 2 })
}

/// A non-negative number with thousands separators.
fn grouped(a: f64, decimals: usize) -> String {
    let text = format!("{a:.decimals$}");
    let (whole, fraction) = text.split_at(text.find('.').unwrap_or(text.len()));
    let mut out = String::with_capacity(text.len() + whole.len() / 3);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out + fraction
}

/// `2026-10-30T16:31:02Z` as `2026-10-30 16:31`.
fn date_time(s: &str) -> String {
    match (s.get(..10), s.get(10..11), s.get(11..16)) {
        (Some(day), Some("T" | " "), Some(time)) => format!("{day} {time}"),
        _ => s.into(),
    }
}

fn field(out: &mut String, text: &str) {
    if text.contains([',', '"', '\n', '\r']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

/// Text from a filing must not run as a formula in a spreadsheet.
fn inert(text: &str) -> std::borrow::Cow<'_, str> {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}").into()
    } else {
        text.into()
    }
}

pub fn csv(data: &Dataset) -> String {
    let mut out = String::from("key");
    for column in &data.columns {
        out.push(',');
        field(&mut out, &inert(if column.label.is_empty() { &column.key } else { &column.label }));
    }
    out.push_str("\r\n");
    for row in &data.rows {
        field(&mut out, &inert(&row.key));
        for i in 0..data.columns.len() {
            out.push(',');
            match row.cell(i) {
                Cell::Null => {}
                Cell::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                Cell::Int(v) => out.push_str(&v.to_string()),
                Cell::Float(v) => out.push_str(&v.to_string()),
                Cell::Text(s) => field(&mut out, &inert(s)),
            }
        }
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ColumnType::*;

    #[test]
    fn numbers() {
        let plain = FormatOptions::default();
        let paren = FormatOptions { parentheses: true, ..plain };
        let full = FormatOptions { compact: false, ..plain };
        for (v, kind, options, want) in [
            (1.23e9, Money, plain, "1.23B"),
            (478_834_000_000.0, Money, plain, "478.83B"),
            (999_999_999.0, Money, plain, "1.00B"),
            (2.5e12, Money, plain, "2.50T"),
            (-4_500_000.0, Money, paren, "(4.50M)"),
            (950.0, Shares, plain, "950"),
            (1_234_567.0, Money, full, "1,234,567"),
            (0.253, Percent, plain, "25.3%"),
            (-0.05, Percent, paren, "(5.0%)"),
            (-0.0001, Percent, plain, "0.0%"),
            (6.427, PerShare, plain, "6.43"),
            (0.0025, PerShare, plain, "0.0025"),
            (-1.5, Ratio, plain, "-1.50"),
            (2026.0, Int, plain, "2026"),
            (12_000.0, Int, plain, "12,000"),
            (f64::NAN, Money, plain, MISSING),
        ] {
            assert_eq!(number(v, kind, &options), want, "{v} {kind:?}");
        }
        assert_eq!(cell(&Cell::Null, Money, &plain), MISSING);
        let at = Cell::Text("2026-10-30T16:31:02Z".into());
        assert_eq!(cell(&at, DateTime, &plain), "2026-10-30 16:31");
        assert_eq!(cell(&at, Text, &plain), "2026-10-30T16:31:02Z");
    }
}
