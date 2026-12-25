//! spotperp.go: the spot market's flow against the perpetual's. Owner: order
//! flow.
//!
//! The same coin's aggressive flow split by market, in quote notional so a
//! spot coin and a perpetual one weigh the same. The chart's market's trades
//! come from its stream (footprint.rs), the other market's from a stream of
//! their own; both from when the kind was shown.

use std::sync::Arc;

use rb_lang::{t, tf};
use rb_market::{self as market, Bar, Trade};

use crate::{
    app::post_stream,
    flow::LiveWant,
    footprint::{Deliver, PERP_TRADE_PACE, SPOT_TRADE_PACE, stream_trades},
    indicator::LiveKind,
    model::Model,
    spawn::Task,
    style::{Color, Palette},
};

/// The 1-second bars kept: six hours.
pub const SP_KEEP: usize = 6 * 3600;
/// A late trade finds its second among this many newest bars.
pub const SP_LATE: usize = 30;
/// A market leads with at least this many times the other's net.
pub const SP_LEAD: f64 = 1.5;
/// A side under this share of the larger's net is noise.
pub const SP_NOISE: f64 = 0.1;
/// The stretch the leader is judged over.
pub const SP_WINDOW_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpBar {
    pub t: i64,
    pub spot: f64,
    pub perp: f64,
    pub spot_vol: f64,
    pub perp_vol: f64,
    pub price: f64,
    pub perp_priced: bool,
}

#[derive(Default)]
pub struct SpotPerp {
    /// Tells this one from another on the same cell.
    pub id: i64,
    pub generation: u64,
    /// The other market.
    pub paired: String,
    pub tasks: Vec<Task>,
    /// A second each, oldest first.
    pub bars: Vec<SpBar>,
    /// When it began, Unix ms.
    pub since: i64,
    pub rev: i64,
}

impl SpotPerp {
    pub fn stop(&mut self) {
        self.tasks.clear();
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpSummary {
    pub spot: f64,
    pub perp: f64,
    pub leader: i32,
    pub none: bool,
    pub diverging: bool,
}

impl SpotPerp {
    /// Counts trades of the spot pair or the perpetual into their seconds.
    pub fn add(&mut self, trades: &[Trade], perp: bool) {
        for t in trades {
            let v = t.price * t.qty;
            if v <= 0.0 {
                continue;
            }
            let Some(b) = self.bar_at(t.t - t.t % 1000) else { continue };
            let signed = if t.buy { v } else { -v };
            if perp {
                b.perp += signed;
                b.perp_vol += v;
                b.price = t.price;
                b.perp_priced = true;
            } else {
                b.spot += signed;
                b.spot_vol += v;
                if !b.perp_priced {
                    b.price = t.price;
                }
            }
        }
        if !trades.is_empty() {
            self.rev = crate::flow::next_trade_rev();
        }
    }

    /// The second from `t`: the newest, a new one after it, or a late one's
    /// among the SP_LATE newest, made in place; none for older.
    fn bar_at(&mut self, t: i64) -> Option<&mut SpBar> {
        let n = self.bars.len();
        if n == 0 || t > self.bars[n - 1].t {
            let price = self.bars.last().map_or(0.0, |b| b.price);
            self.bars.push(SpBar { t, price, ..Default::default() });
            if self.bars.len() > SP_KEEP {
                self.bars.drain(..self.bars.len() - SP_KEEP);
            }
            return self.bars.last_mut();
        }
        for i in (n.saturating_sub(SP_LATE)..n).rev() {
            let b = self.bars[i];
            if b.t == t {
                return Some(&mut self.bars[i]);
            }
            if b.t < t {
                self.bars.insert(i + 1, SpBar { t, price: b.price, ..Default::default() });
                return Some(&mut self.bars[i + 1]);
            }
        }
        None
    }
}

pub fn summarize_spot_perp(bars: &[SpBar], window_ms: i64) -> SpSummary {
    let mut s = SpSummary::default();
    let Some(end) = bars.last().map(|b| b.t) else {
        s.none = true;
        return s;
    };
    for b in bars.iter().rev().take_while(|b| b.t > end - window_ms) {
        s.spot += b.spot;
        s.perp += b.perp;
    }
    let (sa, pa) = (s.spot.abs(), s.perp.abs());
    if sa == 0.0 && pa == 0.0 {
        s.none = true;
    } else if sa >= pa * SP_LEAD {
        s.leader = 1;
    } else if pa >= sa * SP_LEAD {
        s.leader = -1;
    }
    let floor = sa.max(pa) * SP_NOISE;
    s.diverging = sa > floor && pa > floor && (s.spot > 0.0) != (s.perp > 0.0);
    s
}

/// The market a spot pair or perpetual is paired with.
pub fn paired_of(sym: &str) -> String {
    if market::is_perp(sym) { sym.strip_suffix(".P").unwrap_or(sym).into() } else { format!("{sym}.P") }
}

impl Model {
    /// Streams the other market's trades while the chart shows the spot
    /// against perpetual kind, its own coming from its stream.
    pub fn sync_spot_perp(&mut self) {
        let mut want = self.wanted().paired && self.c().is_some_and(|c| c.fp.is_some());
        let Some(c) = self.c() else { return };
        let (cell, sym, generation) = (c.id, c.symbol.clone(), c.r#gen);
        let paired = paired_of(&sym);
        let tf = if want { self.trades_of(&paired) } else { None };
        want = tf.is_some();
        let now = self.now();
        let Some(c) = self.c_mut() else { return };
        if c.sp.as_ref().is_some_and(|s| !want || s.generation != generation) {
            c.sp = None;
        }
        let Some(tf) = tf else { return };
        if c.sp.is_some() {
            return;
        }
        let mut s = SpotPerp { generation, paired: paired.clone(), since: now, ..Default::default() };
        let perp = market::is_perp(&paired);
        let pace = if perp { &PERP_TRADE_PACE } else { &SPOT_TRADE_PACE };
        let (post, chart_sym) = (self.post(), sym);
        // The stream as the footprint's, its holes filled; what it would tell
        // the footprint of them is not the flow's.
        let id = crate::flow::next_trade_rev();
        s.id = id;
        let deliver: Deliver = Arc::new(move |trades, _| {
            post_stream(&post, &chart_sym, Some(cell), move |m| {
                if let Some(s) = m.cell_mut(cell).and_then(|c| c.sp.as_mut()).filter(|s| s.id == id) {
                    s.add(&trades, perp);
                }
            });
        });
        // the anchor is for a backfill, which the flow has none of
        let (anchor, _) = tokio::sync::oneshot::channel();
        s.tasks.push(self.spawn(stream_trades(tf, paired, pace, anchor, deliver)));
        if let Some(c) = self.c_mut() {
            c.sp = Some(s);
        }
    }
}

/// Draws both markets' CVD.
pub struct SpotPerpKind;

impl LiveKind for SpotPerpKind {
    fn wants(&self) -> LiveWant {
        LiveWant { trades: true, paired: true, ..Default::default() }
    }

    fn rev(&self, m: &mut Model) -> i64 {
        m.c().and_then(|c| c.sp.as_ref()).map_or(0, |s| s.rev)
    }

    /// Each bar's running sums of the seconds up to its end, from the first
    /// second, by market.
    fn fill(&self, m: &mut Model, bars: &[Bar], _: &[f64], out: &mut [Vec<f64>]) {
        let iv = m.interval_ms();
        let Some(s) = m.c().and_then(|c| c.sp.as_ref()) else { return };
        let (Some(first), Some(last)) = (s.bars.first(), s.bars.last()) else { return };
        let (mut j, mut spot, mut perp) = (0, 0.0, 0.0);
        for (i, b) in bars.iter().enumerate() {
            if b.t + iv <= first.t || b.t > last.t {
                while j < s.bars.len() && s.bars[j].t < b.t + iv {
                    j += 1;
                }
                continue;
            }
            while j < s.bars.len() && s.bars[j].t < b.t + iv {
                spot += s.bars[j].spot;
                perp += s.bars[j].perp;
                j += 1;
            }
            (out[0][i], out[1][i]) = (spot, perp);
        }
    }

    /// Who leads the last five minutes, and whether they agree.
    fn status(&self, m: &Model) -> (String, bool) {
        let sym = m.c().map_or("", |c| c.symbol.as_str());
        if m.trades_of(sym).is_none() || m.trades_of(&paired_of(sym)).is_none() {
            return (t("需要同一个币的币安现货和永续"), false);
        }
        let Some(s) = m.c().and_then(|c| c.sp.as_ref()).filter(|s| !s.bars.is_empty()) else {
            return (t("载入成交中…"), true);
        };
        if s.bars.iter().all(|b| b.spot_vol == 0.0) {
            return (t("还没有现货成交"), true);
        }
        if s.bars.iter().all(|b| b.perp_vol == 0.0) {
            return (t("还没有永续成交"), true);
        }
        let sum = summarize_spot_perp(&s.bars, SP_WINDOW_MS);
        let mut lead = match sum.leader {
            1 => "现货领先",
            -1 => "永续领先",
            _ => "势均力敌",
        };
        if sum.none {
            lead = "无成交";
        }
        let way = if sum.diverging { "背离" } else { "同向" };
        let since = m.set.chart.loc().at(s.since).format("%H:%M").to_string();
        (tf!("近 5 分钟%s · %s · 记录自 %s", t(lead), t(way), since), true)
    }

    fn legend(&self, _: &Model, _: &Palette) -> Vec<(String, Color)> {
        Vec::new()
    }
}
