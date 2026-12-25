//! position.go: the long and short position boxes. Owner: drawings.

use crate::drawing::{Drawing, Mapper, Point};

/// How wide a new box is.
pub const POSITION_BARS: i64 = 20;
/// In what the market is priced in.
pub const DEFAULT_ACCOUNT: f64 = 1000.0;
/// Percent of the account.
pub const DEFAULT_RISK: f64 = 1.0;

pub fn is_position(kind: &str) -> bool {
    matches!(kind, "long" | "short")
}

pub fn account(d: &Drawing) -> f64 {
    if d.account > 0.0 { d.account } else { DEFAULT_ACCOUNT }
}

pub fn risk_pct(d: &Drawing) -> f64 {
    if d.risk > 0.0 { d.risk } else { DEFAULT_RISK }
}

/// What the stop-loss loses: the risk in money, or that part of the account.
pub fn risk_money(d: &Drawing) -> f64 {
    if d.risk_amt {
        return if d.risk > 0.0 { d.risk } else { account(d) * DEFAULT_RISK / 100.0 };
    }
    account(d) * risk_pct(d) / 100.0
}

/// How much to buy or sell for the stop-loss to lose the risk.
pub fn position_size(d: &Drawing) -> Option<f64> {
    let per = (d.pts[0].p - d.pts[2].p).abs();
    (per != 0.0).then(|| risk_money(d) / per)
}

/// A quantity to about four digits.
pub fn qty_text(q: f64) -> String {
    let d = if q > 0.0 { (3 - q.log10().floor() as i64).clamp(0, 8) } else { 2 };
    format!("{q:.*}", d as usize)
}

/// A new box entered at `pt`: the stop-loss a twentieth of the prices on
/// screen away, the take-profit twice that on the other side.
pub fn position(mut d: Drawing, pt: Point, m: &Mapper) -> Drawing {
    let mut risk = (m.sc.hi - m.sc.lo) * 0.05;
    if d.kind == "short" {
        risk = -risk;
    }
    let end = Point { t: m.time_at(m.idx(pt.t) + POSITION_BARS as f64), p: pt.p };
    d.pts = vec![pt, Point { t: pt.t, p: pt.p + 2.0 * risk }, Point { t: pt.t, p: pt.p - risk }, end];
    d
}

/// Keeps a box square after one of its points moved.
pub fn fix_position(d: &mut Drawing) {
    let e = d.pts[0];
    (d.pts[1].t, d.pts[2].t, d.pts[3].p) = (e.t, e.t, e.p);
    if d.kind == "long" {
        (d.pts[1].p, d.pts[2].p) = (d.pts[1].p.max(e.p), d.pts[2].p.min(e.p));
    } else {
        (d.pts[1].p, d.pts[2].p) = (d.pts[1].p.min(e.p), d.pts[2].p.max(e.p));
    }
}

/// The reward over the risk; `None` without risk.
pub fn risk_reward(d: &Drawing) -> Option<f64> {
    let risk = (d.pts[0].p - d.pts[2].p).abs();
    (risk != 0.0).then(|| (d.pts[1].p - d.pts[0].p).abs() / risk)
}

pub fn ratio_text(d: &Drawing) -> String {
    match risk_reward(d) {
        Some(r) => rb_lang::tf!("盈亏比 %.2f", r),
        None => rb_lang::t("盈亏比 —"),
    }
}
