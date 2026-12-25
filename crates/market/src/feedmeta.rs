//! Where a market's prices come from and how late they are (feedmeta.go).

use std::time::Duration;

use crate::{
    biquote::is_biquote, cnfutures::is_cn_future, exchange::exchange_of, exness::is_exness, instrument::{instrument_of, is_yahoo},
    listed::is_eastmoney, moex::is_moex, mt5::is_mt5, oanda::is_oanda, psx::is_psx, tadawul::is_tadawul,
};

/// For the badge beside the chart's status: "Yahoo Finance", 15 minutes
/// (#136).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FeedMeta {
    /// The data source's name, "东方财富" read in the language shown.
    pub source: &'static str,
    /// 0: as they trade.
    pub delay: Duration,
}

/// A market's from Twelve Data with the user's key: as it trades.
pub const TWELVE_META: FeedMeta = FeedMeta { source: "Twelve Data", delay: Duration::ZERO };

/// Where `id`'s prices come from by default, the free sources: Yahoo, late by
/// the market's delay (the CME's 10 minutes; Cboe's, the LSE's, B3's and
/// Europe's 15; Seoul's and Tokyo's 20; the Nikkei 225's and the dollar
/// index's 30), the PSX's Data Portal 5, the Moscow Exchange's shares from ISS
/// 15, the Saudi Exchange's from CNBC 15, and the others as they trade.
pub fn feed_meta_of(id: &str) -> FeedMeta {
    let of = |source| FeedMeta { source, delay: Duration::ZERO };
    let late = |source| FeedMeta { source, delay: instrument_of(id).map_or(Duration::ZERO, |i| i.delay) };
    if is_yahoo(id) {
        late("Yahoo Finance")
    } else if is_eastmoney(id) {
        of("东方财富")
    } else if is_cn_future(id) {
        of("信易科技（天勤）")
    } else if is_oanda(id) {
        of("OANDA")
    } else if is_biquote(id) {
        of("Biquote")
    } else if is_exness(id) {
        of("Exness")
    } else if is_mt5(id) {
        of("MT5")
    } else if is_psx(id) {
        late("PSX Data Portal")
    } else if is_moex(id) {
        late("MOEX ISS")
    } else if is_tadawul(id) {
        late("CNBC")
    } else {
        of(exchange_of(id).map_or("", |ex| ex.name))
    }
}
