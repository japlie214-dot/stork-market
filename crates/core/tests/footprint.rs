//! footprint_test.go and footprint_cache_test.go, without the screen: what is
//! drawn is checked in the app's flow.rs.

use std::{
    any::Any,
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_core::{
    Model,
    footprint::*,
    footprint_cache::*,
    spawn::Spawner,
};
use rb_market::{self as market, Bar, Feed, OnBar, OnTicker, OnTrade, Trade, TradeFeed};

const IV: i64 = 60_000;

fn trade(t: i64, price: f64, qty: f64, buy: bool) -> Trade {
    Trade { t, price, qty, buy, ..Default::default() }
}

fn bars(ts: &[i64]) -> Vec<Bar> {
    ts.iter().map(|&t| Bar { t, ..Default::default() }).collect()
}

fn row(b: &mut FpBar, key: i64) -> FpRow {
    b.seal();
    b.cell_at(key).map(|i| b.cells[i].row).unwrap_or_default()
}

fn r(bid: f64, ask: f64) -> FpRow {
    FpRow { bid, ask }
}

#[test]
fn footprint_aggregates() {
    let bars = bars(&[0, IV, 2 * IV]);
    let mut fp = Footprint::new(0, 10.0);
    fp.add(
        &[
            trade(IV + 5, 100.0, 1.0, true),
            trade(IV + 6, 109.99, 2.0, false),   // the same row as 100
            trade(IV + 7, 100.0, 0.5, true),
            trade(2 * IV - 1, 110.0, 3.0, false), // the bar's last ms, the row above
            trade(2 * IV, 110.0, 4.0, true),      // the next bar's first
            trade(5 * IV + 1, 120.0, 1.0, true),  // past the bars loaded
            trade(-IV - 1, 90.0, 1.0, true),      // before them
        ],
        &bars,
        IV,
    );
    let b = fp.bars.get_mut(&IV).unwrap();
    assert_eq!((row(b, 10), row(b, 11), b.buy, b.sell), (r(2.0, 1.5), r(3.0, 0.0), 1.5, 5.0));
    assert_eq!(row(fp.bars.get_mut(&(2 * IV)).unwrap(), 11), r(0.0, 4.0));
    assert!(fp.bars.contains_key(&(5 * IV)) && fp.bars.contains_key(&(-2 * IV)) && fp.bars.len() == 4);
}

/// A bar shows only once every trade from its open on is in.
#[test]
fn footprint_complete() {
    let mut fp = Footprint::new(0, 1.0);
    assert!(!fp.complete(IV, IV), "complete before any trade");
    fp.cover(IV + 30); // the stream's first trade, half a bar in
    assert!(!fp.complete(IV, IV) && fp.complete(2 * IV, IV));
    fp.cover(IV); // a trade at the open itself: another may precede it in the same ms
    assert!(!fp.complete(IV, IV), "complete with the open's ms reached");
    fp.cover(IV - 1);
    assert!(fp.complete(IV, IV), "incomplete with the bar before reached");
    fp.open_hole(3 * IV + 10); // the stream dropped
    fp.open_hole(4 * IV + 10); // and again, before the first gap filled
    assert!(fp.complete(2 * IV, IV) && !fp.complete(3 * IV, IV) && !fp.complete(5 * IV, IV), "a hole's bars");
    fp.close_hole();
    assert!(!fp.complete(3 * IV, IV), "complete with one hole still open");
    fp.close_hole();
    assert!(fp.complete(3 * IV, IV) && fp.complete(5 * IV, IV), "incomplete with the holes filled");
}

fn bar_of(rows: &[(i64, f64, f64)]) -> FpBar {
    FpBar { rows: Some(rows.iter().map(|&(k, bid, ask)| (k, r(bid, ask))).collect::<HashMap<_, _>>()), ..Default::default() }
}

#[test]
fn footprint_levels() {
    let mut b = bar_of(&[
        (100, 1.0, 2.0),
        (101, 2.0, 9.0), // bought 9 against 1 sold a row below: buy imbalance
        (102, 6.0, 1.0), // sold 6, against 1 bought a row above
        (103, 0.0, 1.0),
        (105, 1.0, 0.0),
    ]);
    let (lv, poc) = b.levels(1);
    assert!(lv.len() == 5 && lv[poc].key == 101, "levels {lv:?}, poc {poc}");
    let hot: HashMap<i64, (bool, bool)> = lv.iter().map(|l| (l.key, (l.buy_hot, l.sell_hot))).collect();
    assert_eq!(hot[&101], (true, false));
    assert_eq!(hot[&102], (false, true));
    for k in [100, 103, 105] {
        assert_eq!(hot[&k], (false, false));
    }
    // Two rows a level: 100-101, 102-103, 104-105.
    let (lv, poc) = b.levels(2);
    assert!(lv.len() == 3 && lv[0].row == r(3.0, 11.0) && lv[1].row == r(6.0, 2.0) && lv[2].key == 52 && poc == 0, "merged {lv:?}, poc {poc}");
}

#[test]
fn row_steps() {
    for (tick, price, want) in [(0.01, 90000.0, 10.0), (0.01, 3000.0, 0.5), (0.00001, 0.4, 0.00005), (0.0, 90000.0, 10.0)] {
        let got = row_step(tick, price);
        assert!((got - want as f64).abs() <= want * 1e-9, "row_step({tick}, {price}) = {got}, want {want}");
    }
}

/// A market's trades, ids 1 on, every trade feed method serving them: the
/// stream sends the newest, then waits.
#[derive(Default)]
struct Tape {
    trades: Vec<Trade>,
    asked: AtomicUsize,
    /// Days with no archive; `None`: no day has one.
    archives: Option<Vec<i64>>,
    days: Mutex<Vec<i64>>,
    /// Sends trade 1000 and drops; the next connection sends 2500 and 2501.
    dropping: bool,
    conns: AtomicUsize,
    /// Answers each page after a while, counting how many are asked at once.
    slow: bool,
    at: AtomicI32,
    most: AtomicI32,
}

impl Tape {
    fn page(&self, lo: i64, hi: i64) -> Vec<Trade> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.trades.iter().filter(|t| t.id >= lo && t.id < hi).copied().collect()
    }
    fn pages(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl TradeFeed for Tape {
    async fn trades_before(&self, _: &str, before: i64) -> anyhow::Result<Vec<Trade>> {
        if self.slow {
            let n = self.at.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(n, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(30)).await;
            self.at.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(self.page(before - 1000, before))
    }
    async fn trades_from(&self, _: &str, from: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(self.page(from, from + 1000))
    }
    async fn day_trades(&self, _: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        let Some(missing) = &self.archives else { return Err(market::archive::NoArchive.into()) };
        self.days.lock().push(day);
        if missing.contains(&day) {
            return Err(market::archive::NoArchive.into());
        }
        for t in self.trades.iter().filter(|t| t.t >= day && t.t < day + DAY_MS) {
            f(*t);
        }
        Ok(())
    }
    async fn stream_trades(&self, _: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        if self.dropping {
            if self.conns.fetch_add(1, Ordering::SeqCst) == 0 {
                f(self.trades[999]);
                anyhow::bail!("deadline");
            }
            f(self.trades[2499]);
            f(self.trades[2500]);
        } else {
            f(*self.trades.last().unwrap());
        }
        std::future::pending().await
    }
}

/// The tape as a chart's feed.
struct TapeFeed(Arc<Tape>);

#[async_trait]
impl TradeFeed for TapeFeed {
    async fn trades_before(&self, s: &str, before: i64) -> anyhow::Result<Vec<Trade>> {
        self.0.trades_before(s, before).await
    }
    async fn trades_from(&self, s: &str, from: i64) -> anyhow::Result<Vec<Trade>> {
        self.0.trades_from(s, from).await
    }
    async fn day_trades(&self, s: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        self.0.day_trades(s, day, f).await
    }
    async fn stream_trades(&self, s: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        self.0.stream_trades(s, f).await
    }
}

#[async_trait]
impl Feed for TapeFeed {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        anyhow::bail!("offline")
    }
    async fn stream(&self, _: &str, _: &str, _: OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        Some(self)
    }
}

/// 200 trades in each of the last `n` bars, spread over each bar's range, every
/// third bought.
fn tape_for(bars: &[Bar], n: usize, per: i64, gap: i64) -> Vec<Trade> {
    let mut out = Vec::new();
    let mut id = 1;
    for b in &bars[bars.len() - n..] {
        for j in 0..per {
            out.push(Trade {
                id,
                t: b.t + j * gap,
                price: b.l + (b.h - b.l) * ((j * 37 % per) as f64) / per as f64,
                qty: 0.1 + (j % 7) as f64 * 0.3,
                buy: j % 3 == 0,
            });
            id += 1;
        }
    }
    out
}

fn deliver_into(fp: Arc<Mutex<Footprint>>, bars: Vec<Bar>, iv: i64) -> Deliver {
    Arc::new(move |trades, then| {
        let mut fp = fp.lock();
        fp.add(&trades, &bars, iv);
        if let Some(then) = then {
            then(&mut fp);
        }
    })
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// A dropped stream's missed trades are asked for up to the next connection's
/// first, and its hole closes once they are in.
#[tokio::test]
async fn stream_trades_fills_drops() {
    let trades = (1..=3000).map(|id| Trade { id, t: id, price: 100.0, qty: 1.0, buy: false }).collect();
    let tape = Arc::new(Tape { trades, dropping: true, ..Default::default() });
    let fp = Arc::new(Mutex::new(Footprint::new(0, 1.0)));
    let (tx, rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(stream_trades(tape, "BTCUSDT".into(), &SPOT_TRADE_PACE, tx, deliver_into(fp.clone(), bars(&[0]), IV)));
    assert_eq!(rx.await.unwrap().id, 1000);
    until("1000, 1001-2499, 2500, 2501 sold, no holes", || {
        let fp = fp.lock();
        fp.bars.get(&0).is_some_and(|b| b.sell == 1502.0) && fp.holes == 0
    })
    .await;
    task.abort();
}

/// Binance answering 429 holds every chart's trade requests for as long as it
/// asks, not the second a failed request waits.
#[tokio::test]
async fn throttle_holds_pace() {
    let http = rb_net::Stub::http(|_| {
        let mut res = rb_net::Response::status(429, r#"{"code":-1003}"#);
        res.headers.push(("Retry-After".into(), "120".into()));
        Ok(res)
    });
    let bin = market::Binance::new(http);
    let err = bin.trades_before("BTCUSDT", 5000).await.unwrap_err();
    let pace = Pacer::new(1);
    let mut retry = Duration::from_secs(1);
    let _ = tokio::time::timeout(Duration::ZERO, backoff(&err, &mut retry, &pace)).await;
    assert!(pace.held() >= Duration::from_secs(119), "held {:?}", pace.held());
}

const FILL_DAY: i64 = 20_000 * DAY_MS; // a UTC day's start: the stream's first trade is 6h into it
const H: i64 = 3_600_000;

/// A trade every 30s from two days before FILL_DAY to 6h into it.
fn tape_of_days() -> Vec<Trade> {
    let mut out = Vec::new();
    let (mut i, mut at) = (0_i64, FILL_DAY - 2 * DAY_MS);
    while at < FILL_DAY + 6 * H {
        out.push(Trade { id: i + 1, t: at, price: 100.0 + (i % 17) as f64, qty: 0.5 + (i % 5) as f64, buy: i % 3 == 0 });
        i += 1;
        at += 30_000;
    }
    out
}

/// Runs the stream and the backfill on `tape` until every trade of the hourly
/// bars from `need` on is in, and returns the footprint they made.
async fn fill_from(tape: Arc<Tape>, need: i64) -> Footprint {
    let fp = Arc::new(Mutex::new(Footprint::new(0, 1.0)));
    let stopped = Arc::new(AtomicBool::new(false));
    let inner = deliver_into(fp.clone(), bars(&[FILL_DAY - 3 * DAY_MS]), H);
    let flag = stopped.clone();
    let deliver: Deliver = Arc::new(move |t, then| {
        if !flag.load(Ordering::SeqCst) {
            inner(t, then)
        }
    });
    let (needle, wake) = {
        let fp = fp.lock();
        fp.need.store(need, Ordering::SeqCst);
        (fp.need.clone(), fp.wake.clone())
    };
    static PACE: Pacer = Pacer::new(0);
    let fill = FpFill {
        tf: tape.clone(),
        sym: "BTCUSDT".into(),
        pace: &PACE,
        step: 1.0,
        iv_ms: H,
        day_iv: true,
        cache: String::new(),
        need: needle,
        wake,
        deliver: deliver.clone(),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let stream = tokio::spawn(stream_trades(tape, "BTCUSDT".into(), &PACE, tx, deliver));
    let filling = tokio::spawn(fill.run(rx));
    until("the bars to fill in", || fp.lock().complete(need, H)).await;
    tokio::time::sleep(Duration::from_millis(FP_FLUSH_EVERY_MS + 50)).await; // the stream's batch
    stopped.store(true, Ordering::SeqCst);
    stream.abort();
    filling.abort();
    let mut fp = fp.lock();
    let mut out = Footprint::new(0, 1.0);
    (out.since, out.bars) = (fp.since, std::mem::take(&mut fp.bars));
    out
}

/// `fp`'s bars from `need` on are those of every trade.
fn same_bars(fp: &mut Footprint, trades: &[Trade], need: i64) {
    let mut want = Footprint::new(0, 1.0);
    want.add(trades, &bars(&[FILL_DAY - 3 * DAY_MS]), H);
    for (&open, w) in want.bars.iter_mut() {
        if open < need {
            continue;
        }
        w.seal();
        let g = fp.bars.get_mut(&open).unwrap_or_else(|| panic!("no bar {open}"));
        g.seal();
        assert!(g.cells.len() == w.cells.len() && (g.buy - w.buy).abs() <= 1e-6 && (g.sell - w.sell).abs() <= 1e-6, "bar {open}: {g:?}, want {w:?}");
        for (got, r) in g.cells.iter().zip(&w.cells) {
            assert!(got.key == r.key && (got.row.bid - r.row.bid).abs() <= 1e-6 && (got.row.ask - r.row.ask).abs() <= 1e-6, "bar {open}: {got:?}, want {r:?}");
        }
    }
}

/// The days before the stream's come from their archives, the newest first:
/// only the stream's own day is paged, and every trade counts once.
#[tokio::test]
async fn footprint_archives_past_days() {
    let tape = Arc::new(Tape { trades: tape_of_days(), archives: Some(Vec::new()), ..Default::default() });
    let need = FILL_DAY - 2 * DAY_MS + 3 * H;
    let mut fp = fill_from(tape.clone(), need).await;
    same_bars(&mut fp, &tape.trades, need);
    // its 720 trades' page, and those asked for ahead with it
    assert!(tape.pages() <= FP_PAGES_AHEAD as usize, "{} pages", tape.pages());
    let days = tape.days.lock();
    assert!(days.len() == 2 && days.contains(&(FILL_DAY - DAY_MS)), "archives asked for {days:?}");
}

/// A day not archived yet is paged back instead, and the archived day before it
/// follows on.
#[tokio::test]
async fn footprint_unarchived_day_is_paged() {
    let tape = Arc::new(Tape { trades: tape_of_days(), archives: Some(vec![FILL_DAY - DAY_MS]), ..Default::default() });
    let need = FILL_DAY - 2 * DAY_MS + 3 * H;
    let mut fp = fill_from(tape.clone(), need).await;
    same_bars(&mut fp, &tape.trades, need);
    assert!(tape.pages() >= 3, "{} pages: the unarchived day not paged", tape.pages()); // the day's 2880 trades
}

/// An archived day counts as in only once the trades in reach it.
#[test]
fn footprint_islands_wait_for_the_gap() {
    let bars = bars(&[FILL_DAY - 3 * DAY_MS]);
    let day = |from: i64| {
        let mut f = Footprint::new(0, 1.0);
        f.count(trade(from + H, 100.0, 1.0, true), from + H);
        f.bars
    };
    let island = |from, to| FpIsland { from, to, ..Default::default() };
    let mut fp = Footprint::new(0, 1.0);
    fp.cover(FILL_DAY + 5 * H); // the stream's day paged back to 05:00
    fp.add(&[trade(FILL_DAY - DAY_MS + H, 100.0, 7.0, false)], &bars, H);
    fp.merge(island(FILL_DAY - 2 * DAY_MS, FILL_DAY - DAY_MS), day(FILL_DAY - 2 * DAY_MS));
    assert!(!fp.complete(FILL_DAY - 2 * DAY_MS + H, H) && !fp.complete(FILL_DAY - DAY_MS + H, H) && !fp.complete(FILL_DAY + H, H), "bars past the gap complete");
    fp.merge(island(FILL_DAY - DAY_MS, FILL_DAY), day(FILL_DAY - DAY_MS));
    assert!(!fp.complete(FILL_DAY + H, H) && !fp.complete(FILL_DAY - DAY_MS + H, H), "the day before the stream's complete before the pages reach it");
    let b = &fp.bars[&(FILL_DAY - DAY_MS + H)];
    assert!(b.sell == 0.0 && b.buy == 1.0, "the archived bar kept the paged trade: {b:?}");
    // The pages reach past midnight; their trades from before it are the
    // archive's already.
    fp.add(&[trade(FILL_DAY - 1, 100.0, 3.0, false), trade(FILL_DAY + 1, 100.0, 2.0, false)], &bars, H);
    fp.cover(FILL_DAY - 1);
    assert!(fp.since == FILL_DAY - 2 * DAY_MS - 1 && fp.complete(FILL_DAY - 2 * DAY_MS, H), "since {}: not carried over both days", fp.since);
    assert!(!fp.bars.contains_key(&(FILL_DAY - H)) && fp.bars[&FILL_DAY].sell == 2.0, "a paged trade counted twice, or the stream's day's lost");
}

/// The pages are asked for several at once, so a slow answer does not hold up
/// those after it; they are counted in order all the same.
#[tokio::test]
async fn footprint_pages_ahead() {
    let slow = Arc::new(Tape { trades: tape_of_days(), slow: true, ..Default::default() });
    let mut fp = fill_from(slow.clone(), FILL_DAY - 2 * DAY_MS).await; // every day paged: no archives
    same_bars(&mut fp, &slow.trades, FILL_DAY - 2 * DAY_MS);
    let most = slow.most.load(Ordering::SeqCst);
    assert!(most >= 2, "at most {most} page asked for at once");
}

#[test]
fn footprint_retains_requested_history() {
    let mut fp = Footprint::new(0, 1.0);
    for day in 1..=20 {
        let at = day * DAY_MS;
        fp.count(Trade { t: at, id: day, price: 100.0, qty: 1.0, buy: false }, at);
        fp.newest = at;
    }
    fp.cover(i64::MIN);
    fp.trim(5 * DAY_MS);
    assert!(fp.bars.len() == 16 && fp.complete(5 * DAY_MS, DAY_MS) && !fp.complete(4 * DAY_MS, DAY_MS), "lost the requested older day or reported an evicted one complete");
    fp.trim(20 * DAY_MS);
    let floor = (20 - FP_CACHE_DAYS) * DAY_MS;
    assert_eq!(fp.bars.len() as i64, FP_CACHE_DAYS + 1);
    fp.cover(i64::MIN);
    assert!(!fp.complete(floor - DAY_MS, DAY_MS), "late backfill marked evicted history complete");
    let anchor = fp.resume_before(floor - DAY_MS).unwrap();
    assert_eq!((anchor.t, anchor.id), (floor, floor / DAY_MS));
}

fn one_bar() -> Footprint {
    let mut fp = Footprint::new(0, 1.0);
    (fp.iv_ms, fp.since, fp.newest) = (1000, -1, 2000);
    fp.bars.insert(1000, bar_of(&[(100, 0.0, 1.0)]));
    fp
}

#[test]
fn footprint_save_without_cache_path() {
    let mut m = Model::test();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut fp = one_bar();
    m.save_footprint(&mut fp);
    m.spawner = Spawner::Hold(held.clone());
    m.save_footprint(&mut fp);
    assert!(held.lock().is_empty() && fp.saved == [0, 0], "queued a write with an empty cache path");
}

#[tokio::test]
async fn footprint_queued_saves() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    let held = Arc::new(Mutex::new(Vec::new()));
    m.spawner = Spawner::Hold(held.clone());
    let mut fp = one_bar();
    fp.cache = dir.path().join("cache.json").to_string_lossy().into_owned();
    m.save_footprint(&mut fp);
    fp.newest = 3000;
    fp.bars.get_mut(&1000).unwrap().cells[0].row.ask = 2.0;
    m.save_footprint(&mut fp);
    let mut jobs = std::mem::take(&mut *held.lock());
    assert_eq!(jobs.len(), 1, "writers for one file");
    assert!(!std::path::Path::new(&fp.cache).exists(), "file before worker");
    let pending = |fp: &Footprint| read_footprint_cache(&fp.cache, 1000, 1.0).map(|(i, b)| (i.to, b[&1000].buy));
    assert_eq!(pending(&fp), Some((3000, 2.0)), "reopened chart missed pending snapshot");
    jobs.pop().unwrap().await;
    for i in 0..100 {
        fp.bars.get_mut(&1000).unwrap().cells[0].row.ask = i as f64;
    }
    assert_eq!(pending(&fp), Some((3000, 2.0)), "last snapshot did not reach disk");
    assert!(std::path::Path::new(&fp.cache).exists());
}

/// The cache keeps the newest FP_CACHE_DAYS UTC days of bars, however far back
/// the trades in reach.
#[test]
fn footprint_cache_keeps_days() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.icons.dir = Some(dir.path().into());
    let mut fp = Footprint::new(0, 1.0);
    (fp.cache, fp.iv_ms) = (m.footprint_cache("BTCUSDT", H, 1.0), H);
    let bars = bars(&[FILL_DAY - 20 * DAY_MS]);
    let mut trades = Vec::new();
    let (mut i, mut at) = (1, FILL_DAY - 10 * DAY_MS);
    while at <= FILL_DAY + 5 * H {
        trades.push(Trade { id: i, t: at, price: 100.0, qty: 1.0, buy: false });
        i += 1;
        at += H;
    }
    fp.add(&trades, &bars, H);
    fp.cover(i64::MIN);
    m.save_footprint(&mut fp);
    let c: FpCacheFile = serde_json::from_slice(&std::fs::read(&fp.cache).unwrap()).unwrap();
    let from = FILL_DAY - (FP_CACHE_DAYS - 1) * DAY_MS;
    assert_eq!((c.from, c.to, c.bars.len() as i64), (from, FILL_DAY + 5 * H, (FP_CACHE_DAYS - 1) * 24 + 5));
    let (s, _) = read_footprint_cache(&fp.cache, H, 1.0).expect("read back");
    assert_eq!(s.first.t, c.from, "its first trade not the first bar's");
}

/// The chart on the tape, its posts run as they come.
fn footprint_model(tape: Arc<Tape>, spacing: f32) -> Model {
    let mut m = Model::test();
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m.feed_override = Some(Arc::new(move |_| Arc::new(TapeFeed(tape.clone())) as Arc<dyn Feed>));
    m.set.chart.kind = "footprint".into();
    let c = m.c_mut().unwrap();
    c.plot_w = 900.0;
    c.view.spacing = spacing;
    m
}

fn fp_of(m: &Model) -> &Footprint {
    m.c().unwrap().fp.as_ref().unwrap()
}

fn caught_up(m: &Model) -> bool {
    let fp = fp_of(m);
    fp.complete(fp.need.load(Ordering::SeqCst), H)
}

async fn drain_until(m: &mut Model, done: impl Fn(&Model) -> bool) {
    for _ in 0..600 {
        m.drain();
        m.sync_chart();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for the trades");
}

/// The backfill reaches back only as far as the bars in sight, and on as the
/// chart scrolls back.
#[tokio::test]
async fn footprint_backfill_follows_view() {
    let bars = Model::test().c().unwrap().bars.clone();
    // 8000 trades, 8 pages
    let tape = Arc::new(Tape { trades: tape_for(&bars, 40, 200, 1000), ..Default::default() });
    let mut m = footprint_model(tape, 96.0);
    m.sync_chart();
    drain_until(&mut m, |m| m.c().unwrap().fp.is_some() && caught_up(m)).await;
    let need = fp_of(&m).need.load(Ordering::SeqCst);
    assert!(fp_of(&m).since < need && fp_of(&m).since != i64::MIN, "since {}, need {need}: not stopped at the bars in sight", fp_of(&m).since);
    m.c_mut().unwrap().view.offset -= 20.0; // twenty bars back
    m.sync_chart();
    assert!(fp_of(&m).need.load(Ordering::SeqCst) < need, "need did not move back");
    drain_until(&mut m, caught_up).await;
}

/// The bars a footprint had every trade of are cached; a chart opened on the
/// market again reads them back, and once the pages reach them its trades in
/// reach back to the cache's first bar, without paging its trades.
#[tokio::test]
async fn footprint_cached_bars_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let base = Model::test().c().unwrap().bars.clone();
    // 2000 trades in each of the last 6 bars, two pages a bar.
    let trades = tape_for(&base, 6, 2000, 1800);
    let tape = Arc::new(Tape { trades: trades.clone(), ..Default::default() });
    let mut first = footprint_model(tape.clone(), 96.0);
    first.icons.dir = Some(dir.path().into());
    first.sync_chart();
    drain_until(&mut first, |m| m.c().unwrap().fp.is_some() && caught_up(m) && fp_of(m).saved != [0, 0]).await;
    let newest = base.last().unwrap().t;
    let [from, to] = fp_of(&first).saved;
    assert!(to == newest && from <= newest - 3 * H && from > fp_of(&first).since, "cached {:?}, since {}", fp_of(&first).saved, fp_of(&first).since);

    let again = Arc::new(Tape { trades, ..Default::default() });
    // the cache's bars, and the newest, in sight
    let mut next = footprint_model(again.clone(), 200.0);
    next.icons.dir = Some(dir.path().into());
    next.sync_chart();
    assert!(fp_of(&next).need.load(Ordering::SeqCst) >= from, "need is before the cache");
    drain_until(&mut next, caught_up).await;
    drain_until(&mut next, |m| fp_of(m).since == from - 1).await;
    // the newest bar's two pages, one into the cache, and those ahead
    let (n, without) = (again.pages(), tape.pages());
    assert!(n <= 3 + FP_PAGES_AHEAD as usize - 1 && n < without, "{n} pages asked for with the bars cached; {without} without");
    let cached = &fp_of(&first).bars;
    let mut open = from;
    while open < newest {
        let (g, w) = (&fp_of(&next).bars[&open], &cached[&open]);
        let cells = |b: &FpBar| {
            let mut b = b.clone();
            b.seal();
            b.cells.len()
        };
        assert!(cells(g) == cells(w) && (g.buy - w.buy).abs() <= 1e-9 && (g.sell - w.sell).abs() <= 1e-9, "bar {open} read back {g:?}, want {w:?}");
        open += H;
    }
}

/// A market without trades says why over its candles.
#[test]
fn footprint_unsupported() {
    let mut m = Model::test();
    m.c_mut().unwrap().symbol = "CME:ES".into();
    m.set.chart.kind = "footprint".into();
    m.sync_chart();
    assert!(m.c().unwrap().fp.is_none());
    assert_eq!(m.fp_hint(), rb_lang::t("足迹图目前只支持币安现货和永续"));
}
