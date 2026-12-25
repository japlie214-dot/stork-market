//! kline_cache_test.go, kline_cache_limit_test.go and
//! kline_cache_policy_test.go.

use std::{
    any::Any,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_core::{
    Model,
    kline_cache::*,
    kline_cache_policy::*,
    model::fake_bars,
};
use rb_market as market;
use rb_market::Bar;
use rb_net::{Response, Stub};
use serde_json::json;

const DAY: i64 = 24 * 3_600_000;

/// Go's `klineCacheTransport`: Binance's klines of `bars`.
#[derive(Clone)]
struct Binance {
    bars: Arc<Mutex<Vec<Bar>>>,
    asked: Arc<Mutex<Vec<usize>>>,
}

impl Binance {
    fn new(bars: Vec<Bar>) -> Binance {
        Binance { bars: Arc::new(Mutex::new(bars)), asked: Arc::default() }
    }
    fn calls(&self) -> Vec<usize> {
        self.asked.lock().clone()
    }
    fn client(&self) -> market::Binance {
        let this = self.clone();
        market::Binance::new(Stub::http(move |req| {
            let url = url::Url::parse(&req.url).unwrap();
            let q = |k: &str| url.query_pairs().find(|p| p.0 == k).map_or(0, |p| p.1.parse::<i64>().unwrap_or(0));
            let (limit, end) = (q("limit") as usize, q("endTime"));
            this.asked.lock().push(limit);
            let bars = this.bars.lock();
            let mut rows: Vec<_> = bars
                .iter()
                .rev()
                .filter(|b| end <= 0 || b.t <= end)
                .take(limit)
                .map(|b| json!([b.t, b.o.to_string(), b.h.to_string(), b.l.to_string(), b.c.to_string(), b.v.to_string(), b.t + 59_999, "0", 0, b.buy.to_string(), "0", "0"]))
                .collect();
            rows.reverse();
            Ok(Response::ok(serde_json::to_vec(&rows).unwrap()))
        }))
    }
    /// An app on the cache folder `dir`, asking this.
    fn app(&self, dir: &Path) -> Model {
        let mut m = Model::test();
        m.icons.dir = Some(dir.to_path_buf());
        m.bin = self.client();
        m
    }
}

fn btc(interval: &str) -> KlineCacheKey {
    KlineCacheKey { source: "Binance".into(), market: "spot".into(), symbol: "BTCUSDT".into(), interval: interval.into(), profile: "default".into() }
}

/// Bars with positive times, as `n` of them a minute apart need.
fn late_bars(n: usize, iv: i64) -> Vec<Bar> {
    let mut bars = fake_bars(n, iv);
    for b in &mut bars {
        b.t += 100_000_000_000;
    }
    bars
}

fn covered(key: &KlineCacheKey, bars: &[Bar]) -> KlineSnapshot {
    KlineSnapshot { version: KLINE_CACHE_VERSION, key: key.clone(), bars: bars.to_vec(), coverage: vec![KlineCoverage { from: bars[0].t, to: bars[bars.len() - 1].t }] }
}

fn write(file: &Path, s: &KlineSnapshot) {
    atomic_kline_write(file, &serde_json::to_vec(s).unwrap()).unwrap();
}

fn members(list: &[&str]) -> HashSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

type Answer = Arc<dyn Fn(usize) -> Vec<Bar> + Send + Sync>;

/// Go's `policyFeed`: answers from a closure, and may be held at it.
struct Policy {
    answer: Answer,
    gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    calls: Arc<AtomicI64>,
}

fn policy_feed(answer: impl Fn(usize) -> Vec<Bar> + Send + Sync + 'static) -> Policy {
    Policy { answer: Arc::new(answer), gate: None, calls: Arc::default() }
}

#[async_trait]
impl market::Feed for Policy {
    async fn klines(&self, _: &str, _: &str, _: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some((entered, release)) = &self.gate {
            entered.notify_one();
            release.notified().await;
        }
        Ok((self.answer)(limit))
    }
    async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn cached(feed: impl market::Feed + 'static, cache: &KlineCache, root: &Path, key: &KlineCacheKey) -> CachedBarFeed {
    CachedBarFeed { feed: Arc::new(feed), cache: cache.clone(), root: root.to_path_buf(), identity: key.clone(), ticket: cache.ticket(&key.group()) }
}

/// The network down.
fn offline() -> market::Binance {
    market::Binance::new(Stub::offline())
}

use market::Feed as _;

async fn ask(f: &CachedBarFeed, key: &KlineCacheKey, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
    f.klines(&key.symbol, &key.interval, end, limit).await
}

#[tokio::test]
async fn reuses_pages_refreshes_tail_and_honors_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let bars = fake_bars(2500, 60_000);
    let rt = Binance::new(bars.clone());
    let mut a = rt.app(dir.path());
    let got = a.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    assert_eq!(got, bars[1500..]);
    let key = btc("1m");
    let file = key.path(&dir.path().join("klines"));
    assert!(file.exists(), "human-readable cache file");
    assert!(!read_kline_snapshot(&file, &key).unwrap().coverage.is_empty());

    let end = bars[1500].t - 1;
    let older = a.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", end, 1000).await.unwrap();
    assert_eq!((older.len(), older[0].t), (1000, bars[500].t));
    assert_eq!(rt.calls(), [1000, 1000]);

    let mut changed = bars.clone();
    changed[2499].h += 7.0;
    *rt.bars.lock() = changed.clone();
    rt.asked.lock().clear();
    let mut second = rt.app(dir.path());
    let got = second.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    assert_eq!((got.len(), got[999].h), (1000, changed[2499].h));
    assert_eq!(rt.calls(), [3], "a reopened chart asks for three bars");

    let mut third = rt.app(dir.path());
    assert_eq!(third.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", end, 1000).await.unwrap(), older);
    assert_eq!(rt.calls(), [3], "cached history made requests");

    fs::remove_dir_all(file.ancestors().nth(3).unwrap()).unwrap();
    rt.asked.lock().clear();
    let got = third.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    assert_eq!(got.len(), 1000);
    assert_eq!(rt.calls(), [1000], "a deleted cache reused local bars");
}

#[test]
fn paths_separate_intervals_and_profiles() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("klines");
    let minute = KlineCacheKey { symbol: "BTC/USDT".into(), ..btc("1m") };
    let month = KlineCacheKey { interval: "1M".into(), ..minute.clone() };
    let raw = KlineCacheKey { profile: "unadjusted".into(), ..minute.clone() };
    let text = |k: &KlineCacheKey| k.path(&root).to_string_lossy().into_owned();
    for k in [&minute, &month, &raw] {
        assert!(k.path(&root).starts_with(&root));
    }
    assert!(text(&minute) != text(&month) && text(&minute) != text(&raw));
    assert!(text(&minute).contains("1-minute") && text(&month).contains("1-month"));
    let upper = KlineCacheKey { symbol: "BTC/Usdt".into(), ..minute.clone() };
    assert_ne!(text(&upper).to_lowercase(), text(&minute).to_lowercase(), "case-insensitive Windows symbol paths collide");
    for iv in ["5s", "15s", "30s"] {
        let key = KlineCacheKey { interval: iv.into(), ..minute.clone() };
        assert!(text(&key).contains(&format!("{}-second", &iv[..iv.len() - 1])) && text(&key) != text(&minute));
    }
    for name in ["..", ".", "", "con", "COM1", "lpt9", "a/../b", "x. "] {
        let part = cache_part(name);
        assert!(!part.is_empty() && part != ".." && !part.contains(['/', '\\', '.', ':']), "{name:?} -> {part:?}");
        assert!(!part.eq_ignore_ascii_case("con") && !part.eq_ignore_ascii_case("com1"));
    }
}

#[tokio::test]
async fn reads_covered_pine_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = Model::test();
    a.icons.dir = Some(tmp.path().into());
    a.c_mut().unwrap().interval = "1m".into();
    let feed = a.bar_feed("BTCUSDT");
    let feed = feed.as_any().downcast_ref::<CachedBarFeed>().expect("the bar feed exposes the local cache");
    let bars = fake_bars(10, 60_000);
    let key = KlineCacheKey { symbol: "BTCUSDT".into(), interval: "1m".into(), ..feed.identity.clone() };
    write(&key.path(&tmp.path().join("klines")), &covered(&key, &bars));
    assert_eq!(feed.cached_history_before("BTCUSDT", "1m", bars[8].t).await, bars[..8]);
    assert!(feed.cached_history_before("BTCUSDT", "1m", bars[0].t).await.is_empty());
}

#[tokio::test]
async fn offline_chart_reads_what_was_cached() {
    let dir = tempfile::tempdir().unwrap();
    let bars = late_bars(1000, 3_600_000);
    let rt = Binance::new(bars);
    let got = rt.app(dir.path()).bar_feed("BTCUSDT").klines("BTCUSDT", "1h", 0, 1000).await.unwrap();
    assert_eq!(got.len(), 1000);
    let mut b = Model::test();
    b.icons.dir = Some(dir.path().into());
    let got = b.bar_feed("BTCUSDT").klines("BTCUSDT", "1h", 0, 1000).await.unwrap();
    assert_eq!(got.len(), 1000);
}

#[tokio::test]
async fn memory_honors_replacement_and_page_ownership() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let key = btc("1m");
    let mut bars = fake_bars(2500, 60_000);
    let file = key.path(root);
    write(&file, &covered(&key, &bars));
    let cache = KlineCache::default();
    cache.configure(root, members(&["BTCUSDT"]));
    let f = cached(offline(), &cache, root, &key);
    let end = bars[2000].t - 1;
    let mut page = ask(&f, &key, end, 1000).await.unwrap();
    assert_eq!(page.len(), 1000);
    page[0].c = -1.0;
    assert_eq!(ask(&f, &key, end, 1000).await.unwrap()[0], bars[1000], "chart mutation changed the cached page");
    bars[1000].c += 1.0;
    write(&file, &covered(&key, &bars));
    assert_eq!(ask(&f, &key, end, 1000).await.unwrap()[0], bars[1000], "replaced cache retained stale data");
    fs::remove_file(&file).unwrap();
    assert!(ask(&f, &key, end, 1000).await.is_err(), "deleted cache reused memory");
}

/// Bars as a feed gives them once it has adjusted its history.
fn adjusted_bars(bars: &[Bar]) -> Vec<Bar> {
    bars.iter().map(|b| Bar { o: b.o * 0.9, h: b.h * 0.9, l: b.l * 0.9, c: b.c * 0.9, ..*b }).collect()
}

#[tokio::test]
async fn drops_revised_history() {
    let dir = tempfile::tempdir().unwrap();
    let bars = fake_bars(2500, 60_000);
    let rt = Binance::new(bars.clone());
    let mut a = rt.app(dir.path());
    a.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    a.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", bars[1500].t - 1, 1000).await.unwrap();
    let adjusted = adjusted_bars(&bars);
    *rt.bars.lock() = adjusted.clone();
    let mut b = rt.app(dir.path());
    assert_eq!(b.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap(), adjusted[1500..]);
    let older = b.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", adjusted[1500].t - 1, 1000).await.unwrap();
    assert_eq!(older, adjusted[500..1500]);
}

struct Days(Vec<Bar>);

#[async_trait]
impl market::Feed for Days {
    async fn klines(&self, _: &str, _: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let bars: Vec<Bar> = self.0.iter().filter(|b| end <= 0 || b.t <= end).copied().collect();
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }
    async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
async fn drops_days_held_twice() {
    use chrono::{Datelike, TimeZone, Weekday};
    let ny = chrono_tz::America::New_York;
    let (mut midnight, mut open) = (Vec::new(), Vec::new());
    let mut d = chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
    while open.len() < 40 {
        if !matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            let at = |h, m| ny.from_local_datetime(&d.and_hms_opt(h, m, 0).unwrap()).unwrap().timestamp_millis();
            let b = Bar { t: at(0, 0), o: 10.0, h: 12.0, l: 9.0, c: 11.0, v: 5.0, ..Default::default() };
            midnight.push(b);
            open.push(Bar { t: at(9, 30), ..b });
        }
        d = d.succ_opt().unwrap();
    }
    for (name, held, kept) in [("both", merge_klines(&midnight, &open), false), ("the backup's alone", midnight.clone(), false), ("Yahoo's", open.clone(), true)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let key = KlineCacheKey { source: "Yahoo".into(), market: "us".into(), symbol: "US:MU".into(), interval: "1d".into(), profile: "default".into() };
        let file = key.path(root);
        write(&file, &covered(&key, &held));
        let cache = KlineCache::default();
        cache.configure(root, members(&["US:MU"]));
        // The network has the newest 30 days alone: the older 10 are the cache's.
        let f = cached(Days(open[10..].to_vec()), &cache, root, &key);
        for _ in 0..2 {
            assert_eq!(ask(&f, &key, 0, 20).await.unwrap(), open[20..], "{name}");
        }
        let snapshot = read_kline_snapshot(&file, &key).expect("a cache after the fetch");
        assert_eq!(snapshot.bars[0].t == open[0].t, kept, "{name}");
    }
}

/// A damaged cache file never stops a chart.
#[tokio::test]
async fn a_damaged_file_is_only_a_miss() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let key = btc("1m");
    let file = key.path(root);
    let bars = fake_bars(10, 60_000);
    let cache = KlineCache::default();
    cache.configure(root, members(&["BTCUSDT"]));
    let mut backwards = covered(&key, &bars);
    backwards.bars.reverse();
    let garbage: [Vec<u8>; 6] = [
        Vec::new(),
        b"{".to_vec(),
        vec![0xff; 4096],
        vec![b'['; 100_000],
        serde_json::to_vec(&backwards).unwrap(),
        br#"{"version":1,"bars":null}"#.to_vec(),
    ];
    for bad in garbage {
        atomic_kline_write(&file, &bad).unwrap();
        let got = bars.clone();
        let f = cached(policy_feed(move |_| got.clone()), &cache, root, &key);
        assert_eq!(ask(&f, &key, 0, 10).await.unwrap(), bars);
        assert_eq!(read_kline_snapshot(&file, &key).unwrap().bars, bars, "the damaged file was not replaced");
    }
}

#[test]
fn bounds_serialized_bytes_and_coverage() {
    let bars = late_bars(200, 60_000);
    let snapshot = KlineSnapshot {
        coverage: vec![KlineCoverage { from: bars[0].t, to: bars[59].t }, KlineCoverage { from: bars[80].t, to: bars[199].t + 59_999 }],
        ..covered(&btc("1m"), &bars)
    };
    let original = serde_json::to_vec(&snapshot).unwrap();
    let n = original.len() as i64;
    for limit in [n, n - 1, n / 2, 256] {
        let (trimmed, data) = bounded_kline_snapshot(&snapshot, limit).unwrap();
        assert!(data.len() as i64 <= limit);
        assert_eq!(serde_json::from_slice::<KlineSnapshot>(&data).unwrap(), trimmed);
        if limit == n {
            assert_eq!(data, original, "snapshot at the exact limit changed");
        }
        assert_eq!(trimmed.bars, bars[bars.len() - trimmed.bars.len()..]);
        if trimmed.bars.is_empty() {
            assert!(trimmed.coverage.is_empty(), "empty cache still claims coverage");
            continue;
        }
        assert!(trimmed.coverage.iter().all(|s| s.from >= trimmed.bars[0].t && s.from <= s.to));
        assert!(!spans_cover(&trimmed.coverage, bars[60].t, bars[80].t), "trimming filled a gap");
    }
    assert_eq!(serde_json::to_vec(&snapshot).unwrap(), original);
    assert!(bounded_kline_snapshot(&snapshot, 1).is_err());
}

#[tokio::test]
async fn limit_keeps_new_bars_and_redownloads_evicted_history() {
    let dir = tempfile::tempdir().unwrap();
    let bars = late_bars(20_000, 60_000);
    let rt = Binance::new(bars.clone());
    let mut a = rt.app(dir.path());
    a.set.kline_cache_mb = 1;
    let feed = a.bar_feed("BTCUSDT");
    let got = feed.klines("BTCUSDT", "1m", 0, bars.len()).await.unwrap();
    assert!(got == bars, "chart lost downloaded bars: {}", got.len());
    let key = btc("1m");
    let file = key.path(&dir.path().join("klines"));
    let read = || {
        assert!(fs::metadata(&file).unwrap().len() <= 1024 * 1024);
        let s = read_kline_snapshot(&file, &key).unwrap();
        assert!(s.bars.len() >= 1000 && s.bars.len() < bars.len(), "{} bars", s.bars.len());
        s
    };
    let trimmed = read();
    assert!(trimmed.bars == bars[bars.len() - trimmed.bars.len()..]);
    let end = trimmed.bars[0].t - 1;
    let before = rt.calls().len();
    let older = feed.klines("BTCUSDT", "1m", end, 100).await.unwrap();
    assert_eq!((older.len(), older[99].t, rt.calls().len()), (100, end - 59_999, before + 1));
    assert!(read().bars == trimmed.bars, "backfilling old history evicted newer data");
    let mut newest = bars[bars.len() - 1];
    newest.t += 60_000;
    rt.bars.lock().push(newest);
    let got = feed.klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    assert_eq!((got.len(), got[999]), (1000, newest));
    let after = read();
    assert!(*after.bars.last().unwrap() == newest && after.bars[0].t >= trimmed.bars[0].t);
    let mut b = Model::test();
    b.icons.dir = Some(dir.path().into());
    b.set.kline_cache_mb = 1;
    let got = b.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 1000).await.unwrap();
    assert!(got == after.bars[after.bars.len() - 1000..], "trimmed cache could not be reopened offline");
}

#[tokio::test]
async fn lower_limit_trims_existing_file_and_memory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let bars = late_bars(20_000, 60_000);
    let key = btc("1m");
    let snapshot = covered(&key, &bars);
    let file = key.path(root);
    let cache = KlineCache::default();
    cache.configure(root, members(&["BTCUSDT"]));
    assert!(cache.store(&file, snapshot.clone()).is_some());
    assert!(fs::metadata(&file).unwrap().len() > 1024 * 1024);
    let f = cached(offline(), &cache, root, &key);
    cache.set_limit_mb(1);
    let page = ask(&f, &key, bars[bars.len() - 1].t, 1000).await.unwrap();
    assert!(page == bars[bars.len() - 1000..]);
    let read = |c: &KlineCache| {
        let got = c.read(&file, &key).unwrap();
        assert!(!got.bars.is_empty() && got.bars.len() < bars.len());
        got
    };
    let trimmed = read(&cache);
    assert!(fs::metadata(&file).unwrap().len() <= 1024 * 1024);
    assert!(trimmed.bars == bars[bars.len() - trimmed.bars.len()..]);
    assert!(read(&cache).bars == trimmed.bars);
    write(&file, &snapshot);
    let reopened = KlineCache::default();
    reopened.configure(root, members(&["BTCUSDT"]));
    reopened.set_limit_mb(1);
    assert!(read(&reopened).bars == trimmed.bars);
}

struct Fixture {
    _tmp: tempfile::TempDir,
    cache: KlineCache,
    root: PathBuf,
    key: KlineCacheKey,
    now: Arc<AtomicI64>,
}

impl Fixture {
    fn new() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("klines");
        let now = Arc::new(AtomicI64::new(1_797_076_800_000)); // 2026-12-12 12:00 UTC
        let cache = clocked(&now);
        cache.configure(&root, members(&["BTCUSDT"]));
        Fixture { _tmp: tmp, cache, root, key: btc("1m"), now }
    }
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    fn set(&self, ms: i64) {
        self.now.store(ms, Ordering::SeqCst);
    }
    fn configure(&self, list: &[&str]) {
        self.cache.configure(&self.root, members(list));
    }
    fn seed(&self, key: &KlineCacheKey, n: usize) {
        let mut bars = fake_bars(n, 60_000);
        if bars[0].t <= 0 {
            bars = late_bars(n, 60_000);
        }
        assert!(self.cache.store(&key.path(&self.root), covered(key, &bars)).is_some(), "seed cache");
    }
    fn dir(&self) -> PathBuf {
        self.key.group().dir(&self.root)
    }
    fn file(&self) -> PathBuf {
        self.key.path(&self.root)
    }
}

fn clocked(now: &Arc<AtomicI64>) -> KlineCache {
    let cache = KlineCache::default();
    let now = now.clone();
    cache.policy.lock().now = Some(Arc::new(move || now.load(Ordering::SeqCst)));
    cache
}

fn rows(c: &KlineCache) -> Vec<KlineCacheRow> {
    let (rows, err) = c.scan();
    assert!(err.is_none(), "{err:?}");
    rows
}

#[tokio::test]
async fn only_union_members_persist() {
    let dir = tempfile::tempdir().unwrap();
    let rt = Binance::new(fake_bars(40, 60_000));
    let mut a = rt.app(dir.path());
    a.set.watch = vec!["BTCUSDT".into()];
    a.set.watch_decks = serde_json::from_value(json!([{"Name":"inactive","Groups":[{"Name":"other","Symbols":["ETHUSDT"]}]}])).unwrap();
    a.set.active_deck.clear();
    for sym in ["BTCUSDT", "ETHUSDT", "PEPEUSDT"] {
        let feed = a.bar_feed(sym);
        for end in [0, fake_bars(40, 60_000)[20].t] {
            feed.klines(sym, "1m", end, 10).await.unwrap();
        }
        let key = KlineCacheKey { symbol: sym.into(), ..btc("1m") };
        assert_eq!(key.group().dir(&dir.path().join("klines")).exists(), sym != "PEPEUSDT", "{sym}");
    }
    let other = tempfile::tempdir().unwrap();
    let mut b = rt.app(other.path());
    b.set.watch.clear();
    b.bar_feed("BTCUSDT").klines("BTCUSDT", "1m", 0, 10).await.unwrap();
    assert!(!other.path().join("klines").exists());
}

#[test]
fn last_list_removal_persists_at_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Model::test();
    a.icons.dir = Some(dir.path().into());
    a.file = dir.path().join("settings.json");
    a.set.watch = vec!["BTCUSDT".into()];
    a.set.watch_decks = serde_json::from_value(json!([{"Name":"inactive","Groups":[{"Name":"g","Symbols":["BTCUSDT"]}]}])).unwrap();
    a.sync_kline_policy();
    let key = btc("1m");
    let root = dir.path().join("klines");
    let cache = a.klines.clone();
    let bars = late_bars(10, 60_000);
    assert!(cache.store(&key.path(&root), covered(&key, &bars)).is_some());
    rows(&cache);
    a.set.watch.clear();
    a.save();
    assert!(rows(&cache)[0].watched, "inactive deck ignored");
    a.set.watch_decks.clear();
    a.save();
    let deadline = rows(&cache)[0].deadline;
    assert_ne!(deadline, 0, "last-list removal not persisted by save");
    a.save();
    assert_eq!(rows(&cache)[0].deadline, deadline, "save extended deadline");
    // What an imported setup puts in place is heard at the save after it.
    a.set.watch = vec!["BTCUSDT".into()];
    a.save();
    assert_eq!(rows(&cache)[0].deadline, 0);
    a.set.watch.clear();
    a.save();
    assert_ne!(rows(&cache)[0].deadline, 0);
}

#[tokio::test]
async fn deadline_restart_readd_and_boundary() {
    let f = Fixture::new();
    for iv in ["1m", "1h"] {
        for profile in ["default", "other"] {
            f.seed(&KlineCacheKey { interval: iv.into(), profile: profile.into(), ..f.key.clone() }, 10);
        }
    }
    let got = rows(&f.cache);
    assert!(got.len() == 1 && got[0].intervals.len() == 2 && got[0].bytes > 0, "{got:?}");
    f.configure(&[]);
    let deadline = f.now() + DAY;
    assert_eq!(rows(&f.cache)[0].deadline, deadline);
    f.set(f.now() + DAY / 2);
    let restarted = clocked(&f.now);
    restarted.configure(&f.root, members(&[]));
    assert_eq!(rows(&restarted)[0].deadline, deadline, "restart extended deadline");
    restarted.configure(&f.root, members(&["BTCUSDT"]));
    f.set(deadline + 3_600_000);
    restarted.cleanup().unwrap();
    assert!(f.dir().exists());
    restarted.configure(&f.root, members(&[]));
    let deadline = f.now() + DAY;
    f.set(deadline - 1);
    restarted.cleanup().unwrap();
    assert!(f.dir().exists());
    f.set(deadline);
    let feed = cached(offline(), &restarted, &f.root, &f.key);
    assert!(ask(&feed, &f.key, fake_bars(10, 60_000)[9].t, 5).await.is_err(), "expired data was reused");
    restarted.cleanup().unwrap();
    assert!(!f.dir().exists());
}

#[tokio::test]
async fn legacy_grace_and_nonmember_trim() {
    let f = Fixture::new();
    f.seed(&f.key, 20_000);
    let c = clocked(&f.now);
    c.configure(&f.root, members(&[]));
    c.set_limit_mb(1);
    let before = fs::read(f.file()).unwrap();
    let feed = cached(offline(), &c, &f.root, &f.key);
    ask(&feed, &f.key, fake_bars(20_000, 60_000)[19_999].t + 100_000_000_000, 10).await.unwrap();
    assert!(fs::read(f.file()).unwrap() == before, "nonmember read trimmed data");
    let got = rows(&c);
    assert_eq!(got[0].deadline, f.now() + DAY, "legacy cache did not get full grace");
    f.set(f.now() + 3_600_000);
    assert_eq!(rows(&c)[0].deadline, got[0].deadline, "browsing extended grace");
}

#[tokio::test]
async fn removal_and_clear_invalidate_delayed_requests() {
    for action in ["remove", "remove-readd", "clear"] {
        let f = Fixture::new();
        let (entered, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
        let mut network = policy_feed(|_| fake_bars(10, 60_000));
        network.gate = Some((entered.clone(), release.clone()));
        let feed = cached(network, &f.cache, &f.root, &f.key);
        let key = f.key.clone();
        let done = tokio::spawn(async move { ask(&feed, &key, 0, 10).await });
        entered.notified().await;
        if action == "clear" {
            f.cache.clear(&f.key.group()).unwrap();
        } else {
            f.configure(&[]);
            if action == "remove-readd" {
                f.configure(&["BTCUSDT"]);
            }
        }
        release.notify_one();
        done.await.unwrap().unwrap();
        assert!(!f.dir().exists(), "{action}");
    }
}

#[tokio::test]
async fn same_feed_membership_and_clear() {
    let f = Fixture::new();
    f.configure(&[]);
    let offset = Arc::new(AtomicI64::new(0));
    let at = offset.clone();
    let network = policy_feed(move |_| {
        let mut bars = fake_bars(10, 60_000);
        for b in &mut bars {
            b.t += at.load(Ordering::SeqCst);
        }
        bars
    });
    let mut feed = cached(network, &f.cache, &f.root, &f.key);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(!f.file().exists());
    f.configure(&["BTCUSDT"]);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(f.file().exists());
    f.configure(&[]);
    let before = fs::read(f.file()).unwrap();
    offset.store(6_000_000, Ordering::SeqCst);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(fs::read(f.file()).unwrap() == before, "removed feed wrote");
    f.configure(&["BTCUSDT"]);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(fs::read(f.file()).unwrap() != before, "same feed did not resume after readd");
    f.cache.clear(&f.key.group()).unwrap();
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(!f.file().exists());
    feed.ticket = f.cache.ticket(&f.key.group());
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(f.file().exists());
}

#[tokio::test]
async fn same_feed_resumes_after_expiry() {
    let f = Fixture::new();
    let feed = cached(policy_feed(|_| fake_bars(10, 60_000)), &f.cache, &f.root, &f.key);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    f.configure(&[]);
    f.set(f.now() + DAY);
    f.cache.cleanup().unwrap();
    assert!(!f.file().exists());
    f.configure(&["BTCUSDT"]);
    ask(&feed, &f.key, 0, 10).await.unwrap();
    assert!(f.file().exists());
}

#[test]
fn reopen_after_clear_with_shared_chart() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Model::test();
    a.icons.dir = Some(dir.path().into());
    a.file = dir.path().join("settings.json");
    a.open("BTCUSDT", "1h");
    a.set_layout("2h");
    let ids = a.cell_ids();
    for &id in &ids {
        a.on(id, |m| m.open("BTCUSDT", "1h"));
    }
    let share = |a: &Model, i: usize| a.cell(ids[i]).unwrap().share.unwrap();
    let old = share(&a, 0);
    assert_eq!(old, share(&a, 1), "fixture did not share feed");
    a.klines.clear(&btc("1h").group()).unwrap();
    a.on(ids[0], |m| m.open("BTCUSDT", "1h"));
    let fresh = share(&a, 0);
    assert!(fresh != old && a.feeds[&fresh].cache_group != 0, "reopen reused cleared feed");
    assert_eq!(share(&a, 1), old, "clear interrupted another chart");
}

#[test]
fn clear_groups_and_memory() {
    let f = Fixture::new();
    for iv in ["1m", "1h"] {
        for profile in ["default", "other"] {
            f.seed(&KlineCacheKey { interval: iv.into(), profile: profile.into(), ..f.key.clone() }, 10);
        }
    }
    let others = [
        KlineCacheKey { source: "Other".into(), ..f.key.clone() },
        KlineCacheKey { market: "perpetual".into(), ..f.key.clone() },
        KlineCacheKey { symbol: "ETHUSDT".into(), ..f.key.clone() },
    ];
    for k in &others {
        f.seed(k, 10);
    }
    rows(&f.cache);
    assert!(f.cache.read(&f.file(), &f.key).is_some());
    assert!(f.cache.has(&f.key, &f.root));
    f.cache.clear(&f.key.group()).unwrap();
    assert!(!f.dir().exists());
    assert!(!f.cache.has(&f.key, &f.root) && !f.cache.was_cached(&f.key, &f.root) && !f.cache.holds_recent());
    for k in &others {
        assert!(k.path(&f.root).exists());
    }
}

#[test]
fn corrupt_metadata_preserves_data() {
    let f = Fixture::new();
    f.seed(&f.key, 10);
    fs::write(f.root.join("policy.json"), "{").unwrap();
    f.set(f.now() + 100 * 3_600_000);
    let c = clocked(&f.now);
    c.configure(&f.root, members(&[]));
    assert!(c.scan().1.is_some(), "corrupt metadata hidden");
    c.configure(&f.root, members(&["BTCUSDT"]));
    c.configure(&f.root, members(&[]));
    assert!(c.cleanup().is_err(), "corrupt policy accepted");
    assert!(f.file().exists());
    assert_eq!(fs::read(f.root.join("policy.json")).unwrap(), b"{", "overwrote corrupt metadata");
}

#[test]
fn known_corrupt_data_can_be_listed_and_cleared() {
    let f = Fixture::new();
    f.seed(&f.key, 10);
    rows(&f.cache);
    fs::write(f.file(), "bad snapshot").unwrap();
    let got = rows(&f.cache);
    assert!(got.len() == 1 && got[0].bytes == 12, "{got:?}");
    f.cache.clear(&f.key.group()).unwrap();
    assert!(!f.file().exists());
}

#[tokio::test]
async fn startup_and_periodic_cleanup() {
    for startup in [true, false] {
        let f = Fixture::new();
        f.seed(&f.key, 10);
        rows(&f.cache);
        f.configure(&[]);
        if startup {
            f.set(f.now() + DAY);
        }
        let (tick, ticks) = tokio::sync::mpsc::channel(1);
        let cache = f.cache.clone();
        let done = tokio::spawn(async move { cache.maintain(ticks).await });
        if !startup {
            tick.send(()).await.unwrap();
            tick.send(()).await.unwrap(); // the first has been taken
            f.set(f.now() + DAY);
            tick.send(()).await.unwrap();
        }
        drop(tick);
        done.await.unwrap();
        assert!(!f.dir().exists(), "startup {startup}");
    }
}

#[test]
fn transient_metadata_write_retries_deadline() {
    let f = Fixture::new();
    f.seed(&f.key, 10);
    rows(&f.cache);
    let metadata = f.root.join("policy.json");
    fs::remove_file(&metadata).unwrap();
    fs::create_dir(&metadata).unwrap();
    f.configure(&[]);
    assert!(!f.cache.policy.lock().err.is_empty(), "write failure not reported");
    let deadline = f.now() + DAY;
    f.set(f.now() + 3_600_000);
    fs::remove_dir(&metadata).unwrap();
    f.configure(&[]);
    assert_eq!(f.cache.policy.lock().err, "");
    let meta: KlineCacheMetadata = serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
    assert_eq!(meta.entries.unwrap()[0].deadline, deadline, "retry extended deadline");
}

/// A junction on Windows, a symbolic link elsewhere.
fn link_dir(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(out.status.success(), "junction: {out:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn rejects_directory_links() {
    let f = Fixture::new();
    f.seed(&f.key, 10);
    rows(&f.cache);
    f.configure(&[]);
    let outside = tempfile::tempdir().unwrap();
    let sentinel = outside.path().join("keep.txt");
    fs::write(&sentinel, "keep").unwrap();
    let link = f.dir().join("linked");
    link_dir(&link, outside.path());
    assert!(safe_kline_path(&f.root, &link.join("keep.txt")).is_err(), "accepted link");
    assert!(f.cache.clear(&f.key.group()).is_err(), "clear accepted link");
    f.set(f.now() + DAY);
    assert!(f.cache.cleanup().is_err(), "cleanup accepted link");
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep", "external data changed");
    let _ = fs::remove_dir(&link);
}

#[tokio::test]
async fn passthrough_without_cache() {
    let network = policy_feed(|_| Vec::new());
    let calls = network.calls.clone();
    let network: Arc<dyn market::Feed> = Arc::new(network);
    let feed = |root: &str| CachedBarFeed { feed: network.clone(), cache: KlineCache::default(), root: root.into(), identity: Default::default(), ticket: Default::default() };
    for f in [feed(""), feed("unused")] {
        f.klines("BTCUSDT", "1m", 0, 0).await.unwrap();
    }
    feed("").klines("BTCUSDT", "1m", 0, 10).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn allows_linked_ancestor_but_rejects_linked_root() {
    let (parent, target) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let link = parent.path().join("alias");
    link_dir(&link, target.path());
    let root = link.join("klines");
    fs::create_dir(&root).unwrap();
    safe_kline_path(&root, &root.join("file")).expect("linked ancestor");
    assert!(safe_kline_path(&link, &link.join("file")).is_err(), "accepted linked cache root");
    assert!(safe_kline_path(&root, &root.join("..").join("out")).is_err() || cfg!(windows));
    let _ = fs::remove_dir(&link);
}

#[test]
fn clearing_never_leaves_the_cache_folder() {
    let f = Fixture::new();
    let outside = f.root.parent().unwrap().join("keep.txt");
    fs::write(&outside, "keep").unwrap();
    f.seed(&f.key, 10);
    for bad in ["..", "../..", "a\\..\\..", "C:\\", ""] {
        let id = KlineCacheIdentity { source: bad.into(), market: bad.into(), symbol: bad.into() };
        assert!(id.dir(&f.root).starts_with(&f.root) && id.dir(&f.root) != f.root, "{bad:?}");
        f.cache.clear(&id).unwrap();
    }
    assert!(outside.exists() && f.file().exists());
}

#[test]
fn settings_parse_the_cache_limit() {
    for (data, want) in [
        ("{}", 10),
        (r#"{"Symbol":"ETHUSDT","Interval":"4h"}"#, 10),
        (r#"{"KlineCacheMB":0}"#, 10),
        (r#"{"KlineCacheMB":-1}"#, 10),
        (r#"{"KlineCacheMB":1025}"#, 10),
        (r#"{"KlineCacheMB":1.5}"#, 10),
        (r#"{"KlineCacheMB":"32"}"#, 10),
        (r#"{"KlineCacheMB":null}"#, 10),
        (r#"{"KlineCacheMB":1}"#, 1),
        (r#"{"KlineCacheMB":32}"#, 32),
        (r#"{"KlineCacheMB":1024}"#, 1024),
    ] {
        assert_eq!(rb_core::settings::parse_settings(data.as_bytes()).kline_cache_mb, want, "{data}");
    }
}
