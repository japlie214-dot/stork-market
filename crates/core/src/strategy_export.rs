//! strategy_export.go: a strategy's report as a workbook. Owner: strategy
//! runs.

use chrono::{Local, TimeZone};
use rb_lang::{t, tf};
use rb_pine::StrategyResult;

use crate::{
    host::FileKind,
    model::Model,
    strategy_inputs::InputValue,
    strategy_view::{STRATEGY_DATE_LAYOUT, StrategyEntry, strategy_commission_text},
    xlsx::{XlsxCell, XlsxSheet},
};

#[derive(Clone, Default)]
pub struct StrategyReport {
    pub entry: StrategyEntry,
    pub params: Vec<f64>,
    pub first: i64,
    pub last: i64,
}


fn text(s: impl Into<String>) -> XlsxCell {
    XlsxCell::Text(s.into())
}

fn num(v: f64) -> XlsxCell {
    XlsxCell::Number(v)
}

fn when(ms: i64) -> XlsxCell {
    match Local.timestamp_millis_opt(ms).single() {
        Some(d) if ms > 0 => text(d.format("%Y-%m-%d %H:%M").to_string()),
        _ => text(""),
    }
}

fn head(words: &[&str]) -> Vec<XlsxCell> {
    words.iter().map(|w| text(if *w == "ID" { w.to_string() } else { t(w) })).collect()
}

/// The workbook's sheets from a backtest result.
pub fn strategy_report_sheets(entry: &StrategyEntry, res: &StrategyResult, bars: usize) -> Vec<XlsxSheet> {
    let line = |name: &str, value: XlsxCell| vec![text(t(name)), value];
    let summary = vec![
        head(&["指标", "数值"]),
        line("策略", text(t(&entry.kind.name))),
        line("初始资金", num(res.initial_capital)),
        line("最终权益", num(res.equity)),
        line("净利润", num(res.net_profit)),
        line("净利润 %", num(res.net_profit_pct)),
        line("毛利润", num(res.gross_profit)),
        line("毛损", num(res.gross_loss)),
        line("交易次数", num(res.total_trades as f64)),
        line("盈利次数", num(res.winning_trades as f64)),
        line("亏损次数", num(res.losing_trades as f64)),
        line("胜率 %", num(res.win_rate)),
        line("盈亏比", num(res.profit_factor)),
        line("最大回撤", num(res.max_drawdown)),
        line("最大回撤 %", num(res.max_drawdown_pct)),
        line("夏普比率", num(res.sharpe_ratio)),
        line("平均交易", num(res.avg_trade)),
        line("平均盈利", num(res.avg_win)),
        line("平均亏损", num(res.avg_loss)),
        line("K 线数量", num(bars as f64)),
    ];
    let side = |s: i64| if s > 0 { text(t("多")) } else if s < 0 { text(t("空")) } else { text("") };
    let mut trades = vec![head(&["序号", "方向", "数量", "开仓时间", "平仓时间", "开仓价", "平仓价", "手续费", "盈亏", "收益率 %", "累计权益", "开仓信号", "平仓信号"])];
    for tr in &res.trades {
        trades.push(vec![
            num(tr.id as f64), side(if tr.side < 0 { -1 } else { 1 }), num(tr.qty),
            when(tr.entry_time), when(tr.exit_time),
            num(tr.entry), num(tr.exit), num(tr.fee),
            num(tr.pnl), num(tr.return_pct), num(tr.cum_equity),
            text(&tr.entry_id), text(&tr.exit_id),
        ]);
    }
    let mut signals = vec![head(&["K 线序号", "时间", "类型", "ID", "方向", "价格", "数量", "止损", "止盈", "备注"])];
    for s in &res.signals {
        signals.push(vec![
            num(s.bar as f64), when(s.time), text(s.kind), text(&s.id),
            side(s.side), num(s.price), num(s.qty), num(s.sl), num(s.tp), text(&s.comment),
        ]);
    }
    let mut equity = vec![head(&["K 线序号", "权益"])];
    equity.extend(res.equity_curve.iter().enumerate().map(|(i, &v)| vec![num(i as f64), num(v)]));
    [("绩效摘要", summary), ("交易记录", trades), ("信号", signals), ("权益曲线", equity)]
        .into_iter()
        .map(|(name, rows)| XlsxSheet { name: t(name), rows })
        .collect()
}

impl Model {
    /// What the backtest ran on, then its inputs under a header the CSV import
    /// knows, for the sheet saved as a CSV to load too.
    fn strategy_inputs_sheet(&mut self, r: &StrategyReport) -> XlsxSheet {
        let day = |ms: i64| Local.timestamp_millis_opt(ms).single().map_or_else(String::new, |d| d.format(STRATEGY_DATE_LAYOUT).to_string());
        let dates = if r.last > 0 { format!("{} ~ {}", day(r.first), day(r.last)) } else { String::new() };
        let (symbol, interval) = self.c().map_or_else(Default::default, |c| (c.symbol.clone(), c.interval.clone()));
        let base = self.names(&symbol).0 + &self.after(&symbol);
        let iv = crate::chart::interval_of(&interval).map_or(interval, |v| v.name());
        let cfg = r.entry.kind.script.as_ref().map(|s| s.strategy.clone()).unwrap_or_default();
        let line = |name: &str, value: XlsxCell| vec![text(t(name)), value];
        let mut rows = vec![
            vec![text(t("回测背景"))],
            line("策略|表头", text(t(&r.entry.kind.name))),
            line("品种", text(base)),
            line("周期|K 线", text(iv)),
            line("日期范围", text(dates)),
            line("初始资金", num(cfg.initial_capital)),
            line("手续费|回测", text(strategy_commission_text(&cfg))),
            vec![],
            head(&["参数|表头", "数值|表头"]),
        ];
        let fixed = self.c_mut().and_then(|c| c.series.get_mut(&r.entry.ind_id)).and_then(|s| s.vm.as_mut()).map(|vm| vm.fixed_inputs());
        for input in crate::strategy_inputs::strategy_inputs(&r.entry.kind, &r.params, &fixed.unwrap_or_default()) {
            let value = match input.value {
                InputValue::Number(v) => num(v),
                InputValue::Bool(v) => XlsxCell::Bool(v),
                InputValue::Text(v) => text(v),
            };
            rows.push(vec![text(input.name), value]);
        }
        XlsxSheet { name: t("参数|工作表"), rows }
    }

    /// Writes the report as shown to a workbook the user picks a place for.
    pub fn export_strategy_excel(&mut self) {
        let Some(report) = self.strategy_report() else {
            self.host.notify(&t("当前图表还没有回测策略"), "");
            return;
        };
        let bars = self.display_bars().0.len();
        let (symbol, interval) = self.c().map_or_else(Default::default, |c| (c.symbol.clone(), c.interval.clone()));
        let base = self.names(&symbol).0;
        let iv = crate::chart::interval_of(&interval).map_or(interval, |v| v.name());
        let name = format!("backtest-{base}-{iv}-{}.xlsx", Local::now().format("%Y%m%d-%H%M%S"));
        let Some(res) = report.entry.res.clone() else { return };
        let mut sheets = strategy_report_sheets(&report.entry, &res, bars);
        sheets.push(self.strategy_inputs_sheet(&report));
        let said = match crate::xlsx::build(&sheets).and_then(|data| self.host.save_file(FileKind::Xlsx, &name, &data)) {
            Err(e) => tf!("Excel 没导出上：%s", e),
            Ok(path) if !path.is_empty() => tf!("已导出 Excel：%s", path),
            Ok(_) => return,
        };
        self.host.notify(&said, "");
    }
}
