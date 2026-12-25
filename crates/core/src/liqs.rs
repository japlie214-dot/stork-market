// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): lib/managers/marketDataManager.ts and lib/engine/alerts.ts, rewritten in Go and changed, then in Rust.

//! liqs.go: a perpetual's liquidations. Owner: order flow.
//!
//! A Binance perpetual's liquidations, as its stream tells them while something
//! reads them: a chart's 爆仓 pane, or an alert watching for a large one.
//! Binance tells at most one a second for a market, the newest, so this is a
//! sample of them, not every one; and it has no history of them, so they are
//! known from when the stream began only.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rb_deriv::{self as deriv, Liquidation, Pace};
use rb_lang::{t, tf};
use rb_market::{self as market, Bar, ForceOrder};

use crate::{
    app::post_stream,
    derivs::binance_perp,
    indicator::{LiveKind, kind_of},
    model::Model,
    spawn::Task,
    style::{Color, Palette},
};

/// How late a liquidation may come and still be one: a stream reconnecting can
/// tell one again long after.
pub const LIQ_MAX_AGE_MS: i64 = 60_000;
/// How many are kept for a market, the newest.
pub const LIQ_KEEP: usize = 20_000;
/// How long an alert firing every time keeps quiet after it fired: a cascade's
/// liquidations come a second apart.
pub const LIQ_COOLDOWN_MS: i64 = 5_000;
/// The 爆仓 kind's parameter: the notional (USDT) a liquidation is drawn as a
/// bubble over the candles from, 0 for none.
pub const LIQ_BUBBLE: usize = 0;
/// The buckets the legend reads the pace in, 20 of each.
pub const LIQ_WINDOWS: [(&str, i64); 3] = [("15s", 15_000), ("1m", 60_000), ("5m", 300_000)];
pub const PACE_NAMES: [&str; 3] = ["安静", "活跃", "连环"];

#[derive(Default)]
pub struct LiqFeed {
    /// Tells this stream from an earlier one of the market.
    pub id: u64,
    pub sym: String,
    pub stop: Option<Task>,
    /// When the stream began, Unix ms.
    pub since: i64,
    pub list: Vec<Liquidation>,
    pub seen: HashSet<String>,
    pub rev: i64,
}

#[derive(Default)]
pub struct LiqsState {
    /// The liquidations followed, by market.
    pub feeds: HashMap<String, LiqFeed>,
}

/// How busy the liquidations are now in buckets `ms` long.
pub fn liq_pace(f: &LiqFeed, ms: i64, now: i64) -> Pace {
    deriv::pace_of(&deriv::buckets(&f.list, ms, 20, now), deriv::cascade_floor(ms))
}

impl Model {
    /// The markets something reads the liquidations of: the charts' with a 爆仓
    /// pane, the tabs not shown's too, and the large-liquidation alerts'.
    pub fn liqs_wanted(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |sym: &str| {
            if binance_perp(sym) && !out.iter().any(|s| s == sym) {
                out.push(sym.into());
            }
        };
        for c in self.all_cells() {
            if c.indicators.iter().any(|i| kind_of(&i.kind).is_some_and(|k| k.live.is_some_and(|l| l.reads_liqs()))) {
                add(&c.symbol);
            }
        }
        for al in self.set.alerts.iter().filter(|al| al.active && al.cond == "liq") {
            add(&al.symbol);
        }
        out
    }

    /// Follows the markets `liqs_wanted`, and lets go of the others, with what
    /// came of them.
    pub fn sync_liqs(&mut self) {
        let want = self.liqs_wanted();
        self.liqs.feeds.retain(|sym, _| want.contains(sym));
        for sym in want {
            if self.liqs.feeds.contains_key(&sym) {
                continue;
            }
            let feed = self.feed_of(&sym);
            if feed.liq_source().is_none() {
                continue;
            }
            static IDS: AtomicU64 = AtomicU64::new(1);
            let id = IDS.fetch_add(1, Ordering::Relaxed);
            let stop = self.spawn(follow(self.post(), feed, sym.clone(), id, self.clock.clone()));
            let f = LiqFeed { id, sym: sym.clone(), stop: Some(stop), since: self.now(), ..Default::default() };
            self.liqs.feeds.insert(sym, f);
        }
    }

    /// Keeps `o`, heard at `at`, unless it came too late or was heard before,
    /// and fires the alerts it is large enough for.
    pub fn add_liq(&mut self, sym: &str, o: ForceOrder, at: i64) {
        let Some(f) = self.liqs.feeds.get_mut(sym) else { return };
        let id = format!("{}-{}-{}", o.symbol, o.t, o.sell);
        if at - o.t > LIQ_MAX_AGE_MS || f.seen.contains(&id) {
            return;
        }
        if f.seen.len() > 2 * LIQ_KEEP {
            f.seen.clear();
        }
        f.seen.insert(id.clone());
        let l = Liquidation { id, t: o.t, long: o.sell, price: o.price, qty: o.qty, notional: o.price * o.qty };
        let i = f.list.partition_point(|x| x.t <= l.t);
        f.list.insert(i, l.clone());
        if f.list.len() > LIQ_KEEP {
            f.list.drain(..f.list.len() - LIQ_KEEP);
        }
        f.rev += 1;
        self.liq_alerts(sym, &l, at);
    }

    /// Fires the large-liquidation alerts on `sym` that `l` is as large as.
    fn liq_alerts(&mut self, sym: &str, l: &Liquidation, now: i64) {
        let mut changed = false;
        let mut fired = Vec::new();
        for al in &mut self.set.alerts {
            if !al.active || al.cond != "liq" || al.symbol != sym || l.notional < al.price {
                continue;
            }
            if al.expired(now) {
                al.active = false;
                changed = true;
                continue;
            }
            if !al.once && al.triggered_at > 0 && now - al.triggered_at < LIQ_COOLDOWN_MS {
                continue;
            }
            al.triggered_at = now;
            if al.once {
                al.active = false;
            }
            fired.push(al.clone());
        }
        changed |= !fired.is_empty();
        for al in fired {
            let text = self.liq_text(sym, l);
            self.fire_alert(&al, l.price, 0, &text, now);
        }
        if changed {
            self.save();
        }
    }

    /// A price of `sym` at its own step, its thousands apart.
    pub fn comma_price(&self, sym: &str, p: f64) -> String {
        crate::alerts::commas(&self.alert_price(sym, p))
    }

    /// A liquidation read out: 多头爆仓 $312.5K · 6.25 @ 50,000.0.
    pub fn liq_text(&self, sym: &str, l: &Liquidation) -> String {
        let side = if l.long { "多头爆仓" } else { "空头爆仓" };
        format!(
            "{} ${} · {} @ {}",
            t(side),
            crate::chart::format_volume(l.notional),
            rb_lang::go::format_float(l.qty, 'f', -1),
            self.comma_price(sym, l.price)
        )
    }
}

/// A market's stream, started again with a growing pause each time it ends.
async fn follow(post: crate::post::Post, feed: Arc<dyn market::Feed>, sym: String, id: u64, clock: crate::clock::Clock) {
    let mut pause = Duration::from_secs(1);
    loop {
        let began = tokio::time::Instant::now();
        if let Some(src) = feed.liq_source() {
            let mut on = |o: ForceOrder| {
                let (at, s) = (clock.now_ms(), sym.clone());
                post_stream(&post, &sym, None, move |m| {
                    if m.liqs.feeds.get(&s).is_some_and(|f| f.id == id) {
                        m.add_liq(&s, o, at);
                    }
                });
            };
            let _ = src.stream_force_orders(&sym, &mut on).await;
        }
        if began.elapsed() > Duration::from_secs(60) {
            pause = Duration::from_secs(1);
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

/// 爆仓: the liquidations' notional in each bar, the shorts' above zero, the
/// longs' below, and the large ones as bubbles over the candles.
pub struct LiqKind;

impl LiveKind for LiqKind {
    fn rev(&self, m: &mut Model) -> i64 {
        m.c().and_then(|c| m.liqs.feeds.get(&c.symbol)).map_or(0, |f| f.rev)
    }

    fn fill(&self, m: &mut Model, bars: &[Bar], _: &[f64], out: &mut [Vec<f64>]) {
        let iv_ms = m.interval_ms();
        let Some(f) = m.c().and_then(|c| m.liqs.feeds.get(&c.symbol)) else { return };
        for (i, b) in bars.iter().enumerate() {
            if b.t + iv_ms > f.since {
                // from the bar the stream began in on
                (out[0][i], out[1][i]) = (0.0, 0.0);
            }
        }
        for l in &f.list {
            let i = bars.partition_point(|b| b.t <= l.t);
            if i == 0 || l.t >= bars[i - 1].t + iv_ms {
                continue;
            }
            if l.long {
                out[1][i - 1] -= l.notional;
            } else {
                out[0][i - 1] += l.notional;
            }
        }
    }

    fn status(&self, m: &Model) -> (String, bool) {
        m.perp_status()
    }

    fn reads_liqs(&self) -> bool {
        true
    }

    /// The pace in each window, and since when they are known.
    fn legend(&self, m: &Model, k: &Palette) -> Vec<(String, Color)> {
        let Some(f) = m.c().and_then(|c| m.liqs.feeds.get(&c.symbol)) else { return Vec::new() };
        let now = m.now();
        let mut out = Vec::new();
        for (name, ms) in LIQ_WINDOWS {
            let p = liq_pace(f, ms, now);
            let color = match p {
                Pace::Quiet => k.muted,
                Pace::Active => k.text,
                Pace::Cascade => k.amber,
            };
            out.push((format!("  {name} "), k.muted));
            out.push((t(PACE_NAMES[p as usize]), color));
        }
        let since = m.set.chart.loc().at(f.since).format("%H:%M").to_string();
        out.push((format!("  {}", tf!("自 %s 起 · 币安每秒至多推一笔，非全量", since)), k.muted));
        out
    }
}
