//! strategy_journal.go: the journals of mirrored orders and webhook pushes on
//! disk, beside the settings. Owner: strategy runs.

use std::{
    collections::HashMap,
    io::Write as _,
    path::{Path, PathBuf},
};

use rb_lang::{t, tf};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    model::Model,
    strategy_live::{auto_pending_status, is_auto_pending_status},
    strategy_runs::{AutoHookLog, AutoOrderLog, rfc3339},
};

pub const AUTO_ORDERS_ARCHIVE_LIMIT: usize = 1000;
pub const AUTO_ARCHIVE_MAX_BYTES: u64 = 32 * 1024 * 1024;
const AUTO_JOURNAL_MAX_BYTES: u64 = 2 * 1024 * 1024;
const AUTO_HOOKS_KEPT: usize = 200;

/// Writes a complete replacement beside the old journal, so an interrupted
/// write cannot truncate the history.
pub fn write_auto_journal<T: Serialize + ?Sized>(path: Option<&Path>, value: &T) -> std::io::Result<()> {
    let Some(path) = path else { return Ok(()) };
    let data = serde_json::to_vec_pretty(value)?;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no journal directory"))?;
    std::fs::create_dir_all(dir)?;
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("journal directory is not a regular directory"));
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => return Err(std::io::Error::other("journal is not a regular file")),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let tmp = dir.join(format!(".auto-journal-{}", crate::strategy_live::new_client_id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&tmp).and_then(|mut f| {
        f.write_all(&data)?;
        f.sync_all()
    });
    let done = written.and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Reads a journal: `None` for one that is not there. A damaged one is an
/// error, so that it is never written over.
fn read_journal<T: DeserializeOwned>(path: &Path, max: u64) -> std::io::Result<Option<T>> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if m.len() > max => return Err(std::io::Error::other("archive too large to read safely")),
        Ok(_) => {}
    }
    Ok(Some(serde_json::from_slice(&std::fs::read(path)?)?))
}

fn sort_orders(rows: &mut [AutoOrderLog]) {
    rows.sort_by(|a, b| b.time.cmp(&a.time));
}

pub fn auto_order_archive_date(time: &str) -> &str {
    time.get(..10).filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()).unwrap_or("undated")
}

/// Dedupes rows when a day is archived more than once.
fn archive_row_id(o: &AutoOrderLog) -> String {
    if o.sig.is_empty() {
        format!("{}|{}|{}|{}|{}|{}|{}|{}|{:.8}|{:.8}", o.time, o.strategy, o.signal, o.action, o.symbol, o.interval, o.account, o.status, o.amount, o.price)
    } else {
        format!("{}|{}", o.sig, o.key)
    }
}

impl Model {
    fn trading_dir(&self) -> Option<PathBuf> {
        if self.file.as_os_str().is_empty() { None } else { Some(self.file.parent()?.join("trading")) }
    }

    pub fn auto_orders_path(&self) -> Option<PathBuf> {
        Some(self.trading_dir()?.join("auto-orders.json"))
    }

    pub fn auto_hooks_path(&self) -> Option<PathBuf> {
        Some(self.trading_dir()?.join("auto-webhooks.json"))
    }

    pub fn auto_archive_dir(&self) -> Option<PathBuf> {
        Some(self.trading_dir()?.join("auto-orders-archive"))
    }

    /// Only a date-like name, so nothing read can leave the archive folder.
    pub fn auto_archive_path(&self, date: &str) -> Option<PathBuf> {
        if date.is_empty() || date.len() > 16 || !date.chars().all(|c| c.is_ascii_digit() || c == '-') {
            return None;
        }
        Some(self.auto_archive_dir()?.join(format!("auto-orders-{date}.json")))
    }

    pub fn load_auto_orders(&mut self) {
        if self.strategy.auto.orders_loaded {
            return;
        }
        self.strategy.auto.orders_loaded = true;
        let Some(path) = self.auto_orders_path() else { return };
        match read_journal::<Vec<AutoOrderLog>>(&path, AUTO_JOURNAL_MAX_BYTES) {
            Ok(None) => {}
            Ok(Some(mut rows)) => {
                sort_orders(&mut rows);
                self.strategy.auto.orders = rows;
            }
            Err(_) => {
                self.strategy.auto.orders_read_err = true;
                self.strategy.auto.orders_err = t("自动交易记录读取失败，已暂停开仓，请核对记录文件");
                let e = self.strategy.auto.orders_err.clone();
                self.say(&e);
            }
        }
    }

    /// Stores one signal's outcome. A record with a sig replaces the earlier
    /// one of the same signal, so an alert and the order stay one row.
    pub fn append_auto_order(&mut self, mut log: AutoOrderLog) {
        self.load_auto_orders();
        let orders = &self.strategy.auto.orders;
        let found = (!log.sig.is_empty()).then(|| orders.iter().position(|o| o.sig == log.sig && o.key == log.key)).flatten();
        if log.time.is_empty() {
            log.time = found.map_or_else(|| rfc3339(self.now()), |i| self.strategy.auto.orders[i].time.clone());
        }
        match found {
            Some(i) => self.strategy.auto.orders[i] = log,
            None => self.strategy.auto.orders.insert(0, log),
        }
        sort_orders(&mut self.strategy.auto.orders);
        if self.strategy.auto.orders.len() > AUTO_ORDERS_ARCHIVE_LIMIT {
            // A failed archive keeps every row: a matter of what shows, not
            // one to stop trading for.
            self.strategy.auto.archive_err = match self.archive_old_auto_orders() {
                Err(e) => tf!("自动交易记录归档失败：%s；旧记录仍保留在主记录中", e),
                Ok(_) => String::new(),
            };
        }
        self.save_auto_orders();
        self.save(); // the runs' order counts, for a restart
    }

    pub fn save_auto_orders(&mut self) {
        if self.strategy.auto.orders_read_err {
            return;
        }
        match write_auto_journal(self.auto_orders_path().as_deref(), &self.strategy.auto.orders) {
            Ok(()) => self.strategy.auto.orders_err.clear(),
            Err(e) => {
                self.strategy.auto.orders_err = tf!("自动交易记录保存失败，已暂停开仓：%s", e);
                let e = self.strategy.auto.orders_err.clone();
                self.say(&e);
            }
        }
    }

    pub fn load_auto_hooks(&mut self) {
        if self.strategy.auto.hooks_loaded {
            return;
        }
        self.strategy.auto.hooks_loaded = true;
        let Some(path) = self.auto_hooks_path() else { return };
        match read_journal::<Vec<AutoHookLog>>(&path, AUTO_JOURNAL_MAX_BYTES) {
            Ok(None) => {}
            Ok(Some(mut rows)) => {
                rows.sort_by(|a, b| b.time.cmp(&a.time));
                self.strategy.auto.hooks = rows;
            }
            Err(_) => {
                self.strategy.auto.hooks_read_err = true;
                self.strategy.auto.hooks_err = t("Webhook 记录读取失败，已暂停信号推送，请核对记录文件");
                let e = self.strategy.auto.hooks_err.clone();
                self.say(&e);
            }
        }
    }

    pub fn append_auto_hook(&mut self, mut log: AutoHookLog) -> bool {
        self.load_auto_hooks();
        if log.time.is_empty() {
            log.time = rfc3339(self.now());
        }
        if log.id.is_empty() {
            log.id = format!("{}|{}", crate::strategy_live::new_client_id(), log.key);
        }
        self.strategy.auto.hooks.insert(0, log);
        self.strategy.auto.hooks.truncate(AUTO_HOOKS_KEPT);
        self.save_auto_hooks()
    }

    pub fn save_auto_hooks(&mut self) -> bool {
        if self.strategy.auto.hooks_read_err {
            return false;
        }
        match write_auto_journal(self.auto_hooks_path().as_deref(), &self.strategy.auto.hooks) {
            Ok(()) => {
                self.strategy.auto.hooks_err.clear();
                true
            }
            Err(e) => {
                self.strategy.auto.hooks_err = tf!("Webhook 记录保存失败：%s", e);
                let e = self.strategy.auto.hooks_err.clone();
                self.say(&e);
                false
            }
        }
    }

    pub fn find_auto_hook(&mut self, id: &str) -> Option<&AutoHookLog> {
        self.load_auto_hooks();
        self.strategy.auto.hooks.iter().find(|h| h.id == id)
    }

    pub fn last_auto_hook(&mut self, key: &str) -> Option<&AutoHookLog> {
        self.load_auto_hooks();
        self.strategy.auto.hooks.iter().find(|h| h.key == key)
    }

    pub fn auto_order_for_signal(&mut self, sig: &str) -> Option<&AutoOrderLog> {
        if sig.is_empty() {
            return None;
        }
        self.load_auto_orders();
        self.strategy.auto.orders.iter().find(|o| o.sig == sig)
    }

    /// Keeps a POST's result, so each order shows whether its signal got there.
    pub fn finish_auto_hook(&mut self, id: &str, err: Option<String>) {
        self.load_auto_hooks();
        let Some(h) = self.strategy.auto.hooks.iter_mut().find(|h| h.id == id) else { return };
        h.done = true;
        h.status = err.clone().unwrap_or_default();
        let (kind, key, event) = (h.kind.clone(), h.key.clone(), h.event.clone());
        if kind == "signal" {
            if let Some(ix) = self.find_auto_run(&key) {
                self.run_at_mut(ix).signal_msg = match &err {
                    Some(e) => tf!("信号 Webhook 发送失败：%s", e),
                    None => tf!("信号 Webhook 已推送：%s", event),
                };
            }
            if let Some(o) = self.strategy.auto.orders.iter_mut().find(|o| o.sig == id)
                && is_auto_pending_status(&o.status)
            {
                o.status = match &err {
                    Some(e) => tf!("信号 Webhook 推送失败：%s", e),
                    None => auto_pending_status(&t("信号 Webhook 已推送，未确认自动订单")),
                };
                self.save_auto_orders();
            }
        }
        self.save_auto_hooks();
        self.publish_ui();
    }

    fn write_auto_archive(&self, date: &str, rows: Vec<AutoOrderLog>) -> std::io::Result<()> {
        let path = self.auto_archive_path(date).ok_or_else(|| std::io::Error::other("invalid archive date"))?;
        let existing = read_journal::<Vec<AutoOrderLog>>(&path, AUTO_ARCHIVE_MAX_BYTES)?.unwrap_or_default();
        let mut merged: Vec<AutoOrderLog> = Vec::with_capacity(existing.len() + rows.len());
        let mut index = HashMap::new();
        // Incoming rows win: a signal's outcome can come after its first row
        // was archived.
        for o in existing.into_iter().chain(rows) {
            match index.get(&archive_row_id(&o)) {
                Some(&i) => merged[i] = o,
                None => {
                    index.insert(archive_row_id(&o), merged.len());
                    merged.push(o);
                }
            }
        }
        sort_orders(&mut merged);
        write_auto_journal(Some(&path), &merged)
    }

    /// Moves the oldest day into its dated archive; a single busy day only its
    /// overflow. Rows leave memory once the archive is on disk.
    pub fn archive_old_auto_orders(&mut self) -> std::io::Result<usize> {
        let mut total = 0;
        while self.strategy.auto.orders.len() > AUTO_ORDERS_ARCHIVE_LIMIT {
            let rows = &self.strategy.auto.orders;
            let oldest = auto_order_archive_date(&rows[rows.len() - 1].time).to_owned();
            let (day, keep): (Vec<_>, Vec<_>) = if oldest == auto_order_archive_date(&rows[0].time) {
                (rows[AUTO_ORDERS_ARCHIVE_LIMIT..].to_vec(), rows[..AUTO_ORDERS_ARCHIVE_LIMIT].to_vec())
            } else {
                rows.iter().cloned().partition(|o| auto_order_archive_date(&o.time) == oldest)
            };
            if day.is_empty() {
                break;
            }
            let n = day.len();
            self.write_auto_archive(&oldest, day)?;
            self.strategy.auto.orders = keep;
            total += n;
        }
        Ok(total)
    }

    /// The archived days, newest first.
    pub fn auto_archive_dates(&self) -> Vec<String> {
        let Some(entries) = self.auto_archive_dir().and_then(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
        let mut dates: Vec<String> = entries
            .flatten()
            .filter(|e| !e.path().is_dir())
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("auto-orders-")?.strip_suffix(".json").map(str::to_owned))
            .filter(|d| self.auto_archive_path(d).is_some())
            .collect();
        dates.sort_by(|a, b| b.cmp(a));
        dates
    }

    pub fn load_auto_archive(&self, date: &str) -> std::io::Result<Vec<AutoOrderLog>> {
        let path = self.auto_archive_path(date).ok_or_else(|| std::io::Error::other("invalid archive date"))?;
        let mut rows = read_journal::<Vec<AutoOrderLog>>(&path, AUTO_ARCHIVE_MAX_BYTES)?.unwrap_or_default();
        sort_orders(&mut rows);
        Ok(rows)
    }
}
