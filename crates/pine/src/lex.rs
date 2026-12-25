//! The lexer: a source's logical lines, each its indentation level and its
//! tokens.

use std::sync::{Arc, LazyLock};

use rb_lang::{t, tf};
use regex::Regex;

/// A script's text, cheap to copy as Go's strings are.
pub type Text = Arc<str>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TokKind {
    /// names, keywords and qualified names as ta.sma
    #[default]
    Ident,
    Num,
    Str,
    /// #RRGGBB or #RRGGBBAA
    Color,
    Op,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Token {
    pub kind: TokKind,
    /// An identifier's or operator's text, a string's value.
    pub text: Text,
    pub num: f64,
    /// Byte offsets in the source.
    pub start: usize,
    pub end: usize,
}

/// A logical line: its indentation level and its tokens, physical lines
/// continued onto it joined.
pub(crate) struct Line {
    pub level: usize,
    pub toks: Vec<Token>,
}

/// A problem with a script, at bytes `start` to `end` of its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub start: usize,
    pub end: usize,
    pub msg: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

/// The problem `msg` says (already in the language OpenBar shows), at `t`.
pub(crate) fn err_at(t: &Token, msg: impl Into<String>) -> Error {
    Error { start: t.start, end: t.end, msg: msg.into() }
}

/// The line, from 1, that byte offset `off` of `src` is on.
pub fn line(src: &str, off: usize) -> usize {
    let off = off.min(src.len());
    src.as_bytes()[..off].iter().filter(|&&b| b == b'\n').count() + 1
}

const OPS3: [&str; 1] = ["..."];
const OPS2: [&str; 11] = [":=", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "=>"];
const OPS1: &str = "+-*/%<>=?:,()[].!";

/// Splits `src` into logical lines. A physical line goes on the one before it
/// while brackets are open, when it ends with an operator or a comma, or when
/// it is indented by a number of spaces that is not a whole number of levels
/// (four spaces, or a tab).
pub(crate) fn lines(src: &str) -> Result<Vec<Line>, Error> {
    let mut out: Vec<Line> = Vec::new();
    let mut depth = 0usize;
    let mut off = 0usize;
    for phys in src.split_inclusive('\n') {
        let start = off;
        off += phys.len();
        let text = phys.trim_end_matches(['\r', '\n']);
        let (mut indent, mut i) = (0usize, 0usize);
        for b in text.bytes() {
            match b {
                b' ' => indent += 1,
                b'\t' => indent += 4,
                _ => break,
            }
            i += 1;
        }
        let toks = tokenize(&text[i..], start + i)?;
        if toks.is_empty() {
            continue;
        }
        let brackets: Vec<bool> = toks
            .iter()
            .filter(|t| t.kind == TokKind::Op)
            .filter_map(|t| match &*t.text {
                "(" | "[" => Some(true),
                ")" | "]" => Some(false),
                _ => None,
            })
            .collect();
        match out.last_mut() {
            Some(last) if depth > 0 || indent % 4 != 0 || continues(&last.toks) => last.toks.extend(toks),
            _ => out.push(Line { level: indent / 4, toks }),
        }
        for open in brackets {
            depth = if open { depth + 1 } else { depth.saturating_sub(1) };
        }
    }
    Ok(out)
}

/// Whether a line ending with `toks` goes on on the next.
fn continues(toks: &[Token]) -> bool {
    let Some(t) = toks.last() else { return false };
    if t.kind == TokKind::Ident {
        return matches!(&*t.text, "and" | "or" | "not");
    }
    t.kind == TokKind::Op
        && matches!(
            &*t.text,
            "," | "+" | "-" | "*" | "/" | "%" | "?" | ":" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "(" | "["
        )
}

/// Splits one physical line, which starts at byte `base` of the source, into
/// tokens, up to a comment.
fn tokenize(s: &str, base: usize) -> Result<Vec<Token>, Error> {
    let b = s.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    let tok = |kind, text: &str, num, start, end| Token { kind, text: text.into(), num, start, end };
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            return Ok(toks);
        } else if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            let mut v = Vec::new();
            while j < b.len() && b[j] != c {
                if b[j] == b'\\' && j + 1 < b.len() {
                    j += 1;
                    v.push(match b[j] {
                        b'n' => b'\n',
                        b't' => b'\t',
                        other => other,
                    });
                } else {
                    v.push(b[j]);
                }
                j += 1;
            }
            if j >= b.len() {
                return Err(Error { start: base + i, end: base + b.len(), msg: t("字符串没有结束的引号") });
            }
            toks.push(tok(TokKind::Str, &String::from_utf8_lossy(&v), 0.0, base + i, base + j + 1));
            i = j + 1;
        } else if c == b'#' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            let n = j - i - 1;
            if n != 6 && n != 8 {
                return Err(Error { start: base + i, end: base + j, msg: t("颜色要写成 #RRGGBB 或 #RRGGBBAA") });
            }
            toks.push(tok(TokKind::Color, &s[i..j], 0.0, base + i, base + j));
            i = j;
        } else if c.is_ascii_digit() || c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
                let mut k = j + 1;
                if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
                    k += 1;
                }
                if k < b.len() && b[k].is_ascii_digit() {
                    j = k;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
            }
            let Some(v) = scan_float(&s[i..j]) else {
                return Err(Error { start: base + i, end: base + j, msg: tf!("看不懂的数字 %s", &s[i..j]) });
            };
            toks.push(tok(TokKind::Num, &s[i..j], v, base + i, base + j));
            i = j;
        } else if is_ident_start(&s[i..]) {
            let mut j = i;
            while let Some(r) = s[j..].chars().next() {
                if r == '_' || is_letter(r) || is_digit(r) {
                    j += r.len_utf8();
                    continue;
                }
                // A dot followed by a name goes on the name: ta.sma, color.red.
                if r == '.' && j + 1 < s.len() && is_ident_start(&s[j + 1..]) {
                    j += 1;
                    continue;
                }
                break;
            }
            toks.push(tok(TokKind::Ident, &s[i..j], 0.0, base + i, base + j));
            i = j;
        } else {
            let rest = &b[i..];
            let op = OPS3
                .iter()
                .chain(OPS2.iter())
                .find(|o| rest.starts_with(o.as_bytes()))
                .copied()
                .or_else(|| (c.is_ascii() && OPS1.as_bytes().contains(&c)).then(|| &s[i..i + 1]));
            let Some(op) = op else {
                let r = s[i..].chars().next().unwrap_or('\u{fffd}');
                return Err(Error { start: base + i, end: base + i + r.len_utf8(), msg: tf!("看不懂的符号 %q", r) });
            };
            toks.push(tok(TokKind::Op, op, 0.0, base + i, base + i + op.len()));
            i += op.len();
        }
    }
    Ok(toks)
}

/// Reads the float at the start of `s` as Go's `fmt.Sscan` does: "1.2.3" is
/// 1.2, and one past what a float64 holds is an error.
fn scan_float(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut j = digits(0);
    if j < b.len() && b[j] == b'.' {
        j = digits(j + 1);
    }
    if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
        let mut k = j + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        j = digits(k);
    }
    s[..j].parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_letter(c: char) -> bool {
    static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{L}$").expect("letter class"));
    if c.is_ascii() { c.is_ascii_alphabetic() } else { LETTER.is_match(c.encode_utf8(&mut [0; 4])) }
}

fn is_digit(c: char) -> bool {
    static DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").expect("digit class"));
    if c.is_ascii() { c.is_ascii_digit() } else { DIGIT.is_match(c.encode_utf8(&mut [0; 4])) }
}

fn is_ident_start(s: &str) -> bool {
    s.chars().next().is_some_and(|r| r == '_' || is_letter(r))
}
