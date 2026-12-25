//! What the port needs of Go's `fmt`, `strconv` and built-ins, behaving as Go.

use std::fmt::{Display, Write as _};

pub use crate::{sprintf, tf};

/// Go's `max`: NaN if either is NaN, and +0 over -0.
pub fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || (a == b && b.is_sign_negative()) {
        a
    } else {
        b
    }
}

/// Go's `min`: NaN if either is NaN, and -0 under +0.
pub fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b || (a == b && a.is_sign_negative()) {
        a
    } else {
        b
    }
}

/// One argument of a format.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i128),
    Uint(u128),
    Float(f64),
    Float32(f32),
    Bool(bool),
    Char(char),
    Str(String),
    List(Vec<Value>),
}

/// Types that format as themselves rather than through `Display`.
pub trait GoValue {
    fn value(&self) -> Value;
}

macro_rules! go_value {
    ($variant:ident as $as:ty: $($t:ty),*) => {$(
        impl GoValue for $t {
            fn value(&self) -> Value { Value::$variant(*self as $as) }
        }
    )*};
}
go_value!(Int as i128: i8, i16, i32, i64, i128, isize);
go_value!(Uint as u128: u8, u16, u32, u64, u128, usize);
go_value!(Float as f64: f64);
go_value!(Float32 as f32: f32);
go_value!(Bool as bool: bool);
go_value!(Char as char: char);

impl GoValue for str {
    fn value(&self) -> Value {
        Value::Str(self.to_owned())
    }
}
impl GoValue for String {
    fn value(&self) -> Value {
        Value::Str(self.clone())
    }
}
impl GoValue for std::borrow::Cow<'_, str> {
    fn value(&self) -> Value {
        Value::Str(self.to_string())
    }
}
impl GoValue for Value {
    fn value(&self) -> Value {
        self.clone()
    }
}
impl<T: GoValue + ?Sized> GoValue for &T {
    fn value(&self) -> Value {
        (**self).value()
    }
}
impl<T: GoValue + ?Sized> GoValue for &mut T {
    fn value(&self) -> Value {
        (**self).value()
    }
}
impl<T: GoValue> GoValue for [T] {
    fn value(&self) -> Value {
        Value::List(self.iter().map(GoValue::value).collect())
    }
}
impl<T: GoValue, const N: usize> GoValue for [T; N] {
    fn value(&self) -> Value {
        self.as_slice().value()
    }
}
impl<T: GoValue> GoValue for Vec<T> {
    fn value(&self) -> Value {
        self.as_slice().value()
    }
}

// Autoref specialization for `arg!`: `GoValue` types are picked first, any
// other `Display` type falls back to its text.
#[doc(hidden)]
pub struct Wrap<'a, T: ?Sized>(pub &'a T);

#[doc(hidden)]
pub trait ViaValue {
    fn go_value(&self) -> Value;
}
impl<T: GoValue + ?Sized> ViaValue for &Wrap<'_, T> {
    fn go_value(&self) -> Value {
        self.0.value()
    }
}

#[doc(hidden)]
pub trait ViaDisplay {
    fn go_value(&self) -> Value;
}
impl<T: Display + ?Sized> ViaDisplay for Wrap<'_, T> {
    fn go_value(&self) -> Value {
        Value::Str(self.0.to_string())
    }
}

#[derive(Clone, Copy, Default)]
struct Spec {
    minus: bool,
    plus: bool,
    sharp: bool,
    space: bool,
    zero: bool,
    width: Option<usize>,
    precision: Option<usize>,
}

// Go refuses widths and precisions beyond this.
const TOO_LARGE: i128 = 1_000_000;

fn number(chars: &[char], i: &mut usize) -> Option<usize> {
    let start = *i;
    let mut n = 0usize;
    while let Some(d) = chars.get(*i).and_then(|c| c.to_digit(10)) {
        n = (n * 10 + d as usize).min(TOO_LARGE as usize);
        *i += 1;
    }
    (*i > start).then_some(n)
}

/// An explicit argument index, `[2]`: `Err` when malformed.
fn index(chars: &[char], i: &mut usize, count: usize) -> Result<Option<usize>, ()> {
    if chars.get(*i) != Some(&'[') {
        return Ok(None);
    }
    *i += 1;
    let n = number(chars, i);
    if chars.get(*i) != Some(&']') {
        while *i < chars.len() && chars[*i - 1] != ']' {
            *i += 1;
        }
        return Err(());
    }
    *i += 1;
    match n {
        Some(n) if n >= 1 && n <= count => Ok(Some(n - 1)),
        _ => Err(()),
    }
}

/// Go's `fmt.Sprintf`, including its `%!d(MISSING)` style complaints.
pub fn sprintf(format: &str, args: &[Value]) -> String {
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::with_capacity(format.len() + 8 * args.len());
    let mut i = 0;
    let mut arg = 0;
    let mut reordered = false;

    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        let mut spec = Spec::default();
        let mut bad_index = false;
        while let Some(c) = chars.get(i) {
            match c {
                '-' => spec.minus = true,
                '+' => spec.plus = true,
                '#' => spec.sharp = true,
                ' ' => spec.space = true,
                '0' => spec.zero = true,
                _ => break,
            }
            i += 1;
        }

        let mut explicit = false;
        let mut take_index = |i: &mut usize, arg: &mut usize, bad: &mut bool| -> bool {
            match index(&chars, i, args.len()) {
                Ok(Some(n)) => {
                    *arg = n;
                    reordered = true;
                    true
                }
                Ok(None) => false,
                Err(()) => {
                    *bad = true;
                    reordered = true;
                    true
                }
            }
        };

        explicit |= take_index(&mut i, &mut arg, &mut bad_index);
        if chars.get(i) == Some(&'*') {
            i += 1;
            explicit = false;
            match star(args, &mut arg) {
                Some(w) => {
                    spec.minus |= w < 0;
                    spec.width = Some(w.unsigned_abs() as usize);
                }
                None => out.push_str("%!(BADWIDTH)"),
            }
        } else {
            spec.width = number(&chars, &mut i);
            if explicit && spec.width.is_some() {
                bad_index = true;
            }
        }

        if chars.get(i) == Some(&'.') {
            i += 1;
            if explicit {
                bad_index = true;
            }
            explicit = take_index(&mut i, &mut arg, &mut bad_index);
            if chars.get(i) == Some(&'*') {
                i += 1;
                explicit = false;
                match star(args, &mut arg) {
                    Some(p) if p >= 0 => spec.precision = Some(p as usize),
                    Some(_) => {}
                    None => out.push_str("%!(BADPREC)"),
                }
            } else {
                spec.precision = Some(number(&chars, &mut i).unwrap_or(0));
            }
        }
        if !explicit {
            take_index(&mut i, &mut arg, &mut bad_index);
        }

        let Some(&verb) = chars.get(i) else {
            out.push_str("%!(NOVERB)");
            break;
        };
        i += 1;
        if verb == '%' {
            out.push('%');
        } else if bad_index {
            let _ = write!(out, "%!{verb}(BADINDEX)");
        } else if let Some(value) = args.get(arg) {
            arg += 1;
            format_value(&mut out, value, verb, spec);
        } else {
            let _ = write!(out, "%!{verb}(MISSING)");
        }
    }

    if !reordered && arg < args.len() {
        out.push_str("%!(EXTRA ");
        for (n, value) in args[arg..].iter().enumerate() {
            if n > 0 {
                out.push_str(", ");
            }
            out.push_str(type_name(value));
            out.push('=');
            format_value(&mut out, value, 'v', Spec::default());
        }
        out.push(')');
    }
    out
}

fn star(args: &[Value], arg: &mut usize) -> Option<i128> {
    let value = args.get(*arg)?;
    *arg += 1;
    let n = match value {
        Value::Int(n) => *n,
        Value::Uint(n) => i128::try_from(*n).ok()?,
        _ => return None,
    };
    (-TOO_LARGE..=TOO_LARGE).contains(&n).then_some(n)
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Int(_) => "int",
        Value::Uint(_) => "uint",
        Value::Float(_) => "float64",
        Value::Float32(_) => "float32",
        Value::Bool(_) => "bool",
        Value::Char(_) => "int32",
        Value::Str(_) => "string",
        Value::List(_) => "[]interface {}",
    }
}

fn format_value(out: &mut String, value: &Value, verb: char, spec: Spec) {
    let done = match value {
        Value::Int(n) => integer(out, *n < 0, n.unsigned_abs(), verb, spec),
        Value::Uint(n) => integer(out, false, *n, verb, spec),
        Value::Char(c) => integer(out, false, *c as u128, verb, spec),
        Value::Float(f) => float(out, *f, false, verb, spec),
        Value::Float32(f) => float(out, f64::from(*f), true, verb, spec),
        Value::Str(s) => string(out, s, verb, spec),
        Value::Bool(b) => {
            let ok = matches!(verb, 't' | 'v');
            if ok {
                pad(out, if *b { "true" } else { "false" }, spec);
            }
            ok
        }
        Value::List(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(' ');
                }
                format_value(out, item, verb, spec);
            }
            out.push(']');
            true
        }
    };
    if !done {
        let _ = write!(out, "%!{verb}({}=", type_name(value));
        format_value(out, value, 'v', Spec::default());
        out.push(')');
    }
}

fn pad(out: &mut String, s: &str, spec: Spec) {
    let fill = spec.width.unwrap_or(0).saturating_sub(s.chars().count());
    if spec.minus {
        out.push_str(s);
        out.extend(std::iter::repeat_n(' ', fill));
    } else {
        let c = if spec.zero { '0' } else { ' ' };
        out.extend(std::iter::repeat_n(c, fill));
        out.push_str(s);
    }
}

fn integer(out: &mut String, negative: bool, n: u128, verb: char, mut spec: Spec) -> bool {
    let mut digits = match verb {
        'd' | 'v' => n.to_string(),
        'x' => format!("{n:x}"),
        'X' => format!("{n:X}"),
        'o' | 'O' => format!("{n:o}"),
        'b' => format!("{n:b}"),
        'c' | 'q' | 'U' => {
            let c = u32::try_from(n)
                .ok()
                .filter(|_| !negative)
                .and_then(char::from_u32)
                .unwrap_or('\u{fffd}');
            match verb {
                'c' => pad(out, c.encode_utf8(&mut [0; 4]), spec),
                'q' => pad(out, &quote_with(&c.to_string(), '\'', spec.plus), spec),
                _ => {
                    let mut s = format!("U+{n:04X}");
                    if spec.sharp && printable(c) {
                        let _ = write!(s, " '{c}'");
                    }
                    spec.zero = false;
                    pad(out, &s, spec);
                }
            }
            return true;
        }
        _ => return false,
    };

    let sign = if negative {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    let prefix = match verb {
        'x' if spec.sharp => "0x",
        'X' if spec.sharp => "0X",
        'b' if spec.sharp => "0b",
        'O' => "0o",
        _ => "",
    };

    let mut zeros = 0;
    if let Some(p) = spec.precision {
        if p == 0 && n == 0 {
            spec.zero = false;
            pad(out, "", spec);
            return true;
        }
        zeros = p.saturating_sub(digits.len());
    } else if spec.zero
        && !spec.minus
        && let Some(w) = spec.width
    {
        zeros = w.saturating_sub(digits.len() + sign.len());
    }
    if zeros > 0 {
        digits.insert_str(0, &"0".repeat(zeros));
    }
    if spec.sharp && verb == 'o' && !digits.starts_with('0') {
        digits.insert(0, '0');
    }
    spec.zero = false;
    pad(out, &format!("{sign}{prefix}{digits}"), spec);
    true
}

fn string(out: &mut String, s: &str, verb: char, spec: Spec) -> bool {
    let cut = |s: &str| match spec.precision {
        Some(p) => s.chars().take(p).collect::<String>(),
        None => s.to_owned(),
    };
    match verb {
        's' | 'v' => pad(out, &cut(s), spec),
        'q' => {
            let s = cut(s);
            let can_backquote = s
                .chars()
                .all(|c| c != '`' && c != '\u{feff}' && c != '\u{7f}' && (c >= ' ' || c == '\t'));
            if spec.sharp && can_backquote {
                pad(out, &format!("`{s}`"), spec);
            } else {
                pad(out, &quote_with(&s, '"', spec.plus), spec);
            }
        }
        'x' | 'X' => {
            let bytes = s.as_bytes();
            let len = spec.precision.map_or(bytes.len(), |p| p.min(bytes.len()));
            let mut hex = String::new();
            for (n, b) in bytes[..len].iter().enumerate() {
                if spec.space && n > 0 {
                    hex.push(' ');
                }
                if spec.sharp && (spec.space || n == 0) {
                    hex.push_str(if verb == 'x' { "0x" } else { "0X" });
                }
                let _ = match verb {
                    'x' => write!(hex, "{b:02x}"),
                    _ => write!(hex, "{b:02X}"),
                };
            }
            pad(out, &hex, spec);
        }
        _ => return false,
    }
    true
}

/// Go's `strconv.Quote`.
pub fn quote(s: &str) -> String {
    quote_with(s, '"', false)
}

// Close to Go's unicode.IsPrint: controls, format characters, private use and
// spaces other than U+0020 are not printable. Unassigned code points are taken
// as printable.
fn printable(c: char) -> bool {
    if c.is_ascii() {
        return (' '..='~').contains(&c);
    }
    !(c.is_control()
        || c.is_whitespace()
        || matches!(u32::from(c),
            0xad | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x890..=0x891 | 0x8e2 | 0x180e
            | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f | 0xe000..=0xf8ff | 0xfeff
            | 0xfff0..=0xfffb | 0xfffe..=0xffff | 0x110bd | 0x110cd | 0x13430..=0x1343f
            | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe00ff | 0xf0000..))
}

fn quote_with(s: &str, mark: char, ascii: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push(mark);
    for c in s.chars() {
        match c {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if c == mark || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if printable(c) && (!ascii || c.is_ascii()) => out.push(c),
            c => {
                let n = u32::from(c);
                let _ = if n < ' ' as u32 || n == 0x7f {
                    write!(out, "\\x{n:02x}")
                } else if n < 0x10000 {
                    write!(out, "\\u{n:04x}")
                } else {
                    write!(out, "\\U{n:08x}")
                };
            }
        }
    }
    out.push(mark);
    out
}

fn float(out: &mut String, f: f64, single: bool, verb: char, spec: Spec) -> bool {
    let (verb, default) = match verb {
        'v' => ('g', None),
        'b' | 'g' | 'G' | 'x' | 'X' => (verb, None),
        'f' | 'e' | 'E' => (verb, Some(6)),
        'F' => ('f', Some(6)),
        _ => return false,
    };
    let precision = spec.precision.or(default);
    let mut num = convert(f, verb, precision, single);
    if !num.starts_with(['-', '+']) {
        num.insert(0, '+');
    }
    if spec.space && !spec.plus && num.starts_with('+') {
        num.replace_range(..1, " ");
    }
    let mut spec = spec;
    if !f.is_finite() {
        spec.zero = false;
        if f.is_nan() && !spec.space && !spec.plus {
            num.remove(0);
        }
        pad(out, &num, spec);
        return true;
    }
    if spec.sharp && verb != 'b' {
        alternate(&mut num, verb, precision);
    }
    if spec.plus || !num.starts_with('+') {
        // Zeros go between the sign and the digits.
        let fill = spec.width.unwrap_or(0).saturating_sub(num.len());
        if spec.zero && !spec.minus && fill > 0 {
            num.insert_str(1, &"0".repeat(fill));
        }
        pad(out, &num, spec);
    } else {
        pad(out, &num[1..], spec);
    }
    true
}

// The '#' flag: always a decimal point, and %g keeps its trailing zeros.
fn alternate(num: &mut String, verb: char, precision: Option<usize>) {
    let hex = matches!(verb, 'x' | 'X');
    let mut digits: i64 = match verb {
        'g' | 'G' | 'x' => precision.map_or(6, |p| p as i64),
        _ => 0,
    };
    let exponent: &[char] = if hex { &['p', 'P'] } else { &['e', 'E'] };
    let tail = num
        .find(exponent)
        .map(|at| num.split_off(at))
        .unwrap_or_default();
    let mut point = false;
    let mut nonzero = false;
    for c in num.chars().skip(1) {
        if c == '.' {
            point = true;
        } else if !(hex && matches!(c, 'X' | 'x')) {
            nonzero |= c != '0';
            if nonzero {
                digits -= 1;
            }
        }
    }
    if !point {
        if num.len() == 2 && num.ends_with('0') {
            digits -= 1;
        }
        num.push('.');
    }
    for _ in 0..digits.max(0) {
        num.push('0');
    }
    num.push_str(&tail);
}

/// Go's `strconv.FormatFloat(v, fmt, prec, 64)`: `fmt` is one of
/// `b e E f g G x X`, and a negative `prec` asks for the fewest digits that
/// read back as `v`.
pub fn format_float(v: f64, fmt: char, prec: i32) -> String {
    convert(v, fmt, usize::try_from(prec).ok(), false)
}

// Far beyond the digits any f64 has, and within what Rust's formatter takes.
const MAX_PRECISION: usize = 2000;

fn convert(v: f64, fmt: char, precision: Option<usize>, single: bool) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Inf" } else { "+Inf" }.into();
    }
    let precision = precision.map(|p| p.min(MAX_PRECISION));
    match fmt {
        'f' => match precision {
            Some(p) => format!("{v:.p$}"),
            None if single => format!("{}", v as f32),
            None => format!("{v}"),
        },
        'e' | 'E' => scientific(&rust_exponent(v, precision, single), fmt),
        'g' | 'G' => general(v, fmt, precision, single),
        'x' | 'X' => hexadecimal(v, fmt, precision),
        'b' => {
            let (mantissa, exponent) = if single {
                let bits = (v as f32).to_bits();
                let e = ((bits >> 23) & 0xff) as i32;
                let m = u64::from(bits & 0x7f_ffff);
                (if e == 0 { m } else { m | 1 << 23 }, e.max(1) - 127 - 23)
            } else {
                let (m, e) = split(v);
                (m, e - 52)
            };
            let sign = if v.is_sign_negative() { "-" } else { "" };
            format!("{sign}{mantissa}p{exponent:+}")
        }
        _ => format!("%{fmt}"),
    }
}

fn rust_exponent(v: f64, precision: Option<usize>, single: bool) -> String {
    match precision {
        Some(p) => format!("{v:.p$e}"),
        None if single => format!("{:e}", v as f32),
        None => format!("{v:e}"),
    }
}

// Rust writes 1.5e3 where Go writes 1.5e+03.
fn scientific(rust: &str, fmt: char) -> String {
    let (mantissa, exponent) = rust.split_once('e').unwrap_or((rust, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let e = if fmt.is_ascii_uppercase() { 'E' } else { 'e' };
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{mantissa}{e}{sign}{:02}", exponent.unsigned_abs())
}

fn general(v: f64, fmt: char, precision: Option<usize>, single: bool) -> String {
    // The significant digits and the place of the point, as Go counts them.
    let digits_of = precision.map(|p| p.max(1) - 1);
    let rounded = rust_exponent(v, digits_of, single);
    let (mantissa, exponent) = rounded.split_once('e').unwrap_or((&rounded, "0"));
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let count = digits.trim_end_matches('0').len() as i64;
    let point = if count == 0 { 0 } else { exponent + 1 };

    let shortest = precision.is_none();
    let mut prec = precision.map_or(count, |p| p.max(1) as i64);
    let mut limit = prec;
    if limit > count && count >= point {
        limit = count;
    }
    if shortest {
        limit = 6;
    }
    let exp = point - 1;
    if exp < -4 || exp >= limit {
        prec = prec.min(count);
        let p = (prec - 1).max(0) as usize;
        let e = if fmt == 'G' { 'E' } else { 'e' };
        return scientific(&rust_exponent(v, Some(p), single), e);
    }
    if prec > point {
        prec = count;
    }
    let places = (prec - point).max(0) as usize;
    format!("{v:.places$}")
}

// The 53-bit mantissa and unbiased exponent: v = m * 2^(e - 52).
fn split(v: f64) -> (u64, i32) {
    let bits = v.to_bits();
    let e = ((bits >> 52) & 0x7ff) as i32;
    let m = bits & ((1 << 52) - 1);
    (if e == 0 { m } else { m | 1 << 52 }, e.max(1) - 1023)
}

fn hexadecimal(v: f64, fmt: char, precision: Option<usize>) -> String {
    let (mut mantissa, mut exponent) = split(v);
    if mantissa == 0 {
        exponent = 0;
    }
    // One digit before the point, the fraction in the 60 bits below it.
    mantissa <<= 8;
    while mantissa != 0 && mantissa & (1 << 60) == 0 {
        mantissa <<= 1;
        exponent -= 1;
    }
    if let Some(p) = precision
        && p < 15
    {
        let shift = (p * 4) as u32;
        let extra = (mantissa << shift) & ((1 << 60) - 1);
        mantissa >>= 60 - shift;
        if extra | (mantissa & 1) > 1 << 59 {
            mantissa += 1;
        }
        mantissa <<= 60 - shift;
        if mantissa & (1 << 61) != 0 {
            mantissa >>= 1;
            exponent += 1;
        }
    }
    let mut out = String::new();
    if v.is_sign_negative() {
        out.push('-');
    }
    out.push('0');
    out.push(fmt);
    out.push(if mantissa & (1 << 60) != 0 { '1' } else { '0' });
    let mut fraction = mantissa << 4;
    let mut hex = String::new();
    match precision {
        None => {
            while fraction != 0 {
                let _ = write!(hex, "{:x}", fraction >> 60);
                fraction <<= 4;
            }
        }
        Some(p) => {
            for _ in 0..p {
                let _ = write!(hex, "{:x}", fraction >> 60);
                fraction <<= 4;
            }
        }
    }
    if !hex.is_empty() {
        out.push('.');
        out.push_str(&hex);
    }
    out.push('p');
    if fmt == 'X' {
        out = out.to_ascii_uppercase();
    }
    let sign = if exponent < 0 { '-' } else { '+' };
    let _ = write!(out, "{sign}{:02}", exponent.unsigned_abs());
    out
}
