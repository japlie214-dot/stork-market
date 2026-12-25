//! The number patterns str.format's {0,number,…} and str.tostring's format
//! take, as Java's DecimalFormat: 0 a digit always shown, # one shown when
//! there is one, . the decimal point, , the grouping, % times 100 and ‰ times
//! 1000 with their sign, text in '…' as it is, and after a ; the prefix and
//! suffix negative numbers take instead of a minus. Unlike Java, a number
//! under 1 keeps its 0 before the point, as TradingView shows it.

use rb_lang::go::format_float;

/// The named styles of str.format's number placeholders.
pub(crate) fn message_style(name: &str) -> Option<&'static str> {
    Some(match name {
        "" => "#,##0.###",
        "integer" => "#,##0",
        "percent" => "#,##0%",
        "currency" => "$#,##0.00",
        _ => return None,
    })
}

/// A number as str.tostring writes it without a format.
pub(crate) fn num_text(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    format_float((v * 1e8).round() / 1e8, 'f', -1)
}

/// v written by pattern, or pattern itself where it is no pattern
/// decimal_text takes.
pub(crate) fn pattern_text(v: f64, pattern: &str) -> String {
    decimal_text(v, pattern).unwrap_or_else(|| pattern.into())
}

/// One side of a number pattern, its quotes undone.
struct Subpattern<'a> {
    prefix: String,
    body: String,
    suffix: String,
    multiplier: f64,
    /// what follows the first unquoted ;
    negative: Option<&'a str>,
}

/// Reads p up to its first unquoted ;. None where p is no pattern.
fn parse_subpattern(p: &str) -> Option<Subpattern<'_>> {
    let b = p.as_bytes();
    let (mut prefix, mut body, mut suffix) = (Vec::new(), Vec::new(), Vec::new());
    let (mut quoted, mut started, mut ended) = (false, false, false);
    let mut multiplier = 1.0;
    let mut negative = None;
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        if ch == b'\'' {
            if i + 1 < b.len() && b[i + 1] == b'\'' {
                i += 1;
            } else {
                quoted = !quoted;
                i += 1;
                continue;
            }
        } else if !quoted {
            if b"#0.,".contains(&ch) {
                if ended {
                    return None;
                }
                started = true;
                body.push(ch);
                i += 1;
                continue;
            } else if ch == b'%' || b[i..].starts_with("‰".as_bytes()) {
                if multiplier != 1.0 {
                    return None;
                }
                multiplier = if ch == b'%' { 100.0 } else { 1000.0 };
            } else if ch == b';' {
                negative = Some(&p[i + 1..]);
                break;
            }
        }
        if started {
            ended = true;
            suffix.push(ch);
        } else {
            prefix.push(ch);
        }
        i += 1;
    }
    if quoted {
        return None;
    }
    let text = |v: Vec<u8>| String::from_utf8_lossy(&v).into_owned();
    Some(Subpattern { prefix: text(prefix), body: text(body), suffix: text(suffix), multiplier, negative })
}

/// v written by pattern; None where pattern is not one OpenBar can write (an
/// exponent, a misplaced 0 or #, two points).
pub(crate) fn decimal_text(v: f64, pattern: &str) -> Option<String> {
    let pos = parse_subpattern(pattern)?;
    if pos.body.is_empty() {
        return None;
    }
    let (mut neg_prefix, mut neg_suffix) = (format!("-{}", pos.prefix), pos.suffix.clone());
    if let Some(negative) = pos.negative {
        let neg = parse_subpattern(negative)?;
        if neg.negative.is_some() {
            return None;
        }
        (neg_prefix, neg_suffix) = (neg.prefix, neg.suffix);
    }
    let (whole, fraction, decimal) = match pos.body.split_once('.') {
        Some((w, f)) => (w, f, true),
        None => (pos.body.as_str(), "", false),
    };
    if fraction.contains(['.', ',']) || whole.ends_with(',') || whole.contains(",,") {
        return None;
    }
    let group = whole.rfind(',').map_or(0, |i| whole.len() - i - 1);
    let whole = whole.replace(',', "");
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let zeros = |s: &str| s.bytes().filter(|&b| b == b'0').count();
    let (min_int, min_frac) = (zeros(&whole), zeros(fraction));
    if whole.trim_start_matches('#').contains('#')
        || fraction.trim_start_matches('0').contains('0')
        || fraction.len() > 100
        || min_int > 100
    {
        return None;
    }
    let v = v * pos.multiplier;
    if v.is_nan() || v.is_infinite() {
        return Some(num_text(v));
    }
    let digits = format_float(v.abs(), 'f', fraction.len() as i32);
    let (int_part, frac_part) = digits.split_once('.').unwrap_or((&digits, ""));
    let mut frac_part = frac_part;
    while frac_part.len() > min_frac && frac_part.ends_with('0') {
        frac_part = &frac_part[..frac_part.len() - 1];
    }
    let mut int_part = int_part.to_owned();
    if int_part.len() < min_int {
        int_part.insert_str(0, &"0".repeat(min_int - int_part.len()));
    }
    if group > 0 {
        let mut b = String::with_capacity(int_part.len() * 2);
        for (i, d) in int_part.chars().enumerate() {
            if i > 0 && (int_part.len() - i) % group == 0 {
                b.push(',');
            }
            b.push(d);
        }
        int_part = b;
    }
    let mut text = int_part.clone();
    if !frac_part.is_empty() || decimal && fraction.is_empty() {
        text.push('.');
        text.push_str(frac_part);
    }
    // rounded to nothing: no minus
    let nothing = int_part.chars().chain(frac_part.chars()).all(|c| c == '0' || c == ',');
    if v < 0.0 && !nothing {
        return Some(format!("{neg_prefix}{text}{neg_suffix}"));
    }
    Some(format!("{}{text}{}", pos.prefix, pos.suffix))
}

/// str.tostring's v in format: a pattern, or one of the format.* kinds. tick
/// is the market's, for format.mintick.
pub(crate) fn format_number(v: f64, format: &str, tick: f64) -> String {
    match format {
        "" | "inherit" | "price" => num_text(v),
        "mintick" => {
            if v.is_nan() {
                return "NaN".into();
            }
            let d = ((-tick.log10() - 1e-9).ceil() as i32).max(0);
            format_float((v / tick).round() * tick, 'f', d)
        }
        "percent" => pattern_text(v, "0.00") + "%", // not times 100: 85.68 is 85.68%
        "volume" => {
            for (size, unit) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
                if v.abs() >= size {
                    return pattern_text(v / size, "0.###") + unit;
                }
            }
            pattern_text(v, "0")
        }
        _ => pattern_text(v, format),
    }
}
