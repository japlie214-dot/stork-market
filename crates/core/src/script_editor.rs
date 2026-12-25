//! script_editor.go: opening, checking and leaving the editor of the user's
//! scripts (the text editing is the app's). Owner: indicators.

use std::{path::Path, sync::Arc};

use rb_lang::{is_english, t, tf};

use crate::{custom::error_text, indicator::kind_of, model::Model};

/// How long 取消 and 删除 wait to be clicked again, in ms.
pub const ARMED_MS: i64 = 4_000;

#[derive(Default)]
pub struct ScriptEditor {
    /// The script edited; "" for a new one.
    pub key: String,
    /// What is typed.
    pub text: String,
    /// The text last compiled.
    pub checked: Option<String>,
    /// Why it does not run, with the line.
    pub err: String,
    /// Where it goes wrong, or what to warn of: byte ranges, and whether errors.
    pub marks: Vec<(usize, usize, bool)>,
    pub script: Option<Arc<rb_pine::Script>>,
    /// What the file holds, to tell unsaved changes.
    pub saved: String,
    /// When 取消 or 删除 asked to be clicked again, and which.
    pub armed: i64,
    pub arming: String,
    /// What the last save did.
    pub message: String,
    /// Opened from the indicator list, which it goes back to as it closes.
    pub from_list: bool,
}

impl ScriptEditor {
    /// Compiles the text when it changed.
    pub fn check(&mut self) {
        if self.checked.as_ref() == Some(&self.text) {
            return;
        }
        self.checked = Some(self.text.clone());
        (self.err, self.script) = (String::new(), None);
        self.marks.clear();
        match rb_pine::compile(&self.text) {
            Err(e) => {
                self.err = error_text(&self.text, &e);
                self.marks.push((e.start, e.end.max(e.start + 1), true));
            }
            Ok(s) => {
                self.marks.extend(s.warnings.iter().map(|w| (w.start, w.end.max(w.start + 1), false)));
                self.script = Some(s);
            }
        }
    }

    /// What the line under the text says of the script.
    pub fn status(&self) -> String {
        if !self.err.is_empty() {
            return self.err.clone();
        }
        let Some(s) = &self.script else { return String::new() };
        let place = if s.overlay { t("画在 K 线上") } else { t("画在 K 线下方单独一栏") };
        let mut text = tf!("能运行 · %s", place);
        if !s.inputs.is_empty() {
            text += " · ";
            text += &tf!("%d 个参数", s.inputs.len());
        }
        if let Some(w) = s.warnings.first() {
            text += " · ";
            text += &error_text(s.source(), w);
        }
        if s.warnings.len() > 1 {
            text += &tf!("（还有 %d 条提示）", s.warnings.len() - 1);
        }
        text
    }
}

/// What a new indicator starts as, in the language shown.
pub fn new_script() -> &'static str {
    if is_english() {
        r#"//@version=6
indicator("My indicator", overlay = true)
length = input.int(20, "Length", minval = 1)
src = input.source(close, "Source")
plot(ta.sma(src, length), "MA", color = color.orange, linewidth = 2)
"#
    } else {
        r#"//@version=6
indicator("我的指标", overlay = true)
length = input.int(20, "周期", minval = 1)
src = input.source(close, "源")
plot(ta.sma(src, length), "均线", color = color.orange, linewidth = 2)
"#
    }
}

/// The built-in names that start as `prefix` does, functions without their "(".
pub fn completions(prefix: &str) -> Vec<(String, bool)> {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    if prefix.is_empty() {
        return Vec::new();
    }
    let names = NAMES.get_or_init(|| {
        let mut n = rb_pine::names();
        n.extend(["indicator(", "plot(", "hline(", "fill(", "bgcolor(", "plotshape(", "plotchar("].map(String::from));
        n
    });
    names.iter().filter(|n| n.starts_with(prefix)).take(60).map(|n| (n.trim_end_matches('(').to_string(), n.ends_with('('))).collect()
}

impl Model {
    /// Opens the script keyed `key`, or a new one holding `src`.
    pub fn open_editor(&mut self, key: &str, src: &str) {
        let (key, text) = match kind_of(key).filter(|k| !k.custom.is_empty()) {
            Some(k) => match std::fs::read_to_string(&k.custom) {
                Ok(text) => (key.to_string(), text),
                Err(e) => {
                    let base = Path::new(&k.custom).file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.notice(tf!("读不了 %s：%s", base, e), "");
                    return;
                }
            },
            None => (String::new(), src.to_string()),
        };
        let saved = if key.is_empty() { String::new() } else { text.clone() };
        let from_list = self.ind.list;
        let mut ed = ScriptEditor { key, text, saved, from_list, ..Default::default() };
        ed.check();
        self.strategy.editor = Some(ed);
        self.ind.list = false;
        self.publish_ui();
    }

    /// Closes the editor, back to the indicator list when it was opened there.
    pub fn leave_editor(&mut self) {
        if let Some(ed) = self.strategy.editor.take() {
            self.ind.list = ed.from_list;
        }
        self.publish_ui();
    }

    /// Whether `action` was asked for and waits for its second click.
    pub fn editor_armed(&self, action: &str) -> bool {
        let now = self.now();
        self.strategy.editor.as_ref().is_some_and(|ed| ed.arming == action && now - ed.armed < ARMED_MS)
    }

    pub fn arm_editor(&mut self, action: &str) {
        let now = self.now();
        if let Some(ed) = &mut self.strategy.editor {
            (ed.arming, ed.armed) = (action.to_string(), now);
        }
        self.publish_ui();
    }

    pub fn close_editor(&mut self, force: bool) {
        let Some(ed) = &self.strategy.editor else { return };
        if !force && ed.text != ed.saved && !self.editor_armed("cancel") {
            self.arm_editor("cancel");
            return;
        }
        self.leave_editor();
    }

    /// 保存, and with `add` 保存并加到图上: onto the active chart unless there.
    pub fn save_editor(&mut self, add: bool) {
        let Some((key, src)) = self.strategy.editor.as_ref().map(|e| (e.key.clone(), e.text.clone())) else { return };
        let on_chart = self.editor_on_chart();
        let saved = self.save_script(&key, &src);
        let Some(ed) = &mut self.strategy.editor else { return };
        let key = match saved {
            Ok(key) => key,
            Err(e) => {
                ed.message = tf!("没存上：%s", e);
                return;
            }
        };
        (ed.key, ed.saved) = (key.clone(), src);
        let Some(k) = kind_of(&key) else { return };
        ed.message = tf!("已保存到 %s", Path::new(&k.custom).file_name().unwrap_or_default().to_string_lossy());
        if add {
            if !on_chart && k.broken.is_empty() {
                self.add_indicator(&key);
            }
            self.leave_editor();
        }
    }

    /// Whether the active chart shows the script edited.
    pub fn editor_on_chart(&self) -> bool {
        self.strategy
            .editor
            .as_ref()
            .is_some_and(|e| !e.key.is_empty() && self.active_cell().indicators.iter().any(|i| i.kind == e.key))
    }
}
