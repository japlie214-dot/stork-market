// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): lib/adapters/binance.ts, rewritten in Go and changed, then in Rust.

//! derivs.go: a perpetual's open interest and funding. Owner: order flow.
//!
//! A Binance USDⓈ-M perpetual's derivatives data on a chart: its open
//! interest, polled every 5 seconds, and its history, which Binance keeps for
//! 30 days, in the periods nearest the bars'. A chart showing one of the kinds
//! reading it (持仓量) has a feed of its own, stopped once none is on it or the
//! chart shows something else.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rb_deriv as deriv;
use rb_lang::{t, tf};
use rb_market::{self as market, Bar};

use crate::{
    app::{err_text, post_stream, shorten},
    cell::CellId,
    indicator::{LiveKind, kind_of},
    model::Model,
    post::Post,
    spawn::Task,
    style::{Color, Palette},
};

pub const DERIV_POLL_MS: i64 = 5_000;
pub const DERIV_KEEP_MS: i64 = 24 * 3_600_000;
/// The oi kind's parameters: the open interest or its change, and its unit.
pub const OI_SHOW: usize = 0;
pub const OI_UNIT: usize = 1;
pub const REGIME_WINDOWS: [(&str, i64); 3] = [("1m", 60_000), ("5m", 300_000), ("15m", 900_000)];
pub const REGIME_NAMES: [&str; 5] = ["持平", "新多", "空头回补", "新空", "多头平仓"];

pub struct DerivFeed {
    /// Tells this feed from another on the same cell.
    pub id: u64,
    pub sym: String,
    /// The cell's, as it started: another market or bar size ends it.
    pub generation: u64,
    /// The polls and the seed.
    pub tasks: Vec<Task>,
    /// A feed with a derivatives source.
    pub src: Arc<dyn market::Feed>,
    /// Grows as more comes.
    pub rev: i64,
    pub err: String,
    /// Of the history, as Binance names it.
    pub period: String,
    /// The polls, open interest with the chart's price as it came, after the
    /// 5-minute history's last half hour, for the regimes.
    pub live: Vec<deriv::Point>,
    /// The history in `period`, oldest first, back to `hist_from`;
    /// `hist_done` once there is nothing older (30 days back).
    pub hist: Vec<market::OpenInterest>,
    pub hist_from: i64,
    pub hist_done: bool,
    pub hist_busy: bool,
}

/// Whether `sym` is a Binance USDⓈ-M perpetual, whose derivatives data is read.
pub fn binance_perp(sym: &str) -> bool {
    market::exchange_of(sym).is_some_and(|ex| ex.prefix.is_empty()) && market::is_perp(sym) && !market::is_yahoo(sym) && !market::is_eastmoney(sym)
}

/// The period of open interest's history for bars `ms` long: the longest not
/// longer, 5 minutes at the least.
pub fn oi_period(ms: i64) -> &'static str {
    let periods = market::derivs::OI_PERIODS;
    periods.iter().rev().find(|p| p.1 <= ms).unwrap_or(&periods[0]).0
}

fn period_ms(name: &str) -> i64 {
    market::derivs::OI_PERIODS.iter().find(|p| p.0 == name).map_or(0, |p| p.1)
}

fn source(f: &Arc<dyn market::Feed>) -> anyhow::Result<&dyn market::feed::DerivSource> {
    f.deriv_source().ok_or_else(|| anyhow::anyhow!("no derivatives"))
}

/// Sorted by time, one a time.
fn tidy(points: &mut Vec<deriv::Point>) {
    points.sort_by_key(|p| p.t);
    points.dedup_by_key(|p| p.t);
}

/// The last half hour of `sym`'s 5-minute history of open interest, each priced
/// by the minute bar closing as it was taken.
pub async fn seed_points(src: &Arc<dyn market::Feed>, sym: &str) -> anyhow::Result<Vec<deriv::Point>> {
    let hist = source(src)?.open_interest_hist(sym, "5m", 0, 7).await?;
    let bars = src.klines(sym, "1m", 0, 60).await?;
    Ok(hist
        .iter()
        .filter_map(|h| bars.iter().find(|b| b.t + 60_000 == h.t).map(|b| deriv::Point { t: h.t, oi: h.oi, price: b.c }))
        .collect())
}

impl DerivFeed {
    pub fn new(sym: &str, generation: u64, src: Arc<dyn market::Feed>, period: &str) -> DerivFeed {
        static IDS: AtomicU64 = AtomicU64::new(1);
        DerivFeed {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            sym: sym.into(),
            generation,
            tasks: Vec::new(),
            src,
            rev: 0,
            err: String::new(),
            period: period.into(),
            live: Vec::new(),
            hist: Vec::new(),
            hist_from: 0,
            hist_done: false,
            hist_busy: false,
        }
    }

    /// A poll's answer, with the chart's price as it came.
    pub fn add_poll(&mut self, got: Result<market::OpenInterest, String>, price: f64) {
        let oi = match got {
            Ok(oi) => oi,
            Err(e) => {
                self.err = e;
                return;
            }
        };
        self.err.clear();
        self.live.push(deriv::Point { t: oi.t, oi: oi.oi, price });
        let n = self.live.len();
        if n > 1 && self.live[n - 2].t >= oi.t {
            // out of order, or the seed came after
            tidy(&mut self.live);
        }
        let cut = oi.t - DERIV_KEEP_MS;
        let i = self.live.partition_point(|p| p.t < cut);
        self.live.drain(..i);
    }

    pub fn add_seed(&mut self, mut pts: Vec<deriv::Point>) {
        pts.append(&mut self.live);
        self.live = pts;
        tidy(&mut self.live);
    }

    /// Adds the history's newest samples, those newer than it has.
    pub fn add_tail(&mut self, tail: &[market::OpenInterest]) {
        for h in tail {
            // none: want_hist reads it whole
            if self.hist.last().is_some_and(|last| h.t > last.t) {
                self.hist.push(*h);
            }
        }
    }

    /// The open interest as it was last known at `t`, from the history and the
    /// polls, if known within `stale` ms before `t`.
    pub fn oi_at(&self, t: i64, stale: i64) -> Option<market::OpenInterest> {
        let mut best = market::OpenInterest::default();
        let i = self.hist.partition_point(|h| h.t <= t);
        if i > 0 {
            best = self.hist[i - 1];
        }
        let i = self.live.partition_point(|p| p.t <= t);
        if i > 0 && self.live[i - 1].t > best.t {
            let p = self.live[i - 1];
            best = market::OpenInterest { t: p.t, oi: p.oi, value: p.oi * p.price };
        }
        (best.t > 0 && t - best.t <= stale).then_some(best)
    }

    /// The joint move of price and open interest over the last `window` ms,
    /// none till the polls reach back that far.
    pub fn regime(&self, window: i64) -> Option<deriv::Change> {
        deriv::window_change(&self.live, window)
    }
}

/// Posts `f` to the feed `id` on `cell`, if it is still the one, and counts it.
fn deliver(post: &Post, sym: &str, cell: CellId, id: u64, f: impl FnOnce(&mut Model, &mut DerivFeed) + Send + 'static) {
    post_stream(post, sym, Some(cell), move |m| {
        let Some(mut feed) = m.cell_mut(cell).and_then(|c| c.deriv.take()) else { return };
        if feed.id == id {
            f(m, &mut feed);
            feed.rev += 1;
        }
        if let Some(c) = m.cell_mut(cell) {
            c.deriv = Some(feed);
        }
    });
}

/// Asks for the open interest every DERIV_POLL_MS, keeping a day of them; and
/// every 5 minutes for the history's newest, which Binance puts out some
/// minutes after the period ends, for the bars that closed before the polls
/// began.
async fn poll(post: Post, src: Arc<dyn market::Feed>, sym: String, cell: CellId, id: u64, period: &'static str) {
    for n in 0_u64.. {
        let Ok(s) = source(&src) else { return };
        if n % 60 == 0
            && let Ok(tail) = s.open_interest_hist(&sym, period, 0, 3).await
        {
            deliver(&post, &sym, cell, id, move |_, f| f.add_tail(&tail));
        }
        let got = s.open_interest(&sym).await.map_err(|e| err_text(&e));
        deliver(&post, &sym, cell, id, move |m, f| {
            let price = m.cell(cell).and_then(|c| c.live().last().map(|b| b.c)).unwrap_or(0.0);
            f.add_poll(got, price);
        });
        tokio::time::sleep(Duration::from_millis(DERIV_POLL_MS as u64)).await;
    }
}

impl Model {
    /// Where the derivatives of `sym` come from.
    pub fn derivs_of(&self, sym: &str) -> Option<Arc<dyn market::Feed>> {
        if !binance_perp(sym) {
            return None;
        }
        let feed = self.feed_of(sym);
        feed.deriv_source()?;
        Some(feed)
    }

    /// Starts the chart's feed if it has none yet; false for a market without
    /// one.
    pub fn derivs_for(&mut self) -> bool {
        let Some(c) = self.c() else { return false };
        let (cell, sym, generation) = (c.id, c.symbol.clone(), c.r#gen);
        if !binance_perp(&sym) || c.live().is_empty() {
            return false;
        }
        if c.deriv.as_ref().is_some_and(|f| f.generation == generation && f.sym == sym) {
            return true;
        }
        let Some(src) = self.derivs_of(&sym) else { return false };
        self.stop_derivs();
        let period = oi_period(self.interval_ms());
        let mut f = DerivFeed::new(&sym, generation, src.clone(), period);
        f.tasks.push(self.spawn(poll(self.post(), src.clone(), sym.clone(), cell, f.id, period)));
        let (post, id) = (self.post(), f.id);
        f.tasks.push(self.spawn(async move {
            if let Ok(pts) = seed_points(&src, &sym).await {
                deliver(&post, &sym, cell, id, move |_, f| f.add_seed(pts));
            }
        }));
        if let Some(c) = self.c_mut() {
            c.deriv = Some(f);
        }
        true
    }

    /// Asks for the history back to `need`, unless it is on its way or there is
    /// no more.
    pub fn want_hist(&mut self, need: i64) {
        let post = self.post();
        let Some(c) = self.c_mut() else { return };
        let cell = c.id;
        let Some(f) = c.deriv.as_mut() else { return };
        if f.hist_busy || f.hist_done || f.hist_from != 0 && f.hist_from <= need {
            return;
        }
        f.hist_busy = true;
        let mut end = f.hist_from;
        if end > 0 {
            end -= 1;
        }
        let (src, sym, period, id) = (f.src.clone(), f.sym.clone(), f.period.clone(), f.id);
        self.spawn(async move {
            let page = match source(&src) {
                Ok(s) => s.open_interest_hist(&sym, &period, end, 500).await,
                Err(e) => Err(e),
            };
            deliver(&post, &sym, cell, id, move |m, f| m.hist_page(f, page));
        })
        .detach();
    }

    pub fn hist_page(&mut self, f: &mut DerivFeed, page: anyhow::Result<Vec<market::OpenInterest>>) {
        f.hist_busy = false;
        let mut page = match page {
            Ok(page) => page,
            Err(e) => {
                f.err = err_text(&e);
                f.hist_done = true; // not asked again till the chart opens anew
                return;
            }
        };
        let from = f.hist_from;
        if page.first().is_none_or(|p| from != 0 && p.t >= from) {
            f.hist_done = true;
            return;
        }
        let full = page.len() >= 500;
        page.retain(|h| from == 0 || h.t < from);
        page.append(&mut f.hist);
        f.hist = page;
        f.hist_from = f.hist[0].t;
        f.hist_done = !full || f.hist_from < self.now() - 30 * 24 * 3_600_000;
    }

    /// Stops the chart's feed once nothing on it reads the feed or it shows
    /// another market or bar size.
    pub fn sync_derivs(&mut self) {
        let Some(c) = self.c() else { return };
        let Some(f) = &c.deriv else { return };
        let read = c.indicators.iter().any(|i| kind_of(&i.kind).is_some_and(|k| k.live.is_some_and(|l| l.reads_derivs())));
        if f.generation != c.r#gen || f.sym != c.symbol || !read {
            self.stop_derivs();
        }
    }

    pub fn stop_derivs(&mut self) {
        if let Some(c) = self.c_mut() {
            c.deriv = None;
        }
    }

    /// The status of a kind that reads Binance's USDⓈ-M perpetuals only.
    pub(crate) fn perp_status(&self) -> (String, bool) {
        if self.c().is_some_and(|c| binance_perp(&c.symbol)) {
            (String::new(), true)
        } else {
            (t("仅币安 U 本位永续可用"), false)
        }
    }
}

/// 持仓量: the open interest as each bar closed.
pub struct OiKind;

impl LiveKind for OiKind {
    fn rev(&self, m: &mut Model) -> i64 {
        if !m.derivs_for() {
            return 0;
        }
        if let Some(t) = m.c().and_then(|c| c.live().first().map(|b| b.t)) {
            m.want_hist(t);
        }
        m.c().and_then(|c| c.deriv.as_ref()).map_or(0, |f| f.rev)
    }

    fn fill(&self, m: &mut Model, bars: &[Bar], p: &[f64], out: &mut [Vec<f64>]) {
        let (iv_ms, now) = (m.interval_ms(), m.now());
        let Some(c) = m.c() else { return };
        let Some(f) = c.deriv.as_ref().filter(|f| f.sym == c.symbol) else { return };
        let pms = period_ms(&f.period);
        // Known within the bar; bars shorter than the history's period between
        // its samples, from the one before.
        let stale = if iv_ms < pms { pms } else { iv_ms - 1 };
        let value = p[OI_UNIT] == 1.0;
        let mut prev = f64::NAN;
        for (i, b) in bars.iter().enumerate() {
            let v = match f.oi_at((b.t + iv_ms).min(now + DERIV_POLL_MS), stale) {
                None => f64::NAN,
                Some(oi) if value && oi.value > 0.0 => oi.value,
                Some(oi) if value => oi.oi * b.c,
                Some(oi) => oi.oi,
            };
            if p[OI_SHOW] == 1.0 {
                out[1][i] = v - prev;
            } else {
                out[0][i] = v;
            }
            prev = v;
        }
    }

    fn status(&self, m: &Model) -> (String, bool) {
        m.perp_status()
    }

    fn reads_derivs(&self) -> bool {
        true
    }

    /// The regime over each window: up colored when price rose, down when it
    /// fell.
    fn legend(&self, m: &Model, k: &Palette) -> Vec<(String, Color)> {
        let Some(c) = m.c() else { return Vec::new() };
        let Some(f) = c.deriv.as_ref().filter(|f| f.sym == c.symbol) else { return Vec::new() };
        if !f.err.is_empty() && f.live.is_empty() && f.hist.is_empty() {
            return vec![(format!("  {}", tf!("持仓量未取得：%s", shorten(&f.err, 60))), k.down)];
        }
        let mut out = Vec::new();
        for (name, ms) in REGIME_WINDOWS {
            let (mut words, mut color) = (t("收集中"), k.muted);
            if let Some(change) = f.regime(ms) {
                words = t(REGIME_NAMES[change.regime as usize]);
                if change.regime != deriv::Regime::Flat {
                    color = if change.price > 0.0 { k.up } else { k.down };
                }
            }
            out.push((format!("  {name} "), k.muted));
            out.push((words, color));
        }
        out
    }
}

/// A Binance perpetual's funding as the legend reads it, once it is known how
/// many hours apart it settles: over 8 hours and a year, and the mark price's
/// basis over the index.
pub fn funding_text(f: &market::Funding) -> String {
    if f.hours <= 0.0 {
        return String::new();
    }
    let year = deriv::annualized(f.rate, f.hours) * 100.0;
    let mut s = tf!("（年化 %+.2f%%）", year);
    if f.hours != 8.0 {
        s = tf!("（%g 小时一次，折 8h %+.4f%%，年化 %+.2f%%）", f.hours, deriv::funding_8h(f.rate, f.hours) * 100.0, year);
    }
    let bps = deriv::basis_bps(f.mark, f.index);
    if !bps.is_nan() {
        s += &tf!("  ·  基差 %+.1f bp", bps);
    }
    s
}
