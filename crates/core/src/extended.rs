//! extended.go: US stocks' pre-market and after-hours prices. Owner: chart
//! math.

use std::{collections::HashMap, time::Duration};

use rb_market as market;

use crate::{model::Model, style::Color};

pub const PRE_COLOR: Color = Color::rgb(0xfb, 0x8c, 0x00);
pub const POST_COLOR: Color = Color::rgb(0x29, 0x62, 0xff);

#[derive(Debug, Clone, Default)]
pub struct ExtState {
    pub q: market::ExtQuote,
    pub ok: bool,
    pub asked: i64,
}

/// The watchlist's, for its Ext column.
#[derive(Debug, Clone, Default)]
pub struct WatchExt {
    pub quotes: HashMap<String, market::ExtQuote>,
    pub asked: i64,
    /// Those asked, joined.
    pub syms: String,
}

impl Model {
    /// Whether the chart shows a US stock with its extended hours.
    pub fn eth(&self) -> bool {
        self.set.stocks_eth && market::is_us_stock(&self.active_cell().symbol) && self.interval_ms() < 86_400_000
    }

    /// Asks, a minute apart, for the pre-market or after-hours price of a US
    /// stock on the chart.
    pub fn ask_extended(&mut self, sym: &str) {
        if !market::is_us_stock(sym) {
            return;
        }
        let now = self.now();
        let e = self.ext.entry(sym.to_string()).or_default();
        if e.asked > 0 && now - e.asked < 60_000 {
            return;
        }
        e.asked = now;
        let (y, post, sym) = (self.yahoo.clone(), self.post.clone(), sym.to_string());
        self.spawn(async move {
            let Ok(Ok(got)) = tokio::time::timeout(Duration::from_secs(20), y.extended(&sym)).await else { return };
            post.post(move |m| {
                let e = m.ext.entry(sym).or_default();
                (e.q, e.ok) = (got.unwrap_or_default(), got.is_some());
            });
        })
        .detach();
    }

    /// Asks for the watchlist's US stocks' pre-market or after-hours moves,
    /// all at once, again when a minute has passed or the stocks changed,
    /// while the column shows.
    pub fn ask_watch_ext(&mut self) {
        if self.set.watch_cols.iter().any(|p| p.key == "ext" && p.hidden) {
            return;
        }
        let us: Vec<String> = self.watched_symbols().into_iter().filter(|s| market::is_us_stock(s)).collect();
        let key = us.join(",");
        let now = self.now();
        if us.is_empty() || (key == self.watch_ext.syms && now - self.watch_ext.asked < 60_000) {
            return;
        }
        (self.watch_ext.asked, self.watch_ext.syms) = (now, key);
        let (tv, post) = (self.tv.clone(), self.post.clone());
        let at = chrono::DateTime::from_timestamp_millis(now).unwrap_or_default();
        self.spawn(async move {
            let Ok(Ok(got)) = tokio::time::timeout(Duration::from_secs(20), tv.extended(&us, at)).await else { return };
            post.post(move |m| {
                m.watch_ext.quotes = got;
                m.refresh_watch();
            });
        })
        .detach();
    }

    /// `sym`'s pre-market or after-hours price, while there is one.
    pub fn ext_quote(&self, sym: &str) -> Option<market::ExtQuote> {
        self.ext.get(sym).filter(|e| e.ok && e.q.base > 0.0).map(|e| e.q)
    }
}
