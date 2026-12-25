//! mt5_feed.go: the MT5: markets of a MetaTrader 5 terminal, through its
//! bridge. Owner: feeds and caches.
//!
//! Ported by the lead: `mt5_feed`, `MT5_GUIDE`.

use rb_market as market;

use crate::model::Model;

pub const MT5_GUIDE: &str = "https://github.com/margbug01/OpenBar/tree/main/tools/mt5_bridge";

impl Model {
    pub fn mt5_feed(&self) -> market::MT5 {
        let base = std::env::var("OPENBAR_MT5_URL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| market::MT5_DEFAULT_BASE.into());
        market::MT5 { http: self.http.clone(), base }
    }
}
