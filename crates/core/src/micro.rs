//! micro.go: absorption and icebergs read out of the trades. Owner: order
//! flow.
//!
//! Absorption: heavy aggressive volume at one price that fails to move the
//! price through it. Iceberg: a level on the book that keeps refilling after
//! more than it showed has traded against it. Both are heuristics, worked out
//! from the trades and the book as they stream, from when they began.
//!
//! Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0,
//! commit d65197f): lib/engine/microstructure.ts,
//! lib/managers/marketDataManager.ts, rewritten and changed.

use std::collections::HashMap;

use rb_lang::{t, tf};
use rb_market::{Bar, DepthLevel, OrderBook, Trade};

use crate::{flow::LiveWant, footprint::fp_qty, indicator::LiveKind, model::Model};

/// The windows the average window is over.
pub const ABS_KEEP: usize = 30;
/// The trades the average trade needs first.
pub const ICE_WARMUP: usize = 50;
/// The events kept.
pub const MICRO_KEEP: usize = 2000;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AbsOptions {
    /// The windows the trades are summed in.
    pub window_ms: i64,
    /// A row's volume at least this many average windows' total.
    pub min_ratio: f64,
    /// And this share of the window's volume on its side.
    pub min_share: f64,
    /// The price may trade this many rows through it.
    pub slack: i64,
    /// The windows the average needs before any.
    pub warmup: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IceOptions {
    /// Traded at least this many times what the level first showed.
    pub min_traded: f64,
    /// Still showing this share of what it first did.
    pub min_refill: f64,
    /// Confirmed once the level has not traded for this long.
    pub idle_ms: i64,
    /// Or has been watched this long.
    pub max_age_ms: i64,
    /// Traded at least this many average trades.
    pub min_print: f64,
    /// And first showed at least this many.
    pub min_shown: f64,
}

// The detectors' settings: Order Flow Screener's, but for min_shown, which it
// does not have (0). A level showing dust that the price runs through is
// refilled by the next orders at the best price, as any is: two twenty minutes
// of BTC's perpetual found 9 and 7 such "icebergs", each first showing 0.002
// to 0.009 BTC, and none else; replayed, the 7 held a minute as often as the
// price did at the same moments (2 and 3 of 7). Loosened, absorption held no
// more often either (6 of 11 and 6): its thresholds stay, finding none in
// either recording.
pub const ABS_DEFAULT: AbsOptions = AbsOptions { window_ms: 10_000, min_ratio: 1.0, min_share: 0.5, slack: 1, warmup: 6 };
pub const ICE_DEFAULT: IceOptions = IceOptions { min_traded: 1.5, min_refill: 0.5, idle_ms: 3_000, max_age_ms: 30_000, min_print: 10.0, min_shown: 1.0 };

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MicroEvent {
    pub iceberg: bool,
    pub bid: bool,
    pub price: f64,
    pub start: i64,
    pub time: i64,
    pub volume: f64,
    pub ratio: f64,
    /// What an iceberg's level first showed.
    pub shown: f64,
}

#[derive(Debug, Clone, Default)]
pub struct AbsWindow {
    pub start: i64,
    /// By row.
    pub buy: HashMap<i64, f64>,
    pub sell: HashMap<i64, f64>,
    pub buy_total: f64,
    pub sell_total: f64,
    pub high: i64,
    pub low: i64,
    pub close_row: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Absorption {
    pub o: AbsOptions,
    pub w: Option<AbsWindow>,
    pub totals: Vec<f64>,
}

/// A level watched for an iceberg: `price` is its `f64::to_bits`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct IceKey {
    pub bid: bool,
    pub price: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IceCand {
    pub shown0: f64,
    pub shown: f64,
    pub traded: f64,
    pub refills: usize,
    pub first: i64,
    pub last: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Icebergs {
    pub o: IceOptions,
    pub c: HashMap<IceKey, IceCand>,
}

#[derive(Debug, Clone, Default)]
pub struct Micro {
    pub abs: Absorption,
    pub ice: Icebergs,
    /// The trades streamed, for the average trade.
    pub q: f64,
    pub n: usize,
    pub events: Vec<MicroEvent>,
}

impl Absorption {
    pub fn on_trade(&mut self, t: Trade, tick: f64) -> Vec<MicroEvent> {
        let start = t.t - t.t % self.o.window_ms;
        let mut out = Vec::new();
        if self.w.as_ref().is_some_and(|w| start > w.start) {
            out = self.close(tick);
            self.w = None;
        }
        let w = self.w.get_or_insert_with(|| AbsWindow { start, high: i64::MIN, low: i64::MAX, ..Default::default() });
        let row = (t.price / tick).round() as i64;
        if t.buy {
            *w.buy.entry(row).or_default() += t.qty;
            w.buy_total += t.qty;
        } else {
            *w.sell.entry(row).or_default() += t.qty;
            w.sell_total += t.qty;
        }
        (w.high, w.low, w.close_row) = (w.high.max(row), w.low.min(row), row);
        out
    }

    fn close(&mut self, tick: f64) -> Vec<MicroEvent> {
        let Some(w) = self.w.as_ref() else { return Vec::new() };
        let o = self.o;
        let ready = self.totals.len() >= o.warmup;
        let mut avg: f64 = self.totals.iter().sum();
        if ready {
            avg /= self.totals.len() as f64;
        }
        self.totals.push(w.buy_total + w.sell_total);
        if self.totals.len() > ABS_KEEP {
            self.totals.remove(0);
        }
        if !ready || avg <= 0.0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let end = w.start + o.window_ms;
        let event = |bid, row: i64, v: f64| MicroEvent { bid, price: row as f64 * tick, start: w.start, time: end, volume: v, ratio: v / avg, ..Default::default() };
        // sellers hitting one bid while the price holds at or above it
        for (&row, &v) in &w.sell {
            if v < avg * o.min_ratio || v < w.sell_total * o.min_share || w.low < row - o.slack || w.close_row < row {
                continue;
            }
            out.push(event(true, row, v));
        }
        // buyers lifting one offer while it holds at or below it
        for (&row, &v) in &w.buy {
            if v < avg * o.min_ratio || v < w.buy_total * o.min_share || w.high > row + o.slack || w.close_row > row {
                continue;
            }
            out.push(event(false, row, v));
        }
        out
    }
}

fn size_at(levels: &[DepthLevel], price: f64) -> f64 {
    levels.iter().find(|l| l.price == price).map_or(0.0, |l| l.qty)
}

impl Icebergs {
    /// Counts a trade into the level it hit, watched from when it first shows
    /// on top, the book as it was last.
    pub fn on_trade(&mut self, t: Trade, top: &OrderBook) {
        let k = IceKey { bid: !t.buy, price: t.price.to_bits() };
        let c = match self.c.entry(k) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let shown = size_at(if k.bid { &top.bids } else { &top.asks }, t.price);
                if shown <= 0.0 {
                    return;
                }
                e.insert(IceCand { shown0: shown, shown, first: t.t, ..Default::default() })
            }
        };
        c.traded += t.qty;
        c.last = t.t;
    }

    /// Follows what the levels watched show.
    pub fn on_book(&mut self, top: &OrderBook) {
        for (k, c) in &mut self.c {
            let size = size_at(if k.bid { &top.bids } else { &top.asks }, f64::from_bits(k.price));
            if size > c.shown {
                c.refills += 1;
            }
            c.shown = size;
        }
    }

    /// Confirms or drops the levels done with: idle a while, or watched long
    /// enough. `avg` is the average trade.
    pub fn evaluate(&mut self, now: i64, avg: f64) -> Vec<MicroEvent> {
        let mut out = Vec::new();
        let o = self.o;
        self.c.retain(|k, c| {
            if now - c.last < o.idle_ms && now - c.first < o.max_age_ms {
                return true;
            }
            if !(c.traded < o.min_print * avg || c.shown0 < o.min_shown * avg || c.traded < c.shown0 * o.min_traded || c.shown < c.shown0 * o.min_refill || c.refills == 0) {
                out.push(MicroEvent {
                    iceberg: true,
                    bid: k.bid,
                    price: f64::from_bits(k.price),
                    start: c.first,
                    time: c.last,
                    volume: c.traded,
                    ratio: c.traded / c.shown0,
                    shown: c.shown0,
                });
            }
            false
        });
        out
    }
}

impl Model {
    /// Runs the trades streamed to the chart through its detectors.
    pub fn micro_trades(&mut self, trades: &[Trade]) {
        let top = self.c().and_then(|c| self.books.feeds.get(&c.symbol)).filter(|f| f.rev != 0).map(|f| f.top.clone());
        let Some(fp) = self.c_mut().and_then(|c| c.fp.as_mut()) else { return };
        let step = fp.step;
        let m = &mut fp.micro;
        if m.abs.o.window_ms == 0 {
            (m.abs.o, m.ice.o) = (ABS_DEFAULT, ICE_DEFAULT);
        }
        let mut found = Vec::new();
        for &t in trades {
            (m.q, m.n) = (m.q + t.qty, m.n + 1);
            found.extend(m.abs.on_trade(t, step));
            if let Some(top) = &top {
                m.ice.on_trade(t, top);
            }
        }
        self.micro_found(found);
    }

    /// Follows the book of `sym` on the charts of it with trades streaming, the
    /// tabs not shown's too, and confirms their icebergs.
    pub fn micro_book(&mut self, sym: &str) {
        let Some(top) = self.books.feeds.get(sym).map(|f| f.top.clone()) else { return };
        let cells: Vec<_> = self.all_cells().filter(|c| c.fp.is_some() && c.symbol == sym).map(|c| c.id).collect();
        for id in cells {
            self.on(id, |m| {
                let Some(fp) = m.c_mut().and_then(|c| c.fp.as_mut()) else { return };
                let micro = &mut fp.micro;
                if micro.abs.o.window_ms == 0 {
                    return;
                }
                micro.ice.on_book(&top);
                if micro.n >= ICE_WARMUP {
                    let found = micro.ice.evaluate(fp.newest, micro.q / micro.n as f64);
                    m.micro_found(found);
                }
            });
        }
    }

    /// Keeps what the detectors found, and alerts of it where the chart's kind
    /// asks to.
    fn micro_found(&mut self, found: Vec<MicroEvent>) {
        if found.is_empty() {
            return;
        }
        let Some(c) = self.c_mut() else { return };
        let Some(fp) = c.fp.as_mut() else { return };
        let events = &mut fp.micro.events;
        events.extend(found.iter().cloned());
        let over = events.len().saturating_sub(MICRO_KEEP);
        events.drain(..over);
        if !c.indicators.iter().any(|i| i.kind == "micro" && i.shows_on(&c.interval) && i.params.first() == Some(&1.0)) {
            return;
        }
        let sym = c.symbol.clone();
        for ev in &found {
            let text = self.micro_text(&sym, ev);
            self.micro_alert(&sym, &text);
        }
    }

    /// Tells of an absorption or iceberg found: a toast, and the desktop's
    /// notification.
    fn micro_alert(&mut self, sym: &str, text: &str) {
        let text = format!("{} · {text}", self.ticker_name(sym));
        self.say(&text);
        self.host.notify(&t("OpenBar 订单流警报"), &text);
    }

    /// What an event was.
    pub fn micro_text(&self, sym: &str, ev: &MicroEvent) -> String {
        let (price, vol) = (self.alert_price(sym, ev.price), fp_qty(ev.volume));
        match (ev.iceberg, ev.bid) {
            (true, true) => tf!("冰山买单 %s：成交 %s，是挂出 %s 的 %.1f 倍，仍在补单", price, vol, fp_qty(ev.shown), ev.ratio),
            (true, false) => tf!("冰山卖单 %s：成交 %s，是挂出 %s 的 %.1f 倍，仍在补单", price, vol, fp_qty(ev.shown), ev.ratio),
            (false, true) => tf!("吸收：%s 处卖出 %s（平均 10 秒成交量的 %.1f 倍），价格守住", price, vol, ev.ratio),
            (false, false) => tf!("吸收：%s 处买入 %s（平均 10 秒成交量的 %.1f 倍），价格守住", price, vol, ev.ratio),
        }
    }
}

/// Marks what the detectors found over the candles; the app paints them.
pub struct MicroKind;

impl LiveKind for MicroKind {
    fn wants(&self) -> LiveWant {
        LiveWant { trades: true, book: true, ..Default::default() }
    }

    fn rev(&self, m: &mut Model) -> i64 {
        m.c().and_then(|c| c.fp.as_ref()).map_or(0, |fp| fp.rev)
    }

    fn fill(&self, _: &mut Model, _: &[Bar], _: &[f64], _: &mut [Vec<f64>]) {}

    fn status(&self, m: &Model) -> (String, bool) {
        let Some(c) = m.c() else { return (String::new(), true) };
        if m.trades_of(&c.symbol).is_none() || m.books_of(&c.symbol).is_none() {
            return (t("需要逐笔成交和实时盘口：只支持币安现货和永续"), false);
        }
        let Some(fp) = c.fp.as_ref().filter(|fp| fp.streamed_from != 0) else { return (t("载入成交中…"), true) };
        let since = chrono::TimeZone::timestamp_millis_opt(&chrono::Local, fp.streamed_from).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default();
        (tf!("实验 · 自 %s 起 %d 个", since, fp.micro.events.len()), true)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn tr(price: f64, qty: f64, buy: bool, t: i64) -> Trade {
        Trade { t, price, qty, buy, ..Default::default() }
    }

    /// lib/engine/microstructure.ts's samples: heavy selling into a bid that
    /// held flags an absorption once six windows have warmed the average up;
    /// the price trading three rows through it flags none.
    #[test]
    fn absorption() {
        let run = |last: f64| {
            let mut d = Absorption { o: ABS_DEFAULT, ..Default::default() };
            for w in 0..6i64 {
                for i in 0..10i64 {
                    d.on_trade(tr(100.0 + (i % 2) as f64, 1.0, i % 2 == 1, w * 10_000 + i * 500), 1.0);
                }
            }
            for i in 0..30i64 {
                d.on_trade(tr(100.0, 1.0, false, 60_000 + i * 100), 1.0);
            }
            d.on_trade(tr(last, 1.0, last > 100.0, 69_000), 1.0);
            d.on_trade(tr(last, 1.0, last > 100.0, 70_000), 1.0) // closes the window
        };
        let ev = run(101.0);
        assert!(
            ev.len() == 1 && ev[0].bid && !ev[0].iceberg && ev[0].price == 100.0 && ev[0].volume == 30.0 && (ev[0].ratio - 3.0).abs() <= 1e-9 && ev[0].time == 70_000,
            "held: {ev:?}"
        );
        let ev = run(97.0);
        assert!(ev.is_empty(), "traded through: {ev:?}");
    }

    /// microstructure.ts's samples: a level that traded through what it showed
    /// and refilled is an iceberg once idle; one simply consumed is not.
    #[test]
    fn icebergs() {
        let level = |price, qty| DepthLevel { price, qty, ..Default::default() };
        let book = |bid: f64| OrderBook { bids: vec![level(100.0, bid)], asks: vec![level(101.0, 5.0)], ..Default::default() };
        let opts = IceOptions { min_shown: 0.0, ..ICE_DEFAULT }; // the source's
        let mut ic = Icebergs { o: opts, ..Default::default() };
        let mut b = book(5.0);
        for i in 0..4i64 {
            ic.on_trade(tr(100.0, 3.0, false, 1_000 + i * 200), &b);
            b = book(if i % 2 == 1 { 5.0 } else { 2.0 }); // dips, then refills
            ic.on_book(&b);
        }
        let ev = ic.evaluate(2_000, 1.0);
        assert!(ev.is_empty(), "still trading: {ev:?}");
        let ev = ic.evaluate(6_000, 1.0);
        assert!(ev.len() == 1 && ev[0].iceberg && ev[0].bid && ev[0].price == 100.0 && ev[0].volume == 12.0 && ev[0].ratio == 12.0 / 5.0, "refilled: {ev:?}");
        let mut ic = Icebergs { o: opts, ..Default::default() };
        ic.on_trade(tr(100.0, 6.0, false, 1_000), &book(5.0));
        ic.on_book(&OrderBook { bids: vec![level(99.0, 5.0)], ..Default::default() });
        let ev = ic.evaluate(10_000, 1.0);
        assert!(ev.is_empty(), "consumed: {ev:?}");
        // A level showing dust, refilled as the price runs through it, is
        // none: it showed less than an average trade.
        for min_shown in [0.0, ICE_DEFAULT.min_shown] {
            let mut ic = Icebergs { o: IceOptions { min_shown, ..ICE_DEFAULT }, ..Default::default() };
            ic.on_trade(tr(100.0, 2.0, false, 1_000), &book(0.002));
            ic.on_book(&book(0.004));
            let ev = ic.evaluate(10_000, 0.1);
            assert_eq!(ev.len(), usize::from(min_shown == 0.0), "dust, min_shown {min_shown}: {ev:?}");
        }
    }
}
