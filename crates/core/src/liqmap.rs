// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): hooks/useLiquidationHistory.ts and lib/render/liquidationHeatmap.ts, rewritten in Go and changed, then in Rust.

//! liqmap.go: the estimated liquidation levels' heatmap. Owner: order flow.
//!
//! 订单流 › 爆仓价位热力图: where the positions opened over a window would be
//! liquidated, by the model of `deriv::build_map`, drawn faintly behind the
//! candles. It reads its own bars and open interest, Binance's at the window's
//! period, whatever the chart's bars are.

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
    derivs::binance_perp,
    indicator::LiveKind,
    model::Model,
    spawn::Task,
    style::{Color, Palette},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiqMapWindow {
    pub name: &'static str,
    pub period: &'static str,
    pub period_ms: i64,
    pub bars: usize,
}

/// The windows the model runs over: the period of its bars and how many.
pub const LIQ_MAP_WINDOWS: [LiqMapWindow; 4] = [
    LiqMapWindow { name: "12h", period: "5m", period_ms: 300_000, bars: 144 },
    LiqMapWindow { name: "24h", period: "5m", period_ms: 300_000, bars: 288 },
    LiqMapWindow { name: "3d", period: "15m", period_ms: 900_000, bars: 288 },
    LiqMapWindow { name: "7d", period: "1h", period_ms: 3_600_000, bars: 168 },
];
/// The rows of prices the map has.
pub const LIQ_MAP_BINS: usize = 240;
/// The heatmap's colors, faint to strong: violet to amber.
pub const LIQ_MAP_LOW: Color = Color::rgb(0x5e, 0x35, 0xb1);
pub const LIQ_MAP_HIGH: Color = Color::rgb(0xff, 0xca, 0x28);

/// Historical columns only draw a 17-color ramp. Cluster summaries need the
/// exact long and short notionals of the last column only.
#[derive(Debug, Clone, Default)]
pub struct LiqMapGrid {
    pub times: Vec<i64>,
    pub bins: usize,
    pub range: deriv::Range,
    pub scale: f64,
    pub levels: Vec<u8>,
    pub latest: deriv::Map,
}

/// The map of a chart.
#[derive(Default)]
pub struct LiqMapState {
    /// Tells this map from another on the same cell.
    pub id: u64,
    pub sym: String,
    pub generation: u64,
    pub win: usize,
    pub stop: Option<Task>,
    pub m: LiqMapGrid,
    pub err: String,
    pub rev: i64,
}

impl LiqMapState {
    /// The strongest bands of the chart's map about `price`.
    pub fn clusters(&self, price: f64) -> deriv::Clusters {
        deriv::summarize_clusters(&self.m.latest, price, 2)
    }
}

pub fn compact_liq_map(mut m: deriv::Map) -> LiqMapGrid {
    let mut grid = LiqMapGrid { times: m.times.clone(), bins: m.bins, range: m.range, scale: m.scale, ..Default::default() };
    if m.times.is_empty() || m.scale <= 0.0 {
        return grid;
    }
    grid.levels = m.long.iter().zip(&m.short).map(|(&l, &s)| ((f64::from(l + s) / m.scale).min(1.0) * 16.0) as u8).collect();
    let end = m.times.len() - 1;
    m.times = m.times[end..].to_vec();
    m.long = m.long[end * m.bins..].to_vec();
    m.short = m.short[end * m.bins..].to_vec();
    grid.latest = m;
    grid
}

/// Reads a window's bars, with one more so that the first has a change of open
/// interest, and its open interest, and runs the model.
pub async fn load_liq_map(src: &Arc<dyn market::Feed>, sym: &str, w: LiqMapWindow) -> anyhow::Result<deriv::Map> {
    let derivs = src.deriv_source().ok_or_else(|| anyhow::anyhow!("no derivatives"))?;
    let kl = src.klines(sym, w.period, 0, w.bars + 1).await?;
    let hist = derivs.open_interest_hist(sym, w.period, 0, 500.min(w.bars + 1)).await?;
    let mut bars: Vec<deriv::LevelBar> = kl
        .iter()
        .filter(|b| b.h > 0.0 && b.l > 0.0 && b.c > 0.0)
        .map(|b| deriv::LevelBar { t: b.t, h: b.h, l: b.l, c: b.c, v: b.v, buy: b.buy, ..Default::default() })
        .collect();
    let samples: Vec<deriv::OiSample> = hist.iter().map(|h| deriv::OiSample { t: h.t, oi: h.oi }).collect();
    deriv::attach_oi(&mut bars, &samples, w.period_ms);
    match deriv::price_range(&bars) {
        Some(r) if bars.len() >= 2 => Ok(deriv::build_map(&bars, r, LIQ_MAP_BINS)),
        _ => Ok(deriv::Map::default()),
    }
}

impl Model {
    /// The window of the chart's first map, none without one shown.
    pub fn liq_map_win(&self) -> Option<usize> {
        let c = self.c()?;
        let ind = c.indicators.iter().find(|i| i.kind == "liqmap" && i.shows_on(&c.interval))?;
        Some(ind.params.first().map_or(1, |&p| (p.max(0.0) as usize).min(LIQ_MAP_WINDOWS.len() - 1)))
    }

    pub fn stop_liq_map(&mut self) {
        if let Some(c) = self.c_mut() {
            c.lmap = None;
        }
    }

    /// Stops the chart's map once it has none or shows another market.
    pub fn sync_liq_map(&mut self) {
        let win = self.liq_map_win();
        let Some(c) = self.c() else { return };
        if c.lmap.as_ref().is_some_and(|s| s.sym != c.symbol || s.generation != c.r#gen || Some(s.win) != win) {
            self.stop_liq_map();
        }
    }

    /// Starts the chart's map if it has none yet.
    fn start_liq_map(&mut self) -> i64 {
        let Some(win) = self.liq_map_win() else { return 0 };
        let Some(c) = self.c() else { return 0 };
        let (cell, sym, generation) = (c.id, c.symbol.clone(), c.r#gen);
        if !binance_perp(&sym) {
            return 0;
        }
        if let Some(s) = &c.lmap
            && s.sym == sym
            && s.generation == generation
            && s.win == win
        {
            return s.rev;
        }
        let Some(src) = self.derivs_of(&sym) else { return 0 };
        self.stop_liq_map();
        static IDS: AtomicU64 = AtomicU64::new(1);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        let (post, market, clock) = (self.post(), sym.clone(), self.clock.clone());
        let stop = self.spawn(async move {
            loop {
                let w = LIQ_MAP_WINDOWS[win];
                let got = load_liq_map(&src, &market, w).await;
                let failed = got.is_err();
                let got = got.map(compact_liq_map).map_err(|e| err_text(&e));
                post_stream(&post, "", Some(cell), move |m| {
                    let Some(s) = m.cell_mut(cell).and_then(|c| c.lmap.as_mut()).filter(|s| s.id == id) else { return };
                    match got {
                        Ok(grid) => {
                            s.m = grid;
                            s.err.clear();
                        }
                        Err(e) => s.err = e,
                    }
                    s.rev += 1;
                });
                // Again once the period after this one has closed, and Binance
                // has put out its open interest, some seconds after.
                let (p, now) = (w.period_ms, clock.now_ms());
                let wait = if failed { 30_000 } else { ((now / p + 1) * p - now + 20_000).max(30_000) };
                tokio::time::sleep(Duration::from_millis(wait as u64)).await;
            }
        });
        if let Some(c) = self.c_mut() {
            c.lmap = Some(LiqMapState { id, sym, generation, win, stop: Some(stop), ..Default::default() });
        }
        0
    }
}

/// 爆仓价位热力图（估算）. It has no plots: the app draws it.
pub struct LiqMapKind;

impl LiveKind for LiqMapKind {
    fn rev(&self, m: &mut Model) -> i64 {
        m.start_liq_map()
    }

    fn fill(&self, _: &mut Model, _: &[Bar], _: &[f64], _: &mut [Vec<f64>]) {}

    fn status(&self, m: &Model) -> (String, bool) {
        m.perp_status()
    }

    /// It says it is a model's, and its strongest bands either side.
    fn legend(&self, m: &Model, k: &Palette) -> Vec<(String, Color)> {
        let Some(c) = m.c().filter(|c| binance_perp(&c.symbol)) else { return Vec::new() };
        let mut out = vec![(t("估算模型"), k.amber)];
        let Some(s) = c.lmap.as_ref().filter(|s| s.rev != 0) else {
            out.push((format!("  {}", t("计算中…")), k.muted));
            return out;
        };
        if !s.err.is_empty() {
            out.push((format!("  {}", tf!("未取得：%s", shorten(&s.err, 60))), k.down));
            return out;
        }
        let Some(last) = c.live().last() else { return out };
        let clusters = s.clusters(last.c);
        let mut band = |name: &str, cluster: &Option<deriv::Cluster>, color| {
            if let Some(x) = cluster {
                out.push((format!("  {}", t(name)), k.muted));
                out.push((format!(" ${} ≈ {}", crate::chart::format_volume(x.notional), m.comma_price(&c.symbol, x.price)), color));
            }
        };
        band("上方空头", &clusters.above, k.up);
        band("下方多头", &clusters.below, k.down);
        out
    }
}
