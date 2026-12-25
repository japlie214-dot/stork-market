//! Turns quote and exchange APIs into one candle shape (the Go `market`
//! package).
//!
//! Every module's items are re-exported here: `rb_market::{Bar, Feed, Binance}`.

// The shared modules.
pub mod adjustment;
pub mod analyst;
pub mod ashare;
pub mod binance;
pub mod book;
pub mod depth;
pub mod derivs;
pub mod exchange;
pub mod feed;
pub mod feedmeta;
pub mod icons;
pub mod instrument;
pub mod interval;
pub mod listed;
pub mod market;
pub mod perp;
pub mod rest;
pub mod snapshot;
pub mod spot;
pub mod trades;
pub mod usdir;
pub mod ws;
pub mod zhnames;

// The providers.
pub mod archive;
pub mod backup;
pub mod biquote;
pub mod biquote_signalr;
pub mod bitget;
pub mod bitstamp;
pub mod bvb;
pub mod bybit;
pub mod cnfutures;
pub mod deribit;
pub mod eastfeed;
pub mod eastmoney;
pub mod europe;
pub mod exness;
pub mod gate;
pub mod gatecoins;
pub mod hyperliquid;
pub mod mexc;
pub mod mexcperp;
pub mod moex;
pub mod mt5;
pub mod nsedir;
pub mod oanda;
pub mod psx;
pub mod tadawul;
pub mod tdx;
pub mod tdx_history;
pub mod tdx_quotes;
pub mod tencent;
pub mod tqsdk;
pub mod tvscan;
pub mod twelvedata;
pub mod yahoo;

#[cfg(test)]
pub(crate) mod testutil;

#[allow(unused_imports)]
pub use {
    adjustment::*, archive::*, ashare::*, backup::*, binance::*, biquote::*, biquote_signalr::*, bitget::*, bitstamp::*, book::*,
    bvb::*, bybit::*, cnfutures::*, depth::*, deribit::*, derivs::*, eastfeed::*, eastmoney::*, europe::*, exchange::*, exness::*,
    feed::*, feedmeta::*, gate::*, gatecoins::*, hyperliquid::*, icons::*, instrument::*, interval::*, listed::*, market::*, mexc::*,
    mexcperp::*, moex::*, mt5::*, nsedir::*, oanda::*, perp::*, psx::*, rest::*, snapshot::*, spot::*, tadawul::*, tdx::*,
    tdx_history::*, tdx_quotes::*, tencent::*, tqsdk::*, trades::*, tvscan::*, twelvedata::*, usdir::*, ws::*, yahoo::*, zhnames::*,
};
