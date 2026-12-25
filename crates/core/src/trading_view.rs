//! trading_view.go: the exchange accounts' dialog: profiles, queries, orders
//! and confirmation, what of it is logic. Owner: real trading.

use std::sync::Arc;

use rb_net::Http;
use rb_trading as trading;

use crate::{model::Model, spawn::Task};

/// An exchange client as the dialog uses it (Go's `tradingAPI`); tests give
/// their own.
#[async_trait::async_trait]
pub trait TradingApi: Send + Sync {
    async fn balances(&self) -> anyhow::Result<Vec<trading::Balance>>;
    async fn orders(&self, symbol: &str, history: bool) -> anyhow::Result<Vec<trading::Order>>;
    async fn positions(&self, symbol: &str) -> anyhow::Result<Vec<trading::Position>>;
    async fn account_leverages(&self, symbol: &str) -> anyhow::Result<Vec<trading::LeverageSetting>>;
    async fn position_mode(&self) -> anyhow::Result<String>;
    async fn place(&self, r: trading::OrderRequest) -> anyhow::Result<trading::Order>;
    async fn cancel(&self, o: &trading::Order) -> anyhow::Result<()>;
    async fn close(&self, p: &trading::Position) -> anyhow::Result<trading::Order>;
    async fn protect(&self, p: &trading::Position, stop_loss: &str, take_profit: &str) -> anyhow::Result<Vec<trading::Order>>;
}

pub type MakeClient = Arc<dyn Fn(trading::Config, Http) -> anyhow::Result<Arc<dyn TradingApi>> + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TradingIdentity {
    pub config: trading::Config,
    pub symbol: String,
    pub order_symbol: String,
    pub position_symbol: String,
    pub history: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TradeAction {
    pub kind: String,
    pub identity: TradingIdentity,
    pub request: trading::OrderRequest,
    pub order: trading::Order,
    pub position: trading::Position,
    pub sl: String,
    pub tp: String,
    pub display_amount: String,
    pub display_unit: String,
}

#[derive(Debug, Clone, Default)]
pub struct ReportItem<T> {
    pub head: bool,
    pub tr: T,
}

#[derive(Default)]
pub struct TradingState {
    pub open: bool,
    pub enabled: bool,
    pub busy: bool,
    pub config: trading::Config,
    pub profiles: Vec<trading::Config>,
    pub symbol: String,
    pub order_symbol: String,
    pub position_symbol: String,
    pub tab: String,
    pub history: bool,
    pub side: String,
    pub kind: String,
    pub amount: String,
    pub price: String,
    pub margin_mode: String,
    pub position_side: String,
    pub quantity_unit: String,
    pub sl: String,
    pub tp: String,
    pub balances: Vec<trading::Balance>,
    pub orders: Vec<trading::Order>,
    pub open_orders: Vec<trading::Order>,
    pub positions: Vec<trading::Position>,
    pub balance_done: bool,
    pub order_done: bool,
    pub open_order_done: bool,
    pub position_done: bool,
    pub auto_balance: bool,
    pub auto_orders: bool,
    pub auto_open_orders: bool,
    pub auto_positions: bool,
    pub balance_err: String,
    pub order_err: String,
    pub open_order_err: String,
    pub position_err: String,
    pub message: String,
    pub pending: Option<TradeAction>,
    /// The saved account a first 删除账户 asked about.
    pub deleting: String,
    pub identity: TradingIdentity,
    pub result_identity: TradingIdentity,
    pub generation: u64,
    pub operation: String,
    pub stop: Option<Task>,
    pub make_client: Option<MakeClient>,
}

/// Words the exchanges use and their Chinese.
pub const TRADE_WORDS: [(&str, &str); 16] = [
    ("buy", "买入"), ("sell", "卖出"), ("long", "多"), ("short", "空"), ("net", "单向"), ("both", "单向"),
    ("market", "市价"), ("limit", "限价"), ("cross", "全仓"), ("crossed", "全仓"), ("isolated", "逐仓"),
    ("stop_market", "止损市价"), ("take_market", "止盈市价"), ("stop_limit", "止损限价"), ("take_limit", "止盈限价"), ("tpsl", "止盈止损"),
];

impl Model {
    // HOOK(real trading): port stopTrading (trading_view.go).
    pub fn stop_trading(&mut self) {
        self.trading.stop = None;
    }

    // HOOK(real trading): port syncTradingIdentity (trading_view.go).
    pub fn sync_trading_identity(&mut self) {}

    // HOOK(real trading): port autoRefreshTradeTab (trading_view.go).
    pub fn auto_refresh_trade_tab(&mut self, _kind: &str) {}
}
