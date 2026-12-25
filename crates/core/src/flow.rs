//! flow.go: the order flow kinds (CVD, delta, big trades, divergences).
//! Owner: order flow.
//!
//! Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0,
//! commit d65197f): lib/engine/analytics.ts, lib/engine/alerts.ts,
//! lib/managers/marketDataManager.ts, rewritten and changed.

use rb_lang::{go, t};
use rb_market::Bar;

use crate::{
    footprint::{DAY_MS, FpBar},
    indicator::LiveKind,
    model::Model,
};

/// A trade this many times the session's average one is big, and only once
/// the session has had this many trades.
pub const BIG_TRADE_RATIO: f64 = 5.0;
pub const BIG_TRADE_WARMUP: usize = 50;
/// A divergence's price moves at least this many ticks, and its CVD at least
/// this share of the window's volume.
pub const DIV_TICKS: f64 = 2.0;
pub const DIV_SHARE: f64 = 0.1;
pub const FLOW_REACH: i64 = 2 * crate::footprint::DAY_MS;

/// What a kind on the chart needs streaming.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveWant {
    /// Its trades, from now on.
    pub trades: bool,
    /// And back to the leftmost bar in sight.
    pub history: bool,
    /// And the start of that bar's UTC day.
    pub session: bool,
    /// Its whole order book.
    pub book: bool,
    /// And its columns, for the heatmap.
    pub depth: bool,
    /// The trades of the market it is paired with, spot or perpetual.
    pub paired: bool,
}

static TRADE_REVS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Numbers the changes to any chart's trades, so that a revision never comes
/// back.
pub fn next_trade_rev() -> i64 {
    TRADE_REVS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

impl Model {
    /// The open time of the oldest bar the chart's order flow kinds need
    /// trades from, `i64::MAX` for none.
    pub fn flow_need(&self) -> i64 {
        let w = self.wanted();
        let Some(c) = self.c() else { return i64::MAX };
        let bars = c.live();
        let n = bars.len();
        if !w.trades || n == 0 {
            return i64::MAX;
        }
        let mut from = n as i64 - 1;
        if w.history && c.plot_w > 0.0 && !c.replay.active {
            let mut v = c.view;
            self.clamp_view(&mut v, c.plot_w, n);
            from = v.span(c.plot_w, n).0;
        }
        let mut need = bars[from.clamp(0, n as i64 - 1) as usize].t.max(bars[n - 1].t - FLOW_REACH);
        if w.session {
            need -= need % crate::footprint::DAY_MS;
        }
        need
    }

    /// What the shown live kinds of the chart's market need, all of them.
    pub fn wanted(&self) -> LiveWant {
        let mut w = LiveWant::default();
        let Some(c) = self.c() else { return w };
        for ind in c.indicators.iter().filter(|i| i.shows_on(&c.interval)) {
            if let Some(live) = crate::indicator::kind_of(&ind.kind).and_then(|k| k.live) {
                let x = live.wants();
                w = LiveWant {
                    trades: w.trades || x.trades,
                    history: w.history || x.history,
                    session: w.session || x.session,
                    book: w.book || x.book,
                    depth: w.depth || x.depth,
                    paired: w.paired || x.paired,
                };
            }
        }
        w
    }

    /// How far back the chart's trades have to reach.
    pub fn trades_need(&self) -> i64 {
        let need = self.flow_need();
        if self.set.chart.kind == "footprint" { need.min(self.fp_need()) } else { need }
    }

    /// What follows the stream's trades besides the footprint.
    pub(crate) fn stream_followers(&mut self, trades: &[rb_market::Trade]) {
        self.micro_trades(trades);
        let Some(c) = self.c_mut() else { return };
        let perp = rb_market::is_perp(&c.symbol);
        if let Some(sp) = c.sp.as_mut() {
            sp.add(trades, perp);
        }
    }
}

/// Works a kind's values out from the bars' trades, `fl[i]` bar i's, `None`
/// where they are not all in.
pub type FlowCalc = fn(iv_ms: i64, tick: f64, bars: &[Bar], fl: &[Option<&FpBar>], p: &[f64], out: &mut [Vec<f64>]);

/// An order flow kind, worked out from the chart's every trade, which the
/// footprint brings in: summed into its bars as they come, so a bar's flow is
/// its trades' however they came.
pub struct TradeFlowKind {
    /// Its values run from the start of each UTC day: the trades reach back to it.
    pub session: bool,
    pub calc: FlowCalc,
}

pub static CVD: TradeFlowKind = TradeFlowKind { session: false, calc: calc_cvd };
pub static SESSION_VWAP: TradeFlowKind = TradeFlowKind { session: true, calc: calc_session_vwap };
pub static BIG_TRADES: TradeFlowKind = TradeFlowKind { session: true, calc: calc_big_trades };

impl LiveKind for TradeFlowKind {
    fn wants(&self) -> LiveWant {
        LiveWant { trades: true, history: true, session: self.session, ..Default::default() }
    }

    fn rev(&self, m: &mut Model) -> i64 {
        m.c().and_then(|c| c.fp.as_ref()).map_or(0, |fp| fp.rev)
    }

    fn fill(&self, m: &mut Model, bars: &[Bar], p: &[f64], out: &mut [Vec<f64>]) {
        let iv = m.interval_ms();
        let Some(c) = m.c() else { return };
        let Some(fp) = c.fp.as_ref() else { return };
        let empty = FpBar::default(); // no trade in it
        let fl: Vec<Option<&FpBar>> = bars.iter().map(|b| fp.complete(b.t, iv).then(|| fp.bars.get(&b.t).unwrap_or(&empty))).collect();
        (self.calc)(iv, m.tick(&c.symbol), bars, &fl, p, out);
    }

    /// Why the market cannot have it, or that its trades are coming.
    fn status(&self, m: &Model) -> (String, bool) {
        let Some(c) = m.c() else { return (String::new(), true) };
        if m.trades_of(&c.symbol).is_none() {
            return (t("需要逐笔成交：只支持币安现货和永续"), false);
        }
        let iv = m.interval_ms();
        let ready = c.fp.as_ref().is_some_and(|fp| fp.complete(fp.need.load(std::sync::atomic::Ordering::SeqCst), iv));
        (if ready { String::new() } else { t("载入成交中…") }, true)
    }
}

/// The cumulative delta, bought less sold, from the first bar whose trades are
/// in, starting over after one whose are not; and where price and CVD set off
/// opposite ways over `p[0]` bars, both by enough, its value marked bullish
/// (`out[1]`: price down, CVD up) or bearish (`out[2]`), on the bar the
/// divergence begins.
pub fn calc_cvd(_: i64, tick: f64, bars: &[Bar], fl: &[Option<&FpBar>], p: &[f64], out: &mut [Vec<f64>]) {
    let (mut cum, mut run) = (0.0, 0usize); // run: bars in a row with their trades in
    let w = p[0].max(0.0) as usize;
    let mut last = 0;
    for (i, b) in fl.iter().enumerate() {
        let Some(b) = b else {
            (run, last) = (0, 0);
            continue;
        };
        if run == 0 {
            cum = 0.0;
        }
        run += 1;
        cum += b.buy - b.sell;
        out[0][i] = cum;
        if w == 0 || run <= w {
            continue;
        }
        let j = i - w;
        let vol: f64 = fl[j + 1..=i].iter().flatten().map(|x| x.buy + x.sell).sum();
        let d = divergence(bars[i].c - bars[j].c, out[0][i] - out[0][j], vol, tick);
        if d != 0 && d != last {
            out[if d < 0 { 2 } else { 1 }][i] = cum;
        }
        last = d;
    }
}

/// 1 where price fell by at least [`DIV_TICKS`] while the CVD rose by at least
/// [`DIV_SHARE`] of the volume traded meanwhile, -1 for the other way round,
/// else 0.
pub fn divergence(price_move: f64, cvd_move: f64, volume: f64, tick: f64) -> i32 {
    if price_move.abs() < tick * DIV_TICKS || volume <= 0.0 || cvd_move.abs() < volume * DIV_SHARE {
        return 0;
    }
    if price_move < 0.0 && cvd_move > 0.0 {
        1
    } else if price_move > 0.0 && cvd_move < 0.0 {
        -1
    } else {
        0
    }
}

/// The open time of the session bar `t` is in: its UTC day's, or, for bars a
/// day long or longer, its own.
pub fn session_of(t: i64, iv_ms: i64) -> i64 {
    if iv_ms >= DAY_MS { t } else { t - t % DAY_MS }
}

/// The VWAP of each UTC day's trades so far, Σpq/Σq, and it ±1σ and ±2σ,
/// σ = √(Σp²q/Σq − VWAP²): only for a day whose trades are in from its start.
pub fn calc_session_vwap(iv: i64, _: f64, bars: &[Bar], fl: &[Option<&FpBar>], _: &[f64], out: &mut [Vec<f64>]) {
    let (mut q, mut pq, mut p2q) = (0.0, 0.0, 0.0);
    let (mut day, mut ok) = (i64::MIN, false);
    for (i, b) in fl.iter().enumerate() {
        let d = session_of(bars[i].t, iv);
        if d != day {
            (day, ok) = (d, bars[i].t == d);
            (q, pq, p2q) = (0.0, 0.0, 0.0);
        }
        ok = ok && b.is_some();
        let Some(b) = b.filter(|_| ok) else { continue };
        (q, pq, p2q) = (q + b.buy + b.sell, pq + b.pq, p2q + b.p2q);
        if q <= 0.0 {
            continue;
        }
        let vwap = pq / q;
        let sd = go::max(0.0, p2q / q - vwap * vwap).sqrt();
        (out[0][i], out[1][i], out[2][i], out[3][i], out[4][i]) = (vwap, vwap + sd, vwap - sd, vwap + 2.0 * sd, vwap - 2.0 * sd);
    }
}

/// Each bar's largest trade bought (`out[0]`, its price; `out[2]`, what it was
/// worth) and sold (`out[1]`, `out[3]`) where it is at least `p[0]` times the
/// session's average trade so far, once the session has had
/// [`BIG_TRADE_WARMUP`] trades. The session is the UTC day, from the first bar
/// of it whose trades are in.
pub fn calc_big_trades(iv: i64, _: f64, bars: &[Bar], fl: &[Option<&FpBar>], p: &[f64], out: &mut [Vec<f64>]) {
    let ratio = p[0];
    let (mut q, mut n) = (0.0, 0usize);
    let mut day = i64::MIN;
    for (i, b) in fl.iter().enumerate() {
        let d = session_of(bars[i].t, iv);
        if d != day || b.is_none() {
            (day, q, n) = (d, 0.0, 0);
        }
        let Some(b) = b else { continue };
        (q, n) = (q + b.buy + b.sell, n + b.n);
        if n < BIG_TRADE_WARMUP {
            continue;
        }
        let avg = q / n as f64;
        for (side, t) in [b.big_buy, b.big_sell].into_iter().enumerate() {
            if t.qty > 0.0 && t.qty >= ratio * avg {
                (out[side][i], out[side + 2][i]) = (t.price, t.price * t.qty);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A divergence needs both moves big enough: the price two ticks, the CVD
    /// a tenth of the volume traded meanwhile.
    #[test]
    fn divergence_needs_both_moves() {
        for (price, cvd, vol, want) in
            [(-3.0, 20.0, 100.0, 1), (3.0, -20.0, 100.0, -1), (3.0, 20.0, 100.0, 0), (-1.0, 20.0, 100.0, 0), (-3.0, 5.0, 100.0, 0), (-3.0, 20.0, 0.0, 0)]
        {
            assert_eq!(divergence(price, cvd, vol, 1.0), want, "price {price}, CVD {cvd} of {vol}");
        }
    }
}
