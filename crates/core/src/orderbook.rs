//! orderbook.go: the order book panel. Owner: order flow.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use rb_market as market;

use crate::{
    app::{err_text, shorten, suffix},
    model::Model,
    spawn::Task,
};

pub const ORDER_BOOK_WIDTH: f32 = 264.0;
pub const ORDER_BOOK_LEVELS: usize = 10;
pub const ORDER_BOOK_FETCH_LIMIT: usize = 20;
pub const ORDER_BOOK_POLL_INTERVAL_MS: i64 = 1500;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BookMetrics {
    pub best_bid: f64,
    pub best_ask: f64,
    pub mid_price: f64,
    pub spread: f64,
    pub spread_bps: f64,
    pub total_bid_qty: f64,
    pub total_ask_qty: f64,
    pub bid_ratio: f64,
    pub max_cum_qty: f64,
    pub valid: bool,
}

/// Spread, mid price, cumulative volume on each side, the bids' share of it and
/// the deeper side's total.
pub fn compute_book_metrics(ob: &market::OrderBook) -> BookMetrics {
    let side = |levels: &[market::DepthLevel]| {
        let sum: f64 = levels.iter().map(|l| l.qty).sum();
        match levels.last() {
            Some(last) if last.total > sum => last.total,
            _ => sum,
        }
    };
    let mut m = BookMetrics {
        best_bid: ob.bids.first().map_or(0.0, |l| l.price),
        best_ask: ob.asks.first().map_or(0.0, |l| l.price),
        total_bid_qty: side(&ob.bids),
        total_ask_qty: side(&ob.asks),
        ..Default::default()
    };
    m.max_cum_qty = rb_lang::go::max(m.total_bid_qty, m.total_ask_qty);
    let total = m.total_bid_qty + m.total_ask_qty;
    if total > 0.0 {
        m.bid_ratio = m.total_bid_qty / total;
    }
    if m.best_bid > 0.0 && m.best_ask > 0.0 {
        m.mid_price = (m.best_bid + m.best_ask) / 2.0;
        m.spread = m.best_ask - m.best_bid;
        if m.mid_price > 0.0 {
            m.spread_bps = m.spread / m.mid_price * 10000.0;
        }
        m.valid = true;
    }
    m
}

pub fn format_spread_bps(bps: f64) -> String {
    if bps.abs() >= 10.0 { format!("{bps:.1}") } else { format!("{bps:.2}") }
}

/// A quantity of the book, short: 1.25K, 57.000, 0.0031.
pub fn format_order_qty(v: f64) -> String {
    if v >= 1e9 {
        format!("{:.2}B", v / 1e9)
    } else if v >= 1e6 {
        format!("{:.2}M", v / 1e6)
    } else if v >= 1e3 {
        format!("{:.2}K", v / 1e3)
    } else if v >= 100.0 {
        format!("{v:.1}")
    } else if v >= 0.01 {
        format!("{v:.3}")
    } else if v > 0.0 {
        format!("{v:.4}")
    } else {
        "0".into()
    }
}

/// The tests' book in place of the exchange's.
pub type BookFetch = Arc<dyn Fn(String, usize) -> BoxFuture<'static, anyhow::Result<market::OrderBook>> + Send + Sync>;

#[derive(Default)]
pub struct OrderBookState {
    pub symbol: String,
    pub book: market::OrderBook,
    pub loading: bool,
    pub err: String,
    pub generation: u64,
    pub stop: Option<Task>,
    pub fetch: Option<BookFetch>,
    /// 0 uses ORDER_BOOK_POLL_INTERVAL_MS; <0 fetches once (for synchronous
    /// tests).
    pub poll_every_ms: i64,
}

impl Model {
    /// The market as the panel's header names it: BTC/USDT, a perpetual with .P.
    pub fn order_book_symbol_name(&self, sym: &str) -> String {
        let (base, quote) = self.names(sym);
        let mut name = base + &suffix(&quote);
        if market::is_perp(sym) {
            name.push_str(".P");
        }
        name
    }

    pub fn sync_order_book(&mut self) {
        use std::time::Duration;
        if !self.set.order_book {
            self.stop_order_book();
            self.sync_books();
            return;
        }
        let symbol = self.active_cell().symbol.clone();
        let supported = market::supports_depth(&symbol);
        if self.ob.symbol == symbol && (self.ob.stop.is_some() || !supported) {
            return;
        }
        self.stop_order_book();
        self.ob.symbol.clone_from(&symbol);
        self.ob.book = market::OrderBook::default();
        self.ob.err.clear();
        if !supported { return; }
        self.ob.loading = true;
        if self.ob.fetch.is_none() && self.books_of(&symbol).is_some() {
            // Streamed whole: sync_books keeps its feed, which hands the panel
            // the top of the book as it changes.
            self.ob.stop = Some(Task::none());
            if let Some(f) = self.books.feeds.get(&symbol).filter(|f| f.rev != 0) {
                self.ob.book = f.top.clone();
                self.ob.loading = false;
            }
            self.sync_books();
            return;
        }
        let generation = self.ob.generation;
        let fetch = self.ob.fetch.clone();
        let interval = match self.ob.poll_every_ms {
            0 => ORDER_BOOK_POLL_INTERVAL_MS,
            n => n,
        };
        let (http, post) = (self.http.clone(), self.post());
        self.ob.stop = Some(self.spawn(async move {
            loop {
                let got = if let Some(fetch) = &fetch {
                    fetch(symbol.clone(), ORDER_BOOK_FETCH_LIMIT).await
                } else {
                    match tokio::time::timeout(Duration::from_secs(10), market::fetch_depth(&http, &symbol, ORDER_BOOK_FETCH_LIMIT)).await {
                        Ok(result) => result,
                        Err(e) => Err(e.into()),
                    }
                };
                post.post(move |m| {
                    if m.ob.generation != generation || !m.set.order_book { return; }
                    m.ob.loading = false;
                    match got {
                        Ok(book) => { m.ob.book = book; m.ob.err.clear(); }
                        Err(e) => m.ob.err = shorten(&err_text(&e), 120),
                    }
                });
                if interval < 0 { break; }
                tokio::time::sleep(Duration::from_millis(interval as u64)).await;
            }
        }));
    }

    /// Starts the panel's book over, a streamed one's stream too.
    pub fn refresh_order_book(&mut self) {
        if !self.set.order_book {
            return;
        }
        self.stop_order_book();
        self.books.feeds.remove(&self.ob.symbol);
        self.ob.symbol.clear();
        self.sync_order_book();
    }

    pub fn stop_order_book(&mut self) {
        self.ob.generation = self.ob.generation.wrapping_add(1);
        self.ob.stop = None;
        self.ob.loading = false;
    }
}
