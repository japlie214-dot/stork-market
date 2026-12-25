//! Every Chinese text the code hands `t`, `tf!` or a helper saying it has its
//! English, taking the same arguments.

use std::fs;
use std::path::{Path, PathBuf};

// The Go helpers that hand their arguments to T, by the names they keep in
// Rust. Their argument positions can move in the port, so every Chinese
// literal passed to one directly is checked.
const HELPERS: &[&str] = &[
    "err_at",
    "warn",
    "run_err",
    "row",
    "check_row",
    "section",
    "tri_check",
    "bool_check",
    "dialog_header",
    "dropdown",
    "form_label",
    "int_choice",
    "well",
    "legend_button",
    "tool_button",
    "bar_button",
    "corner_button",
    "zoom_bar_button",
    "header",
    "link",
    "line_row",
    "margin",
    "replay_icon_button",
    "replay_text_button",
];
const FORMATS: &[&str] = &["tf", "err_at", "warn", "run_err"];

#[derive(Debug, PartialEq)]
enum Token {
    Str(String),
    Word(String),
    Punct(char),
}

/// Rust source as tokens with their lines, comments dropped.
fn lex(source: &str) -> Vec<(Token, usize)> {
    let c: Vec<char> = source.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < c.len() {
        let start = i;
        let ch = c[i];
        if ch == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                if at(i) == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if at(i) == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
                if depth == 0 || i >= c.len() {
                    break;
                }
            }
        } else if ch == '"' {
            let mut text = String::new();
            i += 1;
            while i < c.len() && c[i] != '"' {
                if c[i] != '\\' {
                    text.push(c[i]);
                    i += 1;
                    continue;
                }
                i += 1;
                match at(i) {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'r' => text.push('\r'),
                    '0' => text.push('\0'),
                    'x' => {
                        let hex: String = [at(i + 1), at(i + 2)].iter().collect();
                        text.extend(u8::from_str_radix(&hex, 16).ok().map(char::from));
                        i += 2;
                    }
                    'u' => {
                        let hex: String = c[i + 2..].iter().take_while(|&&h| h != '}').collect();
                        i += hex.len() + 2;
                        text.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                    }
                    '\n' | '\r' => {
                        while at(i + 1).is_whitespace() {
                            i += 1;
                        }
                    }
                    other => text.push(other),
                }
                i += 1;
            }
            i += 1;
            tokens.push((Token::Str(text), line));
        } else if ch == '\'' {
            // A char literal, or else a lifetime.
            if at(i + 1) == '\\' {
                i += 3;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if at(i + 2) == '\'' {
                i += 3;
            } else {
                i += 1;
            }
        } else if word(ch) {
            while word(at(i)) {
                i += 1;
            }
            let name: String = c[start..i].iter().collect();
            let hashes = c[i..].iter().take_while(|&&h| h == '#').count();
            if matches!(name.as_str(), "r" | "br" | "cr") && at(i + hashes) == '"' {
                let open = i + hashes + 1;
                let mut end = open;
                while end < c.len() && !(c[end] == '"' && (1..=hashes).all(|k| at(end + k) == '#'))
                {
                    end += 1;
                }
                tokens.push((Token::Str(c[open..end].iter().collect()), line));
                i = end + 1 + hashes;
            } else {
                tokens.push((Token::Word(name), line));
            }
        } else {
            if !ch.is_whitespace() {
                tokens.push((Token::Punct(ch), line));
            }
            i += 1;
        }
        i = i.min(c.len());
        line += c[start..i].iter().filter(|&&x| x == '\n').count();
    }
    tokens
}

/// Drops the items marked `#[cfg(test)]`.
fn without_tests(tokens: Vec<(Token, usize)>) -> Vec<(Token, usize)> {
    let marker = ["#", "[", "cfg", "(", "test", ")", "]"];
    let is = |t: &Token, s: &str| match t {
        Token::Word(w) => w == s,
        Token::Punct(p) => s.chars().eq([*p]),
        Token::Str(_) => false,
    };
    let mut skip = vec![false; tokens.len()];
    for start in 0..tokens.len().saturating_sub(marker.len()) {
        if !marker
            .iter()
            .enumerate()
            .all(|(k, m)| is(&tokens[start + k].0, m))
        {
            continue;
        }
        let mut depth = 0i32;
        let mut end = start + marker.len();
        while end < tokens.len() {
            match tokens[end].0 {
                Token::Punct('{' | '(' | '[') => depth += 1,
                Token::Punct('}') => {
                    depth -= 1;
                    if depth <= 0 {
                        break;
                    }
                }
                Token::Punct(')' | ']') => depth -= 1,
                Token::Punct(';' | ',') if depth <= 0 => break,
                _ => {}
            }
            end += 1;
        }
        let end = end.min(tokens.len() - 1);
        skip[start..=end].fill(true);
    }
    tokens
        .into_iter()
        .zip(skip)
        .filter_map(|(t, skipped)| (!skipped).then_some(t))
        .collect()
}

/// The Chinese literals said: (line, text, whether it is a format).
fn said(source: &str) -> Vec<(usize, String, bool)> {
    let tokens = without_tests(lex(source));
    let token = |i: usize| tokens.get(i).map(|t| &t.0);
    let mut found = Vec::new();
    for i in 0..tokens.len() {
        let Some(Token::Word(name)) = token(i) else {
            continue;
        };
        let name = name.as_str();
        let mut open = i + 1;
        if name == "tf" {
            if token(open) != Some(&Token::Punct('!')) {
                continue;
            }
            open += 1;
        } else if name != "t" && !HELPERS.contains(&name) {
            continue;
        }
        if !matches!(token(open), Some(Token::Punct('(' | '['))) {
            continue;
        }
        let helper = name != "t" && name != "tf";
        let mut depth = 1;
        let mut j = open + 1;
        while depth > 0 && j < tokens.len() {
            match &tokens[j].0 {
                Token::Punct('(' | '[' | '{') => depth += 1,
                Token::Punct(')' | ']' | '}') => depth -= 1,
                Token::Str(s) if depth == 1 && (helper || j == open + 1) && has_han(s) => {
                    found.push((tokens[j].1, s.clone(), FORMATS.contains(&name)));
                }
                _ => {}
            }
            j += 1;
        }
    }
    found
}

fn has_han(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(u32::from(c),
            0x2e80..=0x2eff | 0x3005 | 0x3007 | 0x3400..=0x4dbf | 0x4e00..=0x9fff
            | 0xf900..=0xfaff | 0x20000..=0x3ffff)
    })
}

/// The verbs of a format, sorted: English may put them in another order only
/// with explicit indexes, `%[2]s`, which this reads as one verb.
fn sorted_verbs(s: &str) -> Vec<String> {
    let mut verbs = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        let mut verb = String::from("%");
        let mut index = false;
        for c in chars.by_ref() {
            if c == '[' || index {
                index = c != ']';
                continue;
            }
            verb.push(c);
            if !"-+# .*".contains(c) && !c.is_ascii_digit() {
                if c.is_ascii_alphabetic() || c == '%' {
                    verbs.push(verb);
                }
                break;
            }
        }
    }
    verbs.sort();
    verbs
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if path.is_dir() {
            if name != "tests" && name != "testdata" {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_test.rs") {
            out.push(path);
        }
    }
}

#[test]
fn english_for_every_text() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in fs::read_dir(crates).unwrap().flatten() {
        // The signal bot speaks only Chinese, as in Go.
        if entry.file_name() != "signalbot" && entry.file_name() != "lang" {
            sources(&entry.path().join("src"), &mut files);
        }
    }
    files.sort();
    assert!(
        !files.is_empty(),
        "found no sources under {}",
        crates.display()
    );

    let mut seen = 0;
    let mut wrong = Vec::new();
    for path in files {
        let source = fs::read_to_string(&path).unwrap();
        let file = path.strip_prefix(crates).unwrap().display().to_string();
        for (line, text, format) in said(&source) {
            seen += 1;
            match rb_lang::english(&text) {
                None => wrong.push(format!("{file}:{line}: no English for {text:?}")),
                Some(e) if format && sorted_verbs(&text) != sorted_verbs(e) => {
                    wrong.push(format!(
                        "{file}:{line}: {text:?} and {e:?} take different arguments"
                    ));
                }
                Some(_) => {}
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} texts:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    println!("checked {seen} texts");
}

#[test]
fn the_scanner_finds_what_is_said() {
    let source = r##"
        // t("注释")
        fn f<'a>(x: &'a str) { let _ = ('"', '\'', t("甲"), rb_lang::t(r#"乙"#)); }
        fn g() { tf!("丙 %d", n); err_at(1, "丁"); tracing::warn!("戊"); t(name); format!("己"); }
        #[cfg(test)]
        mod tests { fn h() { t("庚"); } }
        fn i() { t("辛\n\
                  壬"); }
    "##;
    let texts = said(source);
    let want = [
        (3, "甲", false),
        (3, "乙", false),
        (4, "丙 %d", true),
        (4, "丁", true),
        (7, "辛\n壬", false),
    ];
    assert_eq!(texts, want.map(|(l, s, f)| (l, s.to_owned(), f)));
    assert_eq!(
        sorted_verbs("%[2]s 占 %.1f%% %d"),
        ["%%", "%.1f", "%d", "%s"]
    );
}

// As many entries as the Go tables hold, counted by tools/gen_en.py.
#[test]
fn the_table_is_whole() {
    assert_eq!(rb_lang::entries().len(), 2883);
    assert_eq!(rb_lang::english("取消"), Some("Cancel"));
}
