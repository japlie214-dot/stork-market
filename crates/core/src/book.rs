// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): lib/engine/orderFlowEngine.ts, components/OBIPanel.tsx, components/OrderBook.tsx, rewritten in Go and changed, then in Rust.

//! book.go: the whole order books streaming, their walls, imbalance and depth
//! columns. Owner: feeds and caches.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;
use rb_lang::{t, tf};
use rb_market::{self as market, Bar, book::Book};

use crate::{
    app::{err_text, post_stream, shorten},
    clock::Clock,
    flow::LiveWant,
    footprint::row_step,
    heatmap::{DepthCol, Heatmap, depth_column},
    indicator::LiveKind,
    model::Model,
    orderbook::ORDER_BOOK_FETCH_LIMIT,
    post::Post,
    spawn::Task,
};

/// The part of the book the imbalance weighs: within ±0.5% of the mid. The top
/// levels alone flip with every quote; a band that wide holds what a move of a
/// few minutes would trade into, and the stream keeps it whole for any market
/// liquid enough to have one.
pub const OBI_BAND: f64 = 0.005;
/// The imbalance's EMA, a step a book message.
pub const OBI_ALPHA: f64 = 0.15;
/// How many rows a side, a footprint row high, walls are looked for among:
/// Order Flow Screener's book depth.
pub const WALL_BUCKETS: usize = 200;
/// How often the book goes to the main thread.
pub const BOOK_EVERY_MS: u64 = 250;
/// The seconds of imbalance kept.
pub const OBI_KEEP: usize = 24 * 3600;

/// Numbers the changes to any market's book.
static BOOK_REVS: AtomicI64 = AtomicI64::new(0);

/// A row of the book, a footprint row high, with a wall's size.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BookWall {
    pub price: f64,
    pub qty: f64,
    pub bid: bool,
}

/// The imbalance's EMA at the end of the second from `t`, Unix ms.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ObiPoint {
    pub t: i64,
    pub v: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ObiRun {
    pub index: i64,
    pub t: i64,
}

#[derive(Default)]
pub struct BookFeed {
    /// Tells this stream from an earlier one of the market.
    pub id: u64,
    pub stop: Option<Task>,
    /// The nearest ORDER_BOOK_FETCH_LIMIT levels a side.
    pub top: market::OrderBook,
    /// A row this big is a wall; 0 till the book comes.
    pub wall: f64,
    /// The walls, nearest the mid first.
    pub walls: Vec<BookWall>,
    /// Exact EMA values, oldest first.
    pub obi: Vec<f64>,
    /// First sample and any breaks in the one-second clock.
    pub clock: Vec<ObiRun>,
    /// Absolute sample index of obi[0].
    pub obi_base: i64,
    /// When the stream began, Unix ms.
    pub since: i64,
    pub err: String,
    pub rev: i64,
    // The heatmap's: its columns, while want_depth, the rows' height, and its
    // picture.
    pub want_depth: Arc<AtomicBool>,
    pub depth: Vec<DepthCol>,
    pub step: f64,
    pub heat: Heatmap,
}

impl BookFeed {
    pub fn stop(&mut self) {
        self.stop = None;
    }

    /// Lays the seconds sampled over those the feed has: the last one it has
    /// may be sampled again, as its second went on.
    pub fn add(&mut self, pts: &[ObiPoint]) {
        for p in pts {
            let index = self.obi_base + self.obi.len() as i64;
            let mut next = 0;
            if let Some(run) = self.clock.last() {
                next = run.t + (index - run.index) * 1000;
                if p.t <= next - 1000 {
                    if p.t == next - 1000
                        && let Some(last) = self.obi.last_mut()
                    {
                        *last = p.v;
                    }
                    continue;
                }
            }
            if self.clock.is_empty() || p.t != next {
                self.clock.push(ObiRun { index, t: p.t });
            }
            self.obi.push(p.v);
        }
        if self.obi.len() > OBI_KEEP {
            self.trim_obi(self.obi.len() - OBI_KEEP);
        }
    }

    fn trim_obi(&mut self, over: usize) {
        self.obi.drain(..over);
        self.obi_base += over as i64;
        while self.clock.len() > 1 && self.clock[1].index <= self.obi_base {
            self.clock.remove(0);
        }
    }

    /// Each bar's imbalance: its last second's EMA.
    pub fn calc_obi(&self, iv: i64, bars: &[Bar], out: &mut [f64]) {
        for (i, b) in bars.iter().enumerate() {
            let end = b.t + iv - 1;
            let j = self.clock.partition_point(|r| r.t <= end);
            if j == 0 {
                continue;
            }
            let run = self.clock[j - 1];
            let last = self.clock.get(j).map_or(self.obi_base + self.obi.len() as i64 - 1, |next| next.index - 1);
            let idx = last.min(run.index + (end - run.t) / 1000);
            if idx >= self.obi_base && run.t + (idx - run.index) * 1000 >= b.t {
                out[i] = self.obi[(idx - self.obi_base) as usize];
            }
        }
    }
}

#[derive(Default)]
pub struct BooksState {
    /// The order books streaming, by market: the panel's, and those of the
    /// charts showing an order book kind.
    pub feeds: HashMap<String, BookFeed>,
}

/// (B−A)/(B+A) of what is bid and asked within OBI_BAND of `mid`.
pub fn obi(b: &Book, mid: f64) -> f64 {
    let bid: f64 = b.bids.iter().filter(|(p, _)| p.0 >= mid * (1.0 - OBI_BAND)).map(|(_, q)| q).sum();
    let ask: f64 = b.asks.iter().filter(|(p, _)| p.0 <= mid * (1.0 + OBI_BAND)).map(|(_, q)| q).sum();
    if bid + ask == 0.0 { 0.0 } else { (bid - ask) / (bid + ask) }
}

/// The book's best bid and ask, 0 for a side with none.
pub fn best_of(b: &Book) -> (f64, f64) {
    (b.bids.keys().next_back().map_or(0.0, |p| p.0), b.asks.keys().next().map_or(0.0, |p| p.0))
}

/// Sums the book into rows `step` high, the WALL_BUCKETS nearest the mid a
/// side, and finds those far above the typical row and in the top tenth: at
/// least max(4 × the median, the 90th percentile).
pub fn find_walls(b: &Book, step: f64) -> (f64, Vec<BookWall>) {
    let mut all: Vec<(i64, f64, bool)> = Vec::new();
    for (side, bid) in [(&b.bids, true), (&b.asks, false)] {
        let mut rows = std::collections::BTreeMap::new();
        for (p, q) in side {
            let k = if bid { (p.0 / step - 1e-9).ceil() } else { (p.0 / step + 1e-9).floor() } as i64;
            *rows.entry(k).or_insert(0.0) += q;
        }
        if bid {
            all.extend(rows.into_iter().rev().take(WALL_BUCKETS).map(|(k, q)| (k, q, bid)));
        } else {
            all.extend(rows.into_iter().take(WALL_BUCKETS).map(|(k, q)| (k, q, bid)));
        }
    }
    if all.is_empty() {
        return (0.0, Vec::new());
    }
    let mut sizes: Vec<f64> = all.iter().map(|r| r.1).collect();
    sizes.sort_by(f64::total_cmp);
    let wall = (4.0 * sizes[sizes.len() / 2]).max(sizes[sizes.len() * 9 / 10]);
    let walls = all.iter().filter(|r| r.1 >= wall).map(|&(k, qty, bid)| BookWall { price: k as f64 * step, qty, bid }).collect();
    (wall, walls)
}

/// What the stream's callback keeps between the book's messages.
struct Sampler {
    ema: Option<f64>,
    /// The second being sampled.
    cur: ObiPoint,
    points: Vec<ObiPoint>,
    cols: Vec<DepthCol>,
    step: f64,
    sent: Option<tokio::time::Instant>,
}

/// Follows a market's book, reconnecting with a growing pause, and hands the
/// feed what it needs every BOOK_EVERY_MS: the imbalance's EMA a second, the top
/// of the book and its walls.
#[allow(clippy::too_many_arguments)]
async fn stream_book(post: Post, feed: Arc<dyn market::Feed>, sym: String, id: u64, tick: f64, want_depth: Arc<AtomicBool>, clock: Clock) {
    let s = Mutex::new(Sampler { ema: None, cur: ObiPoint::default(), points: Vec::new(), cols: Vec::new(), step: 0.0, sent: None });
    let pause = Mutex::new(Duration::from_secs(1));
    loop {
        let Some(streamer) = feed.book_streamer() else { return };
        let mut on = |b: &Book| {
            let (bid, ask) = best_of(b);
            if bid <= 0.0 || ask <= 0.0 {
                return;
            }
            let mid = (bid + ask) / 2.0;
            let mut s = s.lock();
            if s.step == 0.0 {
                s.step = row_step(tick, mid);
            }
            let v = obi(b, mid);
            let ema = s.ema.map_or(v, |e| e + OBI_ALPHA * (v - e));
            s.ema = Some(ema);
            let now = clock.now_ms();
            let sec = now - now % 1000;
            if sec != s.cur.t {
                if s.cur.t != 0 {
                    let cur = s.cur;
                    s.points.push(cur);
                    if want_depth.load(Ordering::SeqCst) {
                        // the book as the second ended
                        let col = depth_column(b, mid, s.step, cur.t);
                        s.cols.push(col);
                    }
                }
                s.cur.t = sec;
            }
            s.cur.v = ema;
            if s.sent.is_some_and(|at| at.elapsed() < Duration::from_millis(BOOK_EVERY_MS)) {
                return;
            }
            s.sent = Some(tokio::time::Instant::now());
            let (bids, asks) = b.top(ORDER_BOOK_FETCH_LIMIT);
            let top = market::OrderBook { symbol: sym.clone(), bids, asks, updated_at: now };
            let (wall, mut walls) = find_walls(b, s.step);
            walls.sort_by(|x, y| (x.price - mid).abs().total_cmp(&(y.price - mid).abs()));
            let mut pts = std::mem::take(&mut s.points);
            pts.push(s.cur);
            let cols = std::mem::take(&mut s.cols);
            let step = s.step;
            *pause.lock() = Duration::from_secs(1);
            deliver(&post, &sym, id, move |m, sym| {
                let Some(f) = m.books.feeds.get_mut(sym) else { return };
                (f.top, f.wall, f.walls, f.step) = (top.clone(), wall, walls, step);
                m.micro_book(sym);
                let Some(f) = m.books.feeds.get_mut(sym) else { return };
                f.err.clear();
                f.add(&pts);
                if !cols.is_empty() && f.want_depth.load(Ordering::SeqCst) {
                    f.add_depth(cols);
                }
                if m.set.order_book && m.ob.symbol == sym && m.ob.fetch.is_none() {
                    m.ob.book = top;
                    m.ob.loading = false;
                    m.ob.err.clear();
                }
            });
        };
        let got = streamer.stream_book(&sym, &mut on).await;
        let why = got.err().map_or(String::new(), |e| shorten(&err_text(&e), 120));
        deliver(&post, &sym, id, move |m, sym| {
            if let Some(f) = m.books.feeds.get_mut(sym) {
                f.err.clone_from(&why);
            }
            if m.ob.symbol == sym && m.ob.fetch.is_none() {
                m.ob.loading = false;
                m.ob.err = why;
            }
        });
        let wait = *pause.lock();
        tokio::time::sleep(wait).await;
        *pause.lock() = (wait * 2).min(Duration::from_secs(30));
    }
}

/// Runs `f` on the model while the stream `id` of `sym` is still the one, and
/// numbers the book's change.
fn deliver(post: &Post, sym: &str, id: u64, f: impl FnOnce(&mut Model, &str) + Send + 'static) {
    let s = sym.to_string();
    post_stream(post, sym, None, move |m| {
        if m.books.feeds.get(&s).is_none_or(|feed| feed.id != id) {
            return;
        }
        f(m, &s);
        if let Some(feed) = m.books.feeds.get_mut(&s) {
            feed.rev = BOOK_REVS.fetch_add(1, Ordering::Relaxed) + 1;
        }
    });
}

impl Model {
    /// The feed that streams `sym`'s whole book, for a market that has one.
    pub fn books_of(&self, sym: &str) -> Option<Arc<dyn market::Feed>> {
        let feed = self.feed_of(sym);
        feed.book_streamer()?;
        Some(feed)
    }

    /// Streams the books wanted, and stops those no longer: the panel's
    /// market's, and those of the charts showing an order book kind, the tabs
    /// not shown's too, for the markets that stream theirs. Each frame.
    pub fn sync_books(&mut self) {
        let mut want: HashSet<String> = HashSet::new();
        let mut depth: HashSet<String> = HashSet::new();
        if self.set.order_book && self.ob.fetch.is_none() {
            want.insert(self.active_cell().symbol.clone());
        }
        for c in self.all_cells() {
            let w = c
                .indicators
                .iter()
                .filter(|i| i.shows_on(&c.interval))
                .filter_map(|i| crate::indicator::kind_of(&i.kind).and_then(|k| k.live))
                .fold(LiveWant::default(), |w, l| {
                    let x = l.wants();
                    LiveWant { book: w.book || x.book, depth: w.depth || x.depth, ..w }
                });
            if w.book {
                want.insert(c.symbol.clone());
                if w.depth {
                    depth.insert(c.symbol.clone());
                }
            }
        }
        self.books.feeds.retain(|sym, _| want.contains(sym));
        for sym in want {
            if !self.books.feeds.contains_key(&sym) {
                let Some(feed) = self.books_of(&sym) else { continue };
                self.start_book(&sym, feed, depth.contains(&sym));
            }
            let want_depth = depth.contains(&sym);
            if let Some(f) = self.books.feeds.get_mut(&sym) {
                f.want_depth.store(want_depth, Ordering::SeqCst);
                if !want_depth && !f.depth.is_empty() {
                    f.depth = Vec::new();
                    f.heat = Heatmap::default();
                }
            }
        }
    }

    fn start_book(&mut self, sym: &str, feed: Arc<dyn market::Feed>, depth: bool) {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        let want_depth = Arc::new(AtomicBool::new(depth));
        let stop = self.spawn(stream_book(self.post(), feed, sym.into(), id, self.tick(sym), want_depth.clone(), self.clock.clone()));
        let f = BookFeed { id, stop: Some(stop), since: self.now(), want_depth, ..Default::default() };
        self.books.feeds.insert(sym.into(), f);
    }

    /// The status of an order book kind: the book is recorded only from when it
    /// began streaming, as Binance keeps no history of it.
    fn book_status(&self) -> (String, bool) {
        let sym = self.c().map_or("", |c| c.symbol.as_str());
        if self.books_of(sym).is_none() {
            return (t("需要实时盘口：只支持币安现货和永续"), false);
        }
        match self.books.feeds.get(sym).filter(|f| f.rev != 0) {
            None => (t("接收盘口中…"), true),
            Some(f) => {
                let since = self.set.chart.loc().at(f.since).format("%H:%M").to_string();
                (tf!("盘口记录自 %s，币安不提供历史盘口", since), true)
            }
        }
    }

    fn book_rev(&self) -> i64 {
        self.c().and_then(|c| self.books.feeds.get(&c.symbol)).map_or(0, |f| f.rev)
    }
}

/// 盘口不平衡: the imbalance as each bar ended.
pub struct ObiKind;

impl LiveKind for ObiKind {
    fn rev(&self, m: &mut Model) -> i64 {
        m.book_rev()
    }
    fn fill(&self, m: &mut Model, bars: &[Bar], _: &[f64], out: &mut [Vec<f64>]) {
        let iv = m.interval_ms();
        if let Some(f) = m.c().and_then(|c| m.books.feeds.get(&c.symbol)) {
            f.calc_obi(iv, bars, &mut out[0]);
        }
    }
    fn status(&self, m: &Model) -> (String, bool) {
        m.book_status()
    }
    fn wants(&self) -> LiveWant {
        LiveWant { book: true, ..Default::default() }
    }
}

/// 挂单热力图. It has no plots: the app draws it.
pub struct HeatmapKind;

impl LiveKind for HeatmapKind {
    fn rev(&self, m: &mut Model) -> i64 {
        m.book_rev()
    }
    fn fill(&self, _: &mut Model, _: &[Bar], _: &[f64], _: &mut [Vec<f64>]) {}
    fn status(&self, m: &Model) -> (String, bool) {
        m.book_status()
    }
    fn wants(&self) -> LiveWant {
        LiveWant { book: true, depth: true, ..Default::default() }
    }
}
