//! The paper account as strategy runs trade it: play money only.

use rb_lang::{t, tf};

use super::{AutoAccount, AutoBroker, AutoDone, AutoError, AutoFound, AutoOrder, AutoPosition, AutoRunCfg};
use crate::{
    model::Model,
    paper::{EXIT_MANUAL, stop_fits, valid_price},
};

pub const PAPER_ACCOUNT_ID: &str = "paper";

pub struct PaperBroker;

impl AutoBroker for PaperBroker {
    fn accounts(&self, _m: &Model) -> Vec<AutoAccount> {
        vec![AutoAccount { id: PAPER_ACCOUNT_ID.into(), name: t("模拟盘账户"), exchange: "PAPER".into() }]
    }

    fn symbol(&self, account: &str, chart: &str) -> Result<String, String> {
        if account != PAPER_ACCOUNT_ID {
            return Err(t("自动交易的 API 账户已移除，请在策略自动交易设置中重新选择"));
        }
        if chart.is_empty() {
            return Err(t("无法取得价格"));
        }
        Ok(chart.into())
    }

    fn positions(&self, m: &Model, _account: &str, symbol: &str) -> Vec<AutoPosition> {
        let acct = &m.set.paper.acct;
        let mark = m.quotes.get(symbol).map(|q| q.last).filter(|&p| valid_price(p)).or_else(|| acct.marks.get(symbol).copied()).unwrap_or(0.0);
        [1, -1]
            .into_iter()
            .filter_map(|side| {
                let qty = acct.qty_on(symbol, side);
                (qty > 0.0).then(|| {
                    let cost: f64 = acct.positions.iter().filter(|p| p.symbol == symbol && p.side == side).map(|p| p.qty * p.entry).sum();
                    AutoPosition { side, qty, entry: cost / qty, mark }
                })
            })
            .collect()
    }

    /// Go's percentage sizing: the part of the free money, times leverage, at
    /// the price now.
    fn size(&self, m: &Model, _account: &str, symbol: &str, price: f64, cfg: &AutoRunCfg) -> Result<(f64, String), String> {
        if cfg.size_mode != "percent" {
            let qty = cfg.amount.trim().parse().ok().filter(|&v: &f64| v > 0.0 && v.is_finite());
            return qty.map(|q| (q, String::new())).ok_or_else(|| t("下单数量必须为正数"));
        }
        let pct = if cfg.size_pct > 0.0 && cfg.size_pct <= 1.0 { cfg.size_pct } else { 1.0 };
        if !valid_price(price) {
            return Err(t("无法取得价格，无法按百分比下单"));
        }
        let acct = &m.set.paper.acct;
        let power = acct.buying_power(symbol, price);
        if !(power > 0.0) {
            return Err(t("可用计价币余额不足，无法按百分比下单"));
        }
        let qty = (acct.size_at(symbol, pct, price) * 1e8).floor() / 1e8;
        let money = |v: f64| format!("{v:.2} USDT");
        let note = tf!(
            "%s%s %s × %s × 杠杆 %s ÷ 市价估算为 %s %s（约 %s）",
            t("按"),
            t("可用余额"),
            money(power / acct.leverage),
            crate::paper_live::size_text(pct),
            crate::paper_live::leverage_text(acct.leverage),
            rb_lang::go::format_float(qty, 'f', -1),
            t("基础币"),
            money(qty * price)
        );
        Ok((qty, note))
    }

    /// Fills at once, or refuses whole: an account never takes a part of an
    /// order, or one whose stop or target is on the wrong side.
    fn entry(&self, m: &mut Model, o: AutoOrder, done: AutoDone) {
        let refuse = |why: &str| Err(AutoError::Rejected(t(why)));
        if !valid_price(o.price) {
            return done(m, refuse("无法取得价格"));
        }
        if (o.sl != 0.0 && !stop_fits(o.side, true, o.sl, o.price)) || (o.tp != 0.0 && !stop_fits(o.side, false, o.tp, o.price)) {
            return done(m, refuse("止损要在亏损一侧，止盈要在盈利一侧"));
        }
        let now = m.now();
        if o.qty > m.set.paper.acct.size_at(&o.symbol, 1.0, o.price) * (1.0 + 1e-9) {
            return done(m, refuse("可用资金不够"));
        }
        let mut filled = false;
        m.change_paper(|acct| {
            filled = acct.fill(&o.symbol, o.side, o.qty, o.price, now);
            if filled && let Some(p) = acct.positions.last_mut() {
                (p.sl, p.tp) = (o.sl, o.tp);
            }
            filled
        });
        done(m, if filled { Ok(()) } else { refuse("可用资金不够") });
    }

    fn close(&self, m: &mut Model, o: AutoOrder, done: AutoDone) {
        if !valid_price(o.price) {
            return done(m, Err(AutoError::Rejected(t("无法取得价格"))));
        }
        let now = m.now();
        let mut closed = false;
        m.change_paper(|acct| {
            closed = acct.close_all(&o.symbol, o.side, o.price, now, EXIT_MANUAL);
            closed
        });
        let none = || AutoError::Rejected(tf!("策略出现平仓信号，但模拟账户 %s 没有对应方向的持仓", o.symbol));
        done(m, closed.then_some(()).ok_or_else(none));
    }

    /// Its writes are never uncertain.
    fn lookup(&self, m: &mut Model, _account: &str, _symbol: &str, _client_id: &str, done: AutoFound) {
        done(m, Ok(true));
    }
}
