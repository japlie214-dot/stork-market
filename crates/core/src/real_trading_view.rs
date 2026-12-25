//! real_trading_view.go: the live toolbar's levels and sizing, what of them is
//! logic. Owner: real trading.

use rb_trading as trading;

use crate::model::Model;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RealLevel {
    pub revision: u64,
    pub key: String,
    pub label: String,
    pub kind: String,
    /// "sl" = stop loss (red), "tp" = take profit (green).
    pub tone: String,
    pub price: f64,
    pub y: f32,
    pub position: trading::Position,
    pub order: trading::Order,
}

/// Used for percentage sizing when neither an open position nor the
/// exchange's account setting could be read; the UI labels it as a fallback.
pub const DEFAULT_REAL_LEVERAGE: f64 = 10.0;
/// The live toolbar opens in percentage mode at 50% of available funds.
pub const DEFAULT_REAL_SIZE_MODE: &str = "percent";
pub const DEFAULT_REAL_SIZE_PCT: f64 = 0.5;
/// The share-of-funds choices on the live toolbar.
pub const REAL_SIZES: [f64; 5] = [0.1, 0.25, 0.5, 0.8, 1.0];

impl Model {}
