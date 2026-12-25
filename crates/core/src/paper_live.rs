//! paper_live.go: live paper trading at the prices as they come. Owner:
//! replay and paper.

use rb_lang::{t, tf};
use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{
    cell::{CellId, DRAG_NONE, DRAG_PAPER},
    model::Model,
    paper_chart::{PaperGrab, PaperPart},
    paper::{EXIT_LIQUIDATED, EXIT_MANUAL, EXIT_STOP, EXIT_TARGET, OrderKind, PaperAccount, PaperExit, new_paper_account, stop_fits, valid_price},
};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperSettings {
    #[serde(rename = "On", skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    #[serde(rename = "Size", skip_serializing_if = "is_zero")]
    pub size: f64,
    #[serde(rename = "Acct")]
    pub acct: PaperAccount,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

pub const PAPER_KINDS: [&str; 3] = ["市价", "限价", "触发单"];

/// The live paper trading bar's order being made.
#[derive(Debug, Clone, Default)]
pub struct PaperForm {
    /// 0 market, 1 limit, 2 stop.
    pub kind: usize,
    pub price: String,
    pub sl: String,
    pub tp: String,
    pub capital: String,
    pub err: String,
    pub lev: bool,
    pub kinds: bool,
    pub sizes: bool,
    pub stops: bool,
    pub orders: bool,
}

pub fn leverage_text(l: f64) -> String {
    rb_lang::go::format_float(l, 'f', -1) + "x"
}

pub fn size_text(s: f64) -> String {
    rb_lang::go::format_float(s * 100.0, 'f', -1) + "%"
}

pub fn side_text(side: i64) -> String {
    t(if side > 0 { "买" } else { "卖" })
}

/// Names an order waiting: 限价 买, 触发单 卖.
pub fn order_text(kind: OrderKind, side: i64) -> String {
    format!("{} {}", t(PAPER_KINDS[(1 + kind.0 as usize).min(2)]), side_text(side))
}

/// 多 for a long, 空 for a short, 空仓 for none.
pub fn position_side_text(side: i64) -> String {
    t(match side {
        s if s > 0 => "多",
        s if s < 0 => "空",
        _ => "空仓",
    })
}

/// Why a trade closed, "" closed by hand.
pub fn exit_text(why: PaperExit) -> String {
    match why {
        EXIT_STOP => t("止损"),
        EXIT_TARGET => t("止盈"),
        EXIT_LIQUIDATED => t("强平"),
        _ => String::new(),
    }
}

pub fn parse_price(s: &str) -> Option<f64> {
    s.trim().replace(',', "").parse().ok().filter(|&v| valid_price(v))
}

impl Model {
    /// A market's price heard, from its chart's stream or the watchlist's
    /// quotes: for its alerts, and the paper account trading it.
    pub fn on_price(&mut self, sym: &str, price: f64) {
        self.check_alerts(sym, price);
        if !self.set.paper.acct.holds(sym) {
            return;
        }
        let mut filled = false;
        let bar = Bar { t: self.now(), o: price, h: price, l: price, c: price, ..Default::default() };
        self.change_paper(|acct| {
            filled = acct.on_bar(sym, &bar);
            filled
        });
        if filled {
            let base = self.names(sym).0;
            self.say(&tf!("模拟交易：%s 有成交", base));
        }
        self.publish_ui();
    }

    /// Changes the live account with `f`, saving it if `f` says it changed,
    /// and follows the prices of the markets it holds now.
    pub fn change_paper(&mut self, f: impl FnOnce(&mut PaperAccount) -> bool) {
        let before = self.quoted_symbols();
        if f(&mut self.set.paper.acct) {
            self.save();
        }
        if before != self.quoted_symbols() {
            self.watch_quotes();
        }
    }

    pub fn toggle_paper(&mut self) {
        self.set.paper.on = !self.set.paper.on;
        self.save();
        self.publish_ui();
    }

    fn chart_symbol(&self) -> String {
        self.c().map_or_else(String::new, |c| c.symbol.clone())
    }

    /// The market's traded price, never an adjusted chart price.
    pub fn live_price(&self) -> Option<f64> {
        let c = self.c()?;
        let price = if self.bar_prices_are_quotes(&c.symbol, &c.interval) {
            c.live().last()?.c
        } else {
            self.quotes.get(&c.symbol)?.last
        };
        valid_price(price).then_some(price)
    }

    /// The chart's market's price for the live account: the chart's, the last
    /// heard there while the chart has none.
    pub fn paper_mark(&self) -> f64 {
        self.live_price().unwrap_or_else(|| self.set.paper.acct.marks.get(&self.chart_symbol()).copied().unwrap_or(0.0))
    }

    /// Places the bar's order of `side` in the chart's market: at the price
    /// now, a position of its own, or waiting for the one typed.
    pub fn paper_order(&mut self, side: i64) {
        self.publish_ui();
        let Some(price) = self.live_price() else { return };
        let kind = self.paper.kind;
        let mut at = 0.0;
        if kind != 0 {
            match parse_price(&self.paper.price) {
                Some(v) => at = v,
                None => {
                    self.paper.err = t("先填好挂单价格");
                    return;
                }
            }
        }
        let (now, size, sym) = (self.now(), self.order_size(), self.chart_symbol());
        let mut ok = false;
        self.change_paper(|acct| {
            ok = if kind == 0 {
                acct.open(&sym, side, size, price, now)
            } else {
                acct.place(&sym, OrderKind(kind as i8 - 1), side, size, at, price, now)
            };
            ok
        });
        self.paper.err = if ok { String::new() } else { t("可用资金不够") };
    }

    /// Closes the positions in the chart's market.
    pub fn paper_close(&mut self) {
        let (sym, mark, now) = (self.chart_symbol(), self.paper_mark(), self.now());
        self.change_paper(|acct| acct.close_all(&sym, 0, mark, now, EXIT_MANUAL));
        self.publish_ui();
    }

    /// Turns the positions in the chart's market, all on one side, the other
    /// way.
    pub fn paper_reverse(&mut self) {
        let (sym, mark, now) = (self.chart_symbol(), self.paper_mark(), self.now());
        self.change_paper(|acct| acct.reverse(&sym, mark, now));
        self.publish_ui();
    }

    /// Sets the stop-loss and take-profit of the one position in the chart's
    /// market as typed, empty for none: each on its side of the price now.
    /// With more, each is set on its tag on the chart.
    pub fn set_stops(&mut self) -> bool {
        self.publish_ui();
        let held = self.set.paper.acct.in_market(&self.chart_symbol());
        let [p] = held.as_slice() else { return false };
        let price = self.paper_mark();
        let (mut sl, mut tp) = (0.0, 0.0);
        for (text, to, loss) in [(&self.paper.sl, &mut sl, true), (&self.paper.tp, &mut tp, false)] {
            if text.trim().is_empty() {
                continue;
            }
            match parse_price(text).filter(|&v| stop_fits(p.side, loss, v, price)) {
                Some(v) => *to = v,
                None => {
                    self.paper.err = t("止损要在亏损一侧，止盈要在盈利一侧");
                    return false;
                }
            }
        }
        let id = p.id;
        if let Some(p) = self.set.paper.acct.positions.iter_mut().find(|p| p.id == id) {
            (p.sl, p.tp) = (sl, tp);
        }
        self.paper.err.clear();
        self.save();
        true
    }

    /// Starts the live account over with the money typed and its leverage.
    pub fn reset_paper(&mut self) {
        self.publish_ui();
        let Some(money) = parse_price(&self.paper.capital) else {
            self.paper.err = t("初始资金要是正数");
            return;
        };
        let acct = &mut self.set.paper.acct;
        let open = acct.report_open;
        *acct = new_paper_account(money, acct.leverage);
        acct.report_open = open;
        self.paper.err.clear();
        self.paper.lev = false;
        self.save();
    }
}

/// The account a chart's tags act on, and the price and time they act at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperDesk {
    /// The chart whose replay it is; `None` for the live account.
    pub replay: Option<CellId>,
    pub price: f64,
    pub at: i64,
}

impl Model {
    /// The chart whose replay's account the current one shows, its own or the
    /// one it follows.
    fn replay_shown(&self) -> Option<CellId> {
        let c = self.c()?;
        c.replay.lead.or_else(|| c.replay.active.then_some(c.id))
    }

    /// The paper account whose trades the chart shows, the market they are in
    /// for it, and the newest time it shows: the replay's, the one it follows'
    /// for a chart following another's (its bars end at that time), or live
    /// the account's in the chart's market.
    pub fn paper_shown(&self) -> Option<(&PaperAccount, String, i64)> {
        let c = self.c()?;
        if let Some(lead) = c.replay.lead {
            return self.cell(lead).map(|l| (&l.replay.sim, String::new(), i64::MAX));
        }
        if c.replay.active {
            return Some((&c.replay.sim, String::new(), self.replay_at()));
        }
        self.set.paper.on.then(|| (&self.set.paper.acct, c.symbol.clone(), i64::MAX))
    }

    /// The replay's account at its newest bar, or live the one trading the
    /// chart's market at the price heard.
    pub fn paper_desk(&mut self) -> Option<PaperDesk> {
        self.paper_shown()?;
        let replay = self.replay_shown();
        let Some(owner) = replay else { return Some(PaperDesk { replay, price: self.paper_mark(), at: self.now() }) };
        let price = self.c()?.bars.last()?.c;
        // a follower is at its lead's time, so at the same price
        let at = self.on(owner, |m| m.replay_at())?;
        Some(PaperDesk { replay, price, at })
    }

    fn desk_account(&mut self, desk: PaperDesk) -> Option<&mut PaperAccount> {
        match desk.replay {
            Some(cell) => self.cell_mut(cell).map(|c| &mut c.replay.sim),
            None => Some(&mut self.set.paper.acct),
        }
    }

    /// A press on the tags, `x`, `y` from the plot's top left: × closes the
    /// position or takes its stop off; TP, SL or a stop's tag starts a drag.
    /// Whether it was on one.
    pub fn paper_press(&mut self, x: f32, y: f32) -> bool {
        if !self.draw.tool.is_empty() || self.c().is_none_or(|c| c.draw.creating.is_some()) {
            return false;
        }
        let Some(desk) = self.paper_desk() else { return false };
        let hit = self.c().and_then(|c| {
            c.paper_hits.iter().rev().find(|h| x >= h.r.x && x < h.r.x + h.r.w && y >= h.r.y && y < h.r.y + h.r.h).copied()
        });
        let Some(hit) = hit else { return false };
        let Some(acct) = self.desk_account(desk).filter(|a| a.position(hit.id).is_some()) else { return false };
        match hit.part {
            PaperPart::Close => {
                acct.close(hit.id, desk.price, desk.at, EXIT_MANUAL);
            }
            PaperPart::ClearSl | PaperPart::ClearTp => {
                acct.set_stop(hit.id, hit.part == PaperPart::ClearSl, 0.0, desk.price);
            }
            _ => {
                if let Some(c) = self.c_mut() {
                    c.drag = DRAG_PAPER;
                    c.grab = PaperGrab { id: hit.id, part: hit.part, price: 0.0 };
                }
                return true;
            }
        }
        self.paper_changed(desk);
        true
    }

    fn paper_changed(&mut self, desk: PaperDesk) {
        if desk.replay.is_none() {
            self.save();
            self.watch_quotes();
        }
        self.publish_ui();
    }

    /// The pointer with a stop in hand, `y` from the plot's top.
    pub fn paper_drag(&mut self, y: f32) {
        let Some(c) = self.c() else { return };
        if c.drag != DRAG_PAPER || c.shown.hi <= c.shown.lo {
            return;
        }
        let price = c.shown.at(y.max(0.0).min(c.plot_h), c.axis);
        let tick = self.tick(&c.symbol);
        let price = if tick > 0.0 { (price / tick).round() * tick } else { price };
        if let Some(c) = self.c_mut() {
            c.grab.price = price;
        }
    }

    /// Sets the stop dragged where it was let go, if on its side of the price.
    pub fn paper_release(&mut self, cancel: bool) {
        let Some(c) = self.c_mut() else { return };
        let grab = std::mem::take(&mut c.grab);
        c.drag = DRAG_NONE;
        if cancel || grab.price <= 0.0 {
            return;
        }
        let Some(desk) = self.paper_desk() else { return };
        let Some(acct) = self.desk_account(desk) else { return };
        if !acct.set_stop(grab.id, grab.part == PaperPart::Sl, grab.price, desk.price) {
            self.say(&t("止损要在亏损一侧，止盈要在盈利一侧"));
            return;
        }
        self.paper_changed(desk);
    }
}
