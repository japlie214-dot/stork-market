//! market_cache.go: the lists and symbol info kept on disk. Owner: feeds and
//! caches.
//!
//! `lookup` (app.rs) calls `write_symbol_info`.

use std::{collections::BTreeMap, path::Path};

use chrono::{DateTime, SecondsFormat};
use rb_market as market;
use serde::{Deserialize, Serialize};

use crate::model::Model;

/// How long cached price steps stay good enough to skip asking the exchange
/// for them.
pub const MARKET_CACHE_AGE_MS: i64 = 24 * 3_600_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedTickers {
    pub cache: String,
    pub list: Vec<market::Ticker>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedSymbols {
    pub cache: String,
    /// Go's time.Time (RFC3339).
    pub at: String,
    pub list: BTreeMap<String, market::Symbol>,
}

/// The exchanges searched: a cache written before a new feed was added is
/// never mistaken for a fresh one.
pub fn market_cache_key() -> String {
    market::EXCHANGES.iter().map(|e| e.name).collect::<Vec<_>>().join("|")
}

/// Writes beside `name` and renames over it, so a reader never sees half of it
/// (Go's `writeFile`). A file that cannot be written keeps nothing.
pub fn write_file(name: &Path, data: &[u8]) {
    let Some(dir) = name.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut tmp = name.as_os_str().to_owned();
    tmp.push(".tmp");
    if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, name).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn fresh(at: &str, now_ms: i64) -> bool {
    DateTime::parse_from_rfc3339(at).is_ok_and(|at| {
        let age = now_ms - at.timestamp_millis();
        age < MARKET_CACHE_AGE_MS && age > -60_000
    })
}

impl Model {
    /// The cached price steps and names, and whether they are fresh.
    pub fn read_symbol_cache(&self, name: &str) -> Option<(BTreeMap<String, market::Symbol>, bool)> {
        let data = std::fs::read(self.icons.dir.as_ref()?.join(name)).ok()?;
        let c: CachedSymbols = serde_json::from_slice(&data).ok()?;
        if c.cache != market_cache_key() || c.list.is_empty() {
            return None;
        }
        let fresh = fresh(&c.at, self.now());
        Some((c.list, fresh))
    }

    /// Keeps what is known of the markets for the next session.
    pub fn write_symbol_info(&mut self) {
        let Some(dir) = self.icons.dir.as_ref() else { return };
        if self.infos.is_empty() {
            return;
        }
        let at = DateTime::from_timestamp_millis(self.now()).unwrap_or_default().to_rfc3339_opts(SecondsFormat::Millis, true);
        let list = self.infos.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Ok(data) = serde_json::to_vec(&CachedSymbols { cache: market_cache_key(), at, list }) {
            write_file(&dir.join("symbol-info.json"), &data);
        }
    }
}
