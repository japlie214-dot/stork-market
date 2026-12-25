//! What a script writes and stops on as it runs: str.format, runtime.error
//! and the log functions.

use rb_lang::{t, tf};

use crate::builtins::given;
use crate::compile::{Bfn, Cx, Registry, VKind, void_x};
use crate::lex::{Text, err_at};
use crate::numformat::{decimal_text, message_style, num_text};
use crate::run::{Machine, RunError, throw};

/// What log.info, log.warning or log.error wrote, on a bar.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub bar: usize,
    /// "info", "warning" or "error"
    pub level: &'static str,
    pub msg: Text,
}

/// The newest log entries a run keeps.
pub const MAX_LOGS: usize = 500;

/// format with {0}, {1}… put in for args, as Java's MessageFormat: a quote
/// starts or ends quoted text, two are one quote, {i} and
/// {i,number[,pattern]} write a number by a DecimalFormat pattern (#,##0.###
/// by default). A {i,date…}, {i,time…} or {i,choice…} writes a number as
/// str.tostring does, and a placeholder of no argument stays as it is.
pub(crate) fn format_text(m: &mut Machine, format: &str, args: &[Cx]) -> String {
    let values: Vec<(Text, f64)> = args
        .iter()
        .map(|v| match v.k {
            VKind::Str => (v.text()(m), 0.0),
            VKind::Float => (Text::default(), v.num()(m)),
            _ => (Text::default(), 0.0),
        })
        .collect();
    let b = format.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let done = |out: Vec<u8>| String::from_utf8_lossy(&out).into_owned();
    let mut quoted = false;
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        if ch == b'\'' {
            if i + 1 < b.len() && b[i + 1] == b'\'' {
                out.push(b'\'');
                i += 2;
            } else {
                quoted = !quoted;
                i += 1;
            }
        } else if quoted || ch != b'{' {
            out.push(ch);
            i += 1;
        } else {
            let Some(mut end) = format[i + 1..].find('}').map(|e| e + i + 1) else {
                out.extend_from_slice(&b[i..]);
                return done(out);
            };
            let mut parts: Vec<&str> = format[i + 1..end].splitn(3, ',').collect();
            if parts.len() == 1 || parts[1].trim() == "number" {
                let mut inner_quote = false;
                end = i + 1;
                while end < b.len() {
                    if b[end] == b'\'' {
                        if end + 1 < b.len() && b[end + 1] == b'\'' {
                            end += 1;
                        } else {
                            inner_quote = !inner_quote;
                        }
                    } else if !inner_quote && b[end] == b'}' {
                        break;
                    }
                    end += 1;
                }
                if end == b.len() {
                    out.extend_from_slice(&b[i..]);
                    return done(out);
                }
                parts = format[i + 1..end].splitn(3, ',').collect();
            }
            let j = parts[0].trim().parse::<i64>().ok().filter(|&j| j >= 0).map(|j| j as usize);
            let Some(j) = j else {
                out.extend_from_slice(&b[i..=end]);
                i = end + 1;
                continue;
            };
            let number_format = parts.len() > 1 && parts[1].trim() == "number";
            match args.get(j).filter(|a| given(a)) {
                None => out.extend_from_slice(&b[i..=end]),
                Some(a) if a.k != VKind::Float => {
                    if number_format {
                        m.run_err(tf!("str.format 的 {%d,number} 要一个数字，这里给的是文字", j));
                    }
                    out.extend_from_slice(values[j].0.as_bytes());
                }
                Some(_) if parts.len() > 1 && !number_format => out.extend_from_slice(num_text(values[j].1).as_bytes()),
                Some(_) => {
                    let mut pattern = message_style("").unwrap_or_default();
                    if parts.len() == 3 {
                        pattern = parts[2].trim();
                    }
                    if !pattern.is_empty()
                        && let Some(named) = message_style(pattern)
                    {
                        pattern = named;
                    }
                    let Some(text) = decimal_text(values[j].1, pattern) else {
                        throw(RunError::new(m.i, tf!("str.format 写不了数字格式 %q", pattern)));
                    };
                    out.extend_from_slice(text.as_bytes());
                }
            }
            i = end + 1;
        }
    }
    done(out)
}

pub(crate) fn register(r: &mut Registry) {
    r.func(
        "runtime.error",
        Bfn::new(&["message"], |_, a, x| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Err(err_at(&x.t, t("runtime.error 要一段文字，说出了什么错")));
            }
            let msg = a[0].text();
            Ok(void_x(move |m| {
                let text = msg(m);
                m.run_err(text.to_string())
            }))
        }),
    );
    for (name, level) in [("log.info", "info"), ("log.warning", "warning"), ("log.error", "error")] {
        r.func(
            name,
            Bfn::new(&["message", "arg…"], move |_, a, x| {
                if !given(&a[0]) || a[0].k != VKind::Str {
                    return Err(err_at(&x.t, tf!("%s 的第一个参数要是文字", &*x.func)));
                }
                let format = a[0].text();
                let args = a[1..].to_vec();
                Ok(void_x(move |m| {
                    let mut text = format(m);
                    if args.first().is_some_and(given) {
                        // log.info(message) is message as it is
                        text = format_text(m, &text, &args).into();
                    }
                    m.logs.push(crate::runtime::LogEntry { bar: m.i, level, msg: text });
                    if m.logs.len() > MAX_LOGS {
                        let over = m.logs.len() - MAX_LOGS;
                        m.logs.drain(..over);
                    }
                }))
            }),
        );
    }
}
