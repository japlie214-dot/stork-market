//! footprint.go: a footprint chart's trades, aggregated by bar and price.
//! Owner: order flow.
//!
//! `park` (app.rs) calls `save_footprint` and `Footprint::stop`.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_market::{self as market, Bar, OnTrade, Trade, TradeFeed};
use tokio::{
    sync::{Notify, oneshot},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{app::post_stream, cell::CellId, micro::Micro, model::Model, post::Post, spawn::Task};

pub const DAY_MS: i64 = 86_400_000;

/// The narrowest bar a footprint is drawn in, in points, as bars.
pub const FP_BAR_SPACING: f32 = 12.0;
/// The narrowest one it is drawn in as numbers.
pub const FP_MIN_SPACING: f32 = 56.0;
/// How wide a footprint chart's bars may be zoomed.
pub const FP_MAX_SPACING: f32 = 200.0;
/// The shortest row of a footprint in numbers, and in bars.
pub const FP_ROW_PX: f32 = 14.0;
pub const FP_BAR_ROW_PX: f32 = 4.0;
/// A side this many times the diagonal one's is in imbalance.
pub const FP_IMBALANCE: f64 = 3.0;
/// The trades a page has, as Binance answers, and the pages asked for at once.
pub const FP_PAGE_SIZE: i64 = 1000;
pub const FP_PAGES_AHEAD: i64 = 4;
/// How often the trades of the two venues are paged.
pub const SPOT_TRADE_PACE_MS: u64 = 100;
pub const PERP_TRADE_PACE_MS: u64 = 600;
/// How often the stream's trades go to the chart.
pub const FP_FLUSH_EVERY_MS: u64 = 250;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FpRow {
    pub bid: f64,
    pub ask: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FpCell {
    pub key: i64,
    pub row: FpRow,
}

/// One bar's trades.
#[derive(Debug, Clone, Default)]
pub struct FpBar {
    /// Unordered trades in the bar currently filling; `None` once sealed.
    pub rows: Option<HashMap<i64, FpRow>>,
    /// Sealed rows, sorted by price.
    pub cells: Vec<FpCell>,
    pub buy: f64,
    pub sell: f64,
    pub n: usize,
    pub pq: f64,
    pub p2q: f64,
    pub big_buy: Trade,
    pub big_sell: Trade,
    pub first: Trade,
}

impl FpBar {
    /// Makes a single allocation for a closed bar. Late trades update the
    /// sorted cells in place.
    pub fn seal(&mut self) {
        let Some(rows) = self.rows.take() else { return };
        self.cells = rows.into_iter().map(|(key, row)| FpCell { key, row }).collect();
        self.cells.sort_unstable_by_key(|c| c.key);
    }

    pub fn cell_at(&self, key: i64) -> Result<usize, usize> {
        self.cells.binary_search_by_key(&key, |c| c.key)
    }

    /// The bar's rows, `mult` merged into each, lowest first, and the one that
    /// traded most.
    pub fn levels(&mut self, mult: i64) -> (Vec<FpLevel>, usize) {
        let mut out = Vec::new();
        let poc = self.levels_into(mult, &mut out);
        (out, poc)
    }

    pub fn levels_into(&mut self, mult: i64, out: &mut Vec<FpLevel>) -> usize {
        self.seal();
        out.clear();
        for c in &self.cells {
            let k = c.key / mult;
            match out.last_mut() {
                Some(l) if l.key == k => {
                    l.row.bid += c.row.bid;
                    l.row.ask += c.row.ask;
                }
                _ => out.push(FpLevel { key: k, row: c.row, ..Default::default() }),
            }
        }
        let mut poc = 0;
        for i in 0..out.len() {
            let mut l = out[i];
            if i > 0 && out[i - 1].key == l.key - 1 {
                let below = out[i - 1].row.bid;
                l.buy_hot = below > 0.0 && l.row.ask >= FP_IMBALANCE * below;
            }
            if i + 1 < out.len() && out[i + 1].key == l.key + 1 {
                let above = out[i + 1].row.ask;
                l.sell_hot = above > 0.0 && l.row.bid >= FP_IMBALANCE * above;
            }
            out[i] = l;
            if l.row.bid + l.row.ask > out[poc].row.bid + out[poc].row.ask {
                poc = i;
            }
        }
        poc
    }
}

/// A stretch of bars all of whose trades came in at once, a past day's from
/// its archive or those cached: the times [from, to), and its oldest trade,
/// the zero Trade for none.
#[derive(Debug, Clone, Default)]
pub struct FpIsland {
    pub from: i64,
    pub to: i64,
    pub first: Trade,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FpLevel {
    pub key: i64,
    pub row: FpRow,
    /// Bought at least FP_IMBALANCE times what sold a row below.
    pub buy_hot: bool,
    /// Sold at least FP_IMBALANCE times what bought a row above.
    pub sell_hot: bool,
}

pub struct Footprint {
    /// Tells this one from another on the same cell.
    pub id: u64,
    /// The cell's as it started: another market or interval starts another.
    pub generation: u64,
    /// The price a row spans.
    pub step: f64,
    /// By open time.
    pub bars: HashMap<i64, FpBar>,
    /// The open time of the bar filling.
    pub filling: Option<i64>,
    pub scratch: Vec<FpLevel>,
    /// Closed bars before this day were evicted.
    pub retained_from: i64,
    /// Where the trades in begin: every one after it is in, but those after
    /// `hole` while `holes` > 0, dropped streams' that are coming.
    pub since: i64,
    pub hole: i64,
    pub holes: i64,
    /// The stretches whose bars came whole. `since` reaches over one once it
    /// reaches into it; trades in one are counted already.
    pub islands: Vec<FpIsland>,
    /// The newest trade's time.
    pub newest: i64,
    /// Moves as trades come in.
    pub rev: i64,
    pub streamed_from: i64,
    /// The stream's trades not yet handed to what follows them.
    pub stream_new: Vec<Trade>,
    pub micro: Micro,
    /// The file the bars are cached in, "" for none: bars `iv_ms` long, which
    /// divide a day. `saved` is the stretch last written, at `saved_at`.
    pub cache: String,
    pub iv_ms: i64,
    pub saved: [i64; 2],
    pub saved_at: i64,
    /// The open time the trades should reach back to, the oldest bar's in
    /// sight; the backfill reads it, and `wake` tells it it moved.
    pub need: Arc<AtomicI64>,
    pub wake: Arc<Notify>,
    /// The backfill's: deliveries of an earlier one are dropped.
    pub fill_seq: Arc<AtomicU64>,
    /// The stream.
    pub tasks: Vec<Task>,
    pub fill_task: Task,
    /// The stream's feed, for resuming the backfill.
    pub source: Option<FillSource>,
}

/// What a backfill is started with.
#[derive(Clone)]
pub struct FillSource {
    pub feed: Arc<dyn TradeFeed>,
    pub sym: String,
    pub cell: CellId,
    pub pace: &'static Pacer,
    pub day_iv: bool,
    pub iv_ms: i64,
}

impl Default for Footprint {
    fn default() -> Self {
        Footprint::new(0, 1.0)
    }
}

impl Footprint {
    pub fn new(generation: u64, step: f64) -> Footprint {
        static IDS: AtomicU64 = AtomicU64::new(1);
        Footprint {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            generation,
            step,
            bars: HashMap::new(),
            filling: None,
            scratch: Vec::new(),
            retained_from: 0,
            since: i64::MAX,
            hole: 0,
            holes: 0,
            islands: Vec::new(),
            newest: 0,
            rev: 0,
            streamed_from: 0,
            stream_new: Vec::new(),
            micro: Micro::default(),
            cache: String::new(),
            iv_ms: 0,
            saved: [0; 2],
            saved_at: 0,
            need: Arc::default(),
            wake: Arc::default(),
            fill_seq: Arc::default(),
            tasks: Vec::new(),
            fill_task: Task::none(),
            source: None,
        }
    }

    pub fn stop(&mut self) {
        self.tasks.clear();
        self.fill_task = Task::none();
    }

    /// Whether every trade of the bar opening at `t`, `iv_ms` long, is in.
    pub fn complete(&self, t: i64, iv_ms: i64) -> bool {
        self.since < t && (self.holes == 0 || t.saturating_add(iv_ms) <= self.hole)
    }

    /// Moves `since` back to `t`, the oldest trade in, and over the islands
    /// that reaches.
    pub fn cover(&mut self, t: i64) {
        self.since = reach(self.since.min(t), &self.islands).0;
        if self.retained_from != 0 {
            self.since = self.since.max(self.retained_from - 1);
        }
    }

    /// Keeps the requested history and the disk-cache window. When the chart
    /// later loads older candles the backfill resumes before the oldest
    /// retained trade.
    pub fn trim(&mut self, first: i64) {
        let mut cutoff = first.min(self.newest - crate::footprint_cache::FP_CACHE_DAYS * DAY_MS);
        cutoff -= cutoff % DAY_MS;
        if cutoff <= self.retained_from || cutoff <= self.since || self.holes > 0 {
            return;
        }
        self.bars.retain(|&t, _| t >= cutoff);
        self.islands.retain(|s| s.to > cutoff);
        for s in &mut self.islands {
            if s.from < cutoff {
                s.from = cutoff;
                s.first = Trade::default();
            }
        }
        (self.since, self.retained_from) = (cutoff - 1, cutoff);
    }

    /// The oldest retained trade, to resume the backfill before, once `t` is
    /// older than what was kept.
    pub fn resume_before(&mut self, t: i64) -> Option<Trade> {
        if self.retained_from == 0 || t >= self.retained_from {
            return None;
        }
        let first = self.bars.values().map(|b| b.first).filter(|f| f.id != 0).min_by_key(|f| f.id)?;
        self.retained_from = 0;
        Some(first)
    }

    /// Lays an island's bars over the footprint's, the trades counted in them
    /// so far dropped.
    pub fn merge(&mut self, mut s: FpIsland, bars: HashMap<i64, FpBar>) {
        if self.retained_from != 0 && s.to <= self.retained_from {
            return;
        }
        self.bars.retain(|&t, _| !(s.from <= t && t < s.to));
        let retained = self.retained_from;
        self.bars.extend(bars.into_iter().filter(|(t, _)| retained == 0 || *t >= retained));
        if self.retained_from != 0 && s.from < self.retained_from {
            s.from = self.retained_from;
            s.first = Trade::default();
        }
        self.islands.push(s);
        self.cover(self.since);
    }

    pub fn open_hole(&mut self, t: i64) {
        if self.holes == 0 {
            self.hole = t;
        }
        self.holes += 1;
    }

    pub fn close_hole(&mut self) {
        self.holes -= 1;
    }

    /// Counts trades into the bars they fall in, but for those an island has.
    pub fn add(&mut self, trades: &[Trade], bars: &[Bar], iv_ms: i64) {
        for t in trades {
            if self.islands.iter().any(|s| s.from <= t.t && t.t < s.to) {
                continue;
            }
            self.count(*t, bar_open(bars, iv_ms, t.t));
            self.newest = self.newest.max(t.t);
        }
    }

    /// Counts a trade into the bar opening at `open`.
    pub fn count(&mut self, t: Trade, open: i64) {
        if self.retained_from != 0 && open < self.retained_from {
            return;
        }
        let have = self.bars.contains_key(&open);
        if let Some(f) = self.filling
            && (f != open || !have)
        {
            if let Some(b) = self.bars.get_mut(&f) {
                b.seal();
            }
            self.filling = None;
        }
        if !have {
            self.bars.insert(open, FpBar { rows: Some(HashMap::new()), ..Default::default() });
            self.filling = Some(open);
        }
        let key = (t.price / self.step + 1e-9).floor() as i64;
        let Some(b) = self.bars.get_mut(&open) else { return };
        let r: &mut FpRow = match b.rows.as_mut() {
            Some(rows) => rows.entry(key).or_default(),
            None => {
                let i = match b.cells.binary_search_by_key(&key, |c| c.key) {
                    Ok(i) => i,
                    Err(i) => {
                        b.cells.insert(i, FpCell { key, row: FpRow::default() });
                        i
                    }
                };
                &mut b.cells[i].row
            }
        };
        if t.buy {
            r.ask += t.qty;
            b.buy += t.qty;
            if t.qty > b.big_buy.qty {
                b.big_buy = t;
            }
        } else {
            r.bid += t.qty;
            b.sell += t.qty;
            if t.qty > b.big_sell.qty {
                b.big_sell = t;
            }
        }
        b.n += 1;
        b.pq += t.price * t.qty;
        b.p2q += t.price * t.price * t.qty;
        if b.first.id == 0 || t.id < b.first.id {
            b.first = t;
        }
    }

    /// Hands the stream's trades, in order, to what follows them.
    pub fn streamed(&mut self, trades: &[Trade]) {
        if self.streamed_from == 0
            && let Some(t) = trades.first()
        {
            self.streamed_from = t.t;
        }
        self.stream_new.extend_from_slice(trades);
    }
}

/// `since` carried over the islands it reaches into, as they join on to the
/// trades in, and the oldest trade of those it went over.
pub fn reach(mut since: i64, islands: &[FpIsland]) -> (i64, Trade) {
    let mut first = Trade::default();
    let mut moved = true;
    while moved {
        moved = false;
        for s in islands {
            if since < s.to && s.from.saturating_sub(1) < since {
                since = s.from.saturating_sub(1);
                moved = true;
                if s.first.id != 0 && (first.id == 0 || s.first.id < first.id) {
                    first = s.first;
                }
            }
        }
    }
    (since, first)
}

/// The open time of the bar `t` falls in: one of `bars`, or of those `iv_ms`
/// apart before or after them.
pub fn bar_open(bars: &[Bar], iv_ms: i64, t: i64) -> i64 {
    let i = bars.partition_point(|b| b.t <= t);
    if i == 0 {
        let first = bars[0].t;
        return first - (first - t + iv_ms - 1) / iv_ms * iv_ms;
    }
    let i = i - 1;
    if i == bars.len() - 1 && t >= bars[i].t + iv_ms {
        return bars[i].t + (t - bars[i].t) / iv_ms * iv_ms;
    }
    bars[i].t
}

/// The price a footprint's row spans: the market's tick times 1, 2 or 5 × 10ⁿ,
/// the least at least a ten-thousandth of price. BTC at 90,000 has rows of 10,
/// ETH at 3,000 of 0.5.
pub fn row_step(mut tick: f64, price: f64) -> f64 {
    let least = price * 1e-4;
    if least <= 0.0 {
        return tick.max(1.0);
    }
    if tick <= 0.0 {
        tick = 10f64.powf(least.log10().floor());
    }
    let mut e = 1.0;
    loop {
        for m in [1.0, 2.0, 5.0] {
            let s = tick * m * e;
            if s >= least * (1.0 - 1e-9) {
                return s;
            }
        }
        e *= 10.0;
    }
}

/// A quantity in four characters or so: 1.2K, 57, 3.25, .25.
pub fn fp_qty(v: f64) -> String {
    let f = |v: f64, d: usize| format!("{v:.d$}");
    if v >= 1e8 {
        f(v / 1e6, 0) + "M"
    } else if v >= 1e6 {
        f(v / 1e6, 1) + "M"
    } else if v >= 1e5 {
        f(v / 1e3, 0) + "K"
    } else if v >= 1e3 {
        f(v / 1e3, 1) + "K"
    } else if v >= 100.0 {
        f(v, 0)
    } else if v >= 10.0 {
        f(v, 1)
    } else if v >= 1.0 {
        f(v, 2)
    } else if v == 0.0 {
        "0".into()
    } else if v < 0.005 {
        "<.01".into()
    } else {
        let s = f(v, 2);
        s.strip_prefix('0').map(str::to_string).unwrap_or(s)
    }
}

// ---- bringing the trades ----

/// Spaces requests `every` apart, whoever makes them.
pub struct Pacer {
    pub next: Mutex<Option<Instant>>,
    pub every: Duration,
}

impl Pacer {
    pub const fn new(every_ms: u64) -> Pacer {
        Pacer { next: Mutex::new(None), every: Duration::from_millis(every_ms) }
    }

    pub async fn wait(&self) {
        let at = {
            let mut next = self.next.lock();
            let now = Instant::now();
            let at = next.map_or(now, |n| n.max(now));
            *next = Some(at + self.every);
            at
        };
        tokio::time::sleep_until(at).await;
    }

    /// Puts off every request for `d`.
    pub fn hold(&self, d: Duration) {
        let mut next = self.next.lock();
        let at = Instant::now() + d;
        if next.is_none_or(|n| at > n) {
            *next = Some(at);
        }
    }

    /// How long until the next request may go.
    pub fn held(&self) -> Duration {
        self.next.lock().map_or(Duration::ZERO, |n| n.saturating_duration_since(Instant::now()))
    }
}

/// The requests' pace: Binance weighs aggTrades 4 for a spot pair, of 6000 a
/// minute (this is 40% of it), and 20 for a perpetual, of 2400. One pacer
/// each, for every chart.
pub static SPOT_TRADE_PACE: Pacer = Pacer::new(SPOT_TRADE_PACE_MS);
pub static PERP_TRADE_PACE: Pacer = Pacer::new(PERP_TRADE_PACE_MS);

/// Waits after a failed request: `retry`, which doubles up to 30s, or, when the
/// exchange throttles, as long as it asks and a minute at least, for which
/// every chart's requests on pace hold too.
pub async fn backoff(err: &anyhow::Error, retry: &mut Duration, pace: &Pacer) {
    let mut d = *retry;
    *retry = (*retry * 2).min(Duration::from_secs(30));
    if let Some(se) = market::rest::status_error(err).filter(|se| se.throttled()) {
        d = se.retry_after.max(Duration::from_secs(60));
        pace.hold(d);
    }
    tokio::time::sleep(d).await;
}

pub type Then = Box<dyn FnOnce(&mut Footprint) + Send>;
/// Hands trades to the main thread, to add to the footprint, and then what
/// they settle.
pub type Deliver = Arc<dyn Fn(Vec<Trade>, Option<Then>) + Send + Sync>;

/// Hands the market's trades over as they happen, in batches, reconnecting
/// with a growing pause. The first trade is the anchor the backfill pages back
/// from. A dropped connection leaves a hole from its last trade, which the
/// trades missed meanwhile fill, asked for up to the next connection's first.
pub async fn stream_trades(tf: Arc<dyn TradeFeed>, sym: String, pace: &'static Pacer, anchor: oneshot::Sender<Trade>, deliver: Deliver) {
    let batch: Arc<Mutex<Vec<Trade>>> = Arc::default();
    let flush = async {
        let mut tick = tokio::time::interval(Duration::from_millis(FP_FLUSH_EVERY_MS));
        loop {
            tick.tick().await;
            let b = std::mem::take(&mut *batch.lock());
            if !b.is_empty() {
                let streamed = b.clone();
                deliver(b, Some(Box::new(move |fp| fp.streamed(&streamed))));
            }
        }
    };
    let follow = async {
        let mut anchor = Some(anchor);
        let mut fills = JoinSet::new();
        let mut last = Trade::default();
        let mut dropped = false; // a connection that had trades dropped, and the next has had none
        let mut pause = Duration::from_secs(1);
        loop {
            let mut first = true;
            let mut on = |t: Trade| {
                if first {
                    first = false;
                    pause = Duration::from_secs(1);
                    if last.id == 0 {
                        if let Some(a) = anchor.take() {
                            let _ = a.send(t);
                        }
                        let at = t.t;
                        deliver(Vec::new(), Some(Box::new(move |fp| fp.cover(at))));
                    } else if dropped && t.id > last.id + 1 {
                        fills.spawn(fill_trades(tf.clone(), sym.clone(), last.id + 1, t.id, pace, deliver.clone()));
                    } else if dropped {
                        deliver(Vec::new(), Some(Box::new(Footprint::close_hole)));
                    }
                    dropped = false;
                }
                if t.id <= last.id {
                    return;
                }
                last = t;
                batch.lock().push(t);
            };
            let _ = tf.stream_trades(&sym, &mut on).await;
            if !first {
                dropped = true;
                let at = last.t;
                deliver(Vec::new(), Some(Box::new(move |fp| fp.open_hole(at))));
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(30));
        }
    };
    tokio::join!(flush, follow);
}

/// Asks for the trades from `from` to `until`-1, which a dropped stream
/// missed, and closes its hole.
pub async fn fill_trades(tf: Arc<dyn TradeFeed>, sym: String, mut from: i64, until: i64, pace: &'static Pacer, deliver: Deliver) {
    let mut retry = Duration::from_secs(1);
    loop {
        pace.wait().await;
        let mut page = match tf.trades_from(&sym, from).await {
            Ok(page) => page,
            Err(e) => {
                backoff(&e, &mut retry, pace).await;
                continue;
            }
        };
        retry = Duration::from_secs(1);
        let n = page.iter().take_while(|t| t.id < until).count();
        page.truncate(n);
        if n == 0 || page[n - 1].id >= until - 1 {
            deliver(page, Some(Box::new(Footprint::close_hole)));
            return;
        }
        from = page[n - 1].id + 1;
        deliver(page, None);
    }
}

/// A task aborted when dropped.
struct Abort<T>(JoinHandle<T>);

impl<T> Drop for Abort<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Day {
    Reading(Abort<anyhow::Result<FpIsland>>),
    /// Not archived.
    Missing,
}

/// Brings in a footprint's trades from before the stream's first, newest
/// first, so the bars nearest now fill in first, until they reach back past
/// `need`, then waits for it to move further back. The stream's first day is
/// paged back from the exchange's API; the days before come from their archives
/// a day at a time, the next one's downloaded while this one's is read, and a
/// day not archived yet is paged back too.
#[derive(Clone)]
pub struct FpFill {
    pub tf: Arc<dyn TradeFeed>,
    pub sym: String,
    pub pace: &'static Pacer,
    pub step: f64,
    pub iv_ms: i64,
    /// The bars divide a day and open at its divisions: archives are summed
    /// into them.
    pub day_iv: bool,
    /// The file the bars are cached in, "" for none.
    pub cache: String,
    pub need: Arc<AtomicI64>,
    pub wake: Arc<Notify>,
    pub deliver: Deliver,
}

impl FpFill {
    pub async fn run(self, anchor: oneshot::Receiver<Trade>) {
        // the oldest trade paged in, which the next page ends before
        let Ok(mut low) = anchor.await else { return };
        let mut since = low.t; // as the footprint's: every trade after it is in
        let today = low.t - low.t % DAY_MS;
        let mut islands = Vec::new();
        if let Some((s, bars)) = crate::footprint_cache::read_footprint_cache(&self.cache, self.iv_ms, self.step) {
            islands.push(s.clone());
            (self.deliver)(Vec::new(), Some(Box::new(move |fp| fp.merge(s, bars))));
        }
        let mut days: HashMap<i64, Day> = HashMap::new();
        // The pages are asked for FP_PAGES_AHEAD at a time, on pace: one waits
        // longer for its answer than the pace spaces them. Aggregate trade ids
        // run on one by one, so the pages ahead end where the one before begins.
        let mut pages: HashMap<i64, Abort<anyhow::Result<Vec<Trade>>>> = HashMap::new();
        let (mut retry, mut day_retry) = (Duration::from_secs(1), Duration::from_secs(1));
        loop {
            let (s, first) = reach(since, &islands);
            since = s;
            if first.id != 0 && first.id < low.id {
                low = first;
            }
            let need = self.need.load(Ordering::SeqCst);
            if since < need {
                self.wake.notified().await;
                continue;
            }
            let day = since - since % DAY_MS;
            if self.day_iv && day < today {
                if day > need {
                    self.prefetch(&mut days, &islands, day - DAY_MS);
                }
                let got = match days.entry(day).or_insert_with(|| self.fetch(day)) {
                    Day::Reading(h) => Some((&mut h.0).await),
                    Day::Missing => None,
                };
                match got {
                    Some(Ok(Ok(isl))) => {
                        days.remove(&day);
                        islands.push(isl);
                        day_retry = Duration::from_secs(1);
                        continue;
                    }
                    // Not archived yet: paged back as the stream's first day.
                    Some(Ok(Err(e))) if e.downcast_ref::<market::archive::NoArchive>().is_some() => {
                        days.insert(day, Day::Missing);
                    }
                    Some(Ok(Err(e))) => {
                        days.remove(&day);
                        backoff(&e, &mut day_retry, &Pacer::new(0)).await;
                        continue;
                    }
                    Some(Err(e)) => {
                        days.remove(&day);
                        backoff(&e.into(), &mut day_retry, &Pacer::new(0)).await;
                        continue;
                    }
                    None => {}
                }
            } else if self.day_iv && need < today {
                self.prefetch(&mut days, &islands, today - DAY_MS);
            }
            for k in 1..FP_PAGES_AHEAD {
                if low.id - k * FP_PAGE_SIZE > 0 {
                    let before = low.id - k * FP_PAGE_SIZE;
                    pages.entry(before).or_insert_with(|| self.page(before));
                }
            }
            let mut p = pages.remove(&low.id).unwrap_or_else(|| self.page(low.id));
            let got = match (&mut p.0).await {
                Ok(got) => got,
                Err(e) => Err(e.into()),
            };
            let trades = match got {
                Ok(trades) => trades,
                Err(e) => {
                    backoff(&e, &mut retry, self.pace).await;
                    continue;
                }
            };
            retry = Duration::from_secs(1);
            if trades.is_empty() {
                // back to the market's first trade
                (self.deliver)(Vec::new(), Some(Box::new(|fp| fp.cover(i64::MIN))));
                return;
            }
            low = trades[0];
            pages.retain(|&before, _| before <= low.id);
            let at = low.t;
            since = since.min(at);
            (self.deliver)(trades, Some(Box::new(move |fp| fp.cover(at))));
        }
    }

    fn page(&self, before: i64) -> Abort<anyhow::Result<Vec<Trade>>> {
        let (tf, sym, pace) = (self.tf.clone(), self.sym.clone(), self.pace);
        Abort(tokio::spawn(async move {
            pace.wait().await;
            tf.trades_before(&sym, before).await
        }))
    }

    fn fetch(&self, day: i64) -> Day {
        let f = self.clone();
        Day::Reading(Abort(tokio::spawn(async move { f.day(day).await })))
    }

    /// Starts reading the archive of a day to come, unless what is needed of it
    /// is in already.
    fn prefetch(&self, days: &mut HashMap<i64, Day>, islands: &[FpIsland], day: i64) {
        let need = day.max(self.need.load(Ordering::SeqCst));
        if !islands.iter().any(|s| s.from <= need && day + DAY_MS <= s.to) {
            days.entry(day).or_insert_with(|| self.fetch(day));
        }
    }

    /// Sums the archive of the day opening at `day` into its bars, off the main
    /// thread, and hands them to the footprint whole, as an island.
    async fn day(&self, day: i64) -> anyhow::Result<FpIsland> {
        let mut sum = Footprint::new(0, self.step);
        let mut s = FpIsland { from: day, to: day + DAY_MS, first: Trade::default() };
        let (from, to, iv) = (s.from, s.to, self.iv_ms);
        let mut first = Trade::default();
        let mut on = |t: Trade| {
            if t.t < from || t.t >= to {
                return;
            }
            if first.id == 0 || t.id < first.id {
                first = t;
            }
            sum.count(t, t.t - t.t % iv);
        };
        self.tf.day_trades(&self.sym, day, &mut on).await?;
        s.first = first;
        if let Some(open) = sum.filling
            && let Some(b) = sum.bars.get_mut(&open)
        {
            b.seal();
        }
        let (island, bars) = (s.clone(), std::mem::take(&mut sum.bars));
        (self.deliver)(Vec::new(), Some(Box::new(move |fp| fp.merge(island, bars))));
        Ok(s)
    }
}

/// A market's trade feed, from the feed that has it.
struct FeedTrades(Arc<dyn market::Feed>);

impl FeedTrades {
    fn tf(&self) -> anyhow::Result<&dyn TradeFeed> {
        self.0.trade_feed().ok_or_else(|| anyhow::anyhow!("no trades"))
    }
}

#[async_trait]
impl TradeFeed for FeedTrades {
    async fn trades_before(&self, symbol: &str, before_id: i64) -> anyhow::Result<Vec<Trade>> {
        self.tf()?.trades_before(symbol, before_id).await
    }
    async fn trades_from(&self, symbol: &str, from_id: i64) -> anyhow::Result<Vec<Trade>> {
        self.tf()?.trades_from(symbol, from_id).await
    }
    async fn stream_trades(&self, symbol: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        self.tf()?.stream_trades(symbol, f).await
    }
    async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        self.tf()?.day_trades(symbol, day, f).await
    }
}

// ---- the model's ----

/// Hands a delivery to the footprint `id` on `cell`, while the backfill that
/// sent it (`fill`, `None` for the stream) still runs.
fn delivery(post: Post, sym: String, cell: CellId, id: u64, fill: Option<(Arc<AtomicU64>, u64)>) -> Deliver {
    Arc::new(move |trades, then| {
        let fill = fill.clone();
        post_stream(&post, &sym, Some(cell), move |m| {
            if fill.is_some_and(|(seq, n)| seq.load(Ordering::SeqCst) != n) {
                return;
            }
            m.on(cell, |m| m.take_trades(id, trades, then));
        });
    })
}

impl Model {
    /// Where the trades of `sym` come from, for a market that has them.
    pub fn trades_of(&self, sym: &str) -> Option<Arc<dyn TradeFeed>> {
        let feed = self.feed_of(sym);
        feed.trade_feed()?;
        Some(Arc::new(FeedTrades(feed)))
    }

    fn take_trades(&mut self, id: u64, trades: Vec<Trade>, then: Option<Then>) {
        let iv_ms = self.interval_ms();
        let Some(c) = self.c_mut() else { return };
        let bars = c.live().clone();
        let Some(fp) = c.fp.as_mut().filter(|fp| fp.id == id) else { return };
        if !bars.is_empty() {
            fp.add(&trades, &bars, iv_ms);
        }
        if let Some(then) = then {
            then(fp);
        }
        fp.rev = crate::flow::next_trade_rev();
        let new = std::mem::take(&mut fp.stream_new);
        if !new.is_empty() {
            self.stream_followers(&new);
        }
    }

    /// Starts the chart's trades coming once it shows a footprint or an order
    /// flow kind of a market that has them, and stops them once it does not;
    /// each frame it tells the backfill how far back they need to go.
    pub fn sync_footprint(&mut self) {
        let flow = self.flow_need();
        let Some(c) = self.c() else { return };
        let mut want = (self.set.chart.kind == "footprint" || flow != i64::MAX) && !c.live().is_empty();
        let (sym, generation) = (c.symbol.clone(), c.r#gen);
        let mut tf = None;
        if want {
            tf = self.trades_of(&sym);
            want = tf.is_some();
        }
        if c_has_stale(self, want, generation)
            && let Some(mut fp) = self.c_mut().and_then(|c| c.fp.take())
        {
            self.save_footprint(&mut fp);
        }
        if !want {
            return;
        }
        if self.c().is_some_and(|c| c.fp.is_none())
            && let Some(tf) = tf
        {
            self.start_footprint(tf);
        }
        let need = self.trades_need();
        let mut first = need;
        // Cumulative indicators also read the complete candles left of the viewport.
        if flow != i64::MAX
            && let Some(b) = self.c().and_then(|c| c.live().first())
        {
            first = first.min(b.t);
        }
        let iv_ms = self.interval_ms();
        let now = self.now();
        let Some(fp) = self.c_mut().and_then(|c| c.fp.as_mut()) else { return };
        fp.trim(first);
        if let Some(low) = fp.resume_before(first) {
            self.resume_fill(low);
        }
        let Some(fp) = self.c_mut().and_then(|c| c.fp.as_mut()) else { return };
        if need != fp.need.load(Ordering::SeqCst) {
            fp.need.store(need, Ordering::SeqCst);
            fp.wake.notify_one();
        }
        // Cached once the backfill has caught up, then a minute at most apart
        // as bars close, as long as the footprint is shown.
        if fp.complete(fp.need.load(Ordering::SeqCst), iv_ms)
            && now - fp.saved_at >= 60_000
            && let Some(mut fp) = self.c_mut().and_then(|c| c.fp.take())
        {
            self.save_footprint(&mut fp);
            if let Some(c) = self.c_mut() {
                c.fp = Some(fp);
            }
        }
    }

    /// The open time of the oldest bar a footprint is drawn for: the leftmost
    /// in sight, or, too narrow for one, the newest.
    pub fn fp_need(&self) -> i64 {
        let Some(c) = self.c() else { return i64::MAX };
        let bars = c.live();
        let n = bars.len();
        if n == 0 {
            return i64::MAX;
        }
        let mut from = n as i64 - 1;
        if c.plot_w > 0.0 && c.view.spacing >= FP_BAR_SPACING && !c.replay.active {
            let mut v = c.view;
            self.clamp_view(&mut v, c.plot_w, n);
            from = v.span(c.plot_w, n).0;
        }
        bars[from.clamp(0, n as i64 - 1) as usize].t
    }

    fn start_footprint(&mut self, tf: Arc<dyn TradeFeed>) {
        let Some(c) = self.c() else { return };
        let (cell, sym, generation) = (c.id, c.symbol.clone(), c.r#gen);
        let (Some(first), Some(last)) = (c.live().first().copied(), c.live().last().copied()) else { return };
        let mut fp = Footprint::new(generation, row_step(self.tick(&sym), last.c));
        fp.need.store(self.trades_need(), Ordering::SeqCst);
        let pace = if market::is_perp(&sym) { &PERP_TRADE_PACE } else { &SPOT_TRADE_PACE };
        let iv_ms = self.interval_ms();
        // A day's archive is summed into bars that open at multiples of their
        // length, and cached ones are kept by them: Binance's within a day, as
        // the bars shown are.
        let day_iv = iv_ms > 0 && DAY_MS % iv_ms == 0 && first.t % iv_ms == 0;
        if day_iv {
            (fp.cache, fp.iv_ms) = (self.footprint_cache(&sym, iv_ms, fp.step), iv_ms);
        }
        let src = FillSource { feed: tf.clone(), sym: sym.clone(), cell, pace, day_iv, iv_ms };
        let (tx, rx) = oneshot::channel();
        let deliver = delivery(self.post(), sym.clone(), cell, fp.id, None);
        fp.tasks.push(self.spawn(stream_trades(tf, sym, pace, tx, deliver)));
        let file = fp.cache.clone();
        fp.fill_task = self.start_fill(&fp, &src, rx, file);
        fp.source = Some(src);
        if let Some(c) = self.c_mut() {
            c.fp = Some(fp);
        }
    }

    fn start_fill(&self, fp: &Footprint, src: &FillSource, anchor: oneshot::Receiver<Trade>, cache: String) -> Task {
        let n = fp.fill_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let fill = FpFill {
            tf: src.feed.clone(),
            sym: src.sym.clone(),
            pace: src.pace,
            step: fp.step,
            iv_ms: src.iv_ms,
            day_iv: src.day_iv,
            cache,
            need: fp.need.clone(),
            wake: fp.wake.clone(),
            deliver: delivery(self.post(), src.sym.clone(), src.cell, fp.id, Some((fp.fill_seq.clone(), n))),
        };
        self.spawn(fill.run(anchor))
    }

    /// Restarts the backfill before `low`, the oldest trade kept.
    fn resume_fill(&mut self, low: Trade) {
        let Some(mut fp) = self.c_mut().and_then(|c| c.fp.take()) else { return };
        if let Some(src) = fp.source.clone() {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(low);
            fp.fill_task = self.start_fill(&fp, &src, rx, String::new());
        }
        if let Some(c) = self.c_mut() {
            c.fp = Some(fp);
        }
    }

    /// How wide a bar may be zoomed: wider in a footprint chart, for its
    /// numbers.
    pub fn widest(&self) -> f32 {
        if self.set.chart.kind == "footprint" { FP_MAX_SPACING } else { crate::chart::MAX_SPACING }
    }

    /// What the legend says of a footprint chart not showing one: why, or that
    /// its trades are coming.
    pub fn fp_hint(&self) -> String {
        let Some(c) = self.c() else { return String::new() };
        if self.trades_of(&c.symbol).is_none() {
            return rb_lang::t("足迹图目前只支持币安现货和永续");
        }
        if c.view.spacing < FP_BAR_SPACING {
            return rb_lang::t("放大后显示足迹");
        }
        let ready = c.fp.as_ref().is_some_and(|fp| fp.complete(fp.need.load(Ordering::SeqCst), self.interval_ms()));
        if ready { String::new() } else { rb_lang::t("足迹图载入成交中…") }
    }
}

fn c_has_stale(m: &Model, want: bool, generation: u64) -> bool {
    m.c().and_then(|c| c.fp.as_ref()).is_some_and(|fp| !want || fp.generation != generation)
}
