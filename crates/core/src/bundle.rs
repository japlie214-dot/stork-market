//! bundle.go: exporting and importing the setup, and the sync folder. Owner:
//! settings.
//!
//! The lead's code calls `push_soon` (from save) and `watch_sync` (from
//! start). A bundle taken from the folder is handed to the window
//! (`take_synced`), which starts over on it; `Syncer::adopt` tells the new
//! start that what it holds is what the folder has.

use std::{
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    custom::read_scripts,
    model::Model,
    settings::{Settings, save_settings, write_atomic},
    spawn::Task,
};
use rb_lang::{t, tf};

pub const BUNDLE_APP: &str = "OpenBar";
pub const BUNDLE_VERSION: i64 = 1;
pub const BUNDLE_FILE: &str = "OpenBar-sync.json";
/// How long after a change the sync folder gets it, once for the changes that
/// come together; and how often it is looked at.
pub const SYNC_DELAY_MS: u64 = 2_000;
pub const SYNC_EVERY_MS: u64 = 3_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigBundle {
    pub app: String,
    pub version: i64,
    /// Go's time.Time (RFC3339).
    pub saved: String,
    pub settings: Value,
    /// By file name in the indicators folder.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub scripts: std::collections::BTreeMap<String, String>,
}

/// A sync folder chosen that holds a bundle: whose setup to keep, the
/// folder's or this machine's, is the user's to say.
pub struct SyncOffer {
    pub dir: PathBuf,
    pub b: ConfigBundle,
    pub s: Box<Settings>,
}

#[derive(Default)]
pub struct Syncer {
    pub watching: bool,
    /// The folder watched and its poller.
    pub folder: Option<(PathBuf, Task)>,
    /// A push waits for SYNC_DELAY_MS.
    pub pending: bool,
    /// The folder's bundle is being read.
    pub reading: bool,
    /// The setup is being written to the folder.
    pub writing: bool,
    /// The folder's bundle as last read.
    pub modified: i64,
    /// What the folder and this machine last had alike.
    pub sum: [u8; 32],
    /// Why the folder does not sync.
    pub err: String,
    pub offer: Option<SyncOffer>,
    /// The folder's bundle, waiting for the user to be free: the folder, its
    /// stamp and its bytes.
    pub incoming: Option<(String, i64, Vec<u8>)>,
    /// Set on a start over a taken bundle: what is here is what the folder
    /// has.
    pub adopt: bool,
}

/// Why the setup cannot sync through `dir`.
pub fn usable_dir(dir: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(dir.is_dir(), tf!("找不到文件夹 %s", dir.display()));
    let probe = dir.join(format!(".openbar-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| anyhow::anyhow!(tf!("这个文件夹写不进去：%s", e.to_string())))?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

fn stamp(s: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(s).ok()
}

/// The file's last write, in nanoseconds.
fn modified(path: &Path) -> std::io::Result<i64> {
    let at = std::fs::metadata(path)?.modified()?;
    Ok(at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64))
}

impl Model {
    /// Syncs the setup through `dir`. A folder holding a bundle already, from
    /// another machine, waits for the user to say whose setup to keep.
    pub fn choose_sync_dir(&mut self, dir: &str) {
        (self.sync.err, self.sync.offer) = (String::new(), None);
        let path = Path::new(dir);
        if let Err(e) = usable_dir(path) {
            self.sync.err = e.to_string();
            return;
        }
        if let Ok(data) = std::fs::read(path.join(BUNDLE_FILE)) {
            match parse_bundle(&data) {
                Err(e) => self.sync.err = tf!("文件夹里的 %s 读不出来：%s", BUNDLE_FILE, e.to_string()),
                Ok(b) => match serde_json::from_value::<Settings>(b.settings.clone()) {
                    Err(e) => self.sync.err = tf!("文件夹里的 %s 读不出来：%s", BUNDLE_FILE, e.to_string()),
                    Ok(s) => self.sync.offer = Some(SyncOffer { dir: path.into(), b, s: Box::new(s) }),
                },
            }
            return;
        }
        self.sync_through(dir.into());
    }

    /// This machine's setup goes to `dir`.
    fn sync_through(&mut self, dir: String) {
        (self.set.sync_dir, self.set.sync_at, self.sync.sum) = (dir, None, [0; 32]);
        self.update_sync_watch();
        self.push_sync();
        self.save();
    }

    /// Syncs through the folder offered: `theirs` gives the settings to start
    /// over on, taken from it; else this machine's goes over it.
    pub fn settle_offer(&mut self, theirs: bool) -> Option<Vec<u8>> {
        let o = self.sync.offer.take()?;
        let dir = o.dir.to_string_lossy().into_owned();
        if !theirs {
            self.sync_through(dir);
            return None;
        }
        self.take_from(&dir, &o.b).map_err(|e| self.sync.err = e.to_string()).ok()
    }

    /// The settings that the bundle `dir` holds makes of this machine's.
    fn take_from(&mut self, dir: &str, b: &ConfigBundle) -> anyhow::Result<Vec<u8>> {
        let data = self.take_bundle(&serde_json::to_vec(b)?)?;
        let mut s: Value = serde_json::from_slice(&data)?;
        if let Some(map) = s.as_object_mut() {
            map.insert("SyncDir".into(), dir.into());
            map.insert("SyncAt".into(), b.saved.clone().into());
        }
        // what is here is left as it is until the window starts over
        (self.set.sync_dir, self.set.sync_at) = (dir.into(), stamp(&b.saved));
        Ok(serde_json::to_vec_pretty(&s)?)
    }

    pub fn stop_sync(&mut self) {
        (self.set.sync_dir, self.set.sync_at) = (String::new(), None);
        self.update_sync_watch();
        self.sync = Syncer { watching: self.sync.watching, ..Default::default() };
        self.save();
    }

    /// Pushes the setup SYNC_DELAY_MS after it changed.
    pub fn push_soon(&mut self) {
        if self.set.sync_dir.is_empty() || self.sync.pending {
            return;
        }
        self.sync.pending = true;
        let post = self.post();
        self.spawn(async move {
            tokio::time::sleep(Duration::from_millis(SYNC_DELAY_MS)).await;
            post.post(|m| {
                m.sync.pending = false;
                m.push_away();
            });
        })
        .detach();
    }

    /// Writes the setup to the sync folder, unless the folder has it.
    pub fn push_sync(&mut self) {
        if self.set.sync_dir.is_empty() {
            return;
        }
        let now = self.now();
        let file = Path::new(&self.set.sync_dir).join(BUNDLE_FILE);
        let written = self.bundle_at(now).and_then(|(data, sum)| put_bundle(&file, &data, sum, self.sync.sum));
        self.pushed(now, written);
    }

    /// `push_sync` away from the window: a sync folder may be a slow share.
    /// Until it is written, nothing read from the folder is taken.
    pub fn push_away(&mut self) {
        let dir = self.set.sync_dir.clone();
        if dir.is_empty() {
            return;
        }
        if self.sync.writing {
            return self.push_soon();
        }
        let now = self.now();
        let (data, sum) = match self.bundle_at(now) {
            Ok(made) => made,
            Err(e) => return self.pushed(now, Err(e)),
        };
        self.sync.writing = true;
        let (last, post) = (self.sync.sum, self.post());
        self.spawn(async move {
            let written = put_bundle(&Path::new(&dir).join(BUNDLE_FILE), &data, sum, last);
            post.post(move |m| {
                m.sync.writing = false;
                if dir == m.set.sync_dir {
                    m.pushed(now, written);
                }
            });
        })
        .detach();
    }

    fn pushed(&mut self, now: i64, written: anyhow::Result<Option<[u8; 32]>>) {
        match written {
            Ok(None) => {}
            Err(e) => self.sync.err = tf!("同步文件夹写不进去：%s", e.to_string()),
            Ok(Some(sum)) => {
                (self.sync.err, self.sync.sum) = (String::new(), sum);
                self.set.sync_at = DateTime::from_timestamp_millis(now).map(|t| t.fixed_offset());
                // not save, which would push again
                let current = self.current();
                if let Err(e) = save_settings(&self.file, &current, self.vault.as_deref()) {
                    self.save_err = e.to_string();
                }
            }
        }
    }

    /// Looks at the sync folder every SYNC_EVERY_MS while the app runs.
    pub fn watch_sync(&mut self) {
        self.sync.watching = true;
        if std::mem::take(&mut self.sync.adopt)
            && let Ok((_, sum)) = self.bundle_at(self.now())
        {
            self.sync.sum = sum;
        }
        self.update_sync_watch();
    }

    fn update_sync_watch(&mut self) {
        if !self.sync.watching {
            return;
        }
        let dir = PathBuf::from(&self.set.sync_dir);
        if self.sync.folder.as_ref().is_some_and(|(d, _)| *d != dir) {
            (self.sync.folder, self.sync.modified) = (None, 0);
        }
        if self.set.sync_dir.is_empty() || self.sync.folder.is_some() {
            return;
        }
        let post = self.post();
        let task = self.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(SYNC_EVERY_MS)).await;
                post.post(Model::pull_sync);
            }
        });
        self.sync.folder = Some((dir, task));
    }

    /// Reads the sync folder's bundle, away from the window, once it changed.
    /// A bundle gone from the folder is written again.
    pub fn pull_sync(&mut self) {
        let dir = self.set.sync_dir.clone();
        if dir.is_empty() || self.sync.reading || self.sync.writing {
            return;
        }
        self.sync.reading = true;
        let (seen, post) = (self.sync.modified, self.post());
        self.spawn(async move {
            let file = Path::new(&dir).join(BUNDLE_FILE);
            let read = modified(&file).and_then(|at| Ok((at, if at == seen { None } else { Some(std::fs::read(&file)?) })));
            post.post(move |m| {
                m.sync.reading = false;
                // read before or amid a write of ours: the next look tells
                if dir != m.set.sync_dir || m.sync.writing {
                    return;
                }
                match read {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        m.sync.sum = [0; 32];
                        m.push_away();
                    }
                    Err(e) => m.sync.err = tf!("同步文件夹读不出来：%s", e.to_string()),
                    Ok((at, Some(data))) => m.sync.incoming = Some((dir, at, data)),
                    Ok((_, None)) => {}
                }
            });
        })
        .detach();
    }

    /// The settings to start over on, if the folder's waiting bundle is
    /// another machine's: not the one this machine last wrote or took,
    /// whatever the machines' clocks say. The one it last had gets what
    /// changed here since. Call it only while the user is free.
    pub fn take_synced(&mut self) -> Option<Vec<u8>> {
        if self.sync.writing {
            return None;
        }
        let (dir, at, data) = self.sync.incoming.take()?;
        if dir != self.set.sync_dir {
            return None;
        }
        let b = match parse_bundle(&data) {
            Ok(b) => b,
            Err(e) => {
                (self.sync.err, self.sync.modified) = (tf!("文件夹里的 %s 读不出来：%s", BUNDLE_FILE, e.to_string()), at);
                return None;
            }
        };
        if stamp(&b.saved).is_some_and(|saved| self.set.sync_at == Some(saved)) {
            self.sync.modified = at;
            self.push_away();
            return None;
        }
        match self.take_from(&dir, &b) {
            Ok(settings) => {
                self.sync.modified = at;
                Some(settings)
            }
            Err(e) => {
                self.sync.err = e.to_string();
                None
            }
        }
    }
}

/// `s` with what is this machine's alone as `from` has it: the 快期 login, the
/// OANDA account and its token, the Twelve Data key, the local API, the SEC
/// contact and the sync folder. A token trades the account, so it stays with
/// the machine: never in an export.
pub fn machine_own(mut s: Value, from: &Value) -> Value {
    fn take(s: &mut Value, from: &Value, path: &[&str]) {
        let Some(map) = s.as_object_mut() else { return };
        let key = path[0];
        let had = from.get(key);
        if path.len() == 1 {
            match had {
                Some(v) => drop(map.insert(key.into(), v.clone())),
                None => drop(map.remove(key)),
            }
        } else if had.is_some() || map.contains_key(key) {
            let inner = map.entry(key).or_insert_with(|| Value::Object(Default::default()));
            take(inner, had.unwrap_or(&Value::Null), &path[1..]);
        }
    }
    for key in ["TqUser", "TqPass", "TqPassIn", "Oanda", "LocalAPI", "LocalAPIPort", "LocalAPIKey", "AIScripts", "SyncDir", "SyncAt", "SecContact"] {
        take(&mut s, from, &[key]);
    }
    take(&mut s, from, &["TwelveData", "Key"]);
    take(&mut s, from, &["TradeNotify", "Webhook"]);
    take(&mut s, from, &["AutoTrade", "SignalWebhook"]);
    s
}

/// Writes a bundle whose sum is `sum` to `file`, which last had `last`'s;
/// None when there is nothing to write.
fn put_bundle(file: &Path, data: &[u8], sum: [u8; 32], last: [u8; 32]) -> anyhow::Result<Option<[u8; 32]>> {
    if sum == last && file.exists() {
        return Ok(None);
    }
    write_atomic(file, data, 0o644)?;
    Ok(Some(sum))
}

/// Reads a bundle, refusing what is not one this version takes.
pub fn parse_bundle(data: &[u8]) -> anyhow::Result<ConfigBundle> {
    let b: ConfigBundle = serde_json::from_slice(data).ok().filter(|b: &ConfigBundle| b.app == BUNDLE_APP).ok_or_else(|| anyhow::anyhow!(t("这不是 OpenBar 的配置文件")))?;
    anyhow::ensure!((1..=BUNDLE_VERSION).contains(&b.version), t("这个配置文件来自更新版本的 OpenBar，请先升级"));
    anyhow::ensure!(b.settings.is_object(), t("配置文件里没有设置"));
    for name in b.scripts.keys() {
        let ok = !name.contains(['/', '\\']) && !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".pine");
        anyhow::ensure!(ok, tf!("配置文件里的脚本名不对：%s", name));
    }
    Ok(b)
}

impl Model {
    /// The setup as it is, saved at this moment.
    pub fn bundle(&self) -> anyhow::Result<Vec<u8>> {
        Ok(self.bundle_at(self.now())?.0)
    }

    /// The bundle stamped `now`, and the sum of what it holds but the stamp.
    fn bundle_at(&self, now: i64) -> anyhow::Result<(Vec<u8>, [u8; 32])> {
        let settings = machine_own(serde_json::to_value(&self.set)?, &Value::Null);
        let mut b = ConfigBundle { app: BUNDLE_APP.into(), version: BUNDLE_VERSION, saved: String::new(), settings, scripts: Default::default() };
        if let Some(dir) = self.indicators_dir() {
            for (path, f) in read_scripts(&dir, &Default::default()).0 {
                if let Some(name) = std::path::Path::new(&path).file_name() {
                    b.scripts.insert(name.to_string_lossy().into_owned(), f.src);
                }
            }
        }
        let sum = Sha256::digest(serde_json::to_vec(&b)?).into();
        b.saved = DateTime::from_timestamp_millis(now).unwrap_or_default().to_rfc3339();
        Ok((serde_json::to_vec_pretty(&b)?, sum))
    }

    /// The settings file `data`, a bundle, makes of this machine's: its
    /// scripts written, the setup there was kept beside the settings.
    pub fn take_bundle(&mut self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let b = parse_bundle(data)?;
        // Before anything is replaced: it must hold the scripts that go.
        if let Some(home) = self.file.parent().filter(|_| !self.file.as_os_str().is_empty()) {
            write_atomic(&home.join("OpenBar-backup.json"), &self.bundle()?, 0o600)?;
        }
        if !b.scripts.is_empty() {
            let dir = self.indicators_dir().ok_or_else(|| anyhow::anyhow!(t("没有放指标的文件夹")))?;
            std::fs::create_dir_all(&dir)?;
            for (name, src) in &b.scripts {
                write_atomic(&dir.join(name), src.as_bytes(), 0o644)?;
            }
        }
        let mut s = machine_own(b.settings, &serde_json::to_value(&self.set)?);
        // A bundle holds the one chart area: its charts are the one tab.
        if let Some(map) = s.as_object_mut() {
            map.remove("Tab");
            map.remove("Tabs");
        }
        Ok(serde_json::to_vec_pretty(&s)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_bundle_leaves_the_machines_keys() {
        let mut m = Model::test();
        m.set.oanda.token = "secret".into();
        m.set.tq_pass = "pass".into();
        m.set.watch = vec!["ETHUSDT".into()];
        let data = m.bundle().unwrap();
        let text = String::from_utf8(data.clone()).unwrap();
        assert!(!text.contains("secret") && !text.contains("\"pass\""), "{text}");
        let mut other = Model::test();
        other.set.oanda.token = "mine".into();
        let s: Value = serde_json::from_slice(&other.take_bundle(&data).unwrap()).unwrap();
        assert_eq!(s["Watch"], json!(["ETHUSDT"]));
        assert_eq!(s["Oanda"]["Token"], "mine");
        assert!(parse_bundle(b"{\"app\":\"x\"}").is_err());
    }
}
