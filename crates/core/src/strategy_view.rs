//! strategy_view.go: the strategy tester's figures and date range. Owner:
//! strategy runs.

use std::sync::Arc;

use chrono::{Days, Local, NaiveDate, TimeZone};
use rb_lang::t;
use rb_pine::{StrategyConfig, StrategyResult, StrategyTrade};

use crate::{
    indicator::{IndKind, built_in_kinds, kind_of},
    model::Model,
    strategy_export::StrategyReport,
};

/// A strategy on a chart and what it worked out.
#[derive(Clone, Default)]
pub struct StrategyEntry {
    /// The indicator's id on the chart.
    pub ind_id: i64,
    pub kind: Arc<IndKind>,
    pub res: Option<Arc<rb_pine::StrategyResult>>,
}

pub const STRATEGY_DATE_LAYOUT: &str = "%Y-%m-%d";

#[derive(Default)]
pub struct StrategyRangeState {
    pub preset: String,
    pub from: String,
    pub to: String,
    pub seen_from: String,
    pub seen_to: String,
    pub invalid: String,
    pub cache_key: String,
    pub result: Option<Arc<rb_pine::StrategyResult>>,
    /// The inputs result was worked out with, and the first and last bars.
    pub params: Vec<f64>,
    pub first: i64,
    pub last: i64,
}

#[derive(Clone, Default)]
pub struct StrategyChoice {
    pub kind: Arc<IndKind>,
    pub ind_id: i64,
}

/// A figure of the report: what it says and its note. A tone is 1 for good,
/// -1 for bad, 0 for plain ink and 2 for muted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrategyFigure {
    pub title: String,
    pub value: String,
    pub note: String,
    pub ink: i8,
    pub note_ink: i8,
}

pub const STRATEGY_FIGURES_H: f32 = 66.0;

fn tone(v: f64) -> i8 {
    if v < 0.0 { -1 } else { 1 }
}

fn pct(v: f64, places: usize) -> String {
    format!("{v:+.places$}%")
}

/// The numbers a backtest is judged by first, for the report and the
/// strategy's settings.
pub fn strategy_figures(res: &StrategyResult) -> [StrategyFigure; 4] {
    let figure = |title: &str, value: String, note: String, ink, note_ink| StrategyFigure { title: t(title), value, note, ink, note_ink };
    let win = if res.total_trades > 0 { format!("{:.1}%", res.win_rate) } else { "—".into() };
    let (pf, pf_note) = if res.total_trades == 0 {
        ("—".into(), String::new())
    } else if res.profit_factor == f64::INFINITY {
        ("∞".into(), t("无亏损"))
    } else {
        (format!("{:.2}", res.profit_factor), String::new())
    };
    let (dd, dd_note, dd_ink) = if res.max_drawdown_pct >= 0.005 {
        (format!("-{:.2}%", res.max_drawdown_pct), format!("-{}", crate::replay_trade::format_usd(res.max_drawdown)), -1)
    } else {
        ("0.00%".into(), "$0.00".into(), 0)
    };
    [
        figure("净利润", crate::replay_trade::format_signed_usd(res.net_profit), pct(res.net_profit_pct, 2), tone(res.net_profit), tone(res.net_profit)),
        figure("胜率", win, rb_lang::tf!("%d胜 / %d负", res.winning_trades, res.losing_trades), 0, 2),
        figure("盈亏比", pf, pf_note, 0, 2),
        figure("最大回撤", dd, dd_note, dd_ink, 2),
    ]
}

/// The entry time of a trade, as the other trade tables tell time.
pub fn strategy_trade_time(tr: &StrategyTrade) -> String {
    match Local.timestamp_millis_opt(tr.entry_time).single() {
        Some(d) if tr.entry_time > 0 => d.format("%Y-%m-%d %H:%M").to_string(),
        _ => "—".into(),
    }
}

pub fn strategy_signal_text(tr: &StrategyTrade) -> String {
    let (en, ex) = (t(&tr.entry_id), t(&tr.exit_id));
    match (en.is_empty(), ex.is_empty()) {
        (false, false) if en != ex => format!("{en} → {ex}"),
        (false, _) => en,
        (true, false) => ex,
        _ => "—".into(),
    }
}

pub fn strategy_commission_text(cfg: &StrategyConfig) -> String {
    if cfg.commission_value <= 0.0 {
        return "0%".into();
    }
    match cfg.commission_type.as_str() {
        "cash_per_order" => rb_lang::tf!("%s/笔", crate::replay_trade::format_usd(cfg.commission_value)),
        "cash_per_contract" => rb_lang::tf!("%s/份", crate::replay_trade::format_usd(cfg.commission_value)),
        _ => format!("{}%", rb_lang::go::format_float(cfg.commission_value, 'f', -1)),
    }
}

fn usable(k: &IndKind) -> bool {
    k.script.as_ref().is_some_and(|s| s.is_strategy) && k.broken.is_empty()
}

#[derive(Default)]
pub struct StrategyState {
    pub open: bool,
    pub menu: bool,
    pub id: i64,
    /// Backtest date range and its cached result.
    pub range: StrategyRangeState,
    /// Strategy accounts, keyed by profile ID.
    pub accounts: std::collections::HashMap<String, crate::strategy_runs::AutoAccountState>,
    /// The strategy runs and their journals.
    pub auto: crate::strategy_live::AutoState,
    /// The script editor while open: the local API leaves its script alone.
    pub editor: Option<crate::script_editor::ScriptEditor>,
}

impl Model {
    /// The chart's strategies, each with what its own run worked out.
    pub fn strategy_entries(&mut self) -> Vec<StrategyEntry> {
        let inds: Vec<_> = self.c().map_or_else(Vec::new, |c| c.indicators.clone());
        inds.iter()
            .filter_map(|ind| {
                let kind = kind_of(&ind.kind).filter(|k| k.script.as_ref().is_some_and(|s| s.is_strategy))?;
                self.update_series(ind);
                let res = self.c()?.series.get(&ind.id)?.vm.as_ref()?.strategy.clone().map(Arc::new);
                Some(StrategyEntry { ind_id: ind.id, kind, res })
            })
            .collect()
    }

    /// Every runnable strategy: the ones on the chart first, then the ones one
    /// click adds (`ind_id` 0).
    pub fn strategy_choices(&self) -> Vec<StrategyChoice> {
        let mut out = Vec::new();
        for ind in self.c().map_or(&[][..], |c| &c.indicators) {
            if let Some(kind) = kind_of(&ind.kind).filter(|k| usable(k)) {
                out.push(StrategyChoice { kind, ind_id: ind.id });
            }
        }
        let on_chart: Vec<String> = out.iter().map(|c| c.kind.key.clone()).collect();
        for kind in built_in_kinds().iter().cloned().chain(crate::custom::custom_list()) {
            if usable(&kind) && !on_chart.contains(&kind.key) {
                out.push(StrategyChoice { kind, ind_id: 0 });
            }
        }
        out
    }

    /// Binds a strategy to the report, or with `live` to automatic trading,
    /// adding its script to the chart first when it is not on it. Changing the
    /// strategy that trades stops it: its cursors belong to the old signals.
    pub fn choose_strategy(&mut self, choice: &StrategyChoice, live: bool) {
        let id = match choice.ind_id {
            0 if usable(&choice.kind) => self.add_indicator(&choice.kind.key),
            0 => None,
            id => Some(id),
        };
        let Some(id) = id else { return };
        self.strategy.id = id;
        self.strategy.range.cache_key.clear();
        if live {
            self.set.auto_trade.ind_id = id;
            let at = &mut self.strategy.auto.trade;
            if at.on {
                at.on = false;
                at.last_message = t("策略已切换，请重新启动");
            }
            at.seen.clear();
            at.signal_seen.clear();
            at.signal_t = 0;
        }
        self.save();
        self.publish_ui();
    }

    /// The range's first and last moment in the days of `zone`, as the trade
    /// tables tell time. Presets count back from the newest loaded bar.
    pub fn strategy_range_in<Z: TimeZone>(&mut self, bars: &[rb_market::Bar], zone: &Z) -> Option<(i64, i64)> {
        let day = |ms: i64| zone.timestamp_millis_opt(ms).single().map(|d| d.date_naive());
        let midnight = |d: NaiveDate| {
            let at = d.and_hms_opt(0, 0, 0)?;
            zone.from_local_datetime(&at).earliest().or_else(|| zone.from_local_datetime(&(at + chrono::Duration::hours(1))).earliest()).map(|d| d.timestamp_millis())
        };
        let (first, end) = (day(bars.first()?.t)?, day(bars.last()?.t)?);
        let r = &mut self.strategy.range;
        if r.preset.is_empty() {
            r.preset = "1y".into();
        }
        let days = match r.preset.as_str() {
            "30d" => 30,
            "60d" => 60,
            "180d" => 180,
            "1y" => 365,
            _ => 0,
        };
        let (from, to) = if days > 0 {
            let start = end.checked_sub_days(Days::new(days)).map_or(first, |d| d.max(first));
            r.from = start.format(STRATEGY_DATE_LAYOUT).to_string();
            r.to = end.format(STRATEGY_DATE_LAYOUT).to_string();
            (r.seen_from, r.seen_to) = (r.from.clone(), r.to.clone());
            (start, end)
        } else {
            let read = |s: &str| NaiveDate::parse_from_str(s, STRATEGY_DATE_LAYOUT).ok().filter(|_| s.len() == 10);
            match (read(&r.from), read(&r.to)) {
                (Some(a), Some(b)) if a <= b => (a, b),
                _ => {
                    r.invalid = t("日期格式应为 YYYY-MM-DD，且开始日期不晚于结束日期");
                    return None;
                }
            }
        };
        r.invalid.clear();
        Some((midnight(from)?, midnight(to.checked_add_days(Days::new(1))?)? - 1))
    }

    pub fn strategy_range_bounds(&mut self, bars: &[rb_market::Bar]) -> Option<(i64, i64)> {
        self.strategy_range_in(bars, &Local)
    }

    /// Reruns the strategy on just the bars of the window. The chart's own
    /// result stays, so its marks and legend keep the whole loaded range.
    pub fn strategy_ranged_result(&mut self, entry: &StrategyEntry, from: i64, to: i64) -> Option<Arc<StrategyResult>> {
        let (bars, _) = self.display_bars();
        let script = entry.kind.script.clone()?;
        let ind = self.c()?.indicators.iter().find(|i| i.id == entry.ind_id)?.clone();
        let (env, env_key, asks) = self.pine_env(&bars);
        let c = self.c()?;
        let key = format!(
            "{}|{}|{}|{}|{}|{}|{:?}|{env_key}|{from}|{to}",
            c.symbol,
            c.interval,
            bars.len(),
            bars.first()?.t,
            bars.last()?.t,
            ind.id,
            ind.params,
        );
        if self.strategy.range.cache_key == key {
            return self.strategy.range.result.clone();
        }
        let subset: Vec<rb_market::Bar> = bars.iter().filter(|b| b.t >= from && b.t <= to).copied().collect();
        let mut res = None;
        if let (Some(a), Some(b)) = (subset.first(), subset.last()) {
            res = script.run(None, &subset, &ind.params, 0, env).strategy.map(Arc::new);
            let r = &mut self.strategy.range;
            (r.params, r.first, r.last) = (ind.params.clone(), a.t, b.t);
        }
        self.security_take(&asks);
        let r = &mut self.strategy.range;
        (r.cache_key, r.result) = (key, res.clone());
        res
    }

    /// The backtest the report shows: over the range chosen, or the whole
    /// chart's when the dates are no range.
    pub fn strategy_report(&mut self) -> Option<StrategyReport> {
        let entries = self.strategy_entries();
        let entry = entries.iter().find(|e| e.ind_id == self.strategy.id).or_else(|| entries.first())?.clone();
        self.strategy.id = entry.ind_id;
        let series = self.c().and_then(|c| c.series.get(&entry.ind_id));
        let mut out = StrategyReport {
            params: series.map_or_else(Vec::new, |s| s.params.clone()),
            first: series.map_or(0, |s| s.first),
            last: series.map_or(0, |s| s.last.t),
            entry,
        };
        let (bars, _) = self.display_bars();
        if let Some((from, to)) = self.strategy_range_bounds(&bars)
            && let Some(res) = self.strategy_ranged_result(&out.entry, from, to)
        {
            let r = &self.strategy.range;
            (out.params, out.first, out.last) = (r.params.clone(), r.first, r.last);
            out.entry.res = Some(res);
        }
        if out.entry.res.is_none() {
            let capital = out.entry.kind.script.as_ref()?.strategy.initial_capital;
            out.entry.res = Some(Arc::new(StrategyResult { initial_capital: capital, equity: capital, cash: capital, ..Default::default() }));
        }
        Some(out)
    }

    /// Scrolls the chart to bar `i` of the backtest.
    pub fn jump_to_strategy_bar(&mut self, i: usize) {
        let n = self.display_bars().0.len();
        if n == 0 || self.c().is_none_or(|c| c.plot_w <= 0.0) {
            return;
        }
        self.center_on(i.min(n - 1));
        if let Some(c) = self.c_mut() {
            c.scale = Default::default();
        }
        self.sync_time();
    }
}
