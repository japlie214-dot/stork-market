//! strategy_live.go: a strategy's signals mirrored onto an account. Owner:
//! strategy live.
//!
//! Signals are backtest events on closed bars; only newly closed bars' signals
//! are mirrored. Nothing here persists an armed session: a restart always needs
//! the user to arm a run again.
//!
//! The one account there is is the paper account ([`PaperBroker`]). This path
//! reaches an account only through [`AutoBroker`], so a real one could be added
//! behind it later; none is, and nothing here builds an exchange order.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use rb_lang::{t, tf};
use rb_pine::StrategySignal;
use serde::{Deserialize, Serialize};

use crate::{model::Model, spawn::Task, strategy_runs::AutoOrderLog};

#[path = "paper_auto.rs"]
mod paper_auto;
#[path = "strategy_signal.rs"]
mod signal;
#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;

pub use paper_auto::{PAPER_ACCOUNT_ID, PaperBroker};

/// How often armed runs are looked at.
pub const AUTO_POLL_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// How long the poll may go quiet before the bridge stops trusting its cursor:
/// the machine slept.
pub const AUTO_POLL_GAP_MS: i64 = 10_000;
/// How long after its bar closed a signal may still be sent, while the account
/// refreshes between the orders of one bar.
pub const AUTO_SIGNAL_LIFE_MS: i64 = 60_000;
/// Bounds the "wait for the position to disappear" guard. A failing position
/// query must not leave a run silently idle forever.
pub const AUTO_CLOSE_GUARD_TIMEOUT_MS: i64 = 90_000;
/// Pending records are real audit rows, but they are not confirmed orders.
pub const AUTO_PENDING_PREFIX: &str = "待确认：";

/// The starting message template. contracts and positionSize use the
/// account-sized amount: a copy bot reading the alert must order what the
/// available balance can fund.
pub const DEFAULT_SIGNAL_MESSAGE: &str = r#"{"action":"{{strategy.order.action}}","symbol":"{{ticker}}","time":"{{timenow}}","price":"{{close}}","positionSize":"{{live_position_size}}","prevMarketPosition":"{{strategy.prev_market_position}}","contracts":"{{live_amount}}","marketPosition":"{{strategy.market_position}}"}"#;
pub const SIGNAL_PLACEHOLDERS: &str = "{{strategy.order.action}} {{ticker}} {{exchange}} {{interval}} {{close}} {{price}} {{time}} {{timenow}} {{timestamp}} {{strategy}} {{signal}} {{id}} {{strategy.order.id}} {{live_amount}} {{live_position_size}} {{strategy.order.contracts}} {{strategy.position_size}} {{strategy.market_position}} {{strategy.market_position_size}} {{strategy.prev_market_position}} {{strategy.prev_market_position_size}} {{sl}} {{tp}}";

/// An account a run can trade on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoAccount {
    pub id: String,
    pub name: String,
    /// What a signal message's {{exchange}} says.
    pub exchange: String,
}

/// What an account holds in one market on one side.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoPosition {
    /// +1 long, -1 short.
    pub side: i64,
    pub qty: f64,
    pub entry: f64,
    pub mark: f64,
}

/// One order a run asks its account for: a market order. A close names the
/// side of the position it closes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoOrder {
    pub client_id: String,
    pub account_id: String,
    /// The account's own name of the market.
    pub symbol: String,
    pub side: i64,
    pub qty: f64,
    /// The price now, 0 unknown.
    pub price: f64,
    /// Protective prices, 0 for none.
    pub sl: f64,
    pub tp: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AutoError {
    /// The account refused: nothing happened.
    Rejected(String),
    /// The write may or may not have happened.
    Unknown { client_id: String, message: String },
}

impl AutoError {
    pub fn message(&self) -> &str {
        match self {
            AutoError::Rejected(m) | AutoError::Unknown { message: m, .. } => m,
        }
    }
}

pub type AutoDone = Box<dyn FnOnce(&mut Model, Result<(), AutoError>) + Send>;
/// Whether the order of a client id is at the account, or why that is unknown.
pub type AutoFound = Box<dyn FnOnce(&mut Model, Result<bool, String>) + Send>;

/// An account runs trade on. The paper account answers at once; a real one
/// would answer later through [`Model::post`].
pub trait AutoBroker: Send + Sync {
    /// The accounts, the default first.
    fn accounts(&self, m: &Model) -> Vec<AutoAccount>;
    /// The account's name of the chart's market, or why it cannot trade it.
    fn symbol(&self, account: &str, chart: &str) -> Result<String, String>;
    /// Why a new position must wait: the balance is missing or stale.
    fn wait_reason(&self, _m: &Model, _account: &str) -> Option<String> {
        None
    }
    /// Whether a write is in flight.
    fn busy(&self, _m: &Model) -> bool {
        false
    }
    /// Asks for the account's data again where it is old.
    fn refresh(&self, _m: &mut Model, _account: &str) {}
    fn positions(&self, m: &Model, account: &str, symbol: &str) -> Vec<AutoPosition>;
    /// The ids of the protective orders of the position on `side`.
    fn protective_orders(&self, _m: &Model, _account: &str, _symbol: &str, _side: i64) -> Vec<String> {
        Vec::new()
    }
    /// The ids of the open orders in the market.
    fn open_orders(&self, _m: &Model, _account: &str, _symbol: &str) -> Vec<String> {
        Vec::new()
    }
    fn order_error(&self, _m: &Model, _account: &str) -> Option<String> {
        None
    }
    /// The quantity of an entry and how it was worked out.
    fn size(&self, m: &Model, account: &str, symbol: &str, price: f64, cfg: &AutoRunCfg) -> Result<(f64, String), String>;
    fn entry(&self, m: &mut Model, order: AutoOrder, done: AutoDone);
    fn close(&self, m: &mut Model, order: AutoOrder, done: AutoDone);
    fn lookup(&self, m: &mut Model, account: &str, symbol: &str, client_id: &str, done: AutoFound);
    /// The base units one unit of quantity stands for, where known.
    fn face(&self, _symbol: &str) -> Option<f64> {
        Some(1.0)
    }
}

/// The configuration captured when a run is armed. Every run trades with its
/// own size, protection and account: changing the settings dialog never
/// retargets a run that is already live.
#[derive(Debug, Clone, Default)]
pub struct AutoRunCfg {
    pub size_mode: String,
    pub size_pct: f64,
    pub amount: String,
    pub sl: String,
    pub tp: String,
    pub allow_short: bool,
    pub max_orders: i64,
    pub account: AutoAccount,
    // Notification and signal-alert settings are frozen per run too, so
    // editing another run or the global dialog cannot change where this run's
    // alerts go after it is armed.
    /// The run has saved its own notification settings.
    pub notify_custom: bool,
    pub notify_on: bool,
    pub notify_webhook: String,
    /// The run has saved its own signal-alert settings.
    pub alert_custom: bool,
    pub signal_hook: bool,
    pub signal_webhook: String,
    pub signal_message: String,
}

fn no(v: &bool) -> bool {
    !*v
}
fn zf(v: &f64) -> bool {
    *v == 0.0
}
fn zi(v: &i64) -> bool {
    *v == 0
}

/// One strategy run's editable parameters. Only the account ID is stored; a run
/// armed with it freezes the account in its own [`AutoRunCfg`] at arm time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoRunSettings {
    #[serde(rename = "SizeMode", skip_serializing_if = "String::is_empty")]
    pub size_mode: String,
    #[serde(rename = "SizePct", skip_serializing_if = "zf")]
    pub size_pct: f64,
    #[serde(rename = "Amount", skip_serializing_if = "String::is_empty")]
    pub amount: String,
    #[serde(rename = "SL", skip_serializing_if = "String::is_empty")]
    pub sl: String,
    #[serde(rename = "TP", skip_serializing_if = "String::is_empty")]
    pub tp: String,
    #[serde(rename = "AllowShort", skip_serializing_if = "no")]
    pub allow_short: bool,
    #[serde(rename = "MaxOrders", skip_serializing_if = "zi")]
    pub max_orders: i64,
    #[serde(rename = "AccountID", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(rename = "NotifyOn", skip_serializing_if = "no")]
    pub notify_on: bool,
    #[serde(rename = "NotifyWebhook", skip_serializing_if = "String::is_empty")]
    pub notify_webhook: String,
    #[serde(rename = "SignalHook", skip_serializing_if = "no")]
    pub signal_hook: bool,
    #[serde(rename = "SignalWebhook", skip_serializing_if = "String::is_empty")]
    pub signal_webhook: String,
    #[serde(rename = "SignalMessage", skip_serializing_if = "String::is_empty")]
    pub signal_message: String,
}

#[derive(Debug, Clone, Default)]
pub struct AutoTradeRuntime {
    /// Stable identity of the binding; survives key changes from editing the
    /// account.
    pub run_id: String,
    /// Unique id: indID|symbol|interval|accountID.
    pub key: String,
    /// Distinguishes a restarted run from an older in-flight request.
    pub session: String,
    /// Account selected for this run; blank migrates to the default.
    pub account_id: String,
    /// Strategy indicator id this run follows.
    pub ind_id: i64,
    /// The account's symbol of `symbol`, for orders.
    pub native: String,
    /// Frozen parameters and account for this run.
    pub cfg: AutoRunCfg,
    /// Per-run settings for the next arm; `None` uses the global settings.
    pub edit: Option<AutoRunSettings>,
    /// Inline editor shown in the manager.
    pub edit_open: bool,
    /// Editor's working copy; cancelled edits never touch `edit`.
    pub edit_draft: AutoRunSettings,
    /// Max-orders text input in the inline editor.
    pub edit_max: String,
    /// Ambiguous write; reconciled when the account can be asked.
    pub halted: bool,
    /// Client id of the write awaiting reconciliation.
    pub halt_client_id: String,
    pub halt_account: String,
    pub halt_symbol: String,
    /// Last automatic reconciliation attempt.
    pub halt_checked: i64,
    pub halt_checking: bool,
    /// Armed for this session, never persisted.
    pub on: bool,
    /// Settings dialog open.
    pub dialog: bool,
    /// Chart symbol the armed strategy runs on, and its interval.
    pub symbol: String,
    pub interval: String,
    /// Display name.
    pub strategy: String,
    /// Newest closed bar already checked.
    pub last_bar_t: i64,
    /// Signal keys mirrored, deduped across frames.
    pub seen: HashSet<String>,
    pub queue: Vec<StrategySignal>,
    /// Accepted close must disappear from refreshed positions before another
    /// order.
    pub closing_side: i64,
    /// When the close was accepted; the guard expires after
    /// AUTO_CLOSE_GUARD_TIMEOUT_MS.
    pub closing_at: i64,
    pub closing_orders: Vec<String>,
    pub opening_side: i64,
    /// Observed position must include the accepted entry before another order.
    pub opening_amount: f64,
    /// The queue is dropped unsent after this.
    pub queue_until: i64,
    /// Last poll; a longer gap means bars closed unwatched.
    pub polled_at: i64,
    /// Skip to the newest closed bar without trading.
    pub resync: bool,
    /// Accepted requests this session, entries and exits.
    pub orders: i64,
    /// Accepted entries; MaxOrders caps only these.
    pub entries: i64,
    /// Last reason a signal was not mirrored.
    pub error: String,
    /// Why a queued signal is waiting for the account.
    pub wait: String,
    /// Last mirrored signal.
    pub last_at: i64,
    /// Short status for the toolbar.
    pub last_message: String,
    // The signal webhook is independent of arming: it follows the strategy on
    // the chart even when no orders are mirrored.
    pub signal_t: i64,
    pub signal_key: String,
    pub signal_seen: HashSet<String>,
    pub signal_msg: String,
    // sim_kind picks the signal to test ("entry" or "exit"), sim_preview is
    // the editable message shown before sending, sim_status reports what the
    // test did. None of this places an order or depends on arming.
    pub sim_kind: String,
    pub sim_preview: String,
    pub sim_status: String,
}

/// The strategy bridge's state (Go's `autoTrade`, `autoRuns`, `autoOrders`…).
pub struct AutoState {
    /// What runs trade on.
    pub broker: Arc<dyn AutoBroker>,
    /// The primary run, and additional armed strategies.
    pub trade: AutoTradeRuntime,
    pub runs: Vec<AutoTradeRuntime>,
    /// Persisted strategy-mirrored orders, newest first.
    pub orders: Vec<AutoOrderLog>,
    pub orders_loaded: bool,
    pub orders_err: String,
    pub orders_read_err: bool,
    /// Selected dated archive, empty = active journal; its rows; archive
    /// failures warn only, they never block entries.
    pub archive_date: String,
    pub archive_orders: Option<Vec<AutoOrderLog>>,
    pub archive_err: String,
    /// Persisted webhook pushes, newest first.
    pub hooks: Vec<crate::strategy_runs::AutoHookLog>,
    pub hooks_loaded: bool,
    pub hooks_err: String,
    pub hooks_read_err: bool,
    /// Signals already posted, deduped across frame and poll.
    pub hook_seen: HashSet<String>,
    /// The dialog: open, its tab, the interval filter of the add-strategy pane.
    pub tab: usize,
    pub add_interval: String,
    /// The dialog's input buffer for the order cap of a run being made.
    pub max_text: String,
    /// The 2s poll, while a run is armed.
    pub poll: Task,
}

impl Default for AutoState {
    fn default() -> Self {
        AutoState {
            broker: Arc::new(PaperBroker),
            trade: Default::default(),
            runs: Vec::new(),
            orders: Vec::new(),
            orders_loaded: false,
            orders_err: String::new(),
            orders_read_err: false,
            archive_date: String::new(),
            archive_orders: None,
            archive_err: String::new(),
            hooks: Vec::new(),
            hooks_loaded: false,
            hooks_err: String::new(),
            hooks_read_err: false,
            hook_seen: HashSet::new(),
            tab: 0,
            add_interval: String::new(),
            max_text: String::new(),
            poll: Task::none(),
        }
    }
}

/// A new id, unique in and across sessions.
pub(crate) fn new_client_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    format!("rb{nanos:x}{:x}", SEQ.fetch_add(1, Ordering::Relaxed))
}

pub fn auto_pending_status(msg: &str) -> String {
    t(AUTO_PENDING_PREFIX) + msg
}

pub fn is_auto_pending_status(status: &str) -> bool {
    status.starts_with(&t(AUTO_PENDING_PREFIX))
}

pub fn auto_signal_key(s: &StrategySignal) -> String {
    format!("{}|{}|{}|{}", s.time, s.kind, s.id, s.side)
}

/// The journal's unique key for one signal of one run. It matches the signal
/// webhook's id so an alert and its order outcome are one row.
pub fn auto_order_signal_key(key: &str, s: &StrategySignal) -> String {
    format!("{key}|{}", auto_signal_key(s))
}

pub fn auto_entry_action(side: i64) -> String {
    t(if side < 0 { "卖出" } else { "买入" })
}

pub fn signal_action(s: &StrategySignal) -> String {
    if s.kind == "entry" { auto_entry_action(s.side) } else { t("平仓") }
}

/// The strategy's signals on the bar that closed at `closed`, after the cursor.
/// Older ones are never sent late: they belong to bars that closed while nobody
/// was watching.
pub fn new_bar_signals(signals: &[StrategySignal], cursor: i64, closed: i64, prev: i64) -> Vec<StrategySignal> {
    let from = cursor.max(prev);
    signals.iter().filter(|s| s.time > from && s.time <= closed).cloned().collect()
}

fn last_entry(signals: &[StrategySignal]) -> Option<usize> {
    signals.iter().rposition(|s| s.kind == "entry")
}

/// One closed bar's signals in the order they are sent: exits as they came, and
/// only the bar's last entry, so a script that queues several entries on one
/// candle does not multiply the position.
pub fn auto_queue(fresh: &[StrategySignal], seen: &HashSet<String>) -> Vec<StrategySignal> {
    let last = last_entry(fresh);
    fresh
        .iter()
        .enumerate()
        .filter(|(i, s)| !(s.kind == "entry" && Some(*i) != last) && !seen.contains(&auto_signal_key(s)))
        .map(|(_, s)| s.clone())
        .collect()
}

impl Model {
    /// The run at `ix`: 0 is the primary, the others follow.
    pub fn run_at(&self, ix: usize) -> &AutoTradeRuntime {
        let a = &self.strategy.auto;
        if ix == 0 { &a.trade } else { &a.runs[ix - 1] }
    }

    pub fn run_at_mut(&mut self, ix: usize) -> &mut AutoTradeRuntime {
        let a = &mut self.strategy.auto;
        if ix == 0 { &mut a.trade } else { &mut a.runs[ix - 1] }
    }

    pub fn auto_broker(&self) -> Arc<dyn AutoBroker> {
        self.strategy.auto.broker.clone()
    }

    /// Keeps the 2s poll going while a run is armed.
    pub fn ensure_auto_poll(&mut self) {
        if self.running_auto_runs().is_empty() {
            self.strategy.auto.poll = Task::none();
            return;
        }
        if !self.strategy.auto.poll.is_finished() {
            return;
        }
        let post = self.post();
        self.strategy.auto.poll = self.spawn(async move {
            loop {
                tokio::time::sleep(AUTO_POLL_EVERY).await;
                post.post(Model::poll_auto_trade);
            }
        });
    }

    /// Looks at every armed run; an account's write lock serializes their
    /// orders so a signal from one strategy never overlaps another's.
    pub fn poll_auto_trade(&mut self) {
        self.load_auto_orders();
        let broker = self.auto_broker();
        let mut accounts: Vec<String> = self.running_auto_runs().iter().map(|&i| self.run_at(i).cfg.account.id.clone()).collect();
        accounts.sort();
        accounts.dedup();
        for id in accounts {
            broker.refresh(self, &id);
        }
        self.auto_reconcile_halted();
        for ix in 0..=self.strategy.auto.runs.len() {
            if self.run_at(ix).on {
                self.poll_one_auto(ix);
            }
        }
        self.ensure_auto_poll();
    }

    /// Checks the newest CLOSED bar only, so a forming candle can never fire an
    /// order early, and sends that bar's signals one at a time, in the
    /// strategy's order: a reversal closes the old position before the new one.
    pub fn poll_one_auto(&mut self, ix: usize) {
        if !self.run_at(ix).on {
            return;
        }
        // A halted run cannot send while an uncertain write is reconciled, but
        // it still walks the bars below so every new signal is journaled.
        let now = self.now();
        let at = self.run_at_mut(ix);
        if now - at.polled_at > AUTO_POLL_GAP_MS {
            at.resync = true;
        }
        at.polled_at = now;
        if !self.auto_run_strategy_still_usable(ix) {
            let reason = t("策略指标已被删除或改为非策略，运行已暂停；请重新选择策略");
            self.expire_auto_queue(ix, &reason);
            let at = self.run_at_mut(ix);
            (at.on, at.error, at.wait) = (false, reason.clone(), String::new());
            (at.last_message, at.resync) = (reason, true);
            self.publish_ui();
            return;
        }
        let symbol = match self.auto_identity(ix) {
            Ok((_, symbol)) => symbol,
            Err(e) => {
                self.run_at_mut(ix).error = e;
                return;
            }
        };
        let unusable = t("绑定图表周期不可用，已暂停下单");
        let Some((closed, prev)) = self.run_bar_times(ix) else {
            // The run stays armed, but without a matching chart there are no
            // bars to signal on: the manager must not claim it is running.
            self.expire_auto_queue(ix, &unusable);
            let at = self.run_at_mut(ix);
            (at.error, at.resync) = (unusable, true);
            return;
        };
        if self.run_at(ix).error == unusable {
            self.run_at_mut(ix).error.clear();
        }
        if self.run_at(ix).resync {
            self.expire_auto_queue(ix, &t("策略数据已重新同步，等待中的信号未下单"));
            let at = self.run_at_mut(ix);
            (at.last_bar_t, at.resync) = (at.last_bar_t.max(closed), false);
            return;
        }
        if closed > self.run_at(ix).last_bar_t {
            let signals = self.run_result_signals(ix);
            let fresh = new_bar_signals(&signals, self.run_at(ix).last_bar_t, closed, prev);
            let ms = rb_market::parse_interval(&self.run_at(ix).interval).map_or(0, |v| v.ms());
            let at = self.run_at_mut(ix);
            at.last_bar_t = closed;
            let queued = auto_queue(&fresh, &at.seen);
            at.queue.clone_from(&queued);
            at.queue_until = closed + ms + AUTO_SIGNAL_LIFE_MS;
            if !fresh.is_empty() {
                self.journal_auto_signals(ix, &queued, &symbol);
                self.journal_skipped_auto_signals(ix, &fresh, &queued, &symbol);
                self.publish_ui();
            }
        }
        // The cap limits new risk only. Once it is reached, queued exits still
        // run so an open position can always be flattened; the run stays armed.
        let max = self.run_at(ix).cfg.max_orders;
        if max > 0 && self.run_at(ix).entries >= max {
            let reason = tf!("已达到本次会话的开仓上限 %d 笔，仅处理平仓信号", max);
            let at = self.run_at_mut(ix);
            let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut at.queue).into_iter().partition(|s| s.kind == "entry");
            at.queue = kept;
            if !dropped.is_empty() {
                self.run_at_mut(ix).error = reason.clone();
                self.expire_auto_signals(ix, &dropped, &reason);
            }
        }
        if self.run_at(ix).queue.is_empty() {
            self.run_at_mut(ix).wait.clear();
            return;
        }
        // An uncertain write keeps the run halted, but a signal on a bar that
        // closed meanwhile still gets an audit row.
        if self.run_at(ix).halted {
            let mut reason = self.run_at(ix).error.clone();
            if reason.is_empty() {
                reason = t("自动交易已暂停，信号未提交");
            }
            self.expire_auto_queue(ix, &reason);
            self.run_at_mut(ix).wait = reason;
            return;
        }
        let broker = self.auto_broker();
        let busy = broker.busy(self);
        if now > self.run_at(ix).queue_until {
            // A busy order slot is temporary; keep the signal alive.
            if busy {
                self.run_at_mut(ix).queue_until = now + AUTO_SIGNAL_LIFE_MS;
            } else {
                let at = self.run_at(ix);
                let mut msg = tf!("%d 个信号等待账户就绪超时，已放弃", at.queue.len());
                if !at.wait.is_empty() {
                    msg = format!("{msg} · {}", at.wait);
                }
                self.expire_auto_queue(ix, &msg);
                let at = self.run_at_mut(ix);
                (at.error, at.wait) = (msg, String::new());
                return;
            }
        }
        if busy {
            self.run_at_mut(ix).wait = t("上一笔订单处理中，等待结果");
            return;
        }
        let account = self.run_at(ix).cfg.account.id.clone();
        // Only a new position needs a fresh balance. An exit closes exposure
        // that already exists and must still work while queries are failing.
        if self.run_at(ix).queue[0].kind == "entry"
            && let Some(reason) = broker.wait_reason(self, &account)
        {
            self.run_at_mut(ix).wait = reason;
            return;
        }
        self.run_at_mut(ix).wait.clear();
        if self.run_at(ix).closing_side != 0
            && let Some(e) = broker.order_error(self, &account)
        {
            // A stale order list may hide old protection orders. Warn and
            // proceed: the signal outranks a read-only failure.
            let at = self.run_at_mut(ix);
            at.error = tf!("订单列表刷新失败，已按最新持仓继续下单，请核对旧保护单：%s", e);
            at.clear_closing();
        }
        if self.run_at(ix).opening_side != 0 {
            let at = self.run_at(ix);
            let (side, amount) = (at.opening_side, at.opening_amount);
            if !self.position_includes(&account, &symbol, side, amount) {
                self.run_at_mut(ix).error = t("开仓已提交，等待交易所持仓确认后继续处理信号");
                return;
            }
            let at = self.run_at_mut(ix);
            (at.opening_side, at.opening_amount) = (0, 0.0);
            at.error.clear();
        }
        if self.run_at(ix).closing_side != 0 {
            let side = self.run_at(ix).closing_side;
            if broker.positions(self, &account, &symbol).iter().any(|p| p.side == side) {
                let at = self.run_at(ix);
                if at.closing_at > 0 && now - at.closing_at > AUTO_CLOSE_GUARD_TIMEOUT_MS {
                    // The close may never have reached the account. Releasing
                    // the guard would let the next signal add to the old
                    // position. Stop the run until a human has looked.
                    let reason = t("平仓后持仓无法确认，自动交易已暂停；请人工核对交易所持仓后再启动");
                    self.expire_auto_queue(ix, &reason);
                    let at = self.run_at_mut(ix);
                    (at.error, at.wait, at.resync) = (reason.clone(), String::new(), true);
                    (at.halted, at.last_message) = (true, reason);
                    at.clear_closing();
                }
                return;
            }
            let open = broker.open_orders(self, &account, &symbol);
            if self.run_at(ix).closing_orders.iter().any(|id| !id.is_empty() && open.contains(id)) {
                self.run_at_mut(ix).error = t("旧持仓保护单仍在，后续下单已暂停；请核对并撤销残留保护单");
                return;
            }
            let at = self.run_at_mut(ix);
            at.clear_closing();
            at.error.clear();
        }
        let at = self.run_at_mut(ix);
        if at.queue.is_empty() {
            return;
        }
        let sig = at.queue.remove(0);
        at.seen.insert(auto_signal_key(&sig));
        match sig.kind {
            "entry" => self.auto_entry(ix, &sig),
            "exit" | "close" => self.auto_exit(ix, &sig),
            _ => {}
        }
        self.publish_ui();
    }

    /// Whether the account shows at least `amount` on `side`.
    fn position_includes(&mut self, account: &str, symbol: &str, side: i64, amount: f64) -> bool {
        self.auto_broker()
            .positions(self, account, symbol)
            .iter()
            .any(|p| p.side == side && p.qty.abs() + rb_lang::go::max(1e-12, amount * 1e-9) >= amount)
    }

    /// The run at `ix`'s account id and its symbol of the run's market.
    pub fn auto_identity(&mut self, ix: usize) -> Result<(String, String), String> {
        let at = self.run_at(ix);
        let (mut account, chart) = (at.cfg.account.id.clone(), at.symbol.clone());
        if account.is_empty() {
            account = self.auto_run_account_id(ix);
        }
        let symbol = self.auto_broker().symbol(&account, &chart)?;
        Ok((account, symbol))
    }

    /// Journals a strategy signal that never became an order. The alert still
    /// goes out: it follows the signal, not the order's outcome.
    pub(crate) fn auto_signal_failure(&mut self, ix: usize, sig: &StrategySignal, action: &str, symbol: &str, reason: &str) {
        let reason = reason.trim().to_owned();
        if reason.is_empty() {
            return;
        }
        self.run_at_mut(ix).error = reason.clone();
        let key = self.run_at(ix).key.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        // A rejected entry never reached the account: a copy bot must not open
        // the position the user disallowed.
        let amount = (sig.kind == "entry").then_some(0.0);
        let entry = self.auto_run_entry(ix);
        let (chart, interval) = (self.run_at(ix).symbol.clone(), self.run_at(ix).interval.clone());
        let hook_id = self.post_signal_alert(&key, &chart, &interval, &entry, sig, sig.time, amount);
        // A broken journal must keep blocking entries. A later good write
        // clears the error, so restore a failure that was already there.
        let journal_err = self.strategy.auto.orders_err.clone();
        let mut log = self.auto_signal_log_base(ix, symbol, sig);
        (log.action, log.status) = (action.to_owned(), reason);
        (log.hook_on, log.hook_state, log.hook_id) = (hook_on, hook_state, hook_id);
        self.append_auto_order(log);
        self.strategy.auto.orders_err = journal_err;
    }

    fn requeue_auto_signal(&mut self, ix: usize, sig: &StrategySignal, reason: &str) {
        let at = self.run_at_mut(ix);
        at.queue.insert(0, sig.clone());
        at.seen.remove(&auto_signal_key(sig));
        if !reason.is_empty() {
            at.wait = reason.into();
        }
    }

    /// Mirrors a strategy's entry. Protection prices come from the settings'
    /// overrides, else from the script's strategy.exit.
    pub fn auto_entry(&mut self, ix: usize, sig: &StrategySignal) {
        self.load_auto_orders();
        let action = auto_entry_action(sig.side);
        let chart = self.run_at(ix).symbol.clone();
        if self.run_at(ix).halted {
            let mut reason = self.run_at(ix).error.clone();
            if reason.is_empty() {
                reason = t("自动交易已暂停，信号未提交");
            }
            return self.auto_signal_failure(ix, sig, &action, &chart, &reason);
        }
        if !self.strategy.auto.orders_err.is_empty() {
            let e = self.strategy.auto.orders_err.clone();
            return self.auto_signal_failure(ix, sig, &action, &chart, &e);
        }
        if sig.side < 0 && !self.run_at(ix).cfg.allow_short {
            return self.auto_signal_failure(ix, sig, &action, &chart, &t("策略出现空头信号，但允许做空未开启"));
        }
        let (account, symbol) = match self.auto_identity(ix) {
            Ok(v) => v,
            Err(e) => return self.auto_signal_failure(ix, sig, &action, &chart, &e),
        };
        let broker = self.auto_broker();
        if broker.busy(self) {
            return self.requeue_auto_signal(ix, sig, &t("上一笔订单处理中，等待结果"));
        }
        // Checked here as well as in the poll so a direct entry call cannot
        // trade on a stale figure.
        if let Some(reason) = broker.wait_reason(self, &account) {
            return self.auto_signal_failure(ix, sig, &action, &symbol, &reason);
        }
        let cfg = self.run_at(ix).cfg.clone();
        let quoted = self.auto_price(ix);
        let price = if quoted > 0.0 { quoted } else { sig.price };
        let refused = |m: &mut Model, why: &str| {
            let why = tf!("信号 %s 未生成订单：%s", sig.id, why);
            m.auto_signal_failure(ix, sig, &action, &symbol, &why);
        };
        let (mut sl, mut tp) = (0.0, 0.0);
        for (typed, scripted, to) in [(&cfg.sl, sig.sl, &mut sl), (&cfg.tp, sig.tp, &mut tp)] {
            if !typed.trim().is_empty() {
                match crate::paper_live::parse_price(typed) {
                    Some(v) => *to = v,
                    None => return refused(self, &t("止损或止盈价格无效")),
                }
            } else if crate::paper::valid_price(scripted) {
                *to = scripted;
            }
        }
        let (qty, note) = match broker.size(self, &account, &symbol, price, &cfg) {
            Ok(v) => v,
            Err(e) => return refused(self, &e),
        };
        if !(qty > 0.0) {
            return refused(self, &t("下单数量必须为正数"));
        }
        let mut opening = qty;
        if let Some(p) = broker.positions(self, &account, &symbol).iter().find(|p| p.side == sig.side) {
            opening += p.qty.abs();
        }
        self.run_at_mut(ix).error.clear();
        let key = self.run_at(ix).key.clone();
        let interval = self.run_at(ix).interval.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        let entry = self.auto_run_entry(ix);
        let hook_id = self.post_signal_alert(&key, &chart, &interval, &entry, sig, sig.time, Some(qty));
        let mut log = self.auto_signal_log_base(ix, &symbol, sig);
        (log.action, log.amount, log.price) = (action, qty, price);
        log.size_basis = note;
        (log.hook_on, log.hook_state, log.hook_id) = (hook_on, hook_state, hook_id);
        // Journal the submission before dispatch: even a crash before the
        // answer must leave an auditable row for this signal.
        log.status = t("订单已提交，等待交易所确认");
        self.append_auto_order(log.clone());
        let order = AutoOrder { client_id: new_client_id(), account_id: account.clone(), symbol: symbol.clone(), side: sig.side, qty, price, sl, tp };
        let req = self.auto_request(ix, "entry", &symbol, sig.side);
        let (side, id) = (sig.side, sig.id.clone());
        broker.entry(
            self,
            order,
            Box::new(move |m, result| {
                let run = m.auto_result_run(&req.run_id, &req.key, &req.session);
                m.notify_auto_order(&req, &result);
                if let Err(e) = result {
                    m.pause_uncertain_auto_exposure(&req, &e);
                    log.status = e.message().to_owned();
                    m.append_auto_order(log);
                    if let Some(i) = run {
                        m.auto_result_error(i, &e);
                    }
                    return;
                }
                log.status.clear();
                let Some(i) = run else { return m.append_auto_order(log) };
                let seen = m.position_includes(&req.account, &req.symbol, side, opening);
                let now = m.now();
                let at = m.run_at_mut(i);
                at.error.clear();
                at.orders += 1;
                at.entries += 1;
                // Nothing to wait for where the position is there already.
                (at.opening_side, at.opening_amount) = if seen { (0, 0.0) } else { (side, opening) };
                at.last_at = now;
                at.last_message = tf!("已提交 %s 信号%s请求 %s", id, auto_entry_action(side), req.symbol);
                m.append_auto_order(log);
            }),
        );
    }

    /// Closes the position on the side the strategy closed. An opposite
    /// position may be a manual trade: guessing which exposure to flatten can
    /// close a position the strategy never opened.
    pub fn auto_exit(&mut self, ix: usize, sig: &StrategySignal) {
        let chart = self.run_at(ix).symbol.clone();
        let (account, symbol) = match self.auto_identity(ix) {
            Ok(v) => v,
            Err(e) => return self.auto_signal_failure(ix, sig, &t("平仓"), &chart, &e),
        };
        let broker = self.auto_broker();
        if broker.busy(self) {
            return self.requeue_auto_signal(ix, sig, &t("上一笔订单处理中，等待结果"));
        }
        // A close uses the position's own size, not the balance, so a balance
        // outage must never stop an exit.
        let held = broker.positions(self, &account, &symbol);
        let Some(pos) = held.into_iter().find(|p| sig.side == 0 || p.side == sig.side) else {
            let why = tf!("策略出现平仓信号，但模拟账户 %s 没有对应方向的持仓", symbol);
            return self.auto_signal_failure(ix, sig, &t("平仓"), &symbol, &why);
        };
        let old = broker.protective_orders(self, &account, &symbol, pos.side);
        let side = if pos.side < 0 { "short" } else { "long" };
        let (amount, mut price) = (pos.qty.abs(), pos.mark);
        if !crate::paper::valid_price(price) {
            price = self.auto_price(ix);
        }
        let face = broker.face(&symbol);
        let pnl = crate::strategy_runs::auto_order_pnl(pos.entry, price, amount * face.unwrap_or(0.0), side).filter(|_| face.is_some());
        let fee = if pnl.is_some() { crate::strategy_runs::auto_order_fee(pos.entry, price, amount * face.unwrap_or(0.0)) } else { 0.0 };
        let key = self.run_at(ix).key.clone();
        let interval = self.run_at(ix).interval.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        let entry = self.auto_run_entry(ix);
        let hook_id = self.post_signal_alert(&key, &chart, &interval, &entry, sig, sig.time, Some(amount));
        let mut log = self.auto_signal_log_base(ix, &symbol, sig);
        (log.action, log.amount, log.price) = (t("平仓"), amount, price);
        (log.entry, log.side) = (pos.entry, side.into());
        (log.pnl, log.has_pnl, log.fee) = (pnl.unwrap_or(0.0), pnl.is_some(), fee);
        (log.hook_on, log.hook_state, log.hook_id) = (hook_on, hook_state, hook_id);
        log.status = auto_pending_status(&t("订单已提交，等待交易所确认"));
        // Journal before dispatch so a timeout or crash still leaves a row.
        self.append_auto_order(log.clone());
        let order = AutoOrder { client_id: new_client_id(), account_id: account.clone(), symbol: symbol.clone(), side: pos.side, qty: amount, price, sl: 0.0, tp: 0.0 };
        let req = self.auto_request(ix, "close", &symbol, pos.side);
        let (close_side, id) = (pos.side, sig.id.clone());
        broker.close(
            self,
            order,
            Box::new(move |m, result| {
                let run = m.auto_result_run(&req.run_id, &req.key, &req.session);
                m.notify_auto_order(&req, &result);
                if let Err(e) = result {
                    m.pause_uncertain_auto_exposure(&req, &e);
                    // A reversal entry depends on this close succeeding.
                    if let Some(i) = run {
                        m.run_at_mut(i).queue.clear();
                    }
                    log.status = e.message().to_owned();
                    m.append_auto_order(log);
                    if let Some(i) = run {
                        m.auto_result_error(i, &e);
                    }
                    return;
                }
                log.status.clear();
                let Some(i) = run else { return m.append_auto_order(log) };
                let now = m.now();
                let at = m.run_at_mut(i);
                at.error.clear();
                at.orders += 1;
                (at.closing_side, at.closing_at) = (close_side, now);
                at.closing_orders = old;
                at.last_at = now;
                at.last_message = tf!("已提交 %s 信号平仓请求 %s", id, req.symbol);
                m.append_auto_order(log);
            }),
        );
    }

    fn auto_request(&mut self, ix: usize, kind: &'static str, symbol: &str, side: i64) -> AutoRequest {
        let at = self.run_at_mut(ix);
        if at.session.is_empty() {
            at.session = new_client_id();
        }
        AutoRequest {
            run_id: at.run_id.clone(),
            key: at.key.clone(),
            session: at.session.clone(),
            account: at.cfg.account.id.clone(),
            symbol: symbol.into(),
            side,
            kind,
            strategy: at.strategy.clone(),
            interval: at.interval.clone(),
            notify_custom: at.cfg.notify_custom,
            notify_on: at.cfg.notify_on,
            notify_webhook: at.cfg.notify_webhook.clone(),
        }
    }

    /// A request's run, after UI changes have moved it; `None` once it was
    /// started again. Historical results are still journaled.
    pub(crate) fn auto_result_run(&self, run_id: &str, key: &str, session: &str) -> Option<usize> {
        let all = self.all_auto_runs();
        let ix = if run_id.is_empty() {
            all.into_iter().find(|&i| self.run_at(i).key == key)
        } else {
            // The key changes when the user edits the account before the
            // answer; the binding id does not.
            all.into_iter().find(|&i| self.run_at(i).run_id == run_id)
        }
        .unwrap_or(0);
        (self.run_at(ix).session == session).then_some(ix)
    }

    pub(crate) fn auto_result_error(&mut self, ix: usize, err: &AutoError) {
        let at = self.run_at_mut(ix);
        at.error = err.message().to_owned();
        if let AutoError::Unknown { client_id, message } = err {
            at.halted = true;
            at.queue.clear();
            at.halt_client_id.clone_from(client_id);
            at.halt_account = at.cfg.account.id.clone();
            at.halt_symbol = at.native.clone();
            (at.halt_checked, at.halt_checking) = (0, false);
            at.error = tf!("订单结果不确定，等待自动核对交易所订单与持仓：%s", message);
        }
    }

    /// An uncertain write belongs to an exposure, even when the session that
    /// sent it has been replaced.
    fn pause_uncertain_auto_exposure(&mut self, req: &AutoRequest, err: &AutoError) {
        if !matches!(err, AutoError::Unknown { .. }) {
            return;
        }
        for ix in self.running_auto_runs() {
            if self.auto_identity(ix).is_ok_and(|(a, s)| a == req.account && s == req.symbol) {
                self.auto_result_error(ix, err);
            }
        }
    }

    /// Resolves an uncertain write as soon as the account can be asked. It
    /// never guesses: with no answer the run stays halted, because sending
    /// again a write that may have filled would double the position. Found or
    /// not, the run resumes from the newest closed bar without the old signal.
    pub fn auto_reconcile_halted(&mut self) {
        let now = self.now();
        for ix in self.all_auto_runs() {
            let run = self.run_at(ix);
            if !run.on || !run.halted || run.halt_checking || run.halt_client_id.is_empty() {
                continue;
            }
            if run.halt_checked > 0 && now - run.halt_checked < 8_000 {
                continue;
            }
            let (account, symbol, client_id) = (run.halt_account.clone(), run.halt_symbol.clone(), run.halt_client_id.clone());
            let (run_id, key, session) = (run.run_id.clone(), run.key.clone(), run.session.clone());
            let run = self.run_at_mut(ix);
            (run.halt_checking, run.halt_checked) = (true, now);
            let cid = client_id.clone();
            let broker = self.auto_broker();
            broker.lookup(
                self,
                &account,
                &symbol,
                &client_id,
                Box::new(move |m, found| {
                    let Some(i) = m.auto_result_run(&run_id, &key, &session) else { return };
                    let at = m.run_at_mut(i);
                    at.halt_checking = false;
                    if !at.halted || at.halt_client_id != cid {
                        return;
                    }
                    match found {
                        Err(e) => {
                            at.error = tf!("交易所暂时无法核对，保持暂停，网络恢复后自动重试：%s", e);
                            return;
                        }
                        Ok(true) => at.last_message = tf!("已自动核对不确定订单 %s，恢复运行", cid),
                        Ok(false) => at.last_message = tf!("已自动核对：订单 %s 未生效，恢复运行", cid),
                    }
                    at.halted = false;
                    at.halt_client_id.clear();
                    at.error.clear();
                    at.wait.clear();
                    at.queue.clear();
                    at.resync = true;
                    m.publish_ui();
                }),
            );
        }
    }

    /// The run's market price: its live quote, then the newest close of its
    /// chart where that is a traded price, else 0 (the signal's price then).
    pub fn auto_price(&self, ix: usize) -> f64 {
        let at = self.run_at(ix);
        if let Some(q) = self.quotes.get(&at.symbol)
            && crate::paper::valid_price(q.last)
        {
            return q.last;
        }
        if !self.bar_prices_are_quotes(&at.symbol, &at.interval) {
            return 0.0;
        }
        self.all_cells()
            .filter(|c| c.symbol == at.symbol && c.interval == at.interval)
            .find_map(|c| c.live().last().map(|b| b.c).filter(|&p| crate::paper::valid_price(p)))
            .unwrap_or(0.0)
    }

    /// Says what became of an order. It never blocks or fails the order.
    fn notify_auto_order(&mut self, req: &AutoRequest, result: &Result<(), AutoError>) {
        let (on, hook) = if req.notify_custom {
            (req.notify_on, req.notify_webhook.clone())
        } else {
            (self.set.trade_notify.on, self.set.trade_notify.webhook.clone())
        };
        let hook = hook.trim().to_owned();
        let kind = t(match req.kind {
            "close" => "平仓",
            _ if req.side < 0 => "卖出",
            _ => "买入下单",
        });
        let status = t(if result.is_ok() { "已提交" } else { "失败" });
        let title = tf!("模拟交易 %s %s", kind, status);
        let body = match result {
            Ok(()) => format!("{} · {status}", req.symbol),
            Err(e) => format!("{} · {status} · {}", req.symbol, e.message()),
        };
        // Every order of a run is told in the window; the system's notice and
        // the webhook are the user's to switch on.
        self.say(&format!("{title} · {body}"));
        if on {
            self.host.notify(&title, &body);
        }
        if hook.is_empty() {
            return;
        }
        let account = self.auto_broker().accounts(self).into_iter().find(|a| a.id == req.account).map_or_else(String::new, |a| a.name);
        // Go's fields; the event says it is paper, so that no receiver takes it
        // for a real order.
        // none for a close, as Go has it: it names the position held, and
        // "buy" would read as an order to buy
        let side = match req.kind {
            "close" => "",
            _ if req.side < 0 => "sell",
            _ => "buy",
        };
        let payload = serde_json::json!({
            "Event": "paper_order", "Title": title, "Message": body, "Kind": req.kind, "Symbol": req.symbol,
            "Side": side, "Status": status, "Account": account,
            "Time": crate::strategy_runs::rfc3339(self.now()), "Auto": true,
        })
        .to_string();
        let (http, post, req) = (self.http.clone(), self.post(), req.clone());
        let id = format!("order|{}|{}", req.key, new_client_id());
        self.spawn(async move {
            let sent = crate::alerts::post_webhook(&http, &hook, payload.clone()).await;
            post.post(move |m| {
                let status = sent.err().map_or_else(String::new, |e| e.to_string());
                m.append_auto_hook(crate::strategy_runs::AutoHookLog {
                    id,
                    key: req.key,
                    kind: "order".into(),
                    event: format!("{kind} {status}"),
                    done: true,
                    strategy: req.strategy,
                    symbol: req.symbol,
                    interval: req.interval,
                    payload,
                    url: hook,
                    status,
                    ..Default::default()
                });
            });
        })
        .detach();
    }

    pub(crate) fn auto_signal_log_base(&mut self, ix: usize, symbol: &str, sig: &StrategySignal) -> AutoOrderLog {
        let at = self.run_at(ix);
        AutoOrderLog {
            key: at.key.clone(),
            sig: auto_order_signal_key(&at.key, sig),
            strategy: at.strategy.clone(),
            signal: sig.id.clone(),
            action: signal_action(sig),
            symbol: symbol.into(),
            interval: at.interval.clone(),
            account: at.cfg.account.name.clone(),
            params: crate::strategy_runs::auto_params_text(&at.cfg),
            ..Default::default()
        }
    }

    /// Records a closed bar's signals as they enter the queue, so a signal is
    /// never missing because the account was busy, the run halted or the app
    /// stopped first.
    fn journal_auto_signals(&mut self, ix: usize, signals: &[StrategySignal], symbol: &str) {
        let key = self.run_at(ix).key.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        for sig in signals {
            let mut log = self.auto_signal_log_base(ix, symbol, sig);
            log.status = t("信号已接收，等待下单");
            (log.hook_on, log.hook_state) = (hook_on, hook_state.clone());
            self.append_auto_order(log);
        }
    }

    /// The signals deduplication kept out of the queue get a row too; one that
    /// already has an outcome is left alone.
    fn journal_skipped_auto_signals(&mut self, ix: usize, fresh: &[StrategySignal], queued: &[StrategySignal], symbol: &str) {
        let keep: HashSet<String> = queued.iter().map(auto_signal_key).collect();
        let last = last_entry(fresh);
        let key = self.run_at(ix).key.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        for (i, s) in fresh.iter().enumerate() {
            if keep.contains(&auto_signal_key(s)) {
                continue;
            }
            let sig = auto_order_signal_key(&key, s);
            if self.strategy.auto.orders.iter().any(|r| r.sig == sig && r.key == key) {
                continue;
            }
            let reason = if s.kind == "entry" && Some(i) != last { "同一根 K 线多次入场，仅最后一笔下单" } else { "重复信号，已忽略" };
            let mut log = self.auto_signal_log_base(ix, symbol, s);
            (log.status, log.hook_on, log.hook_state) = (t(reason), hook_on, hook_state.clone());
            self.append_auto_order(log);
        }
    }

    /// Journals every signal that will not become an order.
    fn expire_auto_signals(&mut self, ix: usize, signals: &[StrategySignal], reason: &str) {
        let reason = reason.trim();
        if reason.is_empty() || signals.is_empty() {
            return;
        }
        let key = self.run_at(ix).key.clone();
        let chart = self.run_at(ix).symbol.clone();
        let (hook_on, hook_state) = self.signal_hook_state(&key);
        for sig in signals {
            let mut log = self.auto_signal_log_base(ix, &chart, sig);
            (log.status, log.hook_on, log.hook_state) = (reason.into(), hook_on, hook_state.clone());
            let hook_id = auto_order_signal_key(&key, sig);
            if self.find_auto_hook(&hook_id).is_some() {
                log.hook_id = hook_id;
            }
            self.append_auto_order(log);
        }
    }

    pub(crate) fn expire_auto_queue(&mut self, ix: usize, reason: &str) {
        let queue = std::mem::take(&mut self.run_at_mut(ix).queue);
        self.expire_auto_signals(ix, &queue, reason);
    }

    /// Runs' half of a chart's history being asked again (app.go): no signal
    /// of what changed is sent.
    pub fn resync_auto_runs(&mut self, feed: crate::model::FeedId) {
        for ix in 0..=self.strategy.auto.runs.len() {
            if !self.run_at(ix).on {
                continue;
            }
            let Some(cell) = self.auto_run_cell(ix) else { continue };
            if !self.feeds.get(&feed).is_some_and(|f| f.cells.contains(&cell)) {
                continue;
            }
            self.expire_auto_queue(ix, &t("策略数据已重新同步，等待中的信号未下单"));
            let times = self.run_bar_times(ix);
            let at = self.run_at_mut(ix);
            at.resync = times.is_none();
            if let Some((closed, _)) = times {
                at.last_bar_t = at.last_bar_t.max(closed);
            }
        }
    }
}

impl AutoTradeRuntime {
    fn clear_closing(&mut self) {
        self.closing_side = 0;
        self.closing_at = 0;
        self.closing_orders.clear();
    }
}

/// What an order's answer needs of the run that asked, as it was then.
#[derive(Clone)]
struct AutoRequest {
    run_id: String,
    key: String,
    session: String,
    account: String,
    symbol: String,
    side: i64,
    kind: &'static str,
    strategy: String,
    interval: String,
    notify_custom: bool,
    notify_on: bool,
    notify_webhook: String,
}
