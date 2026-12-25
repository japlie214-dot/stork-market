// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): lib/engine/liquidationLevels.ts, rewritten in Go and changed.

//! Estimated liquidation levels. Exchanges do not say where the positions
//! open would be liquidated, so this estimates it as the public heatmaps do:
//!
//!  1. Open interest rising over a bar is positions opened near its typical
//!     price (H+L+C)/3, split into longs and shorts by its taker buy share.
//!  2. They are spread over the usual leverage tiers, each liquidated at a
//!     price that follows from the entry.
//!  3. A level stays till price trades through it, liquidating what waits
//!     there, and shrinks in proportion as open interest falls.
//!
//! What comes out is a column a bar of the notional still waiting at each
//! price, for a price × time heatmap.

use std::collections::HashMap;

use rb_lang::go::{max, min};

/// A bar the model reads: its open time (Unix ms), prices, open interest at
/// its close (base units, 0 unknown), volume and taker buy volume (base).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LevelBar {
    pub t: i64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub oi: f64,
    pub v: f64,
    pub buy: f64,
}

/// A leverage and the share of new positions taken at it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tier {
    pub leverage: f64,
    pub weight: f64,
}

/// The retail leverage mix the public heatmaps assume.
pub const TIERS: [Tier; 4] = [
    Tier { leverage: 10.0, weight: 0.25 },
    Tier { leverage: 25.0, weight: 0.30 },
    Tier { leverage: 50.0, weight: 0.25 },
    Tier { leverage: 100.0, weight: 0.20 },
];

/// The lowest tier's maintenance margin rate on the big exchanges.
pub const MAINTENANCE_MARGIN: f64 = 0.004;

/// Where a position entered at `entry` with `leverage` on isolated margin is
/// liquidated.
pub fn liq_price(entry: f64, leverage: f64, long: bool) -> f64 {
    if long {
        entry * (1.0 - 1.0 / leverage + MAINTENANCE_MARGIN)
    } else {
        entry * (1.0 + 1.0 / leverage - MAINTENANCE_MARGIN)
    }
}

/// The prices a map spans.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

/// The bars' range widened, by 35% of it and to 4% of the last close each side
/// at least, so the nearer tiers around the action show.
pub fn price_range(bars: &[LevelBar]) -> Option<Range> {
    const PAD_FRACTION: f64 = 0.35;
    const MIN_HALF_WIDTH: f64 = 0.04;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for b in bars {
        if b.l > 0.0 {
            lo = lo.min(b.l);
        }
        if b.h > 0.0 {
            hi = hi.max(b.h);
        }
    }
    if lo.is_infinite() || hi.is_infinite() {
        return None;
    }
    let mut last = bars.last()?.c;
    if last <= 0.0 {
        last = (lo + hi) / 2.0;
    }
    let pad = max((hi - lo) * PAD_FRACTION, last * MIN_HALF_WIDTH * 0.5);
    Some(Range {
        min: max(0.0, min(lo - pad, last * (1.0 - MIN_HALF_WIDTH))),
        max: max(hi + pad, last * (1.0 + MIN_HALF_WIDTH)),
    })
}

impl Range {
    /// The bin of `bins` over the range `price` falls in, outside [0, bins)
    /// when out of it.
    pub fn bin(&self, price: f64, bins: usize) -> i64 {
        let at = ((price - self.min) / (self.max - self.min) * bins as f64).floor();
        // NaN is far below every bin, as Go's conversion makes it on amd64.
        if at.is_nan() { i64::MIN } else { at as i64 }
    }

    /// `bin`'s middle.
    pub fn price(&self, bin: usize, bins: usize) -> f64 {
        self.min + (bin as f64 + 0.5) / bins as f64 * (self.max - self.min)
    }
}

/// The notional waiting at each price after each bar: column c's bin b at
/// `c * bins + b`, bin 0 the lowest price.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Map {
    pub times: Vec<i64>,
    pub range: Range,
    pub bins: usize,
    pub long: Vec<f32>,
    pub short: Vec<f32>,
    /// The 99th percentile of the cells with any, for color.
    pub scale: f64,
}

/// Runs the model over `bars`, oldest first.
pub fn build_map(bars: &[LevelBar], r: Range, bins: usize) -> Map {
    let cols = bars.len();
    let mut m = Map {
        times: bars.iter().map(|b| b.t).collect(),
        range: r,
        bins,
        long: vec![0.0; cols * bins],
        short: vec![0.0; cols * bins],
        scale: 0.0,
    };
    let (mut long, mut short) = (vec![0.0f64; bins], vec![0.0f64; bins]);
    let span = r.max - r.min;
    let mut prev_oi = 0.0;
    let mut occupied = 0;
    let inside = |i: i64| usize::try_from(i).ok().filter(|&i| i < bins);
    for (c, b) in bars.iter().enumerate() {
        // Price trading through a level liquidates what waits there: longs'
        // below their entries, shorts' above.
        if span > 0.0 && b.l > 0.0 && b.h > 0.0 {
            let from = r.bin(b.l, bins).clamp(0, bins as i64) as usize;
            long[from..].fill(0.0);
            let to = r.bin(b.h, bins).saturating_add(1).clamp(0, bins as i64) as usize;
            short[..to].fill(0.0);
        }
        let oi = b.oi;
        if oi > 0.0 && prev_oi > 0.0 {
            let delta = oi - prev_oi;
            if delta > 0.0 {
                let entry = (b.h + b.l + b.c) / 3.0;
                let notional = delta * entry;
                let buy = if b.v > 0.0 { min(1.0, max(0.0, b.buy / b.v)) } else { 0.5 };
                for t in TIERS {
                    if let Some(i) = inside(r.bin(liq_price(entry, t.leverage, true), bins)) {
                        long[i] += notional * buy * t.weight;
                    }
                    if let Some(i) = inside(r.bin(liq_price(entry, t.leverage, false), bins)) {
                        short[i] += notional * (1.0 - buy) * t.weight;
                    }
                }
            } else if delta < 0.0 {
                let keep = oi / prev_oi;
                for v in long.iter_mut().chain(short.iter_mut()) {
                    *v *= keep;
                }
            }
        }
        if b.oi > 0.0 {
            prev_oi = b.oi;
        }
        for i in 0..bins {
            let (l, s) = (long[i] as f32, short[i] as f32);
            (m.long[c * bins + i], m.short[c * bins + i]) = (l, s);
            if l + s > 0.0 {
                occupied += 1;
            }
        }
    }
    let mut cells = Vec::with_capacity(occupied);
    cells.extend(m.long.iter().zip(&m.short).map(|(l, s)| l + s).filter(|&v| v > 0.0));
    if !cells.is_empty() {
        cells.sort_unstable_by(f32::total_cmp);
        let at = (cells.len() as f64 * 0.99) as usize;
        m.scale = f64::from(cells[at.min(cells.len() - 1)]);
    }
    m
}

/// A band of waiting liquidations: its middle price, notional, and whether it
/// is longs'.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cluster {
    pub price: f64,
    pub notional: f64,
    pub long: bool,
}

/// The strongest bands either side of price in the last column: shorts' above,
/// bought back if price rises into them, longs' below, sold if it falls into
/// them; and the totals.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Clusters {
    pub above: Option<Cluster>,
    pub below: Option<Cluster>,
    pub long_total: f64,
    pub short_total: f64,
}

/// Reads `m`'s last column about `price`, pooling `window` bins each side of a
/// bin so that a band reads as one level.
pub fn summarize_clusters(m: &Map, price: f64, window: usize) -> Clusters {
    let mut s = Clusters::default();
    let cols = m.times.len();
    if cols == 0 || price <= 0.0 {
        return s;
    }
    let off = (cols - 1) * m.bins;
    let pooled = |a: &[f32], bin: usize| {
        (bin.saturating_sub(window)..=(bin + window).min(m.bins - 1))
            .fold(0.0, |sum, i| sum + f64::from(a[off + i]))
    };
    for b in 0..m.bins {
        s.long_total += f64::from(m.long[off + b]);
        s.short_total += f64::from(m.short[off + b]);
        let p = m.range.price(b, m.bins);
        if p > price && m.short[off + b] > 0.0 {
            let n = pooled(&m.short, b);
            if s.above.is_none_or(|c| n > c.notional) {
                s.above = Some(Cluster { price: p, notional: n, long: false });
            }
        } else if p < price && m.long[off + b] > 0.0 {
            let n = pooled(&m.long, b);
            if s.below.is_none_or(|c| n > c.notional) {
                s.below = Some(Cluster { price: p, notional: n, long: true });
            }
        }
    }
    s
}

/// Open interest (base units) at `t`, as Binance's history has it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OiSample {
    pub t: i64,
    pub oi: f64,
}

/// Gives each bar the open interest at its close: the sample at the end of its
/// period, else at its open, else the bar before's.
pub fn attach_oi(bars: &mut [LevelBar], hist: &[OiSample], period_ms: i64) {
    let at: HashMap<i64, f64> = hist.iter().filter(|h| h.oi > 0.0).map(|h| (h.t, h.oi)).collect();
    let mut last = 0.0;
    for b in bars {
        last = *at.get(&(b.t + period_ms)).or_else(|| at.get(&b.t)).unwrap_or(&last);
        b.oi = last;
    }
}
