//! The pullback scanner's rules (scan.go).

use rb_market::Bar;

/// A pullback in a trend the scanner found: a trend making new highs (lows), a
/// push, a pullback down to EMA20, and the first bar that closes back the
/// trend's way. The entry is that bar's close, the stop the pullback's extreme
/// less the pullback once more, the target 2R.
///
/// The lab (zz_lab_test.go, six months of ETHUSDC.P 5m) found no rule that
/// makes these pay, but four that mark the ones not to take; `faults` names
/// those a setup trips, empty for a clean one.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// The signal bar's open time, ms.
    pub bar: i64,
    pub short: bool,
    pub entry: f64,
    pub stop: f64,
    pub target: f64,
    /// The pullback's legs, 1 or 2.
    pub legs: u32,
    /// The pullback over the push.
    pub retrace: f64,
    pub faults: Vec<String>,
}

/// Finds the setups in closed 5m bars, oldest first. A push's extreme gives one
/// setup at most.
pub fn scan(b: &[Bar]) -> Vec<Setup> {
    let (e, atr) = (ema(b, 20), wilder_atr(b, 14));
    let mut out = Vec::new();
    let mut used = [usize::MAX; 2];
    for i in 300..b.len() {
        for short in [false, true] {
            let dir = if short { -1.0 } else { 1.0 };
            let hi = |j: usize| if short { b[j].l } else { b[j].h };
            let lo = |j: usize| if short { b[j].h } else { b[j].l };
            // a bar closing the trend's way, beyond a rising EMA20
            if (b[i].c - b[i].o) * dir <= 0.0 || (b[i].c - e[i]) * dir <= 0.0 || (e[i] - e[i - 10]) * dir <= 0.0 {
                continue;
            }
            // the push's extreme in the 15 bars before this one
            let mut h = i - 15;
            for j in i - 15..i {
                if (hi(j) - hi(h)) * dir > 0.0 {
                    h = j;
                }
            }
            if h >= i - 1 || h == used[usize::from(short)] || !extreme(h, 60, hi, dir) {
                continue;
            }
            // the pullback's extreme m, and this the first bar back since
            let mut m = h + 1;
            for j in h + 1..=i {
                if (lo(j) - lo(m)) * dir < 0.0 {
                    m = j;
                }
            }
            let first = (m + 1..i).all(|j| (b[j].c - b[j].o) * dir <= 0.0);
            if !first || (lo(m) - e[m]) * dir > 0.0015 * e[m] {
                continue; // not the first bar back, or the pullback stopped short of EMA20
            }
            let mut st = h;
            for j in h.saturating_sub(40)..h {
                if (lo(j) - lo(st)) * dir < 0.0 {
                    st = j;
                }
            }
            let (push, pb) = ((hi(h) - lo(st)) * dir, (hi(h) - lo(m)) * dir);
            if push <= 0.0 || pb <= 0.0 {
                continue;
            }
            let mut s = Setup {
                bar: b[i].t,
                short,
                entry: b[i].c,
                stop: lo(m) - dir * pb,
                retrace: pb / push,
                legs: 1,
                ..Default::default()
            };
            s.target = s.entry + 2.0 * (s.entry - s.stop);
            if (h + 1..m).any(|j| (b[j].c - b[j].o) * dir > 0.0) {
                s.legs = 2;
            }
            if (i - 24..=i).any(|j| b[j].h - b[j].l > 3.0 * atr[j - 1]) {
                s.faults.push("近两小时有大K线".into());
            }
            if efficiency(b, i, 48, dir) < 0.08 {
                s.faults.push("4小时在拉锯".into());
            }
            if s.retrace > 0.5 {
                s.faults.push("回撤过半".into());
            }
            if touches(b, &e, i, lo, dir) >= 3 {
                s.faults.push("第3次及以后回踩EMA20".into());
            }
            out.push(s);
            used[usize::from(short)] = h;
        }
    }
    out
}

// Whether bar h's hi beats the n bars before it.
fn extreme(h: usize, n: usize, hi: impl Fn(usize) -> f64, dir: f64) -> bool {
    (h - n..h).all(|j| (hi(j) - hi(h)) * dir < 0.0)
}

// The pullbacks to EMA20 since price last closed across it, this one included.
fn touches(b: &[Bar], e: &[f64], i: usize, lo: impl Fn(usize) -> f64, dir: f64) -> u32 {
    let mut n = 0;
    let mut j = i - 1;
    while j + 200 > i {
        if (b[j].c - e[j]) * dir < 0.0 {
            break;
        }
        if (lo(j) - e[j]) * dir < 0.0006 * e[j] && (lo(j - 1) - e[j - 1]) * dir >= 0.0006 * e[j - 1] {
            n += 1;
        }
        j -= 1;
    }
    n.max(1)
}

// Kaufman's efficiency ratio over n bars ending at i, signed by dir: 1 a
// straight line the trend's way, near 0 a chop.
fn efficiency(b: &[Bar], i: usize, n: usize, dir: f64) -> f64 {
    if i < n + 1 {
        return 0.0;
    }
    let path: f64 = (i - n + 1..=i).map(|j| (b[j].c - b[j - 1].c).abs()).sum();
    if path == 0.0 {
        return 0.0;
    }
    (b[i].c - b[i - n].c) * dir / path
}

// Starts from the SMA of the first n closes, as TradingView does.
fn ema(b: &[Bar], n: usize) -> Vec<f64> {
    let mut e: Vec<f64> = Vec::with_capacity(b.len());
    let k = 2.0 / (n + 1) as f64;
    let mut s = 0.0;
    for (i, bar) in b.iter().enumerate() {
        let v = if i + 1 < n {
            s += bar.c;
            f64::NAN
        } else if i + 1 == n {
            s += bar.c;
            s / n as f64
        } else {
            bar.c * k + e[i - 1] * (1.0 - k)
        };
        e.push(v);
    }
    e
}

fn wilder_atr(b: &[Bar], n: usize) -> Vec<f64> {
    let mut a: Vec<f64> = Vec::with_capacity(b.len());
    for (i, bar) in b.iter().enumerate() {
        let mut tr = bar.h - bar.l;
        if i > 0 {
            let prev = b[i - 1].c;
            tr = tr.max((bar.h - prev).abs().max((bar.l - prev).abs()));
            tr = (a[i - 1] * (n - 1) as f64 + tr) / n as f64;
        }
        a.push(tr);
    }
    a
}
