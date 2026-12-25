//! strategy_runs.go: the manager of strategy runs and their logs. Owner:
//! strategy runs.
//!
//! A run is one armed strategy. Several can run at once, each on its own market
//! of its account; a restart never re-arms one.

use std::{collections::HashSet, sync::Arc};

use chrono::{DateTime, Local, Utc};
use rb_lang::{t, tf};
use rb_market::Bar;
use rb_pine::StrategySignal;
use serde::{Deserialize, Serialize};

use crate::{
    cell::{CellId, LIVE},
    indicator::kind_of,
    model::Model,
    settings::AutoRunState,
    strategy_live::{AutoAccount, AutoRunCfg, AutoRunSettings, AutoTradeRuntime, new_client_id},
    strategy_view::StrategyEntry,
};

/// A real account's cached data would be kept here; the paper account needs
/// none.
#[derive(Debug, Default)]
pub struct AutoAccountState {
    pub updated: i64,
}

pub const AUTO_TRADE_FEE_RATE: f64 = 0.0005;

fn no(v: &bool) -> bool {
    !*v
}
fn zf(v: &f64) -> bool {
    *v == 0.0
}

/// One signal's outcome on the account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoOrderLog {
    /// RFC3339, when the signal was mirrored.
    pub time: String,
    /// Run key that mirrored it, when known.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Unique signal key: run|bar|kind|id|side, for upsert.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sig: String,
    pub strategy: String,
    /// Entry / exit / close id.
    pub signal: String,
    /// buy / sell / close.
    pub action: String,
    pub symbol: String,
    pub interval: String,
    pub amount: f64,
    pub price: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// Failure reason, empty on success.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// Position's average entry price, on close records.
    #[serde(skip_serializing_if = "zf")]
    pub entry: f64,
    /// long / short of the closed position.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub side: String,
    /// Pre-submit price estimate, excluding fees and slippage.
    #[serde(skip_serializing_if = "zf")]
    pub pnl: f64,
    #[serde(skip_serializing_if = "no")]
    pub has_pnl: bool,
    /// Round-trip fee estimate on a close (both sides).
    #[serde(skip_serializing_if = "zf")]
    pub fee: f64,
    /// Settings snapshot used for this order.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub params: String,
    /// How the order amount was sized from the account.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub size_basis: String,
    /// Signal webhook enabled when mirrored.
    #[serde(skip_serializing_if = "no")]
    pub hook_on: bool,
    /// Suppression reason when hook_on is false.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hook_state: String,
    /// The signal push recorded for this order.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hook_id: String,
}

/// One webhook POST of a run: the signal alert or the order notice. `status` is
/// empty when it worked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoHookLog {
    pub id: String,
    /// RFC3339.
    pub time: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// "signal" or "order".
    pub kind: String,
    /// The POST has finished.
    pub done: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub event: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub strategy: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub interval: String,
    pub payload: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
}

/// A chart binding: one strategy on one chart market and interval. The account
/// is appended by [`auto_run_key_for_account`].
pub fn auto_run_key(ind_id: i64, symbol: &str, interval: &str) -> String {
    format!("{ind_id}|{symbol}|{interval}")
}

pub fn auto_run_key_for_account(ind_id: i64, symbol: &str, interval: &str, account: &str) -> String {
    format!("{}|{}", auto_run_key(ind_id, symbol, interval), account.trim())
}

/// The chart binding of a key, without its account.
pub fn auto_run_base_key(key: &str) -> String {
    let parts: Vec<&str> = key.splitn(4, '|').collect();
    if parts.len() >= 4 { parts[..3].join("|") } else { key.into() }
}

/// The open time of the newest closed bar and of the one before (0 for none).
/// The last bar is still forming unless its whole interval has passed.
pub fn closed_times(bars: &[Bar], ms: i64, now: i64) -> Option<(i64, i64)> {
    let mut n = bars.len();
    if n > 0 && now < bars[n - 1].t + ms {
        n -= 1;
    }
    if n == 0 {
        return None;
    }
    Some((bars[n - 1].t, if n > 1 { bars[n - 2].t } else { 0 }))
}

pub fn rfc3339(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).map_or_else(String::new, |d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Estimates a close from the price before it and the base quantity.
pub fn auto_order_pnl(entry: f64, close: f64, qty: f64, side: &str) -> Option<f64> {
    if !(entry > 0.0 && close > 0.0 && qty > 0.0) {
        return None;
    }
    let pnl = (close - entry) * qty;
    Some(if side.to_lowercase().contains("short") { -pnl } else { pnl })
}

/// The round trip's fee estimate: each side costs rate × price × quantity.
pub fn auto_order_fee(entry: f64, close: f64, qty: f64) -> f64 {
    if !(entry > 0.0 && close > 0.0 && qty > 0.0) {
        return 0.0;
    }
    (entry + close) * qty * AUTO_TRADE_FEE_RATE
}

pub fn signed_amount_no_unit(v: f64) -> String {
    let abs = v.abs();
    if abs < 0.005 {
        return "0.00".into();
    }
    format!("{}{abs:.2}", if v < 0.0 { "-" } else { "+" })
}

/// For each row (newest first), the running net P&L up to it in trading order.
pub fn auto_order_cumulative_pnl(rows: &[AutoOrderLog]) -> Vec<f64> {
    let mut out = vec![0.0; rows.len()];
    let mut running = 0.0;
    for (i, row) in rows.iter().enumerate().rev() {
        if row.has_pnl {
            running += row.pnl - row.fee;
        }
        out[i] = running;
    }
    out
}

/// The parameters a run was armed with.
pub fn auto_params_text(cfg: &AutoRunCfg) -> String {
    let size = if cfg.size_mode == "percent" { tf!("仓位 %s", crate::paper_live::size_text(cfg.size_pct)) } else { tf!("数量 %s", cfg.amount) };
    let auto = |s: &str| if s.is_empty() { t("自动") } else { s.to_string() };
    let short = t(if cfg.allow_short { "开" } else { "关" });
    let max = if cfg.max_orders > 0 { cfg.max_orders.to_string() } else { t("不限") };
    tf!("%s · 止损 %s · 止盈 %s · 跟随空头 %s · 开仓上限 %s", size, auto(&cfg.sl), auto(&cfg.tp), short, max)
}

/// The compact local time of the order table.
pub fn auto_order_time(raw: &str) -> String {
    DateTime::parse_from_rfc3339(raw).map_or_else(|_| raw.into(), |d| d.with_timezone(&Local).format("%m-%d %H:%M:%S").to_string())
}

pub fn run_time_text(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(d) if ms > 0 => d.with_timezone(&Local).format("%m-%d %H:%M").to_string(),
        _ => "—".into(),
    }
}

pub fn normalize_auto_settings(src: &AutoRunSettings, account: AutoAccount, custom: bool) -> AutoRunCfg {
    AutoRunCfg {
        size_mode: if src.size_mode == "fixed" { "fixed".into() } else { "percent".into() },
        size_pct: if src.size_pct > 0.0 && src.size_pct <= 1.0 { src.size_pct } else { 0.5 },
        amount: src.amount.clone(),
        sl: src.sl.clone(),
        tp: src.tp.clone(),
        allow_short: src.allow_short,
        max_orders: src.max_orders.max(0),
        account,
        notify_custom: custom,
        notify_on: src.notify_on,
        notify_webhook: src.notify_webhook.trim().into(),
        alert_custom: custom,
        signal_hook: src.signal_hook,
        signal_webhook: src.signal_webhook.trim().into(),
        signal_message: src.signal_message.clone(),
    }
}

impl Model {
    /// The account runs without an explicit selection use.
    pub fn default_auto_account_id(&self) -> String {
        self.auto_broker().accounts(self).first().map_or_else(String::new, |a| a.id.clone())
    }

    /// A saved account; a missing one is an error, so no run silently trades a
    /// different one.
    pub fn auto_account_by_id(&self, id: &str) -> Result<AutoAccount, String> {
        let id = if id.trim().is_empty() { self.default_auto_account_id() } else { id.into() };
        self.auto_broker()
            .accounts(self)
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| t("自动交易的 API 账户已移除，请在策略自动交易设置中重新选择"))
    }

    pub fn auto_account_label(&self, id: &str) -> String {
        if id.trim().is_empty() {
            return t("API 默认账户");
        }
        self.auto_account_by_id(id).map_or_else(|_| tf!("账户已移除（%s）", id), |a| a.name)
    }

    /// The account selected for a run.
    pub fn auto_run_account_id(&self, ix: usize) -> String {
        let run = self.run_at(ix);
        [&run.account_id, &run.edit_draft.account_id]
            .into_iter()
            .chain(run.edit.as_ref().map(|e| &e.account_id))
            .chain([&run.cfg.account.id])
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .map_or_else(|| self.default_auto_account_id(), str::to_owned)
    }

    pub fn auto_settings_from_global(&self) -> AutoRunSettings {
        let src = &self.set.auto_trade;
        let notify = &self.set.trade_notify;
        let mut account_id = src.account_id.trim().to_owned();
        if account_id.is_empty() {
            account_id = self.default_auto_account_id();
        }
        AutoRunSettings {
            size_mode: src.size_mode.clone(),
            size_pct: src.size_pct,
            amount: src.amount.clone(),
            sl: src.sl.clone(),
            tp: src.tp.clone(),
            allow_short: src.allow_short,
            max_orders: src.max_orders,
            account_id,
            notify_on: notify.on,
            notify_webhook: notify.webhook.trim().into(),
            signal_hook: src.signal_hook,
            signal_webhook: src.signal_webhook.trim().into(),
            signal_message: src.signal_message.clone(),
        }
    }

    /// What a run will use the next time it is armed: its edited settings, or
    /// those it was armed with, or the dialog's.
    pub fn auto_settings_for(&self, ix: Option<usize>) -> AutoRunSettings {
        let Some(ix) = ix else { return self.auto_settings_from_global() };
        let run = self.run_at(ix);
        let mut src = if let Some(edit) = &run.edit {
            edit.clone()
        } else if !run.cfg.account.id.is_empty() {
            let mut src = self.auto_settings_from_global();
            let c = &run.cfg;
            (src.size_mode, src.size_pct, src.amount) = (c.size_mode.clone(), c.size_pct, c.amount.clone());
            (src.sl, src.tp, src.allow_short) = (c.sl.clone(), c.tp.clone(), c.allow_short);
            (src.max_orders, src.account_id) = (c.max_orders, c.account.id.clone());
            if c.notify_custom {
                (src.notify_on, src.notify_webhook) = (c.notify_on, c.notify_webhook.clone());
            }
            if c.alert_custom {
                (src.signal_hook, src.signal_webhook, src.signal_message) = (c.signal_hook, c.signal_webhook.clone(), c.signal_message.clone());
            }
            src
        } else {
            self.auto_settings_from_global()
        };
        if !run.account_id.trim().is_empty() {
            src.account_id = run.account_id.trim().into();
        }
        if src.account_id.trim().is_empty() {
            src.account_id = self.default_auto_account_id();
        }
        src
    }

    /// Freezes a run's settings and resolves its account at arm time.
    pub fn run_cfg(&self, ix: Option<usize>) -> Result<AutoRunCfg, String> {
        let custom = ix.is_some_and(|i| self.run_at(i).edit.is_some());
        let src = self.auto_settings_for(ix);
        let account = self.auto_account_by_id(&src.account_id)?;
        Ok(normalize_auto_settings(&src, account, custom))
    }

    pub fn snapshot_auto_run_cfg(&self) -> AutoRunCfg {
        self.run_cfg(None).unwrap_or_default()
    }

    /// Whether a run of `account` in the chart market `chart` would fight run
    /// `other` over one position.
    fn conflicts(&mut self, other: usize, account: &str, chart: &str) -> bool {
        let broker = self.auto_broker();
        match self.auto_identity(other) {
            Ok((a, symbol)) => a == account && broker.symbol(account, chart).map_or(self.run_at(other).symbol == chart, |s| s == symbol),
            Err(_) => self.run_at(other).symbol == chart && self.auto_run_account_id(other) == account,
        }
    }

    /// An armed run that would fight a run of `account` in `chart` over one
    /// position; `own` is the run being armed.
    pub fn conflicting_auto_run(&mut self, account: &str, chart: &str, own: Option<usize>) -> Option<usize> {
        self.all_auto_runs().into_iter().find(|&i| Some(i) != own && self.run_at(i).on && self.conflicts(i, account, chart))
    }

    /// Every run known this session, primary first.
    pub fn all_auto_runs(&self) -> Vec<usize> {
        let a = &self.strategy.auto;
        let mut out = Vec::new();
        if !a.trade.key.is_empty() || !a.trade.strategy.is_empty() || a.trade.on {
            out.push(0);
        }
        out.extend(a.runs.iter().enumerate().filter(|(_, r)| a.trade.key.is_empty() || r.key != a.trade.key).map(|(i, _)| i + 1));
        out
    }

    pub fn running_auto_runs(&self) -> Vec<usize> {
        self.all_auto_runs().into_iter().filter(|&i| self.run_at(i).on).collect()
    }

    pub fn find_auto_run(&self, key: &str) -> Option<usize> {
        let a = &self.strategy.auto;
        if key.is_empty() {
            None
        } else if a.trade.key == key {
            Some(0)
        } else {
            a.runs.iter().position(|r| r.key == key).map(|i| i + 1)
        }
    }

    pub fn find_auto_runs_for_chart(&self, ind_id: i64, symbol: &str, interval: &str) -> Vec<usize> {
        self.all_auto_runs()
            .into_iter()
            .filter(|&i| {
                let r = self.run_at(i);
                r.ind_id == ind_id && r.symbol == symbol && r.interval == interval
            })
            .collect()
    }

    /// The chart a run is bound to, on any tab. With several of one market the
    /// indicator id picks it; an id on two of them picks none, rather than
    /// trade another strategy under the same chart-local id.
    pub fn auto_run_cell(&self, ix: usize) -> Option<CellId> {
        let run = self.run_at(ix);
        let mut found = None;
        for c in self.all_cells().filter(|c| c.symbol == run.symbol && c.interval == run.interval) {
            if run.ind_id <= 0 {
                return Some(c.id);
            }
            if c.indicators.iter().any(|i| i.id == run.ind_id) {
                if found.is_some() {
                    return None;
                }
                found = Some(c.id);
            }
        }
        found
    }

    /// Whether a run's indicator is still a strategy; a missing chart is
    /// reported by [`Model::run_bar_times`].
    pub fn auto_run_strategy_still_usable(&self, ix: usize) -> bool {
        let id = self.run_at(ix).ind_id;
        let Some(cell) = self.auto_run_cell(ix).filter(|_| id > 0) else { return true };
        self.all_cells()
            .find(|c| c.id == cell)
            .and_then(|c| c.indicators.iter().find(|i| i.id == id))
            .and_then(|i| kind_of(&i.kind))
            .is_some_and(|k| k.script.as_ref().is_some_and(|s| s.is_strategy))
    }

    /// Live bars even while the chart replays, as the chart's type shows them,
    /// so that focus cannot change a strategy from synthetic candles to raw.
    fn auto_run_bars(&self, cell: CellId) -> Arc<Vec<Bar>> {
        let Some(bars) = self.all_cells().find(|c| c.id == cell).map(|c| c.live().clone()) else { return Arc::default() };
        let style = &self.set.chart;
        match style.kind.as_str() {
            "heikin" => Arc::new(crate::charttypes::heikin_ashi_bars(&bars)),
            "renko" => Arc::new(crate::charttypes::renko_bars(&bars, style.renko_box, style.renko_wicks).0),
            _ => bars,
        }
    }

    /// The newest closed bar of the run's chart, and the one before; `None`
    /// without a live chart of it.
    pub fn run_bar_times(&mut self, ix: usize) -> Option<(i64, i64)> {
        let id = self.auto_run_cell(ix)?;
        let c = self.all_cells().find(|c| c.id == id)?;
        if c.loading || c.stream != LIVE || c.share.and_then(|f| self.feeds.get(&f)).is_some_and(|f| f.preview) {
            return None;
        }
        let ms = rb_market::parse_interval(&self.run_at(ix).interval).map_or(0, |v| v.ms());
        closed_times(&self.auto_run_bars(id), ms, self.now())
    }

    /// The strategy's signals on the run's own chart, computed from its bars
    /// and its market's environment.
    pub fn run_signals(&mut self, ix: usize) -> Vec<StrategySignal> {
        let Some(cell) = self.auto_run_cell(ix) else { return Vec::new() };
        let ind_id = self.run_at(ix).ind_id;
        let Some(ind) = self.all_cells().find(|c| c.id == cell).and_then(|c| c.indicators.iter().find(|i| i.id == ind_id)).cloned() else {
            return Vec::new();
        };
        let Some(script) = kind_of(&ind.kind).and_then(|k| k.script.clone()) else { return Vec::new() };
        let bars = self.auto_run_bars(cell);
        let Some(live_last) = self.all_cells().find(|c| c.id == cell).and_then(|c| c.live().last().map(|b| b.t)) else { return Vec::new() };
        if bars.is_empty() {
            return Vec::new();
        }
        let sym = self.run_at(ix).symbol.clone();
        let ms = rb_market::parse_interval(&self.run_at(ix).interval).map_or(0, |v| v.ms());
        let (security, asks) = self.security_source(None);
        let mut env = rb_pine::Env {
            tick: self.tick(&sym),
            ticker: sym.as_str().into(),
            interval_ms: ms,
            period: crate::indicator::tv_period(ms).into(),
            day_of: Some(Arc::new(|t: i64| t - t.rem_euclid(86_400_000))),
            last_closed: ms > 0 && self.now() >= live_last + ms,
            security: Some(security),
            ..Default::default()
        };
        if let Some(inst) = rb_market::instrument_of(&sym) {
            let zone = inst.loc.unwrap_or(if inst.future { chrono_tz::America::Chicago } else { chrono_tz::America::New_York });
            env.loc = rb_pine::Zone::Tz(zone);
            env.day_of = Some(Arc::new(move |t| inst.session_start(t)));
        }
        let vm = script.run(None, &bars, &ind.params, 0, env);
        self.on(cell, |m| m.security_take(&asks));
        if vm.err.is_some() {
            return Vec::new();
        }
        vm.strategy.map_or_else(Vec::new, |r| r.signals)
    }

    /// The primary run reuses the chart's own run of the script while the chart
    /// shows the run's live data; others compute from their bound chart.
    pub fn run_result_signals(&mut self, ix: usize) -> Vec<StrategySignal> {
        let run = self.run_at(ix);
        let (symbol, interval, ind_id) = (run.symbol.clone(), run.interval.clone(), run.ind_id);
        let active = self.active_id();
        if ix == 0
            && self.auto_run_cell(ix) == Some(active)
            && self.active_cell().symbol == symbol
            && self.active_cell().interval == interval
            && !self.active_cell().replay.active
            && (ind_id <= 0 || self.set.auto_trade.ind_id == ind_id)
            && let Some(res) = self.on(active, Model::auto_strategy).flatten().and_then(|e| e.res)
        {
            return res.signals.clone();
        }
        self.run_signals(ix)
    }

    /// The run's strategy on its own chart, for its alerts.
    pub fn auto_run_entry(&self, ix: usize) -> StrategyEntry {
        let run = self.run_at(ix);
        self.all_cells()
            .filter(|c| c.symbol == run.symbol && c.interval == run.interval)
            .find_map(|c| c.indicators.iter().find(|i| i.id == run.ind_id))
            .and_then(|i| kind_of(&i.kind).map(|kind| StrategyEntry { ind_id: i.id, kind, res: None }))
            .unwrap_or_default()
    }

    /// Turns the bridge on for the current chart's picked strategy.
    pub fn arm_auto_trade(&mut self) {
        self.publish_ui();
        let Some(entry) = self.auto_strategy() else {
            self.strategy.auto.trade.error = t("请先选择策略");
            return;
        };
        let mut cfg = match self.run_cfg(Some(0)) {
            Ok(c) => c,
            Err(e) => {
                self.strategy.auto.trade.error = e;
                return;
            }
        };
        let Some((symbol, interval)) = self.c().map(|c| (c.symbol.clone(), c.interval.clone())) else { return };
        if let Err(e) = self.auto_broker().symbol(&cfg.account.id, &symbol) {
            self.strategy.auto.trade.error = e;
            return;
        }
        // Only a run made here takes the dialog's input; a restart from the
        // manager keeps its own cap.
        if self.strategy.auto.trade.edit.is_none()
            && let Ok(n) = self.strategy.auto.max_text.trim().parse::<i64>()
            && n >= 0
        {
            cfg.max_orders = n;
            self.set.auto_trade.max_orders = n;
        }
        let ind_id = self.set.auto_trade.ind_id;
        let new_key = auto_run_key_for_account(ind_id, &symbol, &interval, &cfg.account.id);
        if self.conflicting_auto_run(&cfg.account.id, &symbol, Some(0)).is_some() {
            self.strategy.auto.trade.error = tf!("账户 %s 的品种 %s 已有运行中的策略，请先停止后再启动", cfg.account.name, symbol);
            return;
        }
        // Starting another strategy must not stop the one running on another
        // market: park the old primary as an extra run.
        let at = &self.strategy.auto.trade;
        if at.on && !at.key.is_empty() && at.key != new_key {
            let mut old = at.clone();
            if self.conflicts(0, &cfg.account.id, &symbol) {
                old.on = false;
                old.queue.clear();
                old.wait.clear();
                old.last_message = t("已停止（同一账户同一品种只允许一个运行）");
            }
            match self.strategy.auto.runs.iter_mut().find(|r| r.key == old.key) {
                Some(r) => *r = old,
                None => self.strategy.auto.runs.push(old),
            }
        }
        let at = &mut self.strategy.auto.trade;
        if at.run_id.is_empty() {
            at.run_id = new_client_id();
        }
        (at.symbol, at.interval) = (symbol, interval);
        at.strategy = t(&entry.kind.name);
        (at.ind_id, at.key, at.account_id) = (ind_id, new_key, cfg.account.id.clone());
        self.start_session(0, cfg);
        self.save();
        self.say(&t("策略模拟自动交易已启动：只对新收盘的信号下单"));
        self.ensure_auto_poll();
    }

    /// Freezes `cfg` in the run at `ix` and arms it from the newest closed bar.
    /// Signals are recorded at their fill bar's open: the newest fill on a
    /// forming bar is still ahead, and is caught when it closes.
    fn start_session(&mut self, ix: usize, cfg: AutoRunCfg) {
        let account = cfg.account.id.clone();
        let chart = self.run_at(ix).symbol.clone();
        let native = self.auto_broker().symbol(&account, &chart).unwrap_or_default();
        let at = self.run_at_mut(ix);
        at.cfg = cfg;
        at.native = native;
        at.on = true;
        at.error.clear();
        at.wait.clear();
        // Entries are the cap counter: a previous session's would make a fresh
        // run refuse every position.
        (at.orders, at.entries) = (0, 0);
        at.session = new_client_id();
        at.halted = false;
        at.halt_client_id.clear();
        (at.halt_checking, at.halt_checked) = (false, 0);
        at.halt_account.clear();
        at.halt_symbol.clear();
        at.last_message = t("已启动");
        at.seen = HashSet::new();
        at.queue.clear();
        (at.closing_side, at.closing_at) = (0, 0);
        at.closing_orders.clear();
        (at.opening_side, at.opening_amount) = (0, 0.0);
        let times = self.run_bar_times(ix);
        let now = self.now();
        let at = self.run_at_mut(ix);
        at.last_bar_t = times.map_or(0, |t| t.0);
        (at.polled_at, at.resync) = (now, times.is_none());
    }

    /// Arms a run of the manager as it is bound, without retargeting it.
    pub fn arm_run(&mut self, ix: usize) -> bool {
        let cfg = match self.run_cfg(Some(ix)) {
            Ok(c) => c,
            Err(e) => {
                self.run_at_mut(ix).error = e;
                return false;
            }
        };
        let chart = self.run_at(ix).symbol.clone();
        if let Err(e) = self.auto_broker().symbol(&cfg.account.id, &chart) {
            self.run_at_mut(ix).error = e;
            return false;
        }
        if self.conflicting_auto_run(&cfg.account.id, &chart, Some(ix)).is_some() {
            self.run_at_mut(ix).error = tf!("账户 %s 的品种 %s 已有运行中的策略，请先停止后再启动", cfg.account.name, chart);
            return false;
        }
        // The account is part of a run's identity.
        let run = self.run_at_mut(ix);
        run.account_id = cfg.account.id.clone();
        run.key = auto_run_key_for_account(run.ind_id, &run.symbol, &run.interval, &run.account_id);
        if run.run_id.is_empty() {
            run.run_id = new_client_id();
        }
        self.start_session(ix, cfg);
        true
    }

    pub fn start_run(&mut self, ix: usize) {
        if self.arm_run(ix) {
            let run = self.run_at(ix);
            let name = non_empty(&[&run.strategy, &run.symbol]);
            self.say(&tf!("策略模拟自动交易已启动：%s", name));
            self.save();
            self.ensure_auto_poll();
        }
        self.publish_ui();
    }

    /// The strategy tester's and the settings' stop: everything stops.
    pub fn disarm_auto_trade(&mut self) {
        for ix in 0..=self.strategy.auto.runs.len() {
            let at = self.run_at_mut(ix);
            at.on = false;
            at.queue.clear();
            at.wait.clear();
            at.last_message = t("已停止");
        }
        self.strategy.auto.trade.dialog = false;
        self.say(&t("策略自动交易已全部停止"));
        self.save();
        self.ensure_auto_poll();
        self.publish_ui();
    }

    pub fn stop_run(&mut self, ix: usize) {
        let at = self.run_at_mut(ix);
        at.on = false;
        at.queue.clear();
        at.wait.clear();
        at.last_message = t("已停止");
        self.say(&t("策略自动交易已停止"));
        self.save();
        self.ensure_auto_poll();
        self.publish_ui();
    }

    /// Removes a stopped run; its order history stays.
    pub fn delete_auto_run(&mut self, ix: usize) {
        if self.run_at(ix).on {
            return;
        }
        if ix == 0 {
            self.strategy.auto.trade = Default::default();
        } else {
            self.strategy.auto.runs.remove(ix - 1);
        }
        self.save();
        self.say(&t("已删除停止的策略运行记录"));
        self.publish_ui();
    }

    pub fn new_auto_run_on(&self, ind_id: i64, name: &str, symbol: &str, interval: &str, account: &str) -> AutoTradeRuntime {
        let id = if account.trim().is_empty() { self.default_auto_account_id() } else { account.trim().into() };
        AutoTradeRuntime {
            run_id: new_client_id(),
            key: auto_run_key_for_account(ind_id, symbol, interval, &id),
            account_id: id,
            ind_id,
            symbol: symbol.into(),
            interval: interval.into(),
            strategy: name.into(),
            ..Default::default()
        }
    }

    /// Every strategy on every chart that is not a run yet, per account.
    pub fn auto_candidates(&self) -> Vec<AutoTradeRuntime> {
        let mut out: Vec<AutoTradeRuntime> = Vec::new();
        let accounts = self.auto_broker().accounts(self);
        for c in self.all_cells() {
            for ind in &c.indicators {
                let Some(k) = kind_of(&ind.kind).filter(|k| k.script.as_ref().is_some_and(|s| s.is_strategy)) else { continue };
                for a in &accounts {
                    let key = auto_run_key_for_account(ind.id, &c.symbol, &c.interval, &a.id);
                    if out.iter().any(|r| r.key == key) || self.find_auto_run(&key).is_some() {
                        continue;
                    }
                    out.push(self.new_auto_run_on(ind.id, &t(&k.name), &c.symbol, &c.interval, &a.id));
                }
            }
        }
        out
    }

    /// Makes a run of a candidate and arms it, with the dialog's order cap.
    pub fn add_candidate(&mut self, mut cand: AutoTradeRuntime) {
        if let Ok(n) = self.strategy.auto.max_text.trim().parse::<i64>()
            && n >= 0
        {
            let mut settings = self.auto_settings_from_global();
            settings.max_orders = n;
            cand.edit = Some(settings);
            self.set.auto_trade.max_orders = n;
        }
        if self.find_auto_run(&cand.key).is_none() {
            self.strategy.auto.runs.push(cand.clone());
        }
        if let Some(ix) = self.find_auto_run(&cand.key) {
            self.start_run(ix);
        }
    }

    /// Stops the run and opens its settings.
    pub fn edit_auto_run(&mut self, ix: usize) {
        if self.run_at(ix).on {
            self.stop_run(ix);
        }
        let draft = self.auto_settings_for(Some(ix));
        let at = self.run_at_mut(ix);
        at.edit_max = draft.max_orders.to_string();
        at.edit_draft = draft;
        at.edit_open = true;
    }

    /// Keeps the editor's draft for the next arm, unless it would put two live
    /// runs on one position.
    pub fn save_run_edit(&mut self, ix: usize) {
        let at = self.run_at_mut(ix);
        at.edit_draft.max_orders = at.edit_max.trim().parse().ok().filter(|&n: &i64| n >= 0).unwrap_or(0);
        let mut saved = at.edit_draft.clone();
        saved.account_id = saved.account_id.trim().into();
        if saved.account_id.is_empty() {
            saved.account_id = self.default_auto_account_id();
        }
        let account = match self.auto_account_by_id(&saved.account_id) {
            Ok(a) => a,
            Err(e) => {
                self.run_at_mut(ix).last_message = e;
                return;
            }
        };
        let chart = self.run_at(ix).symbol.clone();
        if self.conflicting_auto_run(&account.id, &chart, Some(ix)).is_some() {
            self.run_at_mut(ix).last_message = tf!("账户 %s 的品种 %s 已有运行中的策略，请选择其他账户或先停止", account.name, chart);
            return;
        }
        let run = self.run_at_mut(ix);
        run.account_id = saved.account_id.clone();
        run.key = auto_run_key_for_account(run.ind_id, &run.symbol, &run.interval, &run.account_id);
        run.edit = Some(saved);
        run.edit_open = false;
        self.save();
        self.say(&t("策略设置已保存，重新启动后生效"));
        self.publish_ui();
    }

    /// Stores the manager's bindings into the settings. The armed flag and the
    /// frozen parameters are never stored.
    pub fn capture_auto_runs(&mut self) {
        let a = &self.strategy.auto;
        let mut list = Vec::with_capacity(a.runs.len() + 1);
        if !a.trade.key.is_empty() || !a.trade.strategy.is_empty() || a.trade.on {
            list.push(0);
        }
        list.extend(1..=a.runs.len());
        let runs = list
            .into_iter()
            .map(|ix| {
                let r = self.run_at(ix);
                AutoRunState {
                    run_id: r.run_id.clone(),
                    key: r.key.clone(),
                    ind_id: r.ind_id,
                    symbol: r.symbol.clone(),
                    interval: r.interval.clone(),
                    strategy: r.strategy.clone(),
                    native: r.native.clone(),
                    orders: r.orders,
                    last_at: DateTime::<Utc>::from_timestamp_millis(r.last_at).filter(|_| r.last_at > 0).map(|d| d.fixed_offset()),
                    last_message: r.last_message.clone(),
                    primary: ix == 0,
                    account_id: self.auto_run_account_id(ix),
                    edit: r.edit.clone(),
                }
            })
            .collect();
        self.set.auto_trade.runs = runs;
    }

    /// Rebuilds the manager's bindings. Every run comes back stopped, with no
    /// parameters: only starting it can mirror an order.
    pub fn restore_auto_runs(&mut self) {
        self.strategy.auto.trade = Default::default();
        self.strategy.auto.runs.clear();
        for st in self.set.auto_trade.runs.clone() {
            let mut account = st.account_id.trim().to_owned();
            if account.is_empty()
                && let Some(edit) = &st.edit
            {
                account = edit.account_id.trim().into();
            }
            if account.is_empty() {
                account = self.default_auto_account_id();
            }
            let run = AutoTradeRuntime {
                run_id: if st.run_id.trim().is_empty() { new_client_id() } else { st.run_id.trim().into() },
                key: auto_run_key_for_account(st.ind_id, &st.symbol, &st.interval, &account),
                account_id: account,
                ind_id: st.ind_id,
                symbol: st.symbol,
                interval: st.interval,
                strategy: st.strategy,
                native: st.native,
                orders: st.orders,
                last_at: st.last_at.map_or(0, |t| t.timestamp_millis()),
                last_message: t("已停止"),
                edit: st.edit,
                resync: true,
                ..Default::default()
            };
            if st.primary {
                self.strategy.auto.trade = run;
            } else {
                self.strategy.auto.runs.push(run);
            }
        }
    }

    /// Whether an order record was mirrored by run `ix`.
    pub fn auto_log_belongs_to_run(&self, o: &AutoOrderLog, ix: usize) -> bool {
        let run = self.run_at(ix);
        if !o.key.is_empty() && !run.key.is_empty() {
            if o.key == run.key {
                return true;
            }
            // A three-part key predates account isolation.
            return o.key.matches('|').count() == 2 && run.account_id == self.default_auto_account_id() && o.key == auto_run_base_key(&run.key);
        }
        o.strategy == run.strategy && o.interval == run.interval && (o.symbol == run.native || o.symbol == run.symbol)
    }

    /// A run's order count, last order time and message from the order log: the
    /// run's own counters are the session's.
    pub fn auto_run_activity(&mut self, ix: usize) -> (i64, i64, String) {
        self.load_auto_orders();
        let (mut orders, mut last, mut message) = (0, 0, String::new());
        for o in &self.strategy.auto.orders {
            // A rejected order was never filled.
            if !o.status.is_empty() || !self.auto_log_belongs_to_run(o, ix) {
                continue;
            }
            orders += 1;
            if let Ok(d) = DateTime::parse_from_rfc3339(&o.time)
                && d.timestamp_millis() > last
            {
                last = d.timestamp_millis();
                message = tf!("已提交 %s 信号%s请求 %s", o.signal, o.action, o.symbol);
            }
        }
        (orders, last, message)
    }

    pub fn auto_run_status(&self, ix: usize) -> String {
        let run = self.run_at(ix);
        if !run.on {
            return t("已停止");
        }
        [&run.error, &run.wait]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| if !run.queue.is_empty() { t("信号待处理") } else if !run.last_message.is_empty() { run.last_message.clone() } else { t("运行中") })
    }

    /// Writes the shown order records (all when `rows` is empty) as a CSV file.
    pub fn export_auto_orders_csv(&mut self, rows: &[AutoOrderLog]) {
        self.load_auto_orders();
        self.load_auto_hooks();
        let rows: Vec<AutoOrderLog> = if rows.is_empty() { self.strategy.auto.orders.clone() } else { rows.to_vec() };
        if rows.is_empty() {
            self.say(&t("暂无自动交易订单。"));
            return;
        }
        let cumulative = auto_order_cumulative_pnl(&rows);
        let mut buf = String::from("time,symbol,interval,strategy,signal,signal_key,action,side,amount,price,entry,pnl,pnl_currency,fee,cumulative_pnl,account,status,params,size_basis,hook_on,hook_state,hook_status,hook_payload\n");
        let num = |v: f64| if v == 0.0 { "0".into() } else { rb_lang::go::format_float(v, 'f', -1) };
        for (i, o) in rows.iter().enumerate() {
            let (pnl, currency, fee) = if o.has_pnl { (format!("{:.8}", o.pnl), "USDT", format!("{:.8}", o.fee)) } else { Default::default() };
            let (mut hook_on, mut hook_status, mut payload) = ("false", String::new(), String::new());
            if o.hook_on {
                (hook_on, hook_status) = ("true", "missing".into());
                if let Some(h) = self.find_auto_hook(&o.hook_id) {
                    payload = h.payload.clone();
                    hook_status = if !h.done { "pending".into() } else if !h.status.is_empty() { h.status.clone() } else { "sent".into() };
                }
            }
            let row = [
                o.time.clone(), o.symbol.clone(), o.interval.clone(), o.strategy.clone(), o.signal.clone(), o.sig.clone(), o.action.clone(), o.side.clone(),
                num(o.amount), num(o.price), num(o.entry), pnl, currency.to_string(), fee, format!("{:.8}", cumulative[i]), o.account.clone(), o.status.clone(), o.params.clone(), o.size_basis.clone(),
                hook_on.to_string(), o.hook_state.clone(), hook_status, payload,
            ];
            let row: Vec<String> = row
                .into_iter()
                .map(|v| if v.contains([',', '"', '\n', '\r']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v })
                .collect();
            buf.push_str(&row.join(","));
            buf.push('\n');
        }
        let name = format!("auto-orders-{}.csv", Local::now().format("%Y%m%d-%H%M%S"));
        match self.host.save_file(crate::host::FileKind::Csv, &name, buf.as_bytes()) {
            Err(e) => self.say(&tf!("CSV 没导出上：%s", e)),
            Ok(path) if !path.is_empty() => self.say(&tf!("已导出 CSV：%s", path)),
            Ok(_) => {}
        }
    }

}

pub fn non_empty(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.trim().is_empty()).copied().collect::<Vec<_>>().join(" ")
}
