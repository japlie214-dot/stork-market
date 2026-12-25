// Ported from https://github.com/zadescoxp/order-flow-screener (Apache-2.0, commit d65197f): lib/engine/derivatives.ts, rewritten in Go and changed.

//! Works out what a perpetual's derivatives data says: the joint move of
//! price and open interest, funding over a common interval, the basis, and its
//! liquidations in buckets. Pure functions: the app keeps the data and draws
//! what they work out.

mod levels;

pub use levels::*;

/// A funding rate settled every `hours` hours restated over 8, so that
/// perpetuals settling every 1, 4 or 8 hours compare.
pub fn funding_8h(rate: f64, hours: f64) -> f64 {
    rate * 8.0 / if hours <= 0.0 { 8.0 } else { hours }
}

/// A funding rate settled every `hours` hours over a year.
pub fn annualized(rate: f64, hours: f64) -> f64 {
    rate * 24.0 / if hours <= 0.0 { 8.0 } else { hours } * 365.0
}

/// The mark price's premium over the index, in basis points; NaN without both.
pub fn basis_bps(mark: f64, index: f64) -> f64 {
    if mark <= 0.0 || index <= 0.0 {
        return f64::NAN;
    }
    (mark - index) / index * 1e4
}

/// What the joint move of price and open interest says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Regime {
    /// Either barely moved.
    #[default]
    Flat,
    /// Price up, open interest up.
    NewLongs,
    /// Price up, open interest down.
    ShortCovering,
    /// Price down, open interest up.
    NewShorts,
    /// Price down, open interest down.
    LongUnwind,
}

// Moves smaller than these fractions count as flat: 0.05% of price, 0.1% of
// open interest.
pub const PRICE_FLAT: f64 = 0.0005;
pub const OI_FLAT: f64 = 0.001;

/// The regime of a price change and an open interest change, as fractions
/// (0.001 is 0.1%).
pub fn classify(price_change: f64, oi_change: f64) -> Regime {
    if price_change.abs() < PRICE_FLAT || oi_change.abs() < OI_FLAT {
        return Regime::Flat;
    }
    match (price_change > 0.0, oi_change > 0.0) {
        (true, true) => Regime::NewLongs,
        (true, false) => Regime::ShortCovering,
        (false, true) => Regime::NewShorts,
        (false, false) => Regime::LongUnwind,
    }
}

/// Open interest (base units) and the price at `t` (Unix ms).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    pub t: i64,
    pub oi: f64,
    pub price: f64,
}

/// How price and open interest moved over a window.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Change {
    /// A fraction.
    pub price: f64,
    /// A fraction.
    pub oi: f64,
    /// Base units.
    pub oi_delta: f64,
    pub regime: Regime,
    pub from: Point,
    pub to: Point,
}

/// The longest gap between samples [`window_change`] reads across: Binance's
/// history is 5 minutes apart, the polls 5 seconds.
pub const MAX_GAP: i64 = 300_000;

/// The move over the `window` ms up to the newest of `history`, oldest first,
/// from where it was at the window's start: read between the samples either
/// side of it, [`MAX_GAP`] apart at most. It is `None` with less than two
/// points, or when history does not reach back to the window's start: a
/// shorter window would be called this one.
pub fn window_change(history: &[Point], window: i64) -> Option<Change> {
    let n = history.len();
    if n < 2 {
        return None;
    }
    let to = history[n - 1];
    let cut = to.t - window;
    let i = history.partition_point(|p| p.t < cut);
    if i >= n - 1 || (i == 0 && history[0].t > cut) {
        return None;
    }
    let mut from = history[i];
    if from.t > cut {
        let (a, b) = (history[i - 1], history[i]);
        if b.t - a.t > MAX_GAP {
            return None;
        }
        let w = (cut - a.t) as f64 / (b.t - a.t) as f64;
        from = Point { t: cut, oi: a.oi + (b.oi - a.oi) * w, price: a.price + (b.price - a.price) * w };
    }
    if from.oi <= 0.0 || from.price <= 0.0 {
        return None;
    }
    let price = (to.price - from.price) / from.price;
    let oi = (to.oi - from.oi) / from.oi;
    Some(Change { price, oi, oi_delta: to.oi - from.oi, regime: classify(price, oi), from, to })
}

/// A forced order: a long's when `long`, sold off; a short's bought back
/// otherwise. `t` is when it was filled (Unix ms), `notional` its price times
/// its quantity, in the quote.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Liquidation {
    pub id: String,
    pub t: i64,
    pub long: bool,
    pub price: f64,
    pub qty: f64,
    pub notional: f64,
}

/// The liquidations in a window starting at `t`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bucket {
    pub t: i64,
    /// Notional.
    pub long: f64,
    /// Notional.
    pub short: f64,
    pub count: usize,
}

impl Bucket {
    /// The bucket's notional, both sides.
    pub fn total(&self) -> f64 {
        self.long + self.short
    }
}

/// Puts `liqs` into `n` windows of `ms` each, the last the one holding `now`,
/// oldest first, empty ones too.
pub fn buckets(liqs: &[Liquidation], ms: i64, n: usize, now: i64) -> Vec<Bucket> {
    let start = now / ms * ms - (n as i64 - 1) * ms;
    let mut out: Vec<Bucket> =
        (0..n).map(|i| Bucket { t: start + i as i64 * ms, ..Bucket::default() }).collect();
    for l in liqs {
        if l.t < start {
            continue;
        }
        let Some(b) = out.get_mut(((l.t - start) / ms) as usize) else { continue };
        if l.long {
            b.long += l.notional;
        } else {
            b.short += l.notional;
        }
        b.count += 1;
    }
    out
}

/// How busy liquidations are: in the newest bucket against the buckets before
/// it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pace {
    /// Nothing in the newest bucket.
    #[default]
    Quiet,
    /// Some, at the usual pace.
    Active,
    /// Far above the usual.
    Cascade,
}

/// How many times the median of the non-empty buckets before it the newest's
/// notional is, at least, in a cascade.
pub const CASCADE_MULTIPLE: f64 = 5.0;

/// Reads `buckets`, oldest first: a cascade when there are 4 of them or more,
/// 3 or more before the newest are not empty, and the newest's notional is
/// [`CASCADE_MULTIPLE`] times their median or more, and more than `floor`
/// (quote units), which keeps a quiet market's tiny median from making a
/// handful of small orders a cascade.
pub fn pace_of(buckets: &[Bucket], floor: f64) -> Pace {
    let Some((newest, before)) = buckets.split_last() else { return Pace::Quiet };
    let last = newest.total();
    if last <= 0.0 {
        return Pace::Quiet;
    }
    if buckets.len() < 4 || last <= floor {
        return Pace::Active;
    }
    // The upper median meets the threshold iff a strict majority do.
    let (mut n, mut below) = (0, 0);
    for v in before.iter().map(Bucket::total) {
        if v > 0.0 {
            n += 1;
            if last >= v * CASCADE_MULTIPLE {
                below += 1;
            }
        }
    }
    if n >= 3 && below > n / 2 { Pace::Cascade } else { Pace::Active }
}

/// The notional (USDT) of a liquidation called large: the order flow
/// screener's default for its alert.
pub const LARGE_LIQUIDATION: f64 = 250_000.0;

/// The floor [`pace_of`] takes for buckets `ms` long: a large liquidation's
/// worth a minute. Binance sends at most one liquidation a second for a
/// market, so a quiet market's median bucket is one small order of a few
/// thousand dollars, and five of it would be a cascade without the floor.
pub fn cascade_floor(ms: i64) -> f64 {
    LARGE_LIQUIDATION * ms as f64 / 60_000.0
}

#[cfg(test)]
mod tests;
