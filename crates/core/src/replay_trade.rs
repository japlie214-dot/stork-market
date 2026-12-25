//! replay_trade.go: paper trading in a replay. Play money only.

use rb_lang::{t, tf};

use crate::{
    model::Model,
    paper::{EXIT_MANUAL, PAPER_SIZES, PaperAccount},
};

impl Model {
    /// The part of the buying power an order takes.
    pub fn order_size(&self) -> f64 {
        let s = self.set.paper.size;
        if PAPER_SIZES.contains(&s) { s } else { 1.0 }
    }

    /// Opens a position on `side` at the replay's price now.
    pub fn replay_order(&mut self, side: i64) {
        let (size, at) = (self.order_size(), self.replay_at());
        let mut refused = false;
        if let Some(c) = self.c_mut()
            && c.replay.active
            && let Some(last) = c.bars.last().map(|b| b.c)
        {
            refused = !c.replay.sim.open("", side, size, last, at);
        }
        if refused {
            self.replay_notify(&t("可用保证金不够，开不了新仓"));
        }
        self.publish_ui();
    }

    /// Closes every position at the replay's price now.
    pub fn replay_flatten(&mut self) {
        let at = self.replay_at();
        if let Some(c) = self.c_mut()
            && c.replay.active
            && let Some(last) = c.bars.last().map(|b| b.c)
        {
            c.replay.sim.close_all("", 0, last, at, EXIT_MANUAL);
        }
        self.publish_ui();
    }
}

/// What the account holds with its gain: 多 or 空 with one position, how many
/// with more; the gain alone when tight.
pub fn holding_text(acct: &PaperAccount, gain: f64, tight: bool) -> String {
    let g = format_compact_signed_usd(gain);
    match acct.positions.len() {
        _ if tight => g,
        n if n > 1 => tf!("%d笔持仓 %s", n, g),
        1 if acct.positions[0].side < 0 => tf!("空 %s", g),
        _ => tf!("多 %s", g),
    }
}

/// `v` to `decimals`, thousands grouped.
fn grouped(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let (whole, rest) = s.split_at(s.find('.').unwrap_or(s.len()));
    let mut out = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out + rest
}

fn usd(v: f64, plus: &str, decimals: usize) -> String {
    let sign = if v < 0.0 { "-" } else { plus };
    format!("{sign}${}", grouped(v.abs(), decimals))
}

pub fn format_usd(v: f64) -> String {
    if v.abs() < 0.005 { "$0.00".into() } else { usd(v, "", 2) }
}

pub fn format_signed_usd(v: f64) -> String {
    if v.abs() < 0.005 { "+$0.00".into() } else { usd(v, "+", 2) }
}

pub fn format_whole_usd(v: f64) -> String {
    if v.abs() < 0.5 { "$0".into() } else { usd(v, "", 0) }
}

pub fn format_compact_signed_usd(v: f64) -> String {
    let av = v.abs();
    if av < 0.005 {
        return "+$0".into();
    }
    usd(v, "+", if av >= 100.0 { 0 } else if av >= 10.0 { 1 } else { 2 })
}
