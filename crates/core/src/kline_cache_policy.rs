//! kline_cache_policy.go: what the cache keeps and for how long. Owner: feeds
//! and caches.
//!
//! Only the bars of markets on a watchlist are kept; those of one taken off
//! all of them stay a day more.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use chrono::{DateTime, Datelike, SecondsFormat};
use serde::{Deserialize, Serialize};

use crate::{
    kline_cache::{KLINE_CACHE_VERSION, KlineCache, KlineCacheKey, atomic_kline_write},
    model::Model,
};

pub const KLINE_REMOVAL_GRACE_MS: i64 = 24 * 3_600_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KlineCacheIdentity {
    pub source: String,
    pub market: String,
    pub symbol: String,
}

impl KlineCacheIdentity {
    /// The folder of all the market's bar sizes and profiles.
    pub fn dir(&self, root: &Path) -> PathBuf {
        let key = KlineCacheKey {
            source: self.source.clone(),
            market: self.market.clone(),
            symbol: self.symbol.clone(),
            interval: "1m".into(),
            profile: "default".into(),
        };
        key.path(root).ancestors().nth(3).map(Path::to_path_buf).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KlineCacheTicket {
    pub symbol: u64,
    pub group: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KlineCacheEntry {
    pub identity: KlineCacheIdentity,
    /// When it goes, Unix ms; 0 while the market is listed.
    #[serde(with = "go_time")]
    pub deadline: i64,
}

/// Go's time.Time in JSON, its zero time as 0.
mod go_time {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn text(ms: i64) -> String {
        match DateTime::from_timestamp_millis(ms).filter(|_| ms != 0) {
            Some(t) => t.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            None => "0001-01-01T00:00:00Z".into(),
        }
    }
    pub fn parse(s: &str) -> Option<i64> {
        let t = DateTime::parse_from_rfc3339(s).ok()?;
        match t.year() {
            1 => Some(0),
            y if y < 2000 => None,
            _ => Some(t.timestamp_millis()),
        }
    }
    pub fn serialize<S: Serializer>(ms: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&text(*ms))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        parse(&String::deserialize(d)?).ok_or_else(|| D::Error::custom("invalid Kline cache deadline"))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KlineCacheMetadata {
    pub version: i64,
    pub entries: Option<Vec<KlineCacheEntry>>,
    pub removed: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
pub struct KlineCachePolicy {
    pub root: PathBuf,
    /// Whether `root`'s policy has been looked at.
    pub ready: bool,
    pub members: HashSet<String>,
    pub entries: HashMap<KlineCacheIdentity, KlineCacheEntry>,
    pub removed: HashMap<String, i64>,
    pub symbols: HashMap<String, u64>,
    pub groups: HashMap<KlineCacheIdentity, u64>,
    pub err: String,
    pub load_failed: bool,
    /// The clock, Unix ms; the computer's when `None`.
    pub now: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
}

impl KlineCachePolicy {
    pub fn now_ms(&self) -> i64 {
        match &self.now {
            Some(now) => now(),
            None => chrono::Utc::now().timestamp_millis(),
        }
    }

    /// Whether `id` was taken off every list longer ago than the grace.
    pub(crate) fn expired(&self, id: &KlineCacheIdentity) -> bool {
        let deadline = self.entries.get(id).map_or(0, |e| e.deadline);
        !self.members.contains(&id.symbol) && deadline != 0 && self.now_ms() >= deadline
    }

    pub(crate) fn ticket_valid(&self, id: &KlineCacheIdentity, t: KlineCacheTicket) -> bool {
        t.symbol == self.symbols.get(&id.symbol).copied().unwrap_or(0) && t.group == self.groups.get(id).copied().unwrap_or(0)
    }

    fn load(&mut self, data: &[u8]) -> Result<(), &'static str> {
        let meta: KlineCacheMetadata = serde_json::from_slice(data).ok().filter(|m: &KlineCacheMetadata| m.version == 1).ok_or("invalid Kline cache policy metadata")?;
        for e in meta.entries.unwrap_or_default() {
            if e.identity.source.is_empty() || e.identity.market.is_empty() || e.identity.symbol.is_empty() {
                return Err("invalid Kline cache deadline or identity");
            }
            if self.entries.insert(e.identity.clone(), e).is_some() {
                return Err("duplicate Kline cache identity");
            }
        }
        for (sym, deadline) in meta.removed {
            let deadline = go_time::parse(&deadline).unwrap_or(0);
            if sym.is_empty() || deadline == 0 {
                return Err("invalid Kline cache removal deadline");
            }
            self.removed.insert(sym, deadline);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct KlineCacheRow {
    pub identity: KlineCacheIdentity,
    pub bytes: u64,
    pub intervals: Vec<String>,
    pub watched: bool,
    pub deadline: i64,
}

/// A symbolic link, a junction or another reparse point.
fn is_link(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if info.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    info.file_type().is_symlink()
}

/// Rejects links and junctions in every existing component from `path` up to
/// and including `root`, and a path outside it.
pub fn safe_kline_path(root: &Path, path: &Path) -> anyhow::Result<()> {
    let root = std::path::absolute(root)?;
    let path = std::path::absolute(path)?;
    let inside = path.strip_prefix(&root).is_ok_and(|rel| rel.components().all(|c| matches!(c, std::path::Component::Normal(_))));
    anyhow::ensure!(inside, "cache path outside root");
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(info) => anyhow::ensure!(!is_link(&info), "cache link refused: {}", p.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if p == root {
            break;
        }
    }
    Ok(())
}

/// Fails if there is a link anywhere below `dir`.
fn no_links_below(dir: &Path) -> anyhow::Result<()> {
    let info = match fs::symlink_metadata(dir) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    anyhow::ensure!(!is_link(&info), "cache link refused: {}", dir.display());
    if info.is_dir() {
        for entry in fs::read_dir(dir)? {
            no_links_below(&entry?.path())?;
        }
    }
    Ok(())
}

/// Every `data.json` below `dir`, links reported and not followed.
fn data_files(dir: &Path, files: &mut Vec<PathBuf>, problems: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                problems.push(e.to_string());
            }
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(info) = fs::symlink_metadata(&path) else { continue };
        if is_link(&info) {
            problems.push(format!("cache link refused: {}", path.display()));
        } else if info.is_dir() {
            data_files(&path, files, problems);
        } else if entry.file_name() == "data.json" {
            files.push(path);
        }
    }
}

/// The market a cache file's own header names, if the file is where it says.
fn header_of(root: &Path, path: &Path) -> io::Result<Option<KlineCacheIdentity>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Header {
        version: i64,
        key: KlineCacheKey,
    }
    let data = fs::read(path)?;
    let Ok(h) = serde_json::from_slice::<Header>(&data) else { return Ok(None) };
    let ok = h.version == KLINE_CACHE_VERSION && h.key.path(root) == path && !h.key.source.is_empty() && !h.key.market.is_empty() && !h.key.symbol.is_empty();
    Ok(ok.then(|| h.key.group()))
}

impl KlineCache {
    pub fn configure(&self, root: &Path, members: HashSet<String>) {
        let mut p = self.policy.lock();
        if p.root != root || !p.ready {
            *p = KlineCachePolicy { root: root.to_path_buf(), ready: true, load_failed: true, now: p.now.take(), ..Default::default() };
            let file = root.join("policy.json");
            if let Err(e) = safe_kline_path(root, &file) {
                p.err = e.to_string();
                return;
            }
            match fs::read(&file) {
                Ok(data) => {
                    if let Err(e) = p.load(&data) {
                        p.err = e.into();
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    p.err = e.to_string();
                    return;
                }
            }
            p.load_failed = false;
        }
        let p = &mut *p;
        let mut changed = false;
        let now = p.now_ms();
        for sym in &p.members {
            if !members.contains(sym) {
                *p.symbols.entry(sym.clone()).or_default() += 1;
                p.removed.insert(sym.clone(), now + KLINE_REMOVAL_GRACE_MS);
                changed = true;
            }
        }
        for sym in &members {
            changed |= p.removed.remove(sym).is_some();
        }
        p.members = members;
        for (id, e) in &mut p.entries {
            let deadline = e.deadline;
            if p.members.contains(&id.symbol) {
                e.deadline = 0;
            } else if let Some(&d) = p.removed.get(&id.symbol) {
                e.deadline = d;
            } else if e.deadline == 0 {
                e.deadline = now + KLINE_REMOVAL_GRACE_MS;
                p.removed.insert(id.symbol.clone(), e.deadline);
            }
            changed |= e.deadline != deadline;
        }
        if changed || !p.err.is_empty() && !p.load_failed {
            persist(p);
        }
    }

    /// Enters `id` in the policy, a market on no list with a day left.
    pub(crate) fn admit_locked(&self, p: &mut KlineCachePolicy, id: &KlineCacheIdentity) -> bool {
        if !p.err.is_empty() || !p.ready {
            return false;
        }
        if p.entries.contains_key(id) {
            return true;
        }
        let mut deadline = 0;
        if !p.members.contains(&id.symbol) {
            deadline = p.removed.get(&id.symbol).copied().unwrap_or(0);
            if deadline == 0 {
                deadline = p.now_ms() + KLINE_REMOVAL_GRACE_MS;
                p.removed.insert(id.symbol.clone(), deadline);
            }
        }
        p.entries.insert(id.clone(), KlineCacheEntry { identity: id.clone(), deadline });
        persist(p)
    }

    pub fn ticket(&self, id: &KlineCacheIdentity) -> KlineCacheTicket {
        let p = self.policy.lock();
        KlineCacheTicket { symbol: p.symbols.get(&id.symbol).copied().unwrap_or(0), group: p.groups.get(id).copied().unwrap_or(0) }
    }

    fn remove_locked(&self, root: &Path, id: &KlineCacheIdentity) -> anyhow::Result<()> {
        let dir = id.dir(root);
        safe_kline_path(root, &dir)?;
        no_links_below(&dir)?;
        self.forget_below(&dir);
        match fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Deletes one market's bars.
    pub fn clear(&self, id: &KlineCacheIdentity) -> anyhow::Result<()> {
        let mut p = self.policy.lock();
        anyhow::ensure!(p.ready, "cache not initialized");
        *p.groups.entry(id.clone()).or_default() += 1;
        self.remove_locked(&p.root, id)
    }

    /// What the cache holds, and what was wrong with it. Inventory reads run
    /// outside the lock; only metadata transitions and deletion take it, and
    /// cleanup rechecks the membership just before deleting.
    pub fn scan(&self) -> (Vec<KlineCacheRow>, Option<anyhow::Error>) {
        let (root, mut known, policy_err) = {
            let p = self.policy.lock();
            let known: HashMap<PathBuf, KlineCacheIdentity> = p.entries.keys().map(|id| (id.dir(&p.root), id.clone())).collect();
            (p.root.clone(), known, p.err.clone())
        };
        if root.as_os_str().is_empty() {
            return (Vec::new(), None);
        }
        if let Err(e) = safe_kline_path(&root, &root) {
            return (Vec::new(), Some(e));
        }
        let mut rows: HashMap<KlineCacheIdentity, KlineCacheRow> = HashMap::new();
        let mut problems: Vec<String> = Vec::new();
        if !policy_err.is_empty() {
            problems.push(policy_err.clone());
        }
        let mut files = Vec::new();
        data_files(&root, &mut files, &mut problems);
        for path in files {
            let (Some(dir), Some(interval)) = (path.ancestors().nth(3), path.ancestors().nth(2).and_then(Path::file_name)) else { continue };
            let id = match known.get(dir) {
                Some(id) => id.clone(),
                None => match header_of(&root, &path) {
                    Ok(Some(id)) => {
                        known.insert(dir.to_path_buf(), id.clone());
                        id
                    }
                    Ok(None) => {
                        problems.push(format!("invalid Kline cache file: {}", path.display()));
                        continue;
                    }
                    Err(e) => {
                        if e.kind() != io::ErrorKind::NotFound {
                            problems.push(e.to_string());
                        }
                        continue;
                    }
                },
            };
            let Ok(info) = fs::metadata(&path) else { continue };
            let interval = interval.to_string_lossy().into_owned();
            let r = rows.entry(id.clone()).or_insert_with(|| KlineCacheRow { identity: id, ..Default::default() });
            r.bytes += info.len();
            if !r.intervals.contains(&interval) {
                r.intervals.push(interval);
            }
        }
        {
            let mut p = self.policy.lock();
            for (id, r) in &mut rows {
                if p.err.is_empty() {
                    self.admit_locked(&mut p, id);
                }
                r.watched = p.members.contains(&id.symbol);
                r.deadline = p.entries.get(id).map_or(0, |e| e.deadline);
            }
            if !p.err.is_empty() && policy_err.is_empty() {
                problems.push(p.err.clone());
            }
        }
        if let Err(e) = self.cleanup() {
            problems.push(e.to_string());
        }
        let mut out: Vec<KlineCacheRow> = rows
            .into_values()
            .filter(|r| fs::symlink_metadata(r.identity.dir(&root)).is_ok())
            .collect();
        for r in &mut out {
            r.intervals.sort();
        }
        out.sort_by_key(|r| format!("{}/{}/{}", r.identity.symbol, r.identity.source, r.identity.market));
        let err = (!problems.is_empty()).then(|| anyhow::anyhow!(problems.join("\n")));
        (out, err)
    }

    /// Deletes what has been on no list for longer than the grace.
    pub fn cleanup(&self) -> anyhow::Result<()> {
        let ids: Vec<KlineCacheIdentity> = {
            let mut p = self.policy.lock();
            if !p.err.is_empty() && !p.load_failed {
                persist(&mut p);
            }
            anyhow::ensure!(p.err.is_empty(), "{}", p.err);
            p.entries.keys().cloned().collect()
        };
        let mut problems = Vec::new();
        for id in ids {
            let p = self.policy.lock();
            if !p.err.is_empty() {
                problems.push(p.err.clone());
                break;
            }
            if p.expired(&id)
                && let Err(e) = self.remove_locked(&p.root, &id)
            {
                problems.push(e.to_string());
            }
        }
        anyhow::ensure!(problems.is_empty(), "{}", problems.join("\n"));
        Ok(())
    }

    /// Looks through the cache, then cleans it at every tick until the ticks end.
    pub async fn maintain(&self, mut ticks: tokio::sync::mpsc::Receiver<()>) {
        let _ = self.scan();
        while ticks.recv().await.is_some() {
            let _ = self.cleanup();
        }
    }
}

fn persist(p: &mut KlineCachePolicy) -> bool {
    if p.load_failed {
        return false;
    }
    let mut entries: Vec<KlineCacheEntry> = p.entries.values().cloned().collect();
    entries.sort_by_cached_key(|e| e.identity.dir(Path::new("")));
    let meta = KlineCacheMetadata {
        version: 1,
        entries: Some(entries),
        removed: p.removed.iter().map(|(s, &d)| (s.clone(), go_time::text(d))).collect(),
    };
    let file = p.root.join("policy.json");
    let done: anyhow::Result<()> = serde_json::to_vec(&meta).map_err(Into::into).and_then(|data| {
        safe_kline_path(&p.root, &file)?;
        Ok(atomic_kline_write(&file, &data)?)
    });
    p.err = done.err().map_or(String::new(), |e| e.to_string());
    p.err.is_empty()
}

impl Model {
    pub fn start_kline_cache(&mut self) {
        self.sync_kline_policy();
        let cache = self.klines.clone();
        self.stop_kline_cache = self.spawn(async move {
            let (tick, ticks) = tokio::sync::mpsc::channel(1);
            let timer = async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    if tick.send(()).await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! {
                () = timer => {}
                () = cache.maintain(ticks) => {}
            }
        });
    }

    /// Tells the cache which markets are on a watchlist, shown or not.
    pub fn sync_kline_policy(&mut self) {
        let Some(dir) = &self.icons.dir else { return };
        let root = dir.join("klines");
        let mut members: HashSet<String> = self.set.watch.iter().cloned().collect();
        for group in self.set.watch_decks.iter().flat_map(|d| &d.groups) {
            members.extend(group.symbols.iter().cloned());
        }
        self.klines.configure(&root, members);
    }
}
