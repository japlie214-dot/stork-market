//! pine_history_test.go: a script that indexes past an array more history
//! fills gets older bars, and only as many as it needs.

use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use rb_core::{
    Model,
    cell::Cell,
    custom::read_scripts,
    indicator::Indicator,
    kline_cache::*,
    pine_history::MAX_PINE_HISTORY_PAGES,
    spawn::{Spawner, Work},
};
use rb_market::{self as market, Bar};
use rb_net::{NetError, Response, Stub};
use serde_json::json;
use tempfile::TempDir;

const PAGE: usize = 1000;

const SCRIPT: &str = r#"//@version=5
indicator("Sample history", overlay=true)
windows = input.int(10, "Windows")
var samples = array.new<float>()
samples.push(volume)
if barstate.islast
    sample = samples.get(windows*150-1)
plot(samples.size())
plot(samples.sum())
"#;

const INVALID: &str = r#"//@version=5
indicator("Invalid history", overlay=true)
var values = array.new<float>(1)
value = 0.0
if barstate.islast
    value := values.get(1)
plot(value)
"#;

/// The scripts are the process's: one test at a time.
static SCRIPTS: Mutex<()> = Mutex::new(());

fn history(n: usize) -> Vec<Bar> {
    (0..n).map(|i| Bar { t: 1_700_000_000_000 + i as i64 * 900_000, o: 100.0, h: 102.0, l: 98.0, c: 100.0, v: 100.0, ..Default::default() }).collect()
}

/// Binance's klines of `bars`, and the `endTime` of each request.
#[derive(Clone, Default)]
struct Binance {
    bars: Vec<Bar>,
    asks: Arc<Mutex<Vec<i64>>>,
    fails: bool,
    /// Ignores `endTime`: the page has nothing older.
    no_new: bool,
}

impl Binance {
    fn client(&self) -> market::Binance {
        let this = self.clone();
        market::Binance::new(Stub::http(move |req| {
            let url = url::Url::parse(&req.url).unwrap();
            let q = |k: &str| url.query_pairs().find(|p| p.0 == k).map_or(0, |p| p.1.parse::<i64>().unwrap_or(0));
            let (limit, mut end) = (q("limit") as usize, q("endTime"));
            this.asks.lock().unwrap().push(end);
            if this.fails {
                return Err(NetError::Io("history unavailable".into()));
            }
            if this.no_new {
                end = 0;
            }
            let mut rows: Vec<_> = this
                .bars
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
    fn asks(&self) -> Vec<i64> {
        self.asks.lock().unwrap().clone()
    }
}

struct App {
    m: Model,
    ind: Indicator,
    held: Arc<parking_lot::Mutex<Vec<Work>>>,
    started: usize,
    _dir: TempDir,
    _lock: MutexGuard<'static, ()>,
}

/// A 15m chart of the last 1000 of 4000 bars showing `src`; work is held.
fn app(src: &str) -> App {
    let lock = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.custom.dir = Some(dir.path().into());
    let c = m.c_mut().unwrap();
    c.interval = "15m".into();
    c.bars = Arc::new(history(4000)[3000..].to_vec());
    c.at_start = false;
    std::fs::write(dir.path().join("history.pine"), src).unwrap();
    let (read, _) = read_scripts(dir.path(), &Default::default());
    m.take_scripts(read, false);
    let ind = m.c().unwrap().indicators.iter().find(|i| i.kind == "pine:history").cloned().expect("history script was not added");
    let held = Arc::new(parking_lot::Mutex::new(Vec::new()));
    m.spawner = Spawner::Hold(held.clone());
    App { m, ind, held, started: 0, _dir: dir, _lock: lock }
}

impl App {
    /// A frame: the script's values, brought up to date.
    fn frame(&mut self) {
        self.m.update_series(&self.ind.clone());
    }
    /// Work started so far.
    fn jobs(&self) -> usize {
        self.started + self.held.lock().len()
    }
    /// Runs the oldest held work; what it posts waits for `drain`.
    async fn run(&mut self) {
        let job = self.held.lock().remove(0);
        self.started += 1;
        job.await;
    }
    fn c(&self) -> &Cell {
        self.m.c().unwrap()
    }
    fn error(&self) -> Option<rb_pine::RunError> {
        let s = &self.c().series[&self.ind.id];
        s.vm.as_ref().expect("no Pine machine").err.clone()
    }
    #[track_caller]
    fn require_error(&self) -> rb_pine::RunError {
        let e = self.error().expect("want the array error");
        assert!(e.array_index_out_of_bounds && e.to_string().contains("超出范围"), "want original array error, got {e}");
        e
    }
}

#[tokio::test]
async fn stops_network_recovery() {
    for mode in ["failure", "short", "empty", "no new"] {
        let mut a = app(INVALID);
        a.m.c_mut().unwrap().at_start = true;
        let bars = history(4000);
        let mut rt = Binance::default();
        match mode {
            "failure" => rt.fails = true,
            "short" => rt.bars = bars[2500..3000].to_vec(),
            "no new" => (rt.bars, rt.no_new) = (bars[3000..].to_vec(), true),
            _ => {}
        }
        a.m.bin = rt.client();
        a.frame();
        let original = a.require_error();
        let oldest = a.c().bars[0].t;
        a.run().await;
        a.m.drain();
        for _ in 0..4 {
            a.frame();
            a.require_error();
        }
        let want = if mode == "short" { 1500 } else { 1000 };
        let c = a.c();
        assert_eq!((c.bars.len(), a.jobs(), c.older, c.pine_history_stopped, c.pine_history_pages), (want, 1, false, true, 1), "{mode}");
        assert_eq!(rt.asks(), [oldest - 1], "{mode}");
        if mode != "short" {
            let now = a.require_error();
            assert!(now.bar == original.bar && now.to_string() == original.to_string(), "{mode}: replaced the original runtime error");
        }
        a.m.c_mut().unwrap().bars = Arc::new(bars[2900..].to_vec());
        a.frame();
        a.require_error();
        assert_eq!(a.jobs(), 1, "{mode}: a new oldest restarted a terminated recovery");
    }
}

#[tokio::test]
async fn fetches_only_until_script_recovers() {
    let mut a = app(SCRIPT);
    a.ind.params[0] = 17.0;
    let bars = history(4000);
    let rt = Binance { bars: bars[..3000].to_vec(), ..Default::default() };
    a.m.bin = rt.client();
    let owner = a.c().id;
    let (view, scale) = {
        let c = a.m.c_mut().unwrap();
        c.at_start = true;
        c.view.offset = -20.0;
        c.scale.manual = true;
        (c.scale.lo, c.scale.hi) = (80.0, 120.0);
        (c.view, c.scale)
    };
    // another chart on the same feed
    let shared = rb_core::cell::new_page(a.c().bars.clone());
    let mut peer = Cell::new(Default::default(), &a.m.set.chart);
    (peer.symbol, peer.interval, peer.bars) = (a.c().symbol.clone(), a.c().interval.clone(), a.c().bars.clone());
    (peer.share, peer.feed_page) = (Some(9999), Some(shared.clone()));
    let c = a.m.c_mut().unwrap();
    (c.share, c.feed_page) = (Some(9999), Some(shared.clone()));
    a.m.cells_mut().push(peer);
    a.frame();
    a.require_error();
    for page in 0..2 {
        assert_eq!(a.jobs(), page + 1, "page {page}");
        a.run().await;
        assert_eq!(a.c().bars.len(), (page + 1) * PAGE, "background mutated chart");
        if page == 1 {
            let c = a.m.c_mut().unwrap();
            let mut tail = c.bars.to_vec();
            let last = tail.last_mut().unwrap();
            (last.c, last.v) = (100.5, 555.0);
            c.bars = Arc::new(tail);
            a.m.set_active(1);
        }
        a.m.drain();
        a.m.on(owner, |m| m.update_series(&a.ind.clone()));
        if page == 0 {
            a.m.on(owner, |m| assert!(m.c().unwrap().series[&a.ind.id].vm.as_ref().unwrap().err.is_some()));
        }
    }
    let c = a.m.cell(owner).unwrap();
    let (s, last) = (&c.series[&a.ind.id], c.bars.len() as i64 - 1);
    assert!(s.vm.as_ref().unwrap().err.is_none() && c.bars.len() == 3000, "bars={}", c.bars.len());
    assert_eq!((s.at(0, last), s.at(1, last)), (3000.0, 300455.0));
    assert!(c.view == view && c.scale == scale && c.bars[last as usize].c == 100.5, "recovery changed viewport or live tail");
    assert_eq!(a.ind.params[0], 17.0);
    let page = c.feed_page.as_ref().unwrap();
    assert!(!Arc::ptr_eq(page, &shared) && page.lock().bars == c.bars, "owner retained shared page");
    let peer = &a.m.cells()[1];
    assert!(peer.bars.len() == PAGE && Arc::ptr_eq(peer.feed_page.as_ref().unwrap(), &shared), "recovery changed peer");
    assert_eq!((a.jobs(), rt.asks().len()), (2, 2), "fetched unnecessary page");
    assert!(a.m.cur == a.m.cells()[1].id);
}

#[tokio::test]
async fn uses_covered_local_cache_before_network() {
    let mut a = app(SCRIPT);
    let tmp = tempfile::tempdir().unwrap();
    let bars = history(4000);
    a.m.c_mut().unwrap().at_start = true;
    a.m.icons.dir = Some(tmp.path().into());
    let rt = Binance { bars: bars.clone(), ..Default::default() };
    a.m.bin = rt.client();
    let feed = a.m.bar_feed("BTCUSDT");
    let feed = feed.as_any().downcast_ref::<CachedBarFeed>().expect("bar feed does not expose the local cache");
    let key = KlineCacheKey { symbol: "BTCUSDT".into(), interval: "15m".into(), ..feed.identity.clone() };
    let cached = bars[2000..3001].to_vec();
    let coverage = vec![KlineCoverage { from: cached[0].t, to: cached[cached.len() - 1].t }];
    let snapshot = KlineSnapshot { version: KLINE_CACHE_VERSION, key: key.clone(), bars: cached, coverage, ..Default::default() };
    write(&key.path(&tmp.path().join("klines")), &snapshot);
    a.frame();
    a.require_error();
    assert_eq!(a.jobs(), 1);
    a.run().await;
    a.m.drain();
    for _ in 0..4 {
        a.frame();
    }
    assert!(a.c().bars.len() == 2000 && a.error().is_none() && rt.asks().is_empty(), "bars={} asks={:?}", a.c().bars.len(), rt.asks());
}

fn write(file: &Path, s: &KlineSnapshot) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    atomic_kline_write(file, &serde_json::to_vec(s).unwrap()).unwrap();
}

#[tokio::test]
async fn network_budget() {
    let mut a = app(INVALID);
    let pages = MAX_PINE_HISTORY_PAGES as usize;
    let bars = history((pages + 2) * PAGE);
    a.m.c_mut().unwrap().bars = Arc::new(bars[bars.len() - PAGE..].to_vec());
    let rt = Binance { bars: bars[..bars.len() - PAGE].to_vec(), ..Default::default() };
    a.m.bin = rt.client();
    a.frame();
    a.require_error();
    for page in 0..pages {
        assert_eq!(a.jobs(), page + 1, "page {page}");
        a.run().await;
        a.m.drain();
        a.frame();
        a.require_error();
    }
    assert_eq!((a.jobs(), rt.asks().len()), (pages + 1, pages), "cache lookup after the budget");
    a.run().await;
    a.m.drain();
    a.frame();
    let c = a.c();
    assert!(rt.asks().len() == pages && !c.older && c.pine_history_stopped && c.pine_history_pages == MAX_PINE_HISTORY_PAGES, "exhausted budget fetched more history");
}

#[tokio::test]
async fn skips_replay_strategy_and_other_errors() {
    for mode in ["replay", "strategy", "other error", "first bar", "renko", "v5 negative index"] {
        let src = match mode {
            "strategy" => SCRIPT.replace("indicator(", "strategy("),
            "other error" => "//@version=6\nindicator(\"Other error\")\nruntime.error(\"array out of bounds\")\nplot(close)".into(),
            "first bar" => INVALID.replace("barstate.islast", "barstate.isfirst"),
            "v5 negative index" => INVALID.replace("values.get(1)", "values.get(-1)"),
            _ => SCRIPT.into(),
        };
        let mut a = app(&src);
        if mode == "renko" {
            a.m.set.chart.kind = "renko".into();
        }
        if mode == "replay" {
            let c = a.m.c_mut().unwrap();
            (c.replay.active, c.replay.full) = (true, c.bars.clone());
        }
        a.frame();
        assert!(a.error().is_some() && a.jobs() == 0 && !a.c().older, "{mode}: excluded script requested history");
    }
}

#[tokio::test]
async fn ignores_stale_page() {
    for mode in ["generation", "oldest", "replay", "renko", "empty"] {
        let mut a = app(SCRIPT);
        let rt = Binance { bars: history(3000), ..Default::default() };
        a.m.bin = rt.client();
        a.frame();
        a.require_error();
        a.run().await;
        let renko = mode == "renko";
        let c = a.m.c_mut().unwrap();
        match mode {
            "generation" => c.r#gen += 1,
            "oldest" => c.bars = Arc::new(history(4000)[2900..].to_vec()),
            "replay" => (c.replay.active, c.replay.full) = (true, c.bars.clone()),
            "empty" => c.bars = Arc::default(),
            _ => {}
        }
        if renko {
            a.m.set.chart.kind = "renko".into();
        }
        let (before, view) = (a.c().bars.clone(), a.c().view);
        a.m.drain();
        assert!(a.c().bars == before && a.c().view == view, "{mode}: stale page changed chart");
    }
}

/// A page overlapping the first bar is still a full one: scrolling left goes
/// on loading older bars after it.
#[tokio::test]
async fn overlapping_page_keeps_older_loading() {
    let mut a = app(INVALID);
    let bars = history(4000);
    let rt = Binance { bars: bars[2010..3010].to_vec(), no_new: true, ..Default::default() };
    a.m.bin = rt.client();
    a.frame();
    a.require_error();
    a.run().await;
    a.m.drain();
    a.frame();
    let c = a.c();
    assert!(c.bars.len() == 1990 && c.bars[0].t == bars[2010].t && !c.at_start, "bars={} at_start={}", c.bars.len(), c.at_start);
}
