//! real_trading.go: live orders on the connected account: identity, sizing,
//! review, confirmation, protection and unknown outcomes. Owner: real trading.
//!
//! Real money: confirmation is required exactly where Go requires it.
//!
//! Ported by the lead: the types, `real_stop_scope`, `preset_of`,
//! `remember_real_stops`, `remember_real_size` (saved with the settings). The
//! other methods are calls the lead's code makes: port them.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use rb_trading as trading;
use serde::{Deserialize, Serialize};

use crate::{
    model::Model,
    real_trading_view::RealLevel,
    settings::{NotifySettings, RealSizePreset, RealStopPreset},
    spawn::Task,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RealIdentity {
    pub config: trading::Config,
    pub symbol: String,
    pub chart: String,
}

/// Reports the exchange result to the run that mirrored an order. It runs on
/// the UI thread; a run only counts an order that was actually submitted, and
/// records the reason when it was not.
pub type AutoDone = Arc<dyn Fn(&mut Model, Option<&anyhow::Error>, &str) + Send + Sync>;

#[derive(Clone, Default)]
pub struct RealAction {
    pub kind: String,
    pub identity: RealIdentity,
    pub request: trading::OrderRequest,
    pub position: trading::Position,
    pub order: trading::Order,
    pub old: Vec<trading::Order>,
    pub sl: String,
    pub tp: String,
    pub size_note: String,
    pub covered: HashMap<String, String>,
    /// Mirrored from a strategy signal, for the alert text.
    pub auto: bool,
    /// Stable run identity, for callbacks after an account edit.
    pub run_id: String,
    pub run_key: String,
    pub strategy: String,
    pub interval: String,
    /// The frozen notification settings of the run that mirrored this order.
    /// Manual orders, and runs that never saved their own copy, use the global
    /// settings instead.
    pub notify: NotifySettings,
    pub notify_custom: bool,
    pub auto_done: Option<AutoDone>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RealProtectionIntent {
    pub profile: String,
    pub symbol: String,
    #[serde(rename = "ClientID")]
    pub client_id: String,
    #[serde(rename = "OrderID")]
    pub order_id: String,
    pub side: String,
    pub position_side: String,
    pub margin_mode: String,
    pub amount: String,
    pub observed: String,
    pub target_observed: String,
    #[serde(rename = "SL")]
    pub sl: String,
    #[serde(rename = "TP")]
    pub tp: String,
    pub protected: String,
    pub target: String,
    #[serde(rename = "SLID")]
    pub sl_id: String,
    #[serde(rename = "TPID")]
    pub tp_id: String,
    pub state: String,
    pub error: String,
    /// Go's time.Time (RFC3339).
    pub created: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RealOperation {
    /// Go's time.Time (RFC3339).
    pub at: String,
    pub profile: String,
    pub symbol: String,
    pub kind: String,
    #[serde(rename = "IDs")]
    pub ids: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RealJournal {
    pub intents: Vec<RealProtectionIntent>,
    pub operations: Vec<RealOperation>,
}

/// The toolbar and account of live trading (Go's `realTradingState`).
#[derive(Default)]
pub struct RealTradingState {
    pub on: bool,
    pub report_open: bool,
    pub writing: bool,
    pub querying: bool,
    pub config: trading::Config,
    pub symbol: String,
    pub chart: String,
    pub kind: String,
    pub amount: String,
    pub price: String,
    pub sl: String,
    pub tp: String,
    pub position_side: String,
    pub margin_mode: String,
    pub quantity_unit: String,
    /// net / hedge, read from the exchange.
    pub position_mode: String,
    pub kinds: bool,
    pub stops: bool,
    pub orders_menu: bool,
    pub entry_stops_menu: bool,
    /// "fixed" or "percent".
    pub size_mode: String,
    pub size_pct_text: String,
    pub size_menu: bool,
    pub leverage_menu: bool,
    pub size_pct: f64,
    pub balances: Vec<trading::Balance>,
    pub positions: Vec<trading::Position>,
    pub account_leverages: Vec<trading::LeverageSetting>,
    pub orders: Vec<trading::Order>,
    pub history: Vec<trading::Order>,
    pub balance_err: String,
    pub position_err: String,
    pub order_err: String,
    pub history_err: String,
    pub message: String,
    pub mapping_err: String,
    pub updated: i64,
    pub history_at: i64,
    pub leverage_at: i64,
    /// Manual order awaiting confirmation.
    pub pending: Option<RealAction>,
    /// Strategy order awaiting submission; never shares the manual dialog.
    pub auto_pending: Option<RealAction>,
    pub editing: Option<trading::Position>,
    pub identity: RealIdentity,
    pub generation: u64,
    pub poll_stop: Option<Task>,
    pub query_stop: Option<Task>,
    pub guard_stop: Option<Task>,
    pub guard_busy: bool,
    pub guard_next: usize,
    pub journal_err: String,
    pub journal: RealJournal,
    pub journal_loaded: bool,
    pub rebind: bool,
    /// Tests stop the timer loops and drive them by hand (Go's `schedule`).
    pub manual_schedule: bool,
    pub levels: Vec<RealLevel>,
    pub revision: u64,
}

/// Keys toolbar presets by venue and native symbol: two accounts on the same
/// exchange and market share a symbol's settings, while another contract or
/// exchange never borrows them.
pub fn real_stop_scope(id: &RealIdentity) -> String {
    if id.symbol.is_empty() {
        return String::new();
    }
    format!("{}|{}|{}", id.config.exchange, id.config.market, id.symbol)
}

/// The preset kept under `key`. A Gate spot pair's (BTC_USDT) was kept without
/// the underscore up to v0.20.4.
pub fn preset_of<T: Clone + Default>(presets: &BTreeMap<String, T>, key: &str) -> T {
    presets.get(key).or_else(|| presets.get(&key.replace('_', ""))).cloned().unwrap_or_default()
}

impl Model {
    /// Saves the values shown on the toolbar under the bound symbol.
    /// `current()` calls it before serialising settings, so a chart switch
    /// (which saves first) cannot strand the old symbol's levels.
    pub fn remember_real_stops(&mut self) {
        let s = &self.real;
        let key = real_stop_scope(&s.identity);
        if key.is_empty() {
            return;
        }
        let preset = RealStopPreset { sl: s.sl.trim().into(), tp: s.tp.trim().into() };
        self.set.real_stop_presets.insert(key, preset);
    }

    /// Puts the toolbar's size setting under the bound venue and symbol, as
    /// [`Model::remember_real_stops`].
    pub fn remember_real_size(&mut self) {
        let s = &self.real;
        let key = real_stop_scope(&s.identity);
        if key.is_empty() {
            return;
        }
        let preset = RealSizePreset { size_mode: s.size_mode.clone(), amount: s.amount.trim().into(), size_pct: s.size_pct };
        self.set.real_size_presets.insert(key, preset);
    }

    // HOOK(real trading): port resumeRealTradingProtection (real_trading.go).
    pub fn resume_real_trading_protection(&mut self) {}

    // HOOK(real trading): port shutdownRealTrading (real_trading.go).
    pub fn shutdown_real_trading(&mut self) {
        self.real.poll_stop = None;
        self.real.query_stop = None;
        self.real.guard_stop = None;
    }
}
