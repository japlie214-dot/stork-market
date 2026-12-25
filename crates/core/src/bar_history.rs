//! Bars kept for good, in `history/` beside the settings. New in Stork Market.
//!
//! Sources forget: Yahoo has minutes for a month, five minutes for sixty days
//! and hours for two years. Every closed bar a chart loads is kept here, the
//! watchlist's are fetched once a day without a chart, and a chart that scrolls
//! past its source's beginning goes on with them. Unlike the cache
//! (`kline_cache`) nothing here is ever deleted or thrown out for room.
//!
//! One file holds a month of a bar size below an hour, or all of a longer one:
//! a line of JSON saying what it is, then the bars, packed. A file that does
//! not read back is set aside, not written over.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_market::{self as market, Bar};
use serde::{Deserialize, Serialize};

use crate::{
    agent_api::on_model,
    kline_cache::{KlineCacheKey, atomic_kline_write},
    model::Model,
    post::Post,
};

const DAY: i64 = 86_400_000;
const PAGE: usize = 1000;
/// The bar sizes fetched for the watchlist, and the most pages of each at a time.
const COLLECTED: [(&str, usize); 4] = [("1m", 12), ("5m", 20), ("1h", 20), ("1d", 20)];

const COLLECTED_TO: &str = "collected.json";

#[derive(Clone, Default)]
pub struct BarHistory(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// Held over every read and write: a file is read, merged and written whole.
    root: Mutex<PathBuf>,
    off: AtomicBool,
}

/// What a file says of itself, on its first line.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Head {
    version: u32,
    key: KlineCacheKey,
    from: i64,
    to: i64,
    bars: usize,
}

/// A stock split since the bars before `before` were kept: they read `ratio`
/// times their price. The files stay as they were written.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Split {
    before: i64,
    ratio: f64,
}

/// One market's bars of one size.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    pub key: KlineCacheKey,
    pub from: i64,
    pub to: i64,
    pub bars: usize,
    pub bytes: u64,
}

fn encode(key: &KlineCacheKey, bars: &[Bar]) -> std::io::Result<Vec<u8>> {
    let head = Head { version: 1, key: key.clone(), from: bars.first().map_or(0, |b| b.t), to: bars.last().map_or(0, |b| b.t), bars: bars.len() };
    let mut out = serde_json::to_vec(&head)?;
    out.push(b'\n');
    let mut z = flate2::write::ZlibEncoder::new(out, flate2::Compression::default());
    // Column by column: neighbours are alike, so they pack well.
    let columns: [fn(&Bar) -> [u8; 8]; 7] = [
        |b| b.t.to_le_bytes(),
        |b| b.o.to_le_bytes(),
        |b| b.h.to_le_bytes(),
        |b| b.l.to_le_bytes(),
        |b| b.c.to_le_bytes(),
        |b| b.v.to_le_bytes(),
        |b| b.buy.to_le_bytes(),
    ];
    for column in columns {
        for b in bars {
            z.write_all(&column(b))?;
        }
    }
    z.finish()
}

fn head_of(data: &[u8]) -> Option<(Head, &[u8])> {
    let end = data.iter().position(|&b| b == b'\n')?;
    let head: Head = serde_json::from_slice(&data[..end]).ok()?;
    (head.version == 1).then_some((head, &data[end + 1..]))
}

fn decode(data: &[u8], key: &KlineCacheKey) -> Option<Vec<Bar>> {
    let (head, packed) = head_of(data)?;
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(packed).read_to_end(&mut raw).ok()?;
    let n = head.bars;
    if head.key != *key || raw.len() != n.checked_mul(56)? {
        return None;
    }
    let at = |column: usize, i: usize| <[u8; 8]>::try_from(&raw[(column * n + i) * 8..][..8]).unwrap_or_default();
    let f = |column, i| f64::from_le_bytes(at(column, i));
    let bars: Vec<Bar> = (0..n)
        .map(|i| Bar { t: i64::from_le_bytes(at(0, i)), o: f(1, i), h: f(2, i), l: f(3, i), c: f(4, i), v: f(5, i), buy: f(6, i) })
        .collect();
    bars.windows(2).all(|w| w[0].t < w[1].t).then_some(bars)
}

/// The file a bar opening at `t` is in.
fn file_name(monthly: bool, t: i64) -> String {
    match chrono::DateTime::from_timestamp_millis(t).filter(|_| monthly) {
        Some(at) => at.format("%Y-%m.bars").to_string(),
        None => "all.bars".into(),
    }
}

fn worth_keeping(b: &Bar) -> bool {
    b.t > 0 && [b.o, b.h, b.l, b.c, b.v, b.buy].iter().all(|v| v.is_finite()) && b.c > 0.0
}

/// By how much the source's prices of closed bars differ from those kept, if
/// by the same factor all along, as after a split.
fn split_between(kept: &[Bar], got: &[Bar]) -> Option<Result<f64, ()>> {
    let mut ratios: Vec<f64> = got
        .iter()
        .filter_map(|b| kept.binary_search_by_key(&b.t, |x| x.t).ok().map(|i| b.c / kept[i].c))
        .filter(|r| r.is_finite())
        .collect();
    let apart = ratios.iter().filter(|r| (**r - 1.0).abs() > 0.02).count();
    if apart * 2 <= ratios.len() {
        return None;
    }
    ratios.sort_by(f64::total_cmp);
    let middle = ratios[ratios.len() / 2];
    let alike = ratios.iter().filter(|r| (**r / middle - 1.0).abs() < 0.005).count();
    Some(if ratios.len() >= 3 && alike * 10 >= ratios.len() * 9 { Ok(middle) } else { Err(()) })
}

impl BarHistory {
    pub fn set(&self, root: Option<PathBuf>, on: bool) {
        *self.0.root.lock() = root.unwrap_or_default();
        self.0.off.store(!on, Ordering::SeqCst);
    }

    pub fn on(&self) -> bool {
        !self.0.off.load(Ordering::SeqCst) && !self.0.root.lock().as_os_str().is_empty()
    }

    /// Whether bars under `key` stay true once kept. Prices adjusted for every
    /// dividend are drawn up anew each time, and their sources keep them whole;
    /// seconds would fill the disk.
    pub fn takes(key: &KlineCacheKey) -> bool {
        !matches!(key.profile.as_str(), "adjusted" | "backward-adjusted")
            && !matches!(key.source.as_str(), "MT5" | "")
            && market::parse_interval(&key.interval).is_some_and(|iv| iv.unit != 's')
    }

    fn folder(root: &Path, key: &KlineCacheKey) -> PathBuf {
        key.path(&root.join("bars")).parent().map(Path::to_path_buf).unwrap_or_default()
    }

    fn splits(dir: &Path) -> Vec<Split> {
        fs::read(dir.join("splits.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    /// A file's bars: none if it is not there, an error if it does not read.
    fn read(file: &Path, key: &KlineCacheKey) -> std::io::Result<Vec<Bar>> {
        match fs::read(file) {
            Ok(data) => decode(&data, key).ok_or_else(|| std::io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn at_todays_price(bars: &mut [Bar], splits: &[Split]) {
        for b in bars {
            let r: f64 = splits.iter().filter(|s| b.t < s.before).map(|s| s.ratio).product();
            if r != 1.0 {
                (b.o, b.h, b.l, b.c) = (b.o * r, b.h * r, b.l * r, b.c * r);
                (b.v, b.buy) = (b.v / r, b.buy / r);
            }
        }
    }

    /// Keeps the bars of `got` closed by `now`; `newest`: they are the source's
    /// latest, not a page of its past.
    pub fn add(&self, key: &KlineCacheKey, got: &[Bar], newest: bool, now: i64) -> std::io::Result<()> {
        if !self.on() || !Self::takes(key) {
            return Ok(());
        }
        let Some(iv) = market::parse_interval(&key.interval) else { return Ok(()) };
        let closed: Vec<Bar> = got.iter().filter(|b| b.t + iv.ms() <= now && worth_keeping(b)).copied().collect();
        if closed.is_empty() || !closed.windows(2).all(|w| w[0].t < w[1].t) {
            return Ok(());
        }
        let root = self.0.root.lock();
        let dir = Self::folder(&root, key);
        let mut splits = Self::splits(&dir);
        let mut files: BTreeMap<String, Vec<Bar>> = BTreeMap::new();
        for b in &closed {
            files.entry(file_name(iv.ms() < 3_600_000, b.t)).or_default().push(*b);
        }
        let mut old: HashMap<String, Vec<Bar>> = HashMap::new();
        for name in files.keys() {
            let file = dir.join(name);
            let bars = match Self::read(&file, key) {
                Ok(bars) => bars,
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                    fs::rename(&file, dir.join(format!("{name}.damaged-{now}")))?;
                    Vec::new()
                }
                Err(e) => return Err(e),
            };
            old.insert(name.clone(), bars);
        }
        let mut before: Vec<Bar> = files.keys().flat_map(|name| old[name].iter().copied()).collect();
        Self::at_todays_price(&mut before, &splits);
        match split_between(&before, &closed) {
            Some(Ok(ratio)) if newest => {
                // What is kept from here on is written anew at the new price; the
                // files' older bars, and any the source no longer gives, by the ratio.
                splits.push(Split { before: closed[0].t, ratio });
                atomic_kline_write(&dir.join("splits.json"), &serde_json::to_vec(&splits)?)?;
            }
            // Another price basis that no one factor explains, or a page of the
            // past before the newest told of a split: what is kept stays.
            Some(_) => return Ok(()),
            None => {}
        }
        for (name, bars) in files {
            let was = &old[&name];
            let mut by_time: BTreeMap<i64, Bar> = was.iter().map(|b| (b.t, *b)).collect();
            for mut b in bars {
                // Kept so that reading it, with every split, gives this price.
                let r: f64 = splits.iter().filter(|s| b.t < s.before).map(|s| s.ratio).product();
                if r != 1.0 {
                    (b.o, b.h, b.l, b.c, b.v, b.buy) = (b.o / r, b.h / r, b.l / r, b.c / r, b.v * r, b.buy * r);
                }
                by_time.insert(b.t, b);
            }
            let merged: Vec<Bar> = by_time.into_values().collect();
            if merged != *was {
                atomic_kline_write(&dir.join(&name), &encode(key, &merged)?)?;
            }
        }
        Ok(())
    }

    /// The newest `limit` kept bars opening at or before `end`, at today's prices.
    pub fn before(&self, key: &KlineCacheKey, end: i64, limit: usize) -> Vec<Bar> {
        if !self.on() || !Self::takes(key) {
            return Vec::new();
        }
        let root = self.0.root.lock();
        let dir = Self::folder(&root, key);
        let last = file_name(true, end);
        let mut names: Vec<String> = bar_files(&dir).into_iter().filter(|n| n == "all.bars" || *n <= last).collect();
        names.sort();
        let mut out: Vec<Bar> = Vec::new();
        for name in names.iter().rev() {
            let Ok(mut bars) = Self::read(&dir.join(name), key) else { continue };
            bars.truncate(bars.partition_point(|b| b.t <= end));
            bars.append(&mut out);
            out = bars;
            if out.len() >= limit {
                break;
            }
        }
        out.drain(..out.len().saturating_sub(limit));
        Self::at_todays_price(&mut out, &Self::splits(&dir));
        out
    }

    /// Up to when the source was read through without a hole. Not the newest
    /// kept bar: a chart keeps its first page and leaves what is before it.
    fn collected(&self, key: &KlineCacheKey) -> i64 {
        let root = self.0.root.lock();
        fs::read(Self::folder(&root, key).join(COLLECTED_TO)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(0)
    }

    fn set_collected(&self, key: &KlineCacheKey, to: i64) -> std::io::Result<()> {
        // Nothing kept, as with history off: nothing to say of it. `on` takes
        // the same lock, so it is asked first.
        if !self.on() {
            return Ok(());
        }
        let root = self.0.root.lock();
        let dir = Self::folder(&root, key);
        if !dir.is_dir() {
            return Ok(());
        }
        atomic_kline_write(&dir.join(COLLECTED_TO), to.to_string().as_bytes())
    }

    /// Everything kept, by market and bar size.
    pub fn list(&self) -> Vec<Kept> {
        let root = self.0.root.lock().clone();
        let mut out: HashMap<KlineCacheKey, Kept> = HashMap::new();
        let mut folders = vec![root.join("bars")];
        while let Some(dir) = folders.pop() {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_dir() {
                    folders.push(entry.path());
                    continue;
                }
                if entry.path().extension().is_none_or(|e| e != "bars") {
                    continue;
                }
                let mut start = Vec::new();
                let read = fs::File::open(entry.path()).and_then(|f| f.take(4096).read_to_end(&mut start));
                let (Ok(_), Some((head, _)), Ok(info)) = (read, head_of(&start), entry.metadata()) else { continue };
                let k = out.entry(head.key.clone()).or_insert_with(|| Kept { key: head.key.clone(), from: i64::MAX, ..Default::default() });
                (k.from, k.to) = (k.from.min(head.from), k.to.max(head.to));
                k.bars += head.bars;
                k.bytes += info.len();
            }
        }
        let mut out: Vec<Kept> = out.into_values().collect();
        let size = |k: &Kept| market::parse_interval(&k.key.interval).map_or(0, |iv| iv.ms());
        out.sort_by(|a, b| (&a.key.symbol, &a.key.source, &a.key.profile, size(a)).cmp(&(&b.key.symbol, &b.key.source, &b.key.profile, size(b))));
        out
    }
}

fn bar_files(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    names.filter(|n| n.ends_with(".bars")).collect()
}

/// A source whose bars are kept as they come, and which goes on with the kept
/// ones where its own history begins.
struct Keeping {
    feed: Arc<dyn market::Feed>,
    history: BarHistory,
    key: KlineCacheKey,
}

#[async_trait]
impl market::Feed for Keeping {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let key = KlineCacheKey { symbol: symbol.into(), interval: interval.into(), ..self.key.clone() };
        let got = self.feed.klines(symbol, interval, end, limit).await;
        let mut got = match got {
            Ok(got) => got,
            Err(e) => {
                // Offline, a page wholly kept is as good.
                let kept = if end > 0 { self.history.before(&key, end, limit) } else { Vec::new() };
                return if limit > 0 && kept.len() == limit { Ok(kept) } else { Err(e) };
            }
        };
        let _ = self.history.add(&key, &got, end == 0, chrono::Utc::now().timestamp_millis());
        if got.len() < limit && (end > 0 || !got.is_empty()) {
            let until = got.first().map_or(end, |b| b.t - 1);
            let mut kept = self.history.before(&key, until, limit - got.len());
            kept.append(&mut got);
            got = kept;
        }
        Ok(got)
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
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Fetches what `key`'s source has since it was last read through, page by page
/// back from now; how many requests that took. Broken off halfway, it is read
/// through again the next time.
async fn collect(feed: &dyn market::Feed, history: &BarHistory, key: &KlineCacheKey, pages: usize, pause: Duration) -> anyhow::Result<usize> {
    let since = history.collected(key);
    let (mut end, mut newest, mut asked) = (0, since, 0);
    while asked < pages {
        if asked > 0 {
            tokio::time::sleep(pause).await;
        }
        let got = feed.klines(&key.symbol, &key.interval, end, PAGE).await?;
        asked += 1;
        history.add(key, &got, end == 0, chrono::Utc::now().timestamp_millis())?;
        if let Some(last) = got.last().filter(|_| end == 0) {
            newest = last.t;
        }
        match got.first() {
            Some(first) if got.len() == PAGE && first.t > since => end = first.t - 1,
            _ => break,
        }
    }
    history.set_collected(key, newest)?;
    Ok(asked)
}

/// The watchlist's bars, and what analysts expect of its US stocks, once a day
/// each while the app is open, one request at a time.
async fn collecting(post: Post) {
    let mut done: HashMap<(String, &str), i64> = HashMap::new();
    tokio::time::sleep(Duration::from_secs(45)).await;
    loop {
        let list = on_model(&post, |m| if m.history.on() { m.to_collect() } else { Vec::new() }).await.unwrap_or_default();
        for symbol in list {
            for (interval, pages) in COLLECTED {
                let now = chrono::Utc::now().timestamp_millis();
                if done.get(&(symbol.clone(), interval)).is_some_and(|at| now - at < DAY) {
                    continue;
                }
                let sym = symbol.clone();
                let Ok(Some((feed, history, key))) = on_model(&post, move |m| {
                    let (source, kind, profile) = m.kline_profile(&sym);
                    let key = KlineCacheKey { source, market: kind, symbol: sym.clone(), interval: interval.into(), profile };
                    m.history.on().then(|| (m.bar_feed_of(&sym), m.history.clone(), key))
                })
                .await
                else {
                    continue;
                };
                // A failure is tried again at the next round.
                if collect(&*feed, &history, &key, pages, Duration::from_millis(1500)).await.is_ok() {
                    done.insert((symbol.clone(), interval), now);
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            let sym = symbol.clone();
            if symbol.starts_with("US:") && done.get(&(symbol.clone(), "analysts")).is_none_or(|at| chrono::Utc::now().timestamp_millis() - at >= DAY) {
                post.post_model(move |m| m.want_analysts(&sym, false));
                done.insert((symbol.clone(), "analysts"), chrono::Utc::now().timestamp_millis());
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
    }
}

impl Model {
    /// Follows the setting, and where the settings are.
    pub fn sync_history(&mut self) {
        let dir = self.file.parent().filter(|d| !d.as_os_str().is_empty()).map(|d| d.join("history"));
        self.history.set(dir, !self.set.no_history);
    }

    /// Whether bars of `sym` in size `iv` are kept from `at` or before.
    pub(crate) fn keeps_bars_at(&self, sym: &str, iv: &str, at: i64) -> bool {
        let (source, kind, profile) = self.kline_profile(sym);
        let key = KlineCacheKey { source, market: kind, symbol: sym.into(), interval: iv.into(), profile };
        !self.history.before(&key, at, 1).is_empty()
    }

    pub(crate) fn keeping_feed(&self, feed: Arc<dyn market::Feed>, key: &KlineCacheKey) -> Arc<dyn market::Feed> {
        Arc::new(Keeping { feed, history: self.history.clone(), key: key.clone() })
    }

    /// Whether the source of `sym` may be asked without a chart: not one with an
    /// account or a daily allowance behind it.
    pub fn asks_freely(&self, sym: &str) -> bool {
        !self.twelve_serves(sym) && (market::is_yahoo(sym) || market::exchange_of(sym).is_some())
    }

    /// The watchlist's markets that may be collected.
    fn to_collect(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let groups = self.set.watch_decks.iter().flat_map(|d| &d.groups).flat_map(|g| &g.symbols);
        self.set.watch.iter().chain(groups).filter(|s| self.asks_freely(s) && seen.insert((*s).clone())).cloned().collect()
    }

    /// Fetches the watchlist's bars for as long as the app is open.
    pub fn collect_history(&mut self) {
        self.collecting = self.spawn(collecting(self.post()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;
    const T0: i64 = 1_767_225_600_000; // 2026-01-01

    fn key(interval: &str) -> KlineCacheKey {
        KlineCacheKey { source: "Yahoo".into(), market: "us".into(), symbol: "US:NVDA".into(), interval: interval.into(), profile: "default".into() }
    }
    fn bars(from: i64, step: i64, n: i64, price: f64) -> Vec<Bar> {
        (0..n).map(|i| Bar { t: from + i * step, o: price, h: price + 1.0, l: price - 1.0, c: price + (i % 7) as f64 / 10.0, v: 100.0, buy: 0.0 }).collect()
    }
    fn store() -> (tempfile::TempDir, BarHistory) {
        let dir = tempfile::tempdir().unwrap();
        let h = BarHistory::default();
        h.set(Some(dir.path().join("history")), true);
        (dir, h)
    }

    #[test]
    fn bars_are_kept_by_month_and_read_across_months() {
        let (dir, h) = store();
        let all = bars(T0, 60_000, 60 * 24 * 40, 100.0); // forty days of minutes
        for page in all.chunks(1000) {
            h.add(&key("1m"), page, false, i64::MAX / 2).unwrap();
        }
        assert_eq!(h.before(&key("1m"), i64::MAX, usize::MAX), all);
        let end = all[50_000].t;
        assert_eq!(h.before(&key("1m"), end, 1000), all[49_001..=50_000]);
        let list = h.list();
        assert_eq!((list.len(), list[0].bars, list[0].from, list[0].to), (1, all.len(), all[0].t, all[all.len() - 1].t));
        assert!(list[0].bytes < 56 * all.len() as u64 / 4, "packed: {} bytes", list[0].bytes);
        // Another start of the app finds them again.
        let again = BarHistory::default();
        again.set(Some(dir.path().join("history")), true);
        assert_eq!(again.before(&key("1m"), end, 3).len(), 3);
        assert!(again.before(&key("5m"), end, 3).is_empty());
    }

    #[test]
    fn an_open_bar_and_a_broken_one_are_not_kept() {
        let (_dir, h) = store();
        let mut got = bars(T0, HOUR, 5, 10.0);
        got[2].v = f64::NAN;
        h.add(&key("1h"), &got, true, got[4].t + HOUR / 2).unwrap();
        let times: Vec<i64> = h.before(&key("1h"), i64::MAX, 9).iter().map(|b| (b.t - T0) / HOUR).collect();
        assert_eq!(times, [0, 1, 3]);
    }

    #[test]
    fn a_split_reprices_what_was_kept_before_it() {
        let (_dir, h) = store();
        let old = bars(T0, DAY, 100, 1000.0);
        h.add(&key("1d"), &old, true, i64::MAX / 2).unwrap();
        // Ten for one: the source gives the last forty days at a tenth, and new ones.
        let tenth = |b: &Bar| Bar { o: b.o / 10.0, h: b.h / 10.0, l: b.l / 10.0, c: b.c / 10.0, v: b.v * 10.0, ..*b };
        let mut now: Vec<Bar> = old[60..].iter().map(tenth).collect();
        now.extend(bars(T0 + 100 * DAY, DAY, 5, 100.0));
        for _ in 0..2 {
            h.add(&key("1d"), &now, true, i64::MAX / 2).unwrap();
            let read = h.before(&key("1d"), i64::MAX, usize::MAX);
            assert_eq!(read.len(), 105);
            for (i, b) in read.iter().enumerate() {
                assert!((95.0..105.0).contains(&b.c) && b.v > 99.0, "{i}: {b:?}");
            }
            assert!((read[3].c - old[3].c / 10.0).abs() < 1e-9 && (read[3].v - 1000.0).abs() < 1e-6);
        }
        // A later page of the past, at the new price, is kept at that price.
        let page: Vec<Bar> = old[20..60].iter().map(tenth).collect();
        h.add(&key("1d"), &page, false, i64::MAX / 2).unwrap();
        assert!((h.before(&key("1d"), page[0].t, 1)[0].c - page[0].c).abs() < 1e-9);
    }

    #[test]
    fn prices_no_factor_explains_change_nothing() {
        let (_dir, h) = store();
        let old = bars(T0, DAY, 50, 1000.0);
        h.add(&key("1d"), &old, true, i64::MAX / 2).unwrap();
        let odd: Vec<Bar> = old.iter().enumerate().map(|(i, b)| Bar { c: b.c * (1.1 + i as f64 / 50.0), ..*b }).collect();
        h.add(&key("1d"), &odd, true, i64::MAX / 2).unwrap();
        assert_eq!(h.before(&key("1d"), i64::MAX, 99), old);
        // A small correction by the source is taken.
        let mut fixed = old.clone();
        fixed[7].c += 0.5;
        h.add(&key("1d"), &fixed, true, i64::MAX / 2).unwrap();
        assert_eq!(h.before(&key("1d"), i64::MAX, 99), fixed);
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let (dir, h) = store();
        h.add(&key("1d"), &bars(T0, DAY, 9, 10.0), true, i64::MAX / 2).unwrap();
        let folder = BarHistory::folder(&dir.path().join("history"), &key("1d"));
        fs::write(folder.join("all.bars"), b"half a fi").unwrap();
        assert!(h.before(&key("1d"), i64::MAX, 9).is_empty());
        h.add(&key("1d"), &bars(T0 + 9 * DAY, DAY, 2, 10.0), true, i64::MAX / 2).unwrap();
        assert_eq!(h.before(&key("1d"), i64::MAX, 9).len(), 2);
        let kept = fs::read_dir(&folder).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("damaged"));
        assert!(kept, "never written over");
    }

    #[test]
    fn what_is_not_kept() {
        let (_dir, h) = store();
        for k in [KlineCacheKey { profile: "adjusted".into(), ..key("1d") }, KlineCacheKey { source: "MT5".into(), ..key("1d") }, key("1s")] {
            h.add(&k, &bars(T0, DAY, 9, 10.0), true, i64::MAX / 2).unwrap();
        }
        h.set(Some(_dir.path().join("history")), false);
        h.add(&key("1d"), &bars(T0, DAY, 9, 10.0), true, i64::MAX / 2).unwrap();
        assert!(h.list().is_empty());
    }

    /// A source that remembers only what opened after `floor`.
    struct Forgetful {
        bars: Vec<Bar>,
        floor: Mutex<i64>,
        down: AtomicBool,
    }
    #[async_trait]
    impl market::Feed for Forgetful {
        async fn klines(&self, _: &str, _: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
            anyhow::ensure!(!self.down.load(Ordering::SeqCst), "offline");
            let floor = *self.floor.lock();
            let end = if end == 0 { i64::MAX } else { end };
            let mut got: Vec<Bar> = self.bars.iter().filter(|b| b.t >= floor && b.t <= end).copied().collect();
            got.drain(..got.len().saturating_sub(limit));
            Ok(got)
        }
        async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
            Ok(())
        }
        async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
            Ok(Vec::new())
        }
        async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
            Ok(())
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[tokio::test]
    async fn what_a_chart_kept_first_does_not_hide_the_years_before() {
        let (_dir, h) = store();
        // all of them closed by now: those of the future are not kept
        let all = bars(T0 - 3000 * DAY, DAY, 3000, 50.0);
        let source = Forgetful { bars: all.clone(), floor: Mutex::new(0), down: AtomicBool::new(false) };
        h.add(&key("1d"), &all[2500..], true, i64::MAX / 2).unwrap();
        assert_eq!(h.collected(&key("1d")), 0);
        collect(&source, &h, &key("1d"), 20, Duration::ZERO).await.unwrap();
        assert_eq!(h.before(&key("1d"), i64::MAX, 9999).len(), 3000);
        assert_eq!(collect(&source, &h, &key("1d"), 20, Duration::ZERO).await.unwrap(), 1);
        assert_eq!(h.list().len(), 1);
    }

    #[tokio::test]
    async fn a_chart_goes_on_where_its_source_has_forgotten() {
        let (_dir, h) = store();
        let all = bars(T0, 60_000, 5000, 50.0);
        let source = Arc::new(Forgetful { bars: all.clone(), floor: Mutex::new(0), down: AtomicBool::new(false) });
        assert_eq!(collect(&*source, &h, &key("1m"), 12, Duration::ZERO).await.unwrap(), 6);
        // A day later only the new pages are asked for.
        assert_eq!(collect(&*source, &h, &key("1m"), 12, Duration::ZERO).await.unwrap(), 1);
        *source.floor.lock() = all[4500].t;
        let feed = Keeping { feed: source.clone(), history: h.clone(), key: key("") };
        use market::Feed as _;
        let page = feed.klines("US:NVDA", "1m", all[4600].t, 1000).await.unwrap();
        assert_eq!(page, all[3601..=4600], "part from the source, part from the disk");
        assert_eq!(feed.klines("US:NVDA", "1m", all[3600].t, 1000).await.unwrap(), all[2601..=3600]);
        assert_eq!(feed.klines("US:NVDA", "1m", 0, 1000).await.unwrap(), all[4000..]);
        source.down.store(true, Ordering::SeqCst);
        assert_eq!(feed.klines("US:NVDA", "1m", all[3600].t, 1000).await.unwrap(), all[2601..=3600]);
        assert!(feed.klines("US:NVDA", "1m", all[500].t, 1000).await.is_err(), "less than was asked for: say so");
        assert!(feed.klines("US:NVDA", "1m", 0, 1000).await.is_err(), "old bars are not today's");
    }
}
