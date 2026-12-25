//! The charts' feeds against a stubbed market: what app.go does between a feed
//! and the chart.

use std::{
    any::Any,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_core::{
    CellId, Model,
    cell::{LIVE, RECONNECTING},
    settings::{default_settings, load_settings},
    spawn::Spawner,
};
use rb_market as market;
use rb_market::Bar;
use tokio::sync::broadcast;

const HOUR: i64 = 3_600_000;
const END: i64 = 1_700_000_000_000 / HOUR * HOUR;
/// How many bars the market has before its latest page.
const OLDER: usize = 500;

#[derive(Debug, Clone)]
enum Msg {
    Bar(Bar),
    Break,
}

struct Fake {
    /// Every klines request: symbol, end, limit.
    asked: Mutex<Vec<(String, i64, usize)>>,
    stream: broadcast::Sender<Msg>,
    fail: AtomicBool,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake { asked: Mutex::default(), stream: broadcast::channel(64).0, fail: AtomicBool::new(false) })
    }
    fn asked(&self) -> usize {
        self.asked.lock().len()
    }
}

fn bar(t: i64, c: f64) -> Bar {
    Bar { t, o: c, h: c + 1.0, l: c - 1.0, c, v: 1.0, ..Default::default() }
}

fn page(last: i64, n: usize) -> Vec<Bar> {
    (0..n).map(|i| bar(last - (n - 1 - i) as i64 * HOUR, 100.0)).collect()
}

struct Feed(Arc<Fake>);

#[async_trait]
impl market::Feed for Feed {
    async fn klines(&self, symbol: &str, _: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        self.0.asked.lock().push((symbol.into(), end, limit));
        if self.0.fail.load(Ordering::SeqCst) {
            anyhow::bail!("offline test");
        }
        Ok(if end == 0 { page(END, limit.min(300)) } else { page(end / HOUR * HOUR, limit.min(OLDER)) })
    }
    async fn stream(&self, _: &str, _: &str, f: market::OnBar<'_>) -> anyhow::Result<()> {
        let mut rx = self.0.stream.subscribe();
        while let Ok(Msg::Bar(b)) = rx.recv().await {
            f(b, false, 0);
        }
        anyhow::bail!("broken")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        Ok(Vec::new())
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        std::future::pending().await
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn model(fake: &Arc<Fake>, file: PathBuf) -> Model {
    let spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    let mut m = Model::new(default_settings(), file, rb_net::Stub::offline(), spawner);
    let fake = fake.clone();
    m.feed_override = Some(Arc::new(move |_| Arc::new(Feed(fake.clone())) as Arc<dyn market::Feed>));
    m
}

/// Lets the background run, without running what it posts.
async fn wait(done: impl Fn() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened");
}

/// Runs what is posted until `done`.
async fn until(m: &mut Model, done: impl Fn(&Model) -> bool) {
    for _ in 0..1000 {
        m.drain();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened");
}

fn last(m: &Model) -> Bar {
    *m.active_cell().bars.last().unwrap()
}

async fn opened(fake: &Arc<Fake>) -> Model {
    let mut m = model(fake, PathBuf::new());
    m.open("BTCUSDT", "1h");
    until(&mut m, |m| !m.active_cell().loading).await;
    wait(|| fake.stream.receiver_count() > 0).await;
    m
}

#[tokio::test(start_paused = true)]
async fn first_page() {
    let fake = Fake::new();
    let m = opened(&fake).await;
    let c = m.active_cell();
    assert_eq!((c.bars.len(), c.at_start, c.err.as_str()), (300, false, ""));
    assert_eq!(*fake.asked.lock(), [("BTCUSDT".to_string(), 0, 300)]);
}

#[tokio::test(start_paused = true)]
async fn failed_first_page_says_so_and_is_not_joined() {
    let fake = Fake::new();
    fake.fail.store(true, Ordering::SeqCst);
    let mut m = model(&fake, PathBuf::new());
    m.open("BTCUSDT", "1h");
    until(&mut m, |m| !m.active_cell().loading).await;
    assert_eq!(m.active_cell().err, "offline test");
    assert!(m.feed_keys.is_empty());
}

#[tokio::test(start_paused = true)]
async fn live_bar() {
    let fake = Fake::new();
    let mut m = opened(&fake).await;
    m.quotes.insert("BTCUSDT".into(), market::Ticker { symbol: "BTCUSDT".into(), last: 1.0, ..Default::default() });
    fake.stream.send(Msg::Bar(bar(END, 111.0))).unwrap();
    until(&mut m, |m| last(m).c == 111.0).await;
    assert_eq!((m.active_cell().bars.len(), m.active_cell().stream), (300, LIVE));
    // A chart looking back stays on its bars as a new one comes.
    m.c_mut().unwrap().view.offset = -10.0;
    fake.stream.send(Msg::Bar(bar(END + HOUR, 112.0))).unwrap();
    until(&mut m, |m| m.active_cell().bars.len() == 301).await;
    assert_eq!(m.active_cell().view.offset, -11.0);
}

#[tokio::test(start_paused = true)]
async fn reconnect() {
    let fake = Fake::new();
    let mut m = opened(&fake).await;
    fake.stream.send(Msg::Break).unwrap();
    until(&mut m, |m| m.active_cell().stream == RECONNECTING).await;
    wait(|| fake.asked() == 2 && fake.stream.receiver_count() > 0).await;
    assert_eq!(fake.asked.lock()[1], ("BTCUSDT".to_string(), 0, 1000));
    fake.stream.send(Msg::Bar(bar(END, 120.0))).unwrap();
    until(&mut m, |m| m.active_cell().stream == LIVE && last(m).c == 120.0).await;
    assert_eq!(m.active_cell().bars.len(), 300);
}

fn show_far_back(m: &mut Model) {
    let c = m.c_mut().unwrap();
    (c.built, c.plot_w, c.view.spacing) = (true, 800.0, 2.0);
}

#[tokio::test(start_paused = true)]
async fn older_page() {
    let fake = Fake::new();
    let mut m = opened(&fake).await;
    let first = m.active_cell().bars[0].t;
    show_far_back(&mut m);
    m.load_older();
    assert!(m.active_cell().older);
    m.load_older(); // one at a time
    until(&mut m, |m| !m.active_cell().older).await;
    let c = m.active_cell();
    assert_eq!((c.bars.len(), c.at_start), (300 + OLDER, true));
    assert_eq!(c.bars[OLDER].t, first);
    assert!(c.bars.windows(2).all(|w| w[1].t - w[0].t == HOUR));
    assert_eq!(fake.asked.lock()[1], ("BTCUSDT".to_string(), first - 1, 1000));
}

#[tokio::test(start_paused = true)]
async fn charts_of_one_market_share_a_feed() {
    let fake = Fake::new();
    let mut m = opened(&fake).await;
    m.set_layout("2h");
    let ids: Vec<CellId> = m.cell_ids();
    assert_eq!((fake.asked(), m.feeds.len()), (1, 1));
    let bars = |m: &Model, i: usize| m.cell(ids[i]).unwrap().bars.clone();
    assert!(Arc::ptr_eq(&bars(&m, 0), &bars(&m, 1)));
    fake.stream.send(Msg::Bar(bar(END + HOUR, 130.0))).unwrap();
    until(&mut m, |m| bars(m, 1).len() == 301).await;
    assert!(Arc::ptr_eq(&bars(&m, 0), &bars(&m, 1)));
    // One leaving keeps the feed for the other; the last leaving stops it.
    m.on(ids[1], |m| m.park());
    assert_eq!(m.feeds.len(), 1);
    m.on(ids[0], |m| m.park());
    assert!(m.feeds.is_empty() && m.feed_keys.is_empty());
}

#[tokio::test(start_paused = true)]
async fn late_answers_are_dropped() {
    let fake = Fake::new();
    let mut m = model(&fake, PathBuf::new());
    m.open("BTCUSDT", "1h");
    wait(|| fake.stream.receiver_count() > 0).await; // its page is posted, not run
    m.open("ETHUSDT", "4h");
    m.drain();
    assert!(m.active_cell().loading && m.active_cell().bars.is_empty());

    until(&mut m, |m| !m.active_cell().loading).await;
    show_far_back(&mut m);
    m.load_older();
    let asked = fake.asked();
    wait(|| fake.asked() > asked).await;
    m.open("SOLUSDT", "1h");
    m.drain();
    let c = m.active_cell();
    assert!(c.bars.is_empty() && !c.older && c.loading);
}

#[tokio::test(start_paused = true)]
async fn settings_are_kept() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = model(&fake, file.clone());
    m.open("ETHUSDT", "4h");
    m.set_layout("2h");
    m.set_active(1);
    m.open("SOLUSDT", "1d");
    m.tab_add();
    m.choose("BNBUSDT");
    assert_eq!(m.save_err, "");
    m.shutdown();

    let set = load_settings(&file, None);
    let again = Model::new(set, PathBuf::new(), rb_net::Stub::offline(), Spawner::Drop);
    assert_eq!((again.tabs.len(), again.tab_index(), again.set.layout.as_str(), again.active), (2, 1, "2h", 1));
    let charts = |m: &Model, t: usize| m.tabs[t].cells.iter().map(|c| format!("{} {}", c.symbol, c.interval)).collect::<Vec<_>>();
    assert_eq!(charts(&again, 0), ["ETHUSDT 4h", "SOLUSDT 1d"]);
    assert_eq!(charts(&again, 1), ["ETHUSDT 4h", "BNBUSDT 1d"]);
}

#[test]
fn test_app_as_go() {
    let m = Model::test();
    let c = m.active_cell();
    assert_eq!((c.symbol.as_str(), c.interval.as_str(), c.bars.len(), c.loading, c.stream), ("BTCUSDT", "1h", 600, false, LIVE));
    assert_eq!(m.quotes["BTCUSDT"].last, c.bars[599].c);
}

// startup_cache_test.go, lifecycle_perf_test.go and tabs_test.go's feeds.

use rb_core::{
    intraday_period::INTRADAY_KEY,
    kline_cache::*,
};
use tokio::sync::Semaphore;

const MINUTE: i64 = 60_000;

/// Puts `bars` in `dir`'s cache as the whole of BTCUSDT's `iv`.
fn seed(dir: &std::path::Path, iv: &str, bars: &[Bar]) {
    let key = KlineCacheKey { source: "Binance".into(), market: "spot".into(), symbol: "BTCUSDT".into(), interval: iv.into(), profile: "default".into() };
    let coverage = vec![KlineCoverage { from: bars[0].t, to: bars[bars.len() - 1].t }];
    let data = serde_json::to_vec(&KlineSnapshot { version: KLINE_CACHE_VERSION, key: key.clone(), bars: bars.to_vec(), coverage }).unwrap();
    atomic_kline_write(&key.path(&dir.join("klines")), &data).unwrap();
}

fn minutes(n: usize) -> Vec<Bar> {
    let mut bars = rb_core::model::fake_bars(n, MINUTE);
    for b in &mut bars {
        b.t += 100_000_000_000;
    }
    bars
}

/// A market that answers when let: the newest page, or an older one.
struct Slow {
    bars: Vec<Bar>,
    newest: Semaphore,
    older: Semaphore,
    fail: bool,
    asked: Mutex<Vec<(i64, usize)>>,
}

impl Slow {
    fn new(bars: Vec<Bar>) -> Arc<Slow> {
        Arc::new(Slow { bars, newest: Semaphore::new(0), older: Semaphore::new(0), fail: false, asked: Mutex::default() })
    }
}

struct SlowFeed(Arc<Slow>);

#[async_trait]
impl market::Feed for SlowFeed {
    async fn klines(&self, _: &str, _: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let s = &self.0;
        s.asked.lock().push((end, limit));
        if s.fail {
            anyhow::bail!("offline test");
        }
        let gate = if end == 0 { &s.newest } else { &s.older };
        gate.acquire().await?.forget();
        let bars: Vec<Bar> = s.bars.iter().filter(|b| end == 0 || b.t <= end).copied().collect();
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }
    async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
        std::future::pending().await
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        Ok(Vec::new())
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        std::future::pending().await
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn cached_model(slow: &Arc<Slow>, dir: &std::path::Path) -> Model {
    let spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    let mut m = Model::new(default_settings(), PathBuf::new(), rb_net::Stub::offline(), spawner);
    let slow = slow.clone();
    m.feed_override = Some(Arc::new(move |_| Arc::new(SlowFeed(slow.clone())) as Arc<dyn market::Feed>));
    m.icons.dir = Some(dir.into());
    m
}

#[tokio::test]
async fn startup_cache_before_slow_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let bars = minutes(43_000);
    seed(dir.path(), "1m", &bars);
    let slow = Slow::new(bars.clone()); // never lets the network answer
    let mut m = cached_model(&slow, dir.path());
    m.open("BTCUSDT", "1m");
    until(&mut m, |m| !m.active_cell().loading).await;
    let c = m.active_cell();
    assert!(c.bars.len() == 1000 && c.bars[0] == bars[bars.len() - 1000], "{} bars", c.bars.len());
    assert!(m.feeds.values().all(|f| f.preview));
}

#[tokio::test(start_paused = true)]
async fn startup_cache_with_a_failing_refresh_and_intraday() {
    for iv in ["1m", INTRADAY_KEY] {
        let dir = tempfile::tempdir().unwrap();
        let bars = minutes(1000);
        seed(dir.path(), "1m", &bars);
        let mut slow = Slow::new(bars.clone());
        Arc::get_mut(&mut slow).unwrap().fail = true;
        let mut m = cached_model(&slow, dir.path());
        m.open("BTCUSDT", iv);
        until(&mut m, |m| m.active_cell().stream == RECONNECTING).await;
        let c = m.active_cell();
        assert!(c.bars.len() == 1000 && c.bars[0] == bars[0] && c.err.is_empty(), "{iv}: {} {}", c.bars.len(), c.err);
    }
}

/// The refresh of a preview drops a page asked for behind the cached bars.
#[tokio::test(start_paused = true)]
async fn startup_refresh_discards_pending_old_history() {
    let dir = tempfile::tempdir().unwrap();
    let bars = minutes(3000);
    seed(dir.path(), "1m", &bars[1000..2000]);
    let slow = Slow::new(bars.clone());
    let mut m = cached_model(&slow, dir.path());
    m.open("BTCUSDT", "1m");
    until(&mut m, |m| !m.active_cell().loading).await;
    let c = m.c_mut().unwrap();
    (c.built, c.plot_w, c.view.spacing, c.at_start) = (true, 800.0, rb_core::chart::MIN_SPACING, false);
    c.view.offset = -900.0;
    m.load_older();
    assert!(m.active_cell().older);
    // It waits behind the refresh for the file.
    slow.newest.add_permits(10);
    until(&mut m, |m| m.active_cell().bars.last() == bars.last()).await;
    let shown = m.active_cell().bars.len();
    wait(|| slow.asked.lock().iter().any(|a| a.0 > 0)).await;
    slow.older.add_permits(1);
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        m.drain();
    }
    let c = m.active_cell();
    assert!(c.bars.len() == shown && c.bars[0].t >= bars[2000].t, "stale history accepted: {} from {}", c.bars.len(), c.bars[0].t);
}

#[tokio::test(start_paused = true)]
async fn startup_short_page_after_cache_miss() {
    let dir = tempfile::tempdir().unwrap();
    let slow = Slow::new(minutes(2000));
    slow.newest.add_permits(10);
    let mut m = cached_model(&slow, dir.path());
    m.open("BTCUSDT", "1m");
    until(&mut m, |m| !m.active_cell().loading).await;
    let c = m.active_cell();
    assert_eq!((c.bars.len(), c.at_start), (300, false));
    assert_eq!(*slow.asked.lock(), [(0, 300)]);
}

/// Shows cached bars, waits to be looked at, then gives the live page.
struct Preview {
    cached: Vec<Bar>,
    live: Vec<Bar>,
    looked: Semaphore,
}

struct PreviewFeed(Arc<Preview>);

#[async_trait]
impl market::Feed for PreviewFeed {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        Ok(self.0.live.clone())
    }
    async fn initial_klines(&self, _: &str, _: &str, _: usize, preview: &mut (dyn FnMut(Vec<Bar>) + Send)) -> anyhow::Result<Vec<Bar>> {
        preview(self.0.cached.clone());
        self.0.looked.acquire().await?.forget();
        Ok(self.0.live.clone())
    }
    async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
        std::future::pending().await
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        Ok(Vec::new())
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        std::future::pending().await
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn four_hours(hours: &[Bar]) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    for b in hours {
        let t = b.t - b.t.rem_euclid(4 * HOUR);
        match out.last_mut() {
            Some(l) if l.t == t => (l.h, l.l, l.c, l.v) = (l.h.max(b.h), l.l.min(b.l), b.c, l.v + b.v),
            _ => out.push(Bar { t, ..*b }),
        }
    }
    out
}

/// A replay carried to a bar size previewing cached bars shows none past where
/// it had got to, and cuts the live bars there once they come; so does one
/// that joins another chart's preview.
#[tokio::test(start_paused = true)]
async fn startup_preview_keeps_a_replays_cut() {
    let hours = rb_core::model::fake_bars(1200, HOUR);
    let fours = four_hours(&hours);
    let k = fours.len() - 40;
    let at = fours[k + 1].t;
    let want = *hours.iter().rfind(|b| b.t < at).unwrap();
    for (name, cached, joined) in [("overlapping", 1190, false), ("stale", 850, false), ("overlapping joined", 1190, true), ("stale joined", 850, true)] {
        let preview = Arc::new(Preview { cached: hours[..cached].to_vec(), live: hours[hours.len() - 300..].to_vec(), looked: Semaphore::new(0) });
        let mut m = Model::test();
        m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
        let p = preview.clone();
        m.feed_override = Some(Arc::new(move |_| Arc::new(PreviewFeed(p.clone())) as Arc<dyn market::Feed>));
        m.open("BTCUSDT", "4h");
        // another chart already previewing the hours
        let other = joined.then(|| {
            m.set_layout("2h");
            let other = m.cell_ids()[1];
            m.on(other, |m| m.open("BTCUSDT", "1h"));
            other
        });
        if let Some(other) = other {
            until(&mut m, |m| !m.cell(other).unwrap().bars.is_empty()).await;
        }
        let c = m.c_mut().unwrap();
        (c.bars, c.loading) = (Arc::new(fours.clone()), false);
        m.cut_at(k);
        m.open("BTCUSDT", "1h");
        until(&mut m, |m| m.feeds.values().any(|f| f.preview)).await;
        assert!(m.active_cell().bars.last().is_none_or(|b| b.t < at), "{name}: the preview went past the replay");
        preview.looked.add_permits(10);
        until(&mut m, |m| !m.feeds.values().any(|f| f.preview)).await;
        let c = m.active_cell();
        assert!(c.replay.active && !c.replay.restoring(), "{name}");
        assert_eq!(c.bars.last(), Some(&want), "{name}");
    }
}

/// lifecycle_perf_test.go: the charts of a feed share its page through a
/// backfill and a replay.
#[tokio::test(start_paused = true)]
async fn feed_page_shared_across_replay_and_backfill() {
    let fake = Fake::new();
    let mut m = opened(&fake).await;
    let bars = m.active_cell().bars.clone();
    m.set_layout("4");
    let ids = m.cell_ids();
    assert!(ids.iter().all(|&i| Arc::ptr_eq(&m.cell(i).unwrap().bars, &bars)), "a joining chart copied the page");
    m.on(ids[1], |m| m.older_came(Ok(vec![bar(bars[0].t - HOUR, 1.0)])));
    m.on(ids[2], |m| m.cut_at(25));
    let next = bar(bars[bars.len() - 1].t + HOUR, 2.0);
    let id = m.cell(ids[0]).unwrap().share.unwrap();
    m.receive_bars(id, &[next], false);
    assert!(ids.iter().all(|&i| m.cell(i).unwrap().live().last() == Some(&next)), "the tick did not reach all charts");
}

#[test]
fn quote_context_prunes_stale_markets() {
    let mut m = Model::test();
    let today = m.day_start(m.now());
    let sym = m.active_cell().symbol.clone();
    m.day_opens.insert("old".into(), rb_core::dayopen::DayOpen { day: today - 1, ..Default::default() });
    m.day_opens.insert(sym.clone(), rb_core::dayopen::DayOpen { day: today, price: 100.0, ..Default::default() });
    for i in 0..130 {
        m.ext.insert(i.to_string(), Default::default());
    }
    m.ext.insert(sym.clone(), Default::default());
    m.refresh_quote_context();
    assert!(!m.day_opens.contains_key("old") && m.day_opens[&sym].price == 100.0);
    assert!(m.ext.len() == 1 && m.ext.contains_key(&sym));
}

fn quick_tab(m: &mut Model) {
    m.tab_add();
    let sym = m.active_cell().symbol.clone();
    m.choose(&sym);
}

/// A tab not shown keeps its charts' feeds and the bars they bring.
#[test]
fn tabs_behind_keep_the_feed() {
    let mut m = Model::test();
    m.tab_add();
    m.choose("ETHUSDT");
    let behind = m.active_cell().id;
    let c = m.cell_mut(behind).unwrap();
    (c.bars, c.loading) = (Arc::new(rb_core::model::fake_bars(300, HOUR)), false);
    m.show_tab(0);
    let id = m.cell(behind).unwrap().share.expect("the tab not shown let its chart's feed go");
    let last = *m.cell(behind).unwrap().bars.last().unwrap();
    m.receive_bars(id, &[Bar { t: last.t + HOUR, o: 5.0, h: 6.0, l: 4.0, c: 5.5, v: 9.0, ..Default::default() }], false);
    let c = m.cell(behind).unwrap();
    assert!(c.bars.len() == 301 && c.bars[300].c == 5.5);
    m.show_tab(1);
    let c = m.active_cell();
    assert!(c.id == behind && c.bars.len() == 301 && !c.loading, "coming back reloads the chart");
}

#[test]
fn tabs_follow_their_markets() {
    let mut m = Model::test();
    m.tab_add();
    m.choose("ETHUSDT");
    m.tab_add();
    m.choose("SOLUSDT");
    m.show_tab(0);
    let q = m.quoted_symbols();
    assert!(q.contains(&"ETHUSDT".into()) && q.contains(&"SOLUSDT".into()), "{q:?}");
    m.set.watch.retain(|s| s != "SOLUSDT");
    m.set.watch_decks.clear();
    m.close_tab(2);
    assert!(!m.quoted_symbols().contains(&"SOLUSDT".into()), "the closed tab's market is still followed");
}

#[test]
fn tabs_share_feeds_and_keep_their_own_charts() {
    let mut m = Model::test();
    m.set_layout("2h");
    let first = m.active_cell().id;
    quick_tab(&mut m);
    let second = m.active_cell().id;
    assert!(first != second && m.tabs.len() == 2 && m.set.layout == "2h" && m.cells().len() == 2);
    m.show_tab(0);
    let id = m.cell(second).unwrap().share.expect("the tab not shown has no feed");
    assert!(m.feeds[&id].cells.contains(&second) && m.feeds[&id].cells.contains(&first));
    let n = m.cell(second).unwrap().bars.len();
    let last = m.cell(second).unwrap().bars[n - 1].t;
    m.receive_bars(id, &[bar(last + HOUR, 1.0)], false);
    assert_eq!(m.cell(second).unwrap().bars.len(), n + 1);
    m.show_tab(1);
    m.set_layout("4");
    m.open("ETHUSDT", "4h");
    m.show_tab(0);
    assert!(m.set.layout == "2h" && m.active_cell().symbol == "BTCUSDT" && m.active_cell().id == first);
    m.show_tab(1);
    assert!(m.set.layout == "4" && m.active_cell().symbol == "ETHUSDT" && m.active_cell().id == second);
    m.close_tab(1);
    assert!(m.tabs.len() == 1 && m.active_cell().id == first && m.set.layout == "2h");
}
