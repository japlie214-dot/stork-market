//! real_stats.go: the live account's statistics from its order history.
//! Owner: replay and paper.

use std::collections::HashMap;

use crate::model::Model;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RealClosedTrade {
    pub order_id: String,
    pub symbol: String,
    pub side: String,
    pub open_price: f64,
    pub close_price: f64,
    pub qty: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub close_time: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RealStats {
    pub initial: f64,
    pub equity: f64,
    pub realized_pnl: f64,
    pub unrealized: f64,
    pub net_pnl: f64,
    pub net_pct: f64,
    pub total_trades: usize,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub max_drawdown: f64,
    pub equity_curve: Vec<f64>,
    pub closed: Vec<RealClosedTrade>,
    pub pnl_by_order: HashMap<String, f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RealLot {
    pub price: f64,
    pub qty: f64,
}

impl Model {}
