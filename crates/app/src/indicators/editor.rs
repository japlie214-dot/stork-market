//! The editor of the user's scripts (script_editor.go): Pine highlighted,
//! worked out as it is typed, its errors underlined and told of with their
//! line. Also the dialog that takes a script from a link (script_import.go).

use std::{path::Path, sync::Arc, time::Duration};

use egui::{Color32, Id, Key, Modifiers, Stroke, TextEdit, TextFormat, text::LayoutJob, text_edit::TextEditState};
use rb_core::{indicator::kind_of, script_editor::completions};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, TextField, footer, text};

use crate::app::App;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Text,
    Comment,
    Str,
    Constant,
    Number,
    Keyword,
    Type,
    Function,
    Property,
    Variable,
    Operator,
    Punctuation,
}

const KEYWORDS: [&str; 18] =
    ["if", "else", "for", "to", "by", "while", "switch", "var", "varip", "and", "or", "not", "break", "continue", "import", "export", "method", "type"];
const TYPES: [&str; 14] =
    ["int", "float", "bool", "color", "string", "series", "simple", "const", "line", "label", "box", "linefill", "polyline", "table"];

/// The end of each token of `line`, and its kind.
fn tokenize(line: &str) -> Vec<(usize, Token)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let run = |from: usize, ok: &dyn Fn(u8) -> bool| b[from..].iter().position(|&c| !ok(c)).map_or(b.len(), |n| from + n);
    while i < b.len() {
        let c = b[i];
        let (end, kind) = if line[i..].starts_with("//") {
            (b.len(), Token::Comment)
        } else if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                j += 1 + usize::from(b[j] == b'\\');
            }
            ((j + 1).min(b.len()), Token::Str)
        } else if c == b'#' {
            (run(i + 1, &|c| c.is_ascii_hexdigit()), Token::Constant)
        } else if c.is_ascii_digit() {
            (run(i, &|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E')), Token::Number)
        } else if c == b'_' || c.is_ascii_alphabetic() {
            let j = run(i, &|c| c == b'_' || c == b'.' || c.is_ascii_alphanumeric());
            let w = &line[i..j];
            let call = b[j..].iter().find(|&&c| c != b' ') == Some(&b'(');
            let kind = if KEYWORDS.contains(&w) || w == "in" {
                Token::Keyword
            } else if TYPES.contains(&w) && !call {
                Token::Type
            } else if matches!(w, "true" | "false" | "na") {
                Token::Constant
            } else if call {
                Token::Function
            } else if w.contains('.') {
                Token::Property
            } else {
                Token::Variable
            };
            (j, kind)
        } else if b"+-*/%=<>!?:".contains(&c) {
            (i + 1, Token::Operator)
        } else if c == b' ' || c == b'\t' {
            (run(i, &|c| c == b' ' || c == b'\t'), Token::Text)
        } else {
            (i + line[i..].chars().next().map_or(1, char::len_utf8), Token::Punctuation)
        };
        // an escape may end inside a character
        let mut end = end;
        while !line.is_char_boundary(end) {
            end += 1;
        }
        out.push((end, kind));
        i = end;
    }
    out
}

fn ink(kind: Token, dark: bool, plain: Color32) -> Color32 {
    let pick = |d: u32, l: u32| {
        let v = if dark { d } else { l };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    };
    match kind {
        Token::Comment => pick(0x6a9955, 0x008000),
        Token::Str => pick(0xce9178, 0xa31515),
        Token::Number | Token::Constant => pick(0xb5cea8, 0x098658),
        Token::Keyword => pick(0xc586c0, 0xaf00db),
        Token::Type => pick(0x4ec9b0, 0x267f99),
        Token::Function => pick(0xdcdcaa, 0x795e26),
        Token::Property => pick(0x9cdcfe, 0x001080),
        _ => plain,
    }
}

/// `src` in its colors, the marked ranges underlined.
fn highlight(src: &str, marks: &[(usize, usize, bool)], dark: bool, plain: Color32, error: Color32, warn: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = egui::FontId::monospace(13.0);
    let mut at = 0;
    for line in src.split_inclusive('\n') {
        let mut from = 0;
        for (end, kind) in tokenize(line) {
            // cut where a mark starts or ends
            let (start, stop) = (at + from, at + end);
            let mut cuts: Vec<usize> = marks.iter().flat_map(|m| [m.0, m.1]).filter(|&c| c > start && c < stop && src.is_char_boundary(c)).collect();
            cuts.push(stop);
            cuts.sort_unstable();
            let mut a = start;
            for b in cuts {
                let mut fmt = TextFormat { font_id: font.clone(), color: ink(kind, dark, plain), ..Default::default() };
                if let Some(m) = marks.iter().find(|m| a >= m.0 && a < m.1) {
                    fmt.underline = Stroke::new(1.5, if m.2 { error } else { warn });
                }
                job.append(&src[a..b], 0.0, fmt);
                a = b;
            }
            from = end;
        }
        at += line.len();
    }
    job
}

pub(super) fn show(app: &mut App, ctx: &egui::Context) {
    if app.m.custom.import.open {
        import(app, ctx);
    }
    if app.m.strategy.editor.is_some() {
        editor(app, ctx);
    }
}

fn editor(app: &mut App, ctx: &egui::Context) {
    let on_chart = app.m.editor_on_chart();
    let (deleting, cancelling) = (app.m.editor_armed("delete"), app.m.editor_armed("cancel"));
    if deleting || cancelling {
        ctx.request_repaint_after(Duration::from_millis(500));
    }
    let Some(mut ed) = app.m.strategy.editor.take() else { return };
    ed.check();
    let file = kind_of(&ed.key).filter(|k| !k.custom.is_empty()).map(|k| k.custom.clone());
    let title = match &file {
        Some(f) => tf!("编辑指标 · %s", Path::new(f).file_name().unwrap_or_default().to_string_lossy()),
        None => t("新建指标"),
    };
    let screen = ctx.content_rect();
    let width = (screen.width() - 60.0).min(980.0);
    let height = ((screen.height() - 40.0).min(760.0) - 190.0).max(120.0);
    let (mut delete, mut folder, mut copy, mut cancel, mut save) = (false, false, false, false, None);
    let out = Dialog::new("script-editor", title).width(width).stays_on_outside_click().show(ctx, |ui| {
        let k = rb_ui::kit::theme::palette(ui.ctx());
        let id = Id::unique("pine-code");
        let mut insert = None;
        // The names that start as the word before the cursor does.
        let cursor = TextEditState::load(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map(|r| usize::from(r.primary.index));
        let byte = cursor.map(|c| ed.text.char_indices().nth(c).map_or(ed.text.len(), |p| p.0));
        let prefix = byte.map_or("", |at| {
            let head = &ed.text[..at];
            let from = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).map_or(0, |i| i + head[i..].chars().next().map_or(1, char::len_utf8));
            &head[from..]
        });
        let names = if prefix.len() >= 2 && ui.memory(|m| m.has_focus(id)) { completions(prefix) } else { Vec::new() };
        let names: Vec<_> = names.into_iter().filter(|n| n.0 != prefix).take(8).collect();
        let prefix = prefix.len();
        if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
            // Tab takes the first name offered, else indents by spaces.
            insert = Some(names.first().map_or_else(|| (0, "    ".to_string()), |n| (prefix, n.0.clone())));
        }
        egui::Frame::new().stroke(Stroke::new(1.0, k.line.to32())).corner_radius(6.0).inner_margin(4.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("pine-scroll").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
                let marks = ed.marks.clone();
                let (dark, plain, error, warn) = (k.dark, k.text.to32(), k.down.to32(), k.amber.to32());
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| -> Arc<egui::Galley> {
                    let mut job = highlight(buf.as_str(), &marks, dark, plain, error, warn);
                    job.wrap.max_width = wrap;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let edit = TextEdit::multiline(&mut ed.text)
                    .id(id)
                    .code_editor()
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, height))
                    .layouter(&mut layouter);
                ui.add(edit).accessible_name(t("Pine 代码"));
            });
        });
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            for n in &names {
                if ui.add(Button::new(n.0.clone()).ghost()).clicked() {
                    insert = Some((prefix, n.0.clone()));
                }
            }
        });
        if let (Some((drop, with)), Some(at)) = (insert, byte) {
            ed.text.replace_range(at - drop..at, &with);
            let end = egui::text::CCursor::new(ed.text[..at - drop + with.len()].chars().count());
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
        ed.check();
        ui.horizontal(|ui| {
            let color = if ed.err.is_empty() { k.muted } else { k.down };
            ui.add(egui::Label::new(text::rich(ed.status(), 12.0, 400, color)).wrap());
            if !ed.message.is_empty() {
                ui.label(text::rich(&ed.message, 12.0, 400, k.accent));
            }
        });
        footer(
            ui,
            |ui| {
                if file.is_some() {
                    let words = t(if deleting { "再点一次删除" } else { "删除" });
                    delete = ui.add(Button::new(words).name(t("删除指标"))).clicked();
                    folder = ui.add(Button::new(t("在文件夹中显示"))).clicked();
                }
                copy = ui.add(Button::new(t("复制代码")).name(t("复制脚本代码"))).clicked();
            },
            |ui| {
                if ed.err.is_empty() {
                    let words = t(if on_chart { "保存并关闭" } else { "保存并加到图上" });
                    if ui.add(Button::new(words).primary()).clicked() {
                        save = Some(true);
                    }
                }
                if ui.add(Button::new(t("保存")).name(t("保存指标"))).clicked() {
                    save = Some(false);
                }
                cancel = ui.add(Button::new(t(if cancelling { "放弃修改" } else { "取消" }))).clicked();
            },
        );
    });
    if copy {
        app.m.host.copy_text(&ed.text);
        ed.message = t("代码已复制，可以发给别人");
    }
    let key = ed.key.clone();
    app.m.strategy.editor = Some(ed);
    if let (true, Some(f)) = (folder, &file) {
        app.m.host.show_in_folder(Path::new(f));
    }
    if delete {
        if !deleting {
            app.m.arm_editor("delete");
        } else {
            match app.m.delete_script(&key) {
                Ok(()) => app.m.leave_editor(),
                Err(e) => {
                    if let Some(ed) = &mut app.m.strategy.editor {
                        ed.message = tf!("没删掉：%s", e);
                    }
                }
            }
        }
    } else if let Some(add) = save {
        app.m.save_editor(add);
    } else if cancel {
        app.m.close_editor(cancelling);
    } else if out.close {
        app.m.close_editor(false);
    }
}

fn import(app: &mut App, ctx: &egui::Context) {
    let mut url = app.m.custom.import.url.clone();
    let (busy, err) = (app.m.custom.import.busy, app.m.custom.import.err.clone());
    let mut fetch = false;
    let out = Dialog::new("script-import", t("从 URL / Gist 导入")).width(560.0).show(ctx, |ui| {
        let k = rb_ui::kit::theme::palette(ui.ctx());
        ui.add(egui::Label::new(text::rich(t("贴上 Pine 脚本的 raw 链接、GitHub 文件链接或 Gist 链接，取到后在编辑器里看过代码再保存。"), 12.0, 400, k.muted)).wrap());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let field = TextField::new(&mut url, t("脚本链接")).hint("https://gist.github.com/…").width(420.0).id(Id::unique("script-url"));
            fetch = field.autofocus().show(ui).submitted;
            let words = t(if busy { "获取中…" } else { "获取" });
            fetch |= ui.add(Button::new(words).primary().name(t("获取脚本"))).clicked();
        });
        if !err.is_empty() {
            ui.add(egui::Label::new(text::rich(&err, 12.0, 400, k.down)).wrap());
        }
    });
    app.m.custom.import.url = url;
    if fetch {
        app.m.fetch_script();
    }
    if out.close {
        app.m.close_script_import();
    }
}
