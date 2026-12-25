//! avwap.go: the anchored VWAP's numbers. Owner: indicators (drawing anchors:
//! drawings).

use rb_market::Bar;

use crate::{charttypes::BarStamp, model::Model};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AvwapPoint {
    pub idx: usize,
    pub vwap: f64,
    pub stdev: f64,
}

#[derive(Debug, Clone, Default)]
pub struct AvwapMemo {
    pub bars: BarStamp,
    pub anchor: i64,
    pub generation: u64,
    pub index: usize,
    pub points: Vec<AvwapPoint>,
}

/// The cumulative volume-weighted average price and its standard deviation
/// (weighted Welford) from the first bar at or after `anchor` on, and that
/// bar's index; None where there is no such bar. Without any volume from there
/// (Forex) every bar weighs the same; a bar without volume among bars with it
/// carries the values on.
pub fn compute_anchored_vwap(bars: &[Bar], anchor: i64) -> Option<(usize, Vec<AvwapPoint>)> {
    let first = bars.partition_point(|b| b.t < anchor);
    if first >= bars.len() {
        return None;
    }
    let weighs = |v: f64| v > 0.0 && v.is_finite();
    let has_volume = bars[first..].iter().any(|b| weighs(b.v));
    let mut points = Vec::with_capacity(bars.len() - first);
    let (mut sum, mut mean, mut m2, mut stdev, mut have) = (0.0, 0.0, 0.0, 0.0f64, false);
    for (idx, b) in bars.iter().enumerate().skip(first) {
        let tp = (b.h + b.l + b.c) / 3.0;
        let w = match () {
            () if !has_volume => 1.0,
            () if weighs(b.v) => b.v,
            () => 0.0,
        };
        if w > 0.0 {
            if sum == 0.0 {
                (sum, mean, m2, stdev) = (w, tp, 0.0, 0.0);
            } else {
                sum += w;
                let delta = tp - mean;
                mean += (w / sum) * delta;
                m2 += w * delta * (tp - mean);
                stdev = (m2 / sum).max(0.0).sqrt();
            }
            have = true;
        }
        // before the first volume, the bar's typical price, kept out of the sum
        let (vwap, stdev) = if have { (mean, stdev) } else { (tp, 0.0) };
        points.push(AvwapPoint { idx, vwap, stdev });
    }
    Some((first, points))
}

impl Model {}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(t: i64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { t, o: c, h, l, c, v, ..Default::default() }
    }

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// TestComputeAnchoredVWAP
    #[test]
    fn compute() {
        let bars = [bar(1000, 110.0, 90.0, 100.0, 10.0), bar(2000, 130.0, 110.0, 120.0, 30.0), bar(3000, 120.0, 100.0, 110.0, 0.0), bar(4000, 150.0, 130.0, 140.0, 10.0)];
        let (idx, pts) = compute_anchored_vwap(&bars, 1000).unwrap();
        assert_eq!((idx, pts.len()), (0, 4));
        let want = [(100.0, 0.0), (115.0, 75f64.sqrt()), (115.0, 75f64.sqrt()), (120.0, 160f64.sqrt())];
        for (i, (p, w)) in pts.iter().zip(want).enumerate() {
            assert!(p.idx == i && near(p.vwap, w.0, 1e-12) && near(p.stdev, w.1, 1e-12), "bar {i}: {p:?}");
        }
        let (idx, pts) = compute_anchored_vwap(&bars, 1500).unwrap();
        assert_eq!((idx, pts.len()), (1, 3));
        assert!(near(pts[2].vwap, 125.0, 1e-12) && near(pts[2].stdev, 75f64.sqrt(), 1e-12));

        // leading zero volume
        let bars = [bar(1000, 105.0, 95.0, 100.0, 0.0), bar(2000, 115.0, 105.0, 110.0, 10.0), bar(3000, 135.0, 125.0, 130.0, 10.0)];
        let (idx, pts) = compute_anchored_vwap(&bars, 1000).unwrap();
        assert_eq!((idx, pts.len()), (0, 3));
        assert!(near(pts[0].vwap, 100.0, 1e-12) && pts[0].stdev == 0.0);
        assert!(near(pts[1].vwap, 110.0, 1e-12) && pts[1].stdev == 0.0);
        assert!(near(pts[2].vwap, 120.0, 1e-12) && near(pts[2].stdev, 10.0, 1e-12));

        // large prices stay accurate
        for (base, tol) in [(80_000.0, 1e-9), (1e8, 1e-7)] {
            let bars: Vec<Bar> = (0..4).map(|i| { let p = base + i as f64; bar((i + 1) * 1000, p + 0.5, p - 0.5, p, 10.0 * (i + 1) as f64) }).collect();
            let last = *compute_anchored_vwap(&bars, 1000).unwrap().1.last().unwrap();
            assert!(near(last.vwap, base + 2.0, tol) && near(last.stdev, 1.0, tol), "{base}: {last:?}");
        }

        // no volume at all: a TWAP
        let bars = [bar(1000, 1.11, 1.09, 1.10, 0.0), bar(2000, 1.13, 1.11, 1.12, 0.0), bar(3000, 1.15, 1.13, 1.14, 0.0)];
        let last = compute_anchored_vwap(&bars, 1000).unwrap().1[2];
        assert!(near(last.vwap, 1.12, 1e-12) && near(last.stdev, (0.0008f64 / 3.0).sqrt(), 1e-12));

        assert!(compute_anchored_vwap(&[], 1000).is_none());
        let bars = [bar(1000, 10.0, 10.0, 10.0, 5.0), bar(2000, 20.0, 20.0, 20.0, 5.0)];
        let (idx, pts) = compute_anchored_vwap(&bars, 100).unwrap();
        assert!(idx == 0 && pts.len() == 2 && near(pts[1].vwap, 15.0, 1e-12));
        assert!(compute_anchored_vwap(&bars, 5000).is_none());
    }
}
