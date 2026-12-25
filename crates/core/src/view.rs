//! view.go: the window's sizes and what of its top bar, headline and legend is
//! computed. Owner: chart math.
//!
//! Ported by the lead: the constants, `SortBy`, `BarFit`, `last_price`,
//! `fresher_than_quote`.

use rb_market as market;
use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{model::Model, tabs::TAB_BAR_HEIGHT};

/// The toolbar's, under the tabs.
pub const TITLE_BAR_HEIGHT: f32 = 44.0;
/// The strip's grey between the toolbar and the panels, and between two of
/// them.
pub const PANEL_GAP: f32 = 4.0;
pub const PANEL_ROUND: f32 = 8.0;
pub const TOP_CHROME: f32 = TAB_BAR_HEIGHT + TITLE_BAR_HEIGHT + PANEL_GAP;
/// The watchlist's column on the right, as it starts, and as narrow and wide
/// as it drags.
pub const WATCH_W: f32 = 380.0;
pub const WATCH_MIN_W: f32 = 280.0;
pub const WATCH_MAX_W: f32 = 640.0;
/// The charts beside it at the narrowest.
pub const CHART_MIN_W: f32 = 360.0;
/// The market's detail under the watchlist, as low and high as it drags.
pub const DETAIL_MIN_H: f32 = 120.0;
pub const DETAIL_MAX_H: f32 = 320.0;
/// Its band under the charts at the lowest.
pub const WATCH_MIN_H: f32 = 120.0;
/// A market's row in the band at the narrowest.
pub const WATCH_CELL_W: f32 = 300.0;
/// The strip a folded column leaves, and the button on its edge.
pub const WATCH_FOLD_W: f32 = 14.0;
/// The charts over the band at the lowest.
pub const CHART_MIN_H: f32 = 200.0;
/// Points a wheel notch scrolls on Windows: 3 lines of 33.
pub const NOTCH: f32 = 99.0;
pub const ZOOM_PER_NOTCH: f32 = 1.12;
/// Points dragged down the price axis to widen the prices e times.
pub const AXIS_DRAG: f32 = 150.0;
pub const PRICE_COL_W: f32 = 84.0;
pub const AMOUNT_COL_W: f32 = 72.0;
pub const PCT_COL_W: f32 = 56.0;
pub const WATCH_REMOVE_PAD: f32 = 22.0;
pub const QUOTE_ROW_H: f32 = 44.0;
pub const DRAG_ROOM: f32 = 80.0;
pub const SEARCH_PEEK: usize = 4;
pub const SEARCH_WHOLE: usize = 100;
/// How much the top bar folds: its words, into more, into the starred.
pub const FOLD_WORDS: usize = 1;
pub const FOLD_MORE: usize = 2;
pub const FOLD_STARRED: usize = 3;

/// How much the top bar folds to fit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarFit {
    pub fold: usize,
    pub shown: usize,
    pub need: [f32; FOLD_STARRED + 1],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SortBy {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub col: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub desc: bool,
}

/// The chart's market's last price as the top bar and the detail show it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LastPrice {
    pub last: f64,
    /// The price the move counts from (the day's open or the last close).
    pub from: f64,
    pub chg: f64,
    pub ok: bool,
    pub moved: bool,
}

impl Model {
    /// The market's now, in a replay too.
    pub fn last_price(&self) -> LastPrice {
        let Some(c) = self.c() else { return LastPrice::default() };
        let q = self.quotes.get(&c.symbol);
        let has_q = q.is_some();
        let q = q.cloned().unwrap_or_default();
        let (mut last, mut ok) = (q.last, has_q);
        if let Some(b) = c.live().last()
            && self.bar_prices_are_quotes(&c.symbol, &c.interval)
            && (!has_q || self.fresher_than_quote(b))
        {
            (last, ok) = (b.c, true);
        }
        let chg = self.change(&c.symbol, &q);
        LastPrice { last, from: q.last / (1.0 + chg.unwrap_or(0.0)), chg: chg.unwrap_or(0.0), ok, moved: chg.is_some() && has_q }
    }

    /// Whether `b`, the chart's newest bar, is closer to the moment than the
    /// market's quote: in the regular hours only, not once they are over. A
    /// CME future's regular hours stop at 16:15; a US stock's last hour leaves
    /// out the closing auction, and its pre-market's and after-hours' bars are
    /// not its regular price.
    pub fn fresher_than_quote(&self, b: &Bar) -> bool {
        let Some(c) = self.c() else { return false };
        if !self.bar_prices_are_quotes(&c.symbol, &c.interval) || self.rth() {
            return false;
        }
        if !market::is_us_stock(&c.symbol) {
            return true;
        }
        if self.ext_quote(&c.symbol).is_some() {
            return false;
        }
        self.interval_ms() >= 86_400_000 || market::us_session(b.t) == market::Session::Regular
    }
}
