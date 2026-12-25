//! custom.go: the user's Pine scripts in the indicators folder, and the words
//! on the chart about them. Owner: indicators.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use rb_lang::{t, tf};

use crate::{indicator::IndKind, model::Model};

/// A script as the folder holds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptFile {
    pub path: PathBuf,
    pub src: String,
    pub modified: i64,
    pub size: u64,
}

/// A word on the chart for a moment: what came into the folder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notice {
    pub text: String,
    /// The script it is about, to open in the editor.
    pub edit: String,
    pub at: i64,
}

#[derive(Default)]
pub struct CustomState {
    /// The scripts' folder: beside the settings unless set.
    pub dir: Option<PathBuf>,
    pub notices: Vec<Notice>,
    /// Those OpenBar saved itself.
    pub own_save: HashMap<String, bool>,
    /// The folder's scripts as last read.
    pub known: HashMap<String, ScriptFile>,
    pub watch: Option<crate::spawn::Task>,
    /// Taking a script from a link: the dialog, and how links are fetched.
    pub import: crate::script_import::ScriptImport,
    pub fetcher: crate::script_import::ScriptFetcher,
}

/// The user's scripts as kinds, by key: `kind_of` has no model to ask.
static CUSTOMS: std::sync::RwLock<BTreeMap<String, Arc<IndKind>>> = std::sync::RwLock::new(BTreeMap::new());

pub fn is_script_key(key: &str) -> bool {
    key.starts_with("pine:")
}

/// The user's script keyed `key`; one whose file is gone is a kind that only
/// says so, so that the indicator keeps its settings till it comes back.
pub fn custom_kind(key: &str) -> Option<Arc<IndKind>> {
    let name = key.strip_prefix("pine:")?;
    if let Some(k) = CUSTOMS.read().ok()?.get(key) {
        return Some(k.clone());
    }
    Some(Arc::new(IndKind {
        key: key.into(),
        short: name.into(),
        name: name.into(),
        category: "自定义".into(),
        broken: tf!("找不到脚本文件 %s.pine", name),
        ..Default::default()
    }))
}

/// The folder's scripts, in the order of their keys.
pub fn custom_list() -> Vec<Arc<IndKind>> {
    CUSTOMS.read().map(|c| c.values().cloned().collect()).unwrap_or_default()
}

pub fn script_key(file: &Path) -> String {
    format!("pine:{}", file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
}

/// The folder's scripts, reading again only the files whose time or size
/// changed, and whether anything did.
pub fn read_scripts(dir: &Path, known: &HashMap<String, ScriptFile>) -> (HashMap<String, ScriptFile>, bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (HashMap::new(), !known.is_empty()) };
    let (mut out, mut changed) = (HashMap::new(), false);
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pine")) {
            continue;
        }
        let Ok(info) = e.metadata() else { continue };
        if info.is_dir() {
            continue;
        }
        let modified = info.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64);
        let key = path.to_string_lossy().into_owned();
        if let Some(old) = known.get(&key).filter(|o: &&ScriptFile| o.modified == modified && o.size == info.len()) {
            out.insert(key, old.clone());
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&path) else { continue };
        out.insert(key, ScriptFile { path, src, modified, size: info.len() });
        changed = true;
    }
    let changed = changed || out.len() != known.len();
    (out, changed)
}

fn compile_file(f: &ScriptFile, before: Option<&Arc<IndKind>>) -> IndKind {
    let key = script_key(&f.path);
    let name = key.trim_start_matches("pine:").to_string();
    let mut k = match rb_pine::compile(f.src.trim_start_matches('\u{feff}')) {
        Ok(s) => crate::scripts::script_kind(&key, s, "自定义", &name),
        Err(e) => IndKind {
            key: key.clone(),
            short: name.clone(),
            name: name.clone(),
            category: "自定义".into(),
            broken: tf!("第 %d 行：%s", rb_pine::line(&f.src, e.start), e.msg),
            pane: before.is_some_and(|b| b.pane), // its pane stays as it was
            ..Default::default()
        },
    };
    k.custom = f.path.to_string_lossy().into_owned();
    k.rev = f.modified + f.size as i64;
    k
}

/// Why a script does not run, or what it warns of, with the line.
pub fn error_text(src: &str, e: &rb_pine::Error) -> String {
    tf!("第 %d 行：%s", rb_pine::line(src, e.start), e.msg)
}

/// `dir/name.pine`, or name 2, name 3… while that is taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.join(format!("{name}.pine"));
    let mut n = 2;
    while p.exists() || CUSTOMS.read().is_ok_and(|c| c.contains_key(&script_key(&p))) {
        p = dir.join(format!("{name} {n}.pine"));
        n += 1;
    }
    p
}

/// The folder's README in the language shown. Its first line holds a hash of
/// the text, so any change to it, in either language, makes a new first line.
pub fn readme_text() -> String {
    use sha2::Digest;
    let text = if rb_lang::is_english() { include_str!("../indicators/readme_en.md") } else { include_str!("../indicators/readme.md") };
    let text = text.replace("\r\n", "\n");
    let sum: String = sha2::Sha256::digest(text.as_bytes())[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("<!-- rustbar-indicators-readme {sum} -->\n{text}")
}

/// Puts the folder's README there over any other text: an older one, or one
/// in the other language.
pub fn write_readme(dir: &Path) {
    let text = readme_text();
    let first = text.split('\n').next().unwrap_or_default();
    let p = dir.join("README.md");
    if std::fs::read_to_string(&p).is_ok_and(|data| data.starts_with(&format!("{first}\n"))) {
        return;
    }
    let _ = std::fs::write(p, text);
}

impl Model {
    pub fn indicators_dir(&self) -> Option<PathBuf> {
        if self.custom.dir.is_some() || self.file.as_os_str().is_empty() {
            return self.custom.dir.clone();
        }
        self.file.parent().map(|p| p.join("indicators"))
    }

    /// Reads the folder now, then looks again every 1.5 seconds: a script
    /// saved into it shows on the chart without a restart.
    pub fn watch_scripts(&mut self) {
        let Some(dir) = self.indicators_dir() else { return };
        let _ = std::fs::create_dir_all(&dir);
        write_readme(&dir);
        let (files, _) = read_scripts(&dir, &HashMap::new());
        self.take_scripts(files.clone(), true);
        let post = self.post();
        self.custom.watch = Some(self.spawn(async move {
            let mut files = files;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                let (next, changed) = read_scripts(&dir, &files);
                if !changed {
                    continue;
                }
                files = next.clone();
                post.post(move |m| m.take_scripts(next, false));
            }
        }));
    }

    /// Looks at the folder once.
    pub fn scan_scripts(&mut self) {
        let Some(dir) = self.indicators_dir() else { return };
        let (next, changed) = read_scripts(&dir, &self.custom.known);
        if changed {
            self.take_scripts(next, false);
        }
    }

    /// The scripts of this model's folder, in the order of their keys. The
    /// table is the process's, so it can hold other models' too.
    pub fn my_scripts(&self) -> Vec<Arc<IndKind>> {
        let mine: std::collections::HashSet<String> = self.custom.known.values().map(|f| script_key(&f.path)).collect();
        custom_list().into_iter().filter(|k| mine.contains(&k.key)).collect()
    }

    pub fn take_scripts(&mut self, files: HashMap<String, ScriptFile>, first: bool) {
        let old = CUSTOMS.read().map(|c| c.clone()).unwrap_or_default();
        let (mut next, mut added) = (BTreeMap::new(), Vec::new());
        for f in files.values() {
            let key = script_key(&f.path);
            let before = old.get(&key);
            if let Some(b) = before.filter(|b| b.custom == f.path.to_string_lossy() && b.rev == f.modified + f.size as i64) {
                next.insert(key, b.clone());
                continue;
            }
            let k = Arc::new(compile_file(f, before));
            next.insert(key.clone(), k.clone());
            if !self.custom.known.contains_key(&f.path.to_string_lossy().into_owned()) && !first && !self.custom.own_save.contains_key(&key) && !self.on_any_chart(&key) {
                added.push(k);
            }
        }
        // Only this folder's go: another model in the process (a test's) keeps
        // its own.
        if let Ok(mut c) = CUSTOMS.write() {
            for f in self.custom.known.values() {
                c.remove(&script_key(&f.path));
            }
            c.extend(next);
        }
        self.custom.known = files;
        self.custom.own_save.clear();
        // their inputs may have changed
        for tab in &mut self.tabs {
            for cell in &mut tab.cells {
                for ind in cell.indicators.iter_mut().filter(|i| is_script_key(&i.kind)) {
                    ind.fix();
                }
                cell.series.retain(|_, s| !is_script_key(&s.kind));
            }
        }
        added.sort_by(|a, b| a.key.cmp(&b.key));
        if added.len() > 3 {
            self.notice(tf!("文件夹里多了 %d 个指标，在「指标 › 自定义」里添加", added.len()), "");
        } else {
            for k in added {
                if !k.broken.is_empty() {
                    self.notice(tf!("「%s」有错，%s", k.name, k.broken), &k.key);
                    continue;
                }
                self.add_indicator(&k.key);
                self.notice(tf!("已把「%s」加到图上", k.name), "");
            }
        }
        self.scripts_changed();
    }

    /// Tells the folder's status and the charts of the scripts as they are now.
    fn scripts_changed(&mut self) {
        self.write_status();
        for c in self.cells_mut() {
            c.repaint_data();
        }
        self.publish_ui();
    }

    /// Saves `src` to the script keyed `key`, or to a new file named after its
    /// title when there is none, and reads it at once. The script's key.
    pub fn save_script(&mut self, key: &str, src: &str) -> anyhow::Result<String> {
        let Some(dir) = self.indicators_dir() else { anyhow::bail!(t("没有放指标的文件夹")) };
        std::fs::create_dir_all(&dir)?;
        let file = match crate::indicator::kind_of(key).filter(|k| !k.custom.is_empty()) {
            Some(k) => PathBuf::from(&k.custom),
            None => {
                let name = rb_pine::compile(src).map_or_else(|_| t("我的指标"), |s| s.title.clone());
                free_name(&dir, &crate::mcp_scripts::file_name(&name))
            }
        };
        let mut tmp = file.clone().into_os_string();
        tmp.push(".tmp");
        std::fs::write(&tmp, src)?;
        if let Err(e) = std::fs::rename(&tmp, &file) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        let key = script_key(&file);
        // the watcher will find it: it is not new to the user
        self.custom.own_save.insert(key.clone(), true);
        self.scan_scripts();
        Ok(key)
    }

    /// Moves the script to the trash and takes its indicators off every chart,
    /// those the layout and the tabs hide too.
    pub fn delete_script(&mut self, key: &str) -> anyhow::Result<()> {
        let Some(k) = crate::indicator::kind_of(key).filter(|k| !k.custom.is_empty()) else { return Ok(()) };
        self.host.trash_file(Path::new(&k.custom))?;
        if let Ok(mut c) = CUSTOMS.write() {
            c.remove(key);
        }
        self.custom.known.remove(&k.custom);
        for id in self.all_cell_ids() {
            self.on(id, |m| {
                let gone: Vec<i64> = m.c().map_or_else(Vec::new, |c| c.indicators.iter().filter(|i| i.kind == key).map(|i| i.id).collect());
                for ind in gone {
                    m.remove_indicator(ind);
                }
            });
        }
        self.write_status();
        self.publish_ui();
        Ok(())
    }

    /// Adds the script on the clipboard: to the folder and the chart when it
    /// runs, else to the editor to be put right.
    pub fn import_clipboard(&mut self) {
        let src = self.host.read_clipboard();
        let src = src.trim();
        if src.is_empty() {
            self.notice(t("剪贴板里没有文字，先在 TradingView 或编辑器里复制指标的代码"), "");
            return;
        }
        if rb_pine::compile(src).is_err() {
            self.open_editor("", src);
            return;
        }
        match self.save_script("", &format!("{src}\n")) {
            Ok(key) => {
                self.add_indicator(&key);
                let name = crate::indicator::kind_of(&key).map_or_else(String::new, |k| k.name.clone());
                self.notice(tf!("已从剪贴板导入「%s」，加到了图上", name), "");
            }
            Err(e) => self.notice(tf!("没存上：%s", e), ""),
        }
    }

    /// Writes _status.json: whether each script runs, and if not why, for an
    /// agent writing them.
    pub fn write_status(&self) {
        let Some(dir) = self.indicators_dir() else { return };
        let mut files = serde_json::Map::new();
        for k in self.my_scripts() {
            let mut e = serde_json::json!({"key": k.key, "title": k.name, "ok": k.broken.is_empty()});
            if !k.broken.is_empty() {
                e["error"] = k.broken.clone().into();
            }
            e["overlay"] = (!k.pane).into();
            if !k.params.is_empty() {
                e["inputs"] = k.params.iter().map(|p| p.name.clone()).collect::<Vec<_>>().into();
            }
            if !k.plots.is_empty() {
                e["plots"] = k.plots.iter().map(|p| p.name.clone()).collect::<Vec<_>>().into();
            }
            if let Some(s) = k.script.as_ref().filter(|s| !s.warnings.is_empty()) {
                e["warnings"] = s.warnings.iter().map(|w| error_text(s.source(), w)).collect::<Vec<_>>().into();
            }
            e["on_chart"] = self.on_any_chart(&k.key).into();
            let base = Path::new(&k.custom).file_name().unwrap_or_default().to_string_lossy().into_owned();
            files.insert(base, e);
        }
        let st = serde_json::json!({"updated": chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true), "files": files});
        let tmp = dir.join("_status.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&st).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("_status.json"));
        }
    }

    fn on_any_chart(&self, key: &str) -> bool {
        self.tabs.iter().any(|t| t.cells.iter().any(|c| c.indicators.iter().any(|i| i.kind == key)))
    }

    /// A word on the chart for a moment; the newest three are kept.
    pub(crate) fn notice(&mut self, text: String, edit: &str) {
        let at = self.now();
        self.custom.notices.push(Notice { text, edit: edit.into(), at });
        let extra = self.custom.notices.len().saturating_sub(3);
        self.custom.notices.drain(..extra);
        self.publish_ui();
    }
}
