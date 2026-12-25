//! ashare_source.go: the A shares' source and price adjustment. Owner: feeds
//! and caches.
//!
//! Ported by the lead: the options, `price_adjustment`,
//! `bar_prices_are_quotes`.

use rb_market as market;

use crate::{
    model::Model,
    style::{Choice, opt},
};

pub const ASHARE_SOURCE_OPTIONS: [Choice; 4] = [opt("", "自动"), opt("eastmoney", "东方财富"), opt("tencent", "腾讯行情"), opt("tdx", "通达信")];
pub const ADJUSTMENT_OPTIONS: [Choice; 3] = [opt("", "前复权"), opt("hfq", "后复权"), opt("raw", "不复权")];

impl Model {
    pub fn price_adjustment(&self, sym: &str, interval: &str) -> market::PriceAdjustment {
        let mut e = self.east.clone();
        e.adjustment = self.set.adjustment;
        let iv = market::parse_interval(interval).unwrap_or(market::Interval::new(0, 'm'));
        e.effective_adjustment(sym, iv)
    }

    pub fn bar_prices_are_quotes(&self, sym: &str, interval: &str) -> bool {
        !market::is_eastmoney(sym) || self.price_adjustment(sym, interval) == market::PriceAdjustment::None
    }
}
