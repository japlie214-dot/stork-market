//! The traits of a market data source (Feed, Crypto, Funder) and of what some
//! sources can do besides, which Go finds by type assertion. A [`Feed`]'s
//! `quoter()`, `trade_feed()` and the like answer `None` unless it can.

use std::any::Any;

use async_trait::async_trait;

use crate::{
    binance::{Symbol, Ticker},
    book::Book,
    derivs::{ForceOrder, OpenInterest},
    instrument::Instrument,
    market::Bar,
    perp::Funding,
    trades::Trade,
};

/// Each update of a bar: the bar, whether it has closed, and the source's
/// event time in Unix ms.
pub type OnBar<'a> = &'a mut (dyn FnMut(Bar, bool, i64) + Send);
pub type OnTicker<'a> = &'a mut (dyn FnMut(Ticker) + Send);
pub type OnTrade<'a> = &'a mut (dyn FnMut(Trade) + Send);
/// The book must not be kept: it changes after the call.
pub type OnBook<'a> = &'a mut (dyn FnMut(&Book) + Send);
pub type OnForceOrder<'a> = &'a mut (dyn FnMut(ForceOrder) + Send);

/// Where a market's bars and quotes come from: Binance for its spot pairs and
/// its perpetuals, Yahoo for CME futures and US stocks.
///
/// Dropping a future stops it; `stream` and `watch` end only with an error.
#[async_trait]
pub trait Feed: Send + Sync {
    /// Up to `limit` bars opening at or before `end` (Unix ms, 0 for now),
    /// oldest first.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>>;
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()>;
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>>;
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()>;

    /// For the places that need the concrete type (Go's `feed.(market.Yahoo)`).
    /// Every impl is `{ self }`. On a `Box<dyn Feed>` call `(**b).as_any()`.
    fn as_any(&self) -> &dyn Any;

    /// The bars a chart opens with; a caching feed shows `preview` while it
    /// fetches the rest.
    async fn initial_klines(&self, symbol: &str, interval: &str, limit: usize, preview: &mut (dyn FnMut(Vec<Bar>) + Send)) -> anyhow::Result<Vec<Bar>> {
        let _ = preview;
        self.klines(symbol, interval, 0, limit).await
    }
    /// Bars before `before` kept on this computer; none unless the feed caches.
    async fn cached_history_before(&self, symbol: &str, interval: &str, before: i64) -> Vec<Bar> {
        let _ = (symbol, interval, before);
        Vec::new()
    }

    fn crypto(&self) -> Option<&dyn Crypto> {
        None
    }
    fn funder(&self) -> Option<&dyn Funder> {
        None
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        None
    }
    fn searcher(&self) -> Option<&dyn Searcher> {
        None
    }
    fn book_streamer(&self) -> Option<&dyn BookStreamer> {
        None
    }
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        None
    }
    fn deriv_source(&self) -> Option<&dyn DerivSource> {
        None
    }
    fn liq_source(&self) -> Option<&dyn LiqSource> {
        None
    }
}

/// A feed of a crypto exchange's spot pairs or of its perpetuals: a [`Feed`]
/// that also lists every market it has, for the search.
#[async_trait]
pub trait Crypto: Feed {
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>>;
}

/// Tells a perpetual's mark price and funding.
#[async_trait]
pub trait Funder: Send + Sync {
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding>;
    /// How many hours apart funding is settled; 0 where the exchange does not
    /// tell.
    async fn funding_hours(&self, symbol: &str) -> anyhow::Result<f64> {
        let _ = symbol;
        Ok(0.0)
    }
}

/// Prices of many markets asked for once.
#[async_trait]
pub trait Quoter: Send + Sync {
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>>;
}

/// Finds markets by a search.
#[async_trait]
pub trait Searcher: Send + Sync {
    async fn search(&self, query: &str) -> anyhow::Result<Vec<Instrument>>;
}

/// Streams a market's whole order book.
#[async_trait]
pub trait BookStreamer: Send + Sync {
    async fn stream_book(&self, symbol: &str, f: OnBook<'_>) -> anyhow::Result<()>;
}

/// Has a market's every trade, which the footprint chart is made of.
#[async_trait]
pub trait TradeFeed: Send + Sync {
    async fn trades_before(&self, symbol: &str, before_id: i64) -> anyhow::Result<Vec<Trade>>;
    async fn trades_from(&self, symbol: &str, from_id: i64) -> anyhow::Result<Vec<Trade>>;
    async fn stream_trades(&self, symbol: &str, f: OnTrade<'_>) -> anyhow::Result<()>;
    /// A past UTC day's trades, from the daily archive: `NoArchive` for a day
    /// not yet published.
    async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()>;
}

/// Where a perpetual's derivatives data comes from.
#[async_trait]
pub trait DerivSource: Feed + Funder {
    async fn open_interest(&self, symbol: &str) -> anyhow::Result<OpenInterest>;
    async fn open_interest_hist(&self, symbol: &str, period: &str, end: i64, limit: usize) -> anyhow::Result<Vec<OpenInterest>>;
}

/// Where a perpetual's liquidations come from.
#[async_trait]
pub trait LiqSource: Send + Sync {
    async fn stream_force_orders(&self, symbol: &str, f: OnForceOrder<'_>) -> anyhow::Result<()>;
}

/// What takes over from Yahoo when it fails (backup.rs).
#[async_trait]
pub trait YahooBackup: Feed + Quoter + Searcher {
    fn has(&self, id: &str) -> bool;
}
