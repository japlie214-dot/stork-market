//! kline_cache.go: bars kept on disk so a chart shows at once. Owner: feeds
//! and caches.
//!
//! A damaged, missing or unwritable file is only a miss: the feed is asked.

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_market as market;
use rb_market::Bar;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    app::{FIRST_PAGE_BARS, FULL_PAGE_BARS},
    kline_cache_policy::{KlineCacheIdentity, KlineCachePolicy, KlineCacheTicket, safe_kline_path},
    model::Model,
};

pub const KLINE_CACHE_VERSION: i64 = 1;
pub const DEFAULT_KLINE_CACHE_MB: i64 = 10;
pub const MAX_KLINE_CACHE_MB: i64 = 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KlineCacheKey {
    pub source: String,
    pub market: String,
    pub symbol: String,
    pub interval: String,
    pub profile: String,
}

impl KlineCacheKey {
    pub fn group(&self) -> KlineCacheIdentity {
        KlineCacheIdentity { source: self.source.clone(), market: self.market.clone(), symbol: self.symbol.clone() }
    }

    /// The key's file below `root`: readable names, none able to leave it.
    pub fn path(&self, root: &Path) -> PathBuf {
        let mut readable = cache_part(&self.symbol);
        readable.truncate(64); // ASCII only
        let digest = Sha256::digest(self.symbol.as_bytes());
        let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        root.join(cache_part(&self.source))
            .join(cache_part(&self.market))
            .join(format!("{readable}-{hex}"))
            .join(interval_part(&self.interval))
            .join(cache_part(&self.profile))
            .join("data.json")
    }
}

/// `name` as one folder's name on any system.
pub fn cache_part(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            out.push(b as char);
        } else {
            out += &format!("~{b:02x}");
        }
    }
    let mut name = out.trim_end_matches(['.', ' ']).to_string();
    let lower = name.to_ascii_lowercase();
    let device = matches!(lower.as_str(), "" | "con" | "prn" | "aux" | "nul")
        || lower.len() == 4 && (lower.starts_with("com") || lower.starts_with("lpt")) && (b'1'..=b'9').contains(&lower.as_bytes()[3]);
    if device {
        name.insert(0, '_');
    }
    name
}

fn interval_part(key: &str) -> String {
    let Some(iv) = market::parse_interval(key) else { return cache_part(key) };
    let unit = match iv.unit {
        's' => "second",
        'm' => "minute",
        'h' => "hour",
        'd' => "day",
        'w' => "week",
        _ => "month",
    };
    format!("{}-{unit}", iv.n)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KlineCoverage {
    pub from: i64,
    pub to: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KlineSnapshot {
    pub version: i64,
    pub key: KlineCacheKey,
    pub bars: Vec<Bar>,
    pub coverage: Vec<KlineCoverage>,
}

/// The file last read or written, so a chart paging through it parses it once.
struct Recent {
    file: PathBuf,
    data: Vec<u8>,
    snapshot: Arc<KlineSnapshot>,
}

#[derive(Default)]
struct Memory {
    /// One request at a time works on a file.
    locks: HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
    known: HashSet<PathBuf>,
    recent: Option<Recent>,
}

/// The cache, shared with the feeds that run in the background.
#[derive(Clone, Default)]
pub struct KlineCache(Arc<CacheState>);

#[derive(Default)]
pub struct CacheState {
    /// Go's `disk` lock and what it guards. Taken before `memory`.
    pub policy: Mutex<KlineCachePolicy>,
    memory: Mutex<Memory>,
    pub limit: AtomicI64,
}

impl Deref for KlineCache {
    type Target = CacheState;
    fn deref(&self) -> &CacheState {
        &self.0
    }
}

pub fn normalized_kline_cache_mb(mb: i64) -> i64 {
    if !(1..=MAX_KLINE_CACHE_MB).contains(&mb) { DEFAULT_KLINE_CACHE_MB } else { mb }
}

impl KlineCache {
    pub fn set_limit_mb(&self, mb: i64) {
        self.limit.store(normalized_kline_cache_mb(mb) * 1024 * 1024, Ordering::SeqCst);
    }
    pub fn max_bytes(&self) -> i64 {
        match self.limit.load(Ordering::SeqCst) {
            limit if limit > 0 => limit,
            _ => DEFAULT_KLINE_CACHE_MB * 1024 * 1024,
        }
    }

    pub fn file_lock(&self, file: &Path) -> Arc<tokio::sync::Mutex<()>> {
        self.memory.lock().locks.entry(file.to_path_buf()).or_default().clone()
    }

    pub fn was_cached(&self, key: &KlineCacheKey, root: &Path) -> bool {
        let _policy = self.policy.lock();
        self.memory.lock().known.contains(&key.path(root))
    }

    pub fn has(&self, key: &KlineCacheKey, root: &Path) -> bool {
        let policy = self.policy.lock();
        if policy.expired(&key.group()) {
            return false;
        }
        let file = key.path(root);
        let mut memory = self.memory.lock();
        if !memory.known.contains(&file) {
            return false;
        }
        if fs::metadata(&file).is_err() {
            memory.known.remove(&file);
            return false;
        }
        true
    }

    /// Whether the last file read or written is still held.
    pub fn holds_recent(&self) -> bool {
        self.memory.lock().recent.is_some()
    }

    pub(crate) fn forget_below(&self, dir: &Path) {
        let mut memory = self.memory.lock();
        memory.known.retain(|f| !f.starts_with(dir));
        if memory.recent.as_ref().is_some_and(|r| r.file.starts_with(dir)) {
            memory.recent = None;
        }
    }

    fn mark_known(&self, file: &Path) {
        self.memory.lock().known.insert(file.to_path_buf());
    }

    /// The snapshot in `file`, trimmed to the limit if its market is listed.
    pub fn read(&self, file: &Path, key: &KlineCacheKey) -> Option<Arc<KlineSnapshot>> {
        let mut policy = self.policy.lock();
        let trim = policy.members.contains(&key.symbol);
        let (snapshot, size) = self.read_file(file, key)?;
        if trim && size > self.max_bytes() {
            if let Some(trimmed) = self.store_locked(&mut policy, file, (*snapshot).clone()) {
                return Some(trimmed);
            }
        }
        Some(snapshot)
    }

    /// The snapshot in `file` and the file's size.
    fn read_file(&self, file: &Path, key: &KlineCacheKey) -> Option<(Arc<KlineSnapshot>, i64)> {
        let Ok(data) = fs::read(file) else {
            let mut memory = self.memory.lock();
            if memory.recent.as_ref().is_some_and(|r| r.file == file) {
                memory.recent = None;
            }
            return None;
        };
        let size = data.len() as i64;
        {
            let mut memory = self.memory.lock();
            if let Some(r) = memory.recent.as_ref().filter(|r| r.file == file) {
                if size <= self.max_bytes() && r.snapshot.key == *key && r.data == data {
                    return Some((r.snapshot.clone(), size));
                }
                memory.recent = None;
            }
        }
        let snapshot = Arc::new(parse_snapshot(&data, key)?);
        self.memory.lock().recent = Some(Recent { file: file.to_path_buf(), data, snapshot: snapshot.clone() });
        Some((snapshot, size))
    }

    /// Writes `snapshot`, cut to the limit, as `file`.
    pub fn store(&self, file: &Path, snapshot: KlineSnapshot) -> Option<Arc<KlineSnapshot>> {
        let mut policy = self.policy.lock();
        self.store_locked(&mut policy, file, snapshot)
    }

    fn store_locked(&self, _policy: &mut KlineCachePolicy, file: &Path, snapshot: KlineSnapshot) -> Option<Arc<KlineSnapshot>> {
        let (snapshot, data) = bounded_kline_snapshot(&snapshot, self.max_bytes()).ok()?;
        self.write_locked(file, snapshot, data)
    }

    fn write_locked(&self, file: &Path, snapshot: KlineSnapshot, data: Vec<u8>) -> Option<Arc<KlineSnapshot>> {
        atomic_kline_write(file, &data).ok()?;
        let snapshot = Arc::new(snapshot);
        self.memory.lock().recent = Some(Recent { file: file.to_path_buf(), data, snapshot: snapshot.clone() });
        self.mark_known(file);
        Some(snapshot)
    }
}

/// Whether `got` prices a bar `old` has closed, every one but its last,
/// otherwise: the feed has adjusted its history since, as 前复权 does after a
/// dividend and a split does, and `old` no longer goes with it.
pub fn revised_klines(old: &[Bar], got: &[Bar]) -> bool {
    if old.len() < 2 {
        return false;
    }
    let closed = &old[..old.len() - 1];
    got.iter().any(|b| {
        closed.binary_search_by_key(&b.t, |x| x.t).is_ok_and(|i| {
            let c = &closed[i];
            c.o != b.o || c.h != b.h || c.l != b.l || c.c != b.c
        })
    })
}

/// Whether `bars` have a period of `key`'s twice: Yahoo's own and its
/// backup's, which opened at other times up to v0.20.4.
fn repeated_klines(key: &KlineCacheKey, bars: &[Bar]) -> bool {
    if key.source != "Yahoo" {
        return false;
    }
    let y = market::Yahoo { rth: key.profile == "regular-hours", eth: key.profile == "extended-hours", ..market::Yahoo::new(rb_net::Stub::offline()) };
    y.repeats(&key.symbol, &key.interval, bars)
}

pub fn merge_klines(old: &[Bar], got: &[Bar]) -> Vec<Bar> {
    let mut by_time = std::collections::BTreeMap::new();
    for bar in old.iter().chain(got) {
        by_time.insert(bar.t, *bar);
    }
    by_time.into_values().collect()
}

fn finite_bar(b: &Bar) -> bool {
    [b.o, b.h, b.l, b.c, b.v, b.buy].iter().all(|v| v.is_finite())
}

fn valid_cache_bars(bars: &[Bar]) -> bool {
    bars.iter().all(|b| b.t > 0 && finite_bar(b)) && bars.windows(2).all(|w| w[0].t < w[1].t)
}

fn parse_snapshot(data: &[u8], key: &KlineCacheKey) -> Option<KlineSnapshot> {
    let s: KlineSnapshot = serde_json::from_slice(data).ok()?;
    let ok = s.version == KLINE_CACHE_VERSION
        && s.key == *key
        && valid_cache_bars(&s.bars)
        && !repeated_klines(key, &s.bars)
        && s.coverage.iter().all(|c| c.from <= c.to);
    ok.then_some(s)
}

pub fn read_kline_snapshot(file: &Path, key: &KlineCacheKey) -> Option<KlineSnapshot> {
    parse_snapshot(&fs::read(file).ok()?, key)
}

fn encode(snapshot: &KlineSnapshot) -> anyhow::Result<Vec<u8>> {
    // JSON has no NaN: serde would write null, a file that reads back damaged.
    anyhow::ensure!(snapshot.bars.iter().all(finite_bar), "a bar that is not a number");
    Ok(serde_json::to_vec(snapshot)?)
}

/// `snapshot` without its oldest bars, as many as it takes to be written in
/// `limit` bytes, and that writing of it.
pub fn bounded_kline_snapshot(snapshot: &KlineSnapshot, limit: i64) -> anyhow::Result<(KlineSnapshot, Vec<u8>)> {
    let mut snapshot = snapshot.clone();
    let mut data = encode(&snapshot)?;
    while data.len() as i64 > limit {
        anyhow::ensure!(!snapshot.bars.is_empty(), "kline cache metadata exceeds file limit");
        let mut excess = data.len() as i64 - limit;
        let mut dropped = 0;
        while excess > 0 && dropped < snapshot.bars.len() {
            excess -= serde_json::to_vec(&snapshot.bars[dropped])?.len() as i64 + 1;
            dropped += 1;
        }
        snapshot.bars.drain(..dropped);
        let coverage = std::mem::take(&mut snapshot.coverage);
        if let Some(first) = snapshot.bars.first() {
            let from = first.t;
            snapshot.coverage = coverage.into_iter().filter(|s| s.to >= from).map(|s| KlineCoverage { from: s.from.max(from), to: s.to }).collect();
        }
        data = encode(&snapshot)?;
    }
    snapshot.bars.shrink_to_fit();
    Ok((snapshot, data))
}

/// Writes beside `file` and renames over it, so a reader never sees half.
pub fn atomic_kline_write(file: &Path, data: &[u8]) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".kline-{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let done = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(data))
        .and_then(|()| fs::rename(&tmp, file));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

pub fn spans_cover(spans: &[KlineCoverage], from: i64, to: i64) -> bool {
    if from > to {
        return false;
    }
    let mut spans = spans.to_vec();
    spans.sort_by_key(|s| s.from);
    let mut reached = from;
    for span in spans {
        if span.to < reached {
            continue;
        }
        if span.from > reached {
            return false;
        }
        if span.to >= to || span.to == i64::MAX {
            return true;
        }
        reached = span.to + 1;
    }
    false
}

fn merge_coverage(mut spans: Vec<KlineCoverage>, next: KlineCoverage) -> Vec<KlineCoverage> {
    spans.push(next);
    spans.sort_by_key(|s| s.from);
    let mut out: Vec<KlineCoverage> = Vec::new();
    for span in spans {
        match out.last_mut() {
            Some(last) if last.to >= span.from.saturating_sub(1) => last.to = last.to.max(span.to),
            _ => out.push(span),
        }
    }
    out
}

/// The `limit` bars up to `end`, if the cache has them all.
fn cached_page(s: &KlineSnapshot, end: i64, limit: usize) -> Option<Vec<Bar>> {
    let stop = s.bars.partition_point(|b| b.t <= end);
    let start = stop.checked_sub(limit)?;
    let page = &s.bars[start..stop];
    spans_cover(&s.coverage, page.first()?.t, end).then(|| page.to_vec())
}

fn cached_latest(s: &KlineSnapshot, limit: usize) -> Option<Vec<Bar>> {
    let page = &s.bars[s.bars.len().checked_sub(limit)?..];
    spans_cover(&s.coverage, page.first()?.t, s.bars.last()?.t).then(|| page.to_vec())
}

fn newest(mut bars: Vec<Bar>, limit: usize) -> Vec<Bar> {
    bars.drain(..bars.len().saturating_sub(limit));
    bars
}

/// A feed that reads and fills the cache (Go's `cachedBarFeed`). An empty
/// `root` passes everything through.
#[derive(Clone)]
pub struct CachedBarFeed {
    pub feed: Arc<dyn market::Feed>,
    pub cache: KlineCache,
    pub root: PathBuf,
    pub identity: KlineCacheKey,
    pub ticket: KlineCacheTicket,
}

impl CachedBarFeed {
    fn key(&self, symbol: &str, interval: &str) -> KlineCacheKey {
        KlineCacheKey { symbol: symbol.into(), interval: interval.into(), ..self.identity.clone() }
    }

    /// What the cache has of `key`, unless cleared, removed too long ago or
    /// its policy unreadable.
    fn read(&self, key: &KlineCacheKey) -> Option<Arc<KlineSnapshot>> {
        let c = &self.cache;
        let id = key.group();
        let file = key.path(&self.root);
        let trim;
        {
            let mut policy = c.policy.lock();
            if !policy.ticket_valid(&id, self.ticket) || !policy.err.is_empty() {
                return None;
            }
            if let Err(e) = safe_kline_path(&self.root, &file) {
                policy.err = e.to_string();
                return None;
            }
            fs::metadata(&file).ok()?;
            if policy.ready && (!c.admit_locked(&mut policy, &id) || policy.expired(&id)) {
                return None;
            }
            trim = policy.members.contains(&id.symbol);
        }
        let (mut snapshot, size) = c.read_file(&file, key)?;
        let mut data = None;
        if trim && size > c.max_bytes()
            && let Ok((bounded, encoded)) = bounded_kline_snapshot(&snapshot, c.max_bytes())
        {
            snapshot = Arc::new(bounded);
            data = Some(encoded);
        }
        let policy = c.policy.lock();
        if !policy.ticket_valid(&id, self.ticket) || !policy.err.is_empty() || policy.expired(&id) {
            return None;
        }
        if let Some(data) = data
            && policy.members.contains(&id.symbol)
            && data.len() as i64 <= c.max_bytes()
        {
            c.write_locked(&file, (*snapshot).clone(), data);
        }
        c.mark_known(&file);
        Some(snapshot)
    }

    fn save(&self, file: &Path, key: &KlineCacheKey, got: &[Bar], end: i64, limit: usize) {
        if got.is_empty() || !valid_cache_bars(got) {
            return;
        }
        let c = &self.cache;
        let id = key.group();
        {
            let mut policy = c.policy.lock();
            if !policy.ticket_valid(&id, self.ticket) || !policy.members.contains(&key.symbol) || !policy.err.is_empty() {
                return;
            }
            if let Err(e) = safe_kline_path(&self.root, file) {
                policy.err = e.to_string();
                return;
            }
            if !c.admit_locked(&mut policy, &id) {
                return;
            }
        }
        let old = c.read_file(file, key).map(|(s, _)| s);
        let mut snapshot = match old {
            Some(s) if !revised_klines(&s.bars, got) && !repeated_klines(key, &merge_klines(&s.bars, got)) => (*s).clone(),
            _ => KlineSnapshot { version: KLINE_CACHE_VERSION, key: key.clone(), ..Default::default() },
        };
        snapshot.bars = merge_klines(&snapshot.bars, got);
        if got.len() == limit {
            let to = if end == 0 { got[got.len() - 1].t } else { end };
            if got[0].t <= to {
                snapshot.coverage = merge_coverage(std::mem::take(&mut snapshot.coverage), KlineCoverage { from: got[0].t, to });
            }
        }
        let Ok((snapshot, data)) = bounded_kline_snapshot(&snapshot, c.max_bytes()) else { return };
        let policy = c.policy.lock();
        if !policy.ticket_valid(&id, self.ticket) || !policy.members.contains(&key.symbol) || !policy.err.is_empty() {
            return;
        }
        if data.len() as i64 > c.max_bytes() {
            return;
        }
        c.write_locked(file, snapshot, data);
    }

    /// `fallback` answers with the cached bars when the feed does not answer.
    async fn fetch(&self, symbol: &str, interval: &str, end: i64, limit: usize, fallback: bool) -> anyhow::Result<Vec<Bar>> {
        if limit == 0 || self.root.as_os_str().is_empty() {
            return self.feed.klines(symbol, interval, end, limit).await;
        }
        let mut request = self.clone();
        request.ticket.symbol = self.cache.ticket(&self.identity.group()).symbol;
        let key = self.key(symbol, interval);
        let file = key.path(&self.root);
        let lock = self.cache.file_lock(&file);
        let _guard = lock.lock().await;
        let snapshot = request.read(&key);
        if end > 0 {
            if let Some(bars) = snapshot.as_ref().and_then(|s| cached_page(s, end, limit)) {
                return Ok(bars);
            }
            let got = self.feed.klines(symbol, interval, end, limit).await?;
            request.save(&file, &key, &got, end, limit);
            return Ok(got);
        }
        if let Some(snapshot) = &snapshot
            && let Some(cached) = cached_latest(snapshot, limit)
        {
            let last = cached[cached.len() - 1].t;
            if limit <= 2 {
                let got = match self.feed.klines(symbol, interval, 0, limit).await {
                    Ok(got) => got,
                    Err(_) if fallback => return Ok(cached),
                    Err(e) => return Err(e),
                };
                if got.len() == limit && valid_cache_bars(&got) && got[0].t <= last && got[got.len() - 1].t >= last {
                    request.save(&file, &key, &got, 0, limit);
                    return Ok(newest(merge_klines(&snapshot.bars, &got), limit));
                }
                return Ok(got);
            }
            // The newest bars, a closed one the cache has among them to tell
            // the feed has not adjusted its history since.
            let probe = match self.feed.klines(symbol, interval, 0, 3).await {
                Ok(probe) => probe,
                Err(_) if fallback => return Ok(cached),
                Err(e) => return Err(e),
            };
            if probe.len() == 3 && (probe[1].t == last || probe[2].t == last) && valid_cache_bars(&probe) && !revised_klines(&snapshot.bars, &probe) {
                request.save(&file, &key, &probe, 0, 3);
                return Ok(newest(merge_klines(&snapshot.bars, &probe), limit));
            }
        }
        let got = self.feed.klines(symbol, interval, 0, limit).await?;
        request.save(&file, &key, &got, 0, limit);
        Ok(got)
    }
}

#[async_trait]
impl market::Feed for CachedBarFeed {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        self.fetch(symbol, interval, end, limit, true).await
    }
    async fn stream(&self, symbol: &str, interval: &str, f: market::OnBar<'_>) -> anyhow::Result<()> {
        self.feed.stream(symbol, interval, f).await
    }
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        self.feed.symbols(names).await
    }
    async fn watch(&self, symbols: &[String], f: market::OnTicker<'_>) -> anyhow::Result<()> {
        self.feed.watch(symbols, f).await
    }
    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn initial_klines(&self, symbol: &str, interval: &str, limit: usize, preview: &mut (dyn FnMut(Vec<Bar>) + Send)) -> anyhow::Result<Vec<Bar>> {
        if limit > 0 && !self.root.as_os_str().is_empty() {
            let key = self.key(symbol, interval);
            let lock = self.cache.file_lock(&key.path(&self.root));
            let bars = {
                let _guard = lock.lock().await;
                self.read(&key).and_then(|s| {
                    let full = if limit == FIRST_PAGE_BARS { cached_latest(&s, FULL_PAGE_BARS) } else { None };
                    full.or_else(|| cached_latest(&s, limit))
                })
            };
            if let Some(bars) = bars {
                preview(bars);
            }
        }
        self.fetch(symbol, interval, 0, limit, false).await
    }

    /// The cached bars before `before` in the span the cache covers across
    /// `before`, none when it covers none: a Pine script's history, where the
    /// page before the chart's first bar is not all cached.
    async fn cached_history_before(&self, symbol: &str, interval: &str, before: i64) -> Vec<Bar> {
        if self.root.as_os_str().is_empty() || before <= 0 {
            return Vec::new();
        }
        let key = self.key(symbol, interval);
        let lock = self.cache.file_lock(&key.path(&self.root));
        let _guard = lock.lock().await;
        let Some(s) = self.read(&key) else { return Vec::new() };
        let Some(span) = s.coverage.iter().find(|c| c.from <= before && before <= c.to) else { return Vec::new() };
        let start = s.bars.partition_point(|b| b.t < span.from);
        let stop = s.bars.partition_point(|b| b.t < before);
        s.bars[start..stop].to_vec()
    }
}

impl Model {
    /// Where `sym`'s bars are kept: (source, market, profile).
    pub fn kline_profile(&self, sym: &str) -> (String, String, String) {
        let prefix = || sym.split(':').next().unwrap_or_default().to_lowercase();
        let of = |source: &str, kind: &str, profile: &str| (source.to_string(), kind.to_string(), profile.to_string());
        if self.twelve_serves(sym) {
            // the user's own source: never the free one's bars
            of("TwelveData", &prefix(), "user-key")
        } else if market::is_yahoo(sym) {
            let profile = if sym.starts_with("CME:") && self.set.futures_rth {
                "regular-hours"
            } else if market::is_us_stock(sym) && self.set.stocks_eth {
                "extended-hours"
            } else {
                "default"
            };
            of("Yahoo", &prefix(), profile)
        } else if market::is_eastmoney(sym) {
            let mut source = "Eastmoney";
            if market::is_a_share(sym) {
                source = match self.east.a_share_source {
                    market::AShareSource::Eastmoney => "EastmoneyDirect",
                    market::AShareSource::Tencent => "Tencent",
                    market::AShareSource::Tdx => "TDX",
                    _ => source,
                };
            }
            let profile = match self.price_adjustment(sym, "1d") {
                market::PriceAdjustment::None => "unadjusted",
                market::PriceAdjustment::Backward => "backward-adjusted",
                _ => "adjusted",
            };
            of(source, &prefix(), profile)
        } else if market::is_cn_future(sym) {
            of("Shinnytech", "futures", "default")
        } else if market::is_oanda(sym) {
            of("OANDA", "forex", if self.set.oanda.live { "live" } else { "practice" })
        } else if market::is_biquote(sym) {
            of("Biquote", "forex", "default")
        } else if market::is_exness(sym) {
            of("Exness", "cfd", "default")
        } else if market::is_mt5(sym) {
            of("MT5", "cfd", "default")
        } else if market::is_psx(sym) {
            of("PSX", "psx", "default")
        } else if market::is_moex(sym) {
            of("MOEX", "moex", "default")
        } else if market::is_tadawul(sym) {
            of("CNBC", "tadawul", "default")
        } else {
            let ex = market::exchange_of(sym).unwrap_or(&market::EXCHANGES[0]);
            of(ex.name, if market::is_perp(sym) { "perpetual" } else { "spot" }, "default")
        }
    }

    /// `f` reading and filling the cache under `key` below `root`.
    pub fn cached_bar_feed(&mut self, f: Arc<dyn market::Feed>, key: KlineCacheKey, root: PathBuf, ticket: KlineCacheTicket) -> Arc<dyn market::Feed> {
        Arc::new(CachedBarFeed { feed: f, cache: self.klines.clone(), root, identity: key, ticket })
    }
}
