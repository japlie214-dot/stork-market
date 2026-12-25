//! mcp_scripts.go: the MCP tools that read and save Pine scripts. Owner: api
//! and edgar.
//!
//! The chart's tools read what is on screen; these read the user's own code
//! and change it, so they also ask for the key in the command the settings
//! give, and saving is off until the user turns it on there.

use std::{io::Write as _, path::Path, sync::Arc};

use rb_lang::{t, tf};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    agent_api::on_model,
    app::shorten,
    custom::{Notice, custom_list},
    indicator::IndKind,
    mcp::args,
    model::Model,
    post::Post,
    strategy_view::StrategyEntry,
};

pub const MAX_MCP_SCRIPT: usize = 256 << 10;
/// In the scripts' folder, whose watcher skips folders.
pub const BACKUP_DIR: &str = "backup";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpScript {
    pub name: String,
    pub title: String,
    pub strategy: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub compile_error: String,
    #[serde(rename = "onActiveChart")]
    pub on_chart: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub runtime_error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub locked: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

fn kind(key: &str) -> Option<Arc<IndKind>> {
    custom_list().into_iter().find(|k| k.key == key)
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// A compile error or warning with where in `src` it is.
fn problem(src: &str, e: &rb_pine::Error) -> String {
    let before = String::from_utf8_lossy(&src.as_bytes()[..e.start.min(src.len())]).into_owned();
    let col = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
    format!("Line {}, column {col}: {}", rb_pine::line(src, e.start), e.msg)
}

/// A title as a file's name.
pub(crate) fn file_name(title: &str) -> String {
    let safe: String = title.trim().chars().map(|r| if r"/\:*?<>|".contains(r) || r == '"' || r < ' ' { '_' } else { r }).collect();
    let safe = safe.trim_matches(['.', ' ']);
    if safe.is_empty() { shorten(&t("我的指标"), 60) } else { shorten(safe, 60) }
}

/// A name Windows opens a device for, whatever follows its first dot. The
/// folder may be synced to Windows, so no system takes one.
fn windows_device(name: &str) -> bool {
    regex::Regex::new(r"(?i)^(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[0-9¹²³]) *(\.|$)").is_ok_and(|r| r.is_match(name))
}

/// Refuses a name that is not a plain, unused file name in `dir`.
fn new_script_name(dir: &Path, name: &str) -> Result<(), String> {
    if name.is_empty() || file_name(name) != name || windows_device(name) {
        return Err(format!("{name:?} cannot name a script: use up to 60 letters, digits, spaces, - or _, with no path and no Windows device name. Nothing was saved"));
    }
    // The file system has the last word: it may ignore case.
    match std::fs::symlink_metadata(dir.join(format!("{name}.pine"))) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!("a file named like {name}.pine is there already: call pine_read for the scripts' exact names. Nothing was saved")),
    }
}

fn keep_backup(file: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(file)?.write_all(data)
}

impl Model {
    /// Refuses a client without the key, and one that is to save while the
    /// user has not allowed it.
    fn mcp_script_access(&self, auth: &str, write: bool) -> Result<(), String> {
        let page = t("设置") + " › " + &t("本地接口");
        let key = &self.set.local_api_key;
        if key.is_empty() || !same(auth, &format!("Bearer {key}")) {
            return Err(format!("this MCP client has no valid Stork Market key, which the script tools need. Ask the user to run `claude mcp remove rustbar`, then copy the command in Stork Market's {page} and run it"));
        }
        let d = &self.settings_dialog;
        if write && (!self.set.ai_scripts || d.editing && !d.ai_scripts_before) {
            return Err(format!("the user has not allowed AI to change scripts. Ask them to tick “{}” in Stork Market's {page} and press {}. Nothing was saved", t("允许 AI 修改脚本"), t("确认")));
        }
        Ok(())
    }

    /// Why an assistant may not change the script keyed `key`, or "" when it
    /// may: an automatic run trades by it, or its signals or alerts go out to a
    /// webhook, which may trade on them. `strategy` is whether it is a
    /// strategy, or is to become one.
    pub fn script_lock(&self, key: &str, strategy: bool) -> String {
        for ix in self.all_auto_runs() {
            let run = self.run_at(ix);
            if run.on && self.run_follows(ix, key) {
                return format!("It is running: automatic paper trading places orders by it on {} {}.", run.symbol, run.interval);
            }
        }
        for c in self.all_cells() {
            for ind in c.indicators.iter().filter(|i| strategy && i.kind == key) {
                let mut keys = vec![String::new()];
                keys.extend(self.find_auto_runs_for_chart(ind.id, &c.symbol, &c.interval).into_iter().map(|i| self.run_at(i).key.clone()));
                let entry = StrategyEntry { ind_id: ind.id, ..Default::default() };
                let sends = keys.iter().any(|k| {
                    let (on, hook, _) = self.signal_alert_settings(k, &entry, &c.symbol, &c.interval);
                    on && !hook.trim().is_empty()
                });
                if sends {
                    return format!("It is a strategy on the {} {} chart while the strategy signal webhook is on, so its signals are sent out.", c.symbol, c.interval);
                }
            }
        }
        self.set
            .alerts
            .iter()
            .find(|a| a.active && a.ind_kind == key && !a.webhook.is_empty())
            .map_or_else(String::new, |a| format!("An active alert on {} sends its signals to a webhook.", a.symbol))
    }

    /// Whether run `ix` trades by the script keyed `key`. Indicators' ids are a
    /// chart's own, so it looks on the run's chart; when no chart shows the
    /// run's market now, on any, as the run goes on once its chart is back.
    fn run_follows(&self, ix: usize, key: &str) -> bool {
        let run = self.run_at(ix);
        let (mut bound, mut elsewhere) = (false, false);
        for c in self.all_cells() {
            let here = c.symbol == run.symbol && c.interval == run.interval;
            for ind in c.indicators.iter().filter(|i| run.ind_id <= 0 || i.id == run.ind_id) {
                if here && ind.kind == key {
                    return true;
                }
                bound = bound || here;
                elsewhere = elsewhere || ind.kind == key;
            }
        }
        !bound && elsewhere
    }

    fn mcp_script_of(&mut self, k: &IndKind) -> McpScript {
        let strategy = k.script.as_ref().is_some_and(|s| s.is_strategy);
        let mut out = McpScript {
            name: k.key.strip_prefix("pine:").unwrap_or(&k.key).to_owned(),
            title: k.name.clone(),
            strategy,
            compile_error: k.broken.clone(),
            locked: self.script_lock(&k.key, strategy),
            ..Default::default()
        };
        let id = self.active_id();
        let shown: Vec<_> = self.active_cell().indicators.iter().filter(|i| i.kind == k.key).cloned().collect();
        for ind in shown {
            out.on_chart = true;
            if ind.hidden || k.script.is_none() || !out.runtime_error.is_empty() {
                continue;
            }
            let err = self.on(id, |m| {
                m.update_series(&ind);
                let e = m.c()?.series.get(&ind.id)?.vm.as_ref()?.err.as_ref()?;
                Some(format!("at bar_index {}: {}", e.bar, e.msg))
            });
            out.runtime_error = err.flatten().unwrap_or_default();
        }
        out
    }

    fn mcp_notice(&mut self, text: String, edit: &str) {
        let at = self.now();
        self.custom.notices.push(Notice { text, edit: edit.into(), at });
        let extra = self.custom.notices.len().saturating_sub(3);
        self.custom.notices.drain(..extra);
    }

    fn write_script(&mut self, file: &Path, key: &str, src: &str) -> Result<(), String> {
        let mut tmp = file.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, src).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&tmp, file) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        // the watcher will find it: it is not new to the user
        self.custom.own_save.insert(key.into(), true);
        self.scan_scripts();
        Ok(())
    }

    /// Saves `src`, which compiles, to the script named `name` and says so on
    /// the chart. The script, and where the version before is.
    fn save_ai_script(&mut self, name: &str, src: &str, strategy: bool) -> Result<(Arc<IndKind>, String), String> {
        let Some(dir) = self.indicators_dir() else { return Err("Stork Market has no scripts folder".into()) };
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let key = format!("pine:{name}");
        let old = kind(&key).filter(|k| !k.custom.is_empty() && Path::new(&k.custom).parent() == Some(dir.as_path()));
        let was_strategy = old.as_ref().and_then(|o| o.script.as_ref()).is_some_and(|s| s.is_strategy);
        let why = self.script_lock(&key, strategy || was_strategy);
        if !why.is_empty() {
            return Err(why + " Nothing was saved. Save the change under another name, or ask the user to stop that first");
        }
        if self.strategy.editor.as_ref().is_some_and(|e| e.key == key) {
            return Err("the user has this script open in Stork Market's editor. Ask them to close it first. Nothing was saved".into());
        }
        let saved = |key: &str| kind(key).ok_or_else(|| "the script was written but could not be read back".to_string());
        let Some(old) = old else {
            new_script_name(&dir, name)?;
            self.write_script(&dir.join(format!("{name}.pine")), &key, src)?;
            let k = saved(&key)?;
            // A strategy is the user's to add: on a chart it may take the id
            // an auto-trading run follows, or post to the signal webhook.
            if strategy {
                self.mcp_notice(tf!("AI 新建了策略「%s」，在「指标 › 自定义」里添加", k.name), &key);
                return Ok((k, String::new()));
            }
            if !self.all_cells().any(|c| c.indicators.iter().any(|i| i.kind == key)) {
                let id = self.active_id();
                self.on(id, |m| m.add_indicator(&key));
            }
            self.mcp_notice(tf!("已把「%s」加到图上", k.name), &key);
            return Ok((k, String::new()));
        };
        let file = Path::new(&old.custom);
        let info = std::fs::symlink_metadata(file).map_err(|e| e.to_string())?;
        if !info.is_file() {
            let base = file.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("{base} is a link, not a file in the scripts folder. Nothing was saved"));
        }
        let was = std::fs::read(file).map_err(|e| e.to_string())?;
        if was == src.as_bytes() {
            return Ok((old, String::new()));
        }
        let backup = format!("{BACKUP_DIR}/{name} {}.pine", chrono::Local::now().format("%Y%m%d-%H%M%S%.6f"));
        keep_backup(&dir.join(&backup), &was).map_err(|e| format!("the version before could not be kept, so nothing was saved: {e}"))?;
        self.write_script(file, &key, src)?;
        let k = saved(&key)?;
        self.mcp_notice(tf!("AI 改了「%s」，上一版在脚本文件夹的 backup 里", k.name), &key);
        Ok((k, backup))
    }
}

pub(crate) async fn read(raw: Value, auth: String, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        name: String,
    }
    let a: Args = args(&raw)?;
    on_model(post, move |m| {
        m.mcp_script_access(&auth, false)?;
        if a.name.is_empty() {
            let list: Vec<McpScript> = m.my_scripts().iter().map(|k| m.mcp_script_of(k)).collect();
            return Ok(json!({"scripts": list}));
        }
        let Some(k) = kind(&format!("pine:{}", a.name)) else {
            return Err(format!("no script is named {:?}: call pine_read without a name for the list", a.name));
        };
        let src = std::fs::read_to_string(&k.custom).map_err(|e| e.to_string())?;
        let mut s = m.mcp_script_of(&k);
        s.source = src.trim_start_matches('\u{feff}').to_owned(); // Notepad's, which the compiler does not take
        Ok(json!(s))
    })
    .await?
}

pub(crate) async fn write(raw: Value, auth: String, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        name: String,
        source: String,
        check_only: bool,
    }
    #[derive(Serialize)]
    struct Out {
        #[serde(flatten)]
        script: McpScript,
        saved: bool,
        #[serde(skip_serializing_if = "String::is_empty")]
        backup: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
    }
    let a: Args = args(&raw)?;
    let (check_only, key) = (a.check_only, auth.clone());
    on_model(post, move |m| m.mcp_script_access(&key, !check_only)).await??;
    let source = a.source.strip_prefix('\u{feff}').unwrap_or(&a.source).to_owned();
    if source.len() > MAX_MCP_SCRIPT {
        return Err(format!("the script is {} bytes, over the limit of {MAX_MCP_SCRIPT}. Nothing was saved", source.len()));
    }
    let script = rb_pine::compile(&source).map_err(|e| format!("it does not compile, so nothing was saved. {}", problem(&source, &e)))?;
    let mut out = Out {
        script: McpScript { name: a.name.clone(), title: script.title.clone(), strategy: script.is_strategy, ..Default::default() },
        saved: false,
        backup: String::new(),
        warnings: script.warnings.iter().map(|w| problem(&source, w)).collect(),
    };
    if a.check_only {
        return Ok(json!(out));
    }
    let strategy = script.is_strategy;
    on_model(post, move |m| {
        // the user may have turned it off while it compiled
        m.mcp_script_access(&auth, true)?;
        let (k, backup) = m.save_ai_script(&a.name, &source, strategy)?;
        (out.script, out.backup, out.saved) = (m.mcp_script_of(&k), backup, true);
        Ok(json!(out))
    })
    .await?
}
