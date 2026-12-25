//! charttypes.go: Heikin Ashi, Renko and the bars each chart type shows.
//! Owner: chart math.

use std::sync::Arc;

use rb_lang::go::{max, min};
use rb_market::Bar;

use crate::model::Model;

pub const MAX_RENKO_BRICKS: usize = 10000;

/// What a cache was built from: the bar array (by its address), its length
/// and ends.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarStamp {
    pub first: usize,
    pub n: usize,
    pub revision: u64,
    pub first_t: i64,
    pub prev: Bar,
    pub last: Bar,
}

/// The transformed bars of a cell, invalidated whenever chart type, Renko
/// settings, or raw bars change.
#[derive(Debug, Clone, Default)]
pub struct DisplayBarCache {
    pub kind: String,
    pub renko_box: f64,
    pub renko_wicks: bool,
    pub generation: u64,
    pub n: usize,
    pub first: Bar,
    pub last: Bar,
    pub bars: Arc<Vec<Bar>>,
    pub brick_size: f64,
}

/// Heikin Ashi candles of `bars`: the same times and volumes, one for one.
pub fn heikin_ashi_bars(bars: &[Bar]) -> Vec<Bar> {
    let mut ha: Vec<Bar> = Vec::with_capacity(bars.len());
    for b in bars {
        let c = (b.o + b.h + b.l + b.c) / 4.0;
        let o = ha.last().map_or((b.o + b.c) / 2.0, |p| (p.o + p.c) / 2.0);
        ha.push(Bar { o, h: max(b.h, max(o, c)), l: min(b.l, min(o, c)), c, ..*b });
    }
    ha
}

/// Wilder's ATR(`period`) for the brick size, falling back to the average
/// high minus low and then to 0.5% of the first close.
fn renko_atr(bars: &[Bar], period: usize) -> f64 {
    let n = bars.len();
    if n == 0 {
        return 0.0;
    }
    let tr = |i: usize| {
        let hl = bars[i].h - bars[i].l;
        if i == 0 {
            return hl;
        }
        let pc = bars[i - 1].c;
        max(hl, max((bars[i].h - pc).abs(), (bars[i].l - pc).abs()))
    };
    if n >= period && period > 0 {
        let mut atr = (0..period).map(tr).sum::<f64>() / period as f64;
        for i in period..n {
            atr = (atr * (period - 1) as f64 + tr(i)) / period as f64;
        }
        if atr > 0.0 && atr.is_finite() {
            return atr;
        }
    }
    let sum: f64 = bars.iter().map(|b| b.h - b.l).filter(|&d| d > 0.0).sum();
    let avg = sum / n as f64;
    if avg > 0.0 && avg.is_finite() {
        return avg;
    }
    max(bars[0].c.abs() * 0.005, 1e-8)
}

/// Bars as Renko bricks of `box_size`, or of Wilder's ATR(14) when it is not
/// above 0, and the size. The volume is conserved, the bricks one bar makes
/// get times 1 ms apart, there is at least one brick and at most
/// [`MAX_RENKO_BRICKS`].
///
/// With `wicks`, a brick's low, when it rose, or high, when it fell, is the
/// furthest the price went the other way since the brick before. Of the
/// bricks one bar makes, the first has it: the bar turned before it ran
/// through them all to its close.
pub fn renko_bars(bars: &[Bar], box_size: f64, wicks: bool) -> (Vec<Bar>, f64) {
    let Some(&start_bar) = bars.first() else { return (Vec::new(), 0.0) };
    let size = if box_size > 0.0 && box_size.is_finite() { box_size } else { renko_atr(bars, 14) };
    let eps = size * 1e-9;
    let (mut top, mut bot) = (start_bar.c, start_bar.c);
    let mut vol = start_bar.v;
    let (mut hi, mut lo) = (f64::NEG_INFINITY, f64::INFINITY); // since the last brick
    let mut bricks: Vec<Bar> = Vec::new();
    for b in &bars[1..] {
        vol += b.v;
        (hi, lo) = (max(hi, b.h), min(lo, b.l));
        let start = bricks.len();
        while b.c >= top + size - eps && bricks.len() < MAX_RENKO_BRICKS {
            let next = top + size;
            bricks.push(Bar { o: top, h: next, l: top, c: next, ..Default::default() });
            (bot, top) = (top, next);
        }
        while b.c <= bot - size + eps && bricks.len() < MAX_RENKO_BRICKS {
            let next = bot - size;
            bricks.push(Bar { o: bot, h: bot, l: next, c: next, ..Default::default() });
            (top, bot) = (bot, next);
        }
        let k = bricks.len() - start;
        if k == 0 {
            continue;
        }
        let each = vol / k as f64;
        for j in 0..k {
            let at = start + j;
            let mut t = b.t + j as i64;
            if at > 0 && t <= bricks[at - 1].t {
                t = bricks[at - 1].t + 1;
            }
            (bricks[at].t, bricks[at].v) = (t, each);
        }
        vol = 0.0;
        let first = &mut bricks[start];
        if wicks && first.c > first.o {
            first.l = min(first.l, lo);
        } else if wicks {
            first.h = max(first.h, hi);
        }
        (hi, lo) = (f64::NEG_INFINITY, f64::INFINITY);
    }
    if bricks.is_empty() {
        let (o, last) = (start_bar.c, bars[bars.len() - 1]);
        bricks.push(Bar { t: last.t, o, h: max(o, last.c), l: min(o, last.c), c: last.c, v: vol, ..Default::default() });
    } else if vol > 0.0 {
        if let Some(b) = bricks.last_mut() {
            b.v += vol;
        }
    }
    (bricks, size)
}

impl BarStamp {
    pub fn of(bars: &[Bar]) -> BarStamp {
        let Some(&last) = bars.last() else { return BarStamp::default() };
        BarStamp {
            first: bars.as_ptr() as usize,
            n: bars.len(),
            revision: 0,
            first_t: bars[0].t,
            prev: if bars.len() > 1 { bars[bars.len() - 2] } else { Bar::default() },
            last,
        }
    }
}

impl Model {
    /// The series the chart type shows for `bars`, and the Renko brick size (0
    /// for the other types). The bars themselves are never changed; what is
    /// made of them is kept on the cell.
    pub fn display_bars_of(&mut self, bars: Arc<Vec<Bar>>) -> (Arc<Vec<Bar>>, f64) {
        let n = bars.len();
        let kind = self.set.chart.kind.as_str();
        if n == 0 || (kind != "heikin" && kind != "renko") {
            return (bars, 0.0);
        }
        let (kind, box_size, wicks) = (kind.to_string(), self.set.chart.renko_box, self.set.chart.renko_wicks);
        let (first, last) = (bars[0], bars[n - 1]);
        let Some(c) = self.c_mut() else { return (bars, 0.0) };
        let generation = c.r#gen;
        let cache = &c.disp_cache;
        if cache.kind == kind
            && cache.renko_box == box_size
            && cache.renko_wicks == wicks
            && cache.generation == generation
            && cache.n == n
            && cache.first == first
            && cache.last == last
            && !cache.bars.is_empty()
        {
            return (cache.bars.clone(), cache.brick_size);
        }
        let (out, brick) = if kind == "heikin" { (heikin_ashi_bars(&bars), 0.0) } else { renko_bars(&bars, box_size, wicks) };
        let out = Arc::new(out);
        c.disp_cache =
            DisplayBarCache { kind, renko_box: box_size, renko_wicks: wicks, generation, n, first, last, bars: out.clone(), brick_size: brick };
        (out, brick)
    }

    pub fn display_bars(&mut self) -> (Arc<Vec<Bar>>, f64) {
        let bars = self.c().map(|c| c.bars.clone()).unwrap_or_default();
        self.display_bars_of(bars)
    }

    /// Tells apart what the chart types make of the bars, for the caches of
    /// what is computed from them.
    pub fn bars_tag(&self, brick_size: f64) -> String {
        match self.set.chart.kind.as_str() {
            "heikin" => "heikin".into(),
            "renko" => format!("renko:{}:{}", rb_lang::go::format_float(brick_size, 'g', 12), self.set.chart.renko_wicks),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(t: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { t, o, h, l, c, v, ..Default::default() }
    }

    #[test]
    fn heikin_ashi() {
        assert!(heikin_ashi_bars(&[]).is_empty());
        let raw = [bar(1000, 100.0, 110.0, 95.0, 105.0, 50.0), bar(2000, 105.0, 120.0, 104.0, 115.0, 80.0), bar(3000, 115.0, 116.0, 90.0, 95.0, 120.0)];
        let want = [bar(1000, 102.5, 110.0, 95.0, 102.5, 50.0), bar(2000, 102.5, 120.0, 102.5, 111.0, 80.0), bar(3000, 106.75, 116.0, 90.0, 104.0, 120.0)];
        assert_eq!(heikin_ashi_bars(&raw), want);
    }

    #[test]
    fn renko() {
        assert_eq!(renko_bars(&[], 0.0, false), (Vec::new(), 0.0));
        let flat = |t, o: f64, c: f64, v| bar(t, o, o.max(c), o.min(c), c, v);
        let bars = [
            flat(1, 100.0, 100.0, 10.0),
            flat(2, 100.0, 109.0, 11.0),
            flat(3, 109.0, 122.0, 12.0),
            flat(4, 122.0, 110.0, 13.0),
            flat(5, 110.0, 100.0, 14.0),
            flat(6, 100.0, 115.0, 15.0),
            flat(7, 115.0, 131.0, 16.0),
        ];
        let (bricks, size) = renko_bars(&bars, 10.0, false);
        assert_eq!(size, 10.0);
        let want = [
            bar(3, 100.0, 110.0, 100.0, 110.0, 16.5),
            bar(4, 110.0, 120.0, 110.0, 120.0, 16.5),
            bar(5, 110.0, 110.0, 100.0, 100.0, 27.0),
            bar(7, 110.0, 120.0, 110.0, 120.0, 15.5),
            bar(8, 120.0, 130.0, 120.0, 130.0, 15.5),
        ];
        assert_eq!(bricks, want);

        let atr: Vec<Bar> = (0..20).map(|i| { let c = 100.0 + i as f64 * 2.0; bar((i + 1) * 1000, c - 2.0, c + 2.0, c - 2.0, c, 10.0) }).collect();
        let (auto, size) = renko_bars(&atr, 0.0, false);
        assert!((size - 4.0).abs() < 1e-9 && auto.len() >= 5);

        let short = [bar(1, 100.0, 106.0, 100.0, 105.0, 1.0), bar(2, 105.0, 115.0, 105.0, 115.0, 1.0)];
        assert!((renko_bars(&short, 0.0, false).1 - 8.0).abs() < 1e-9);

        let level = [bar(1, 200.0, 200.0, 200.0, 200.0, 5.0), bar(2, 200.0, 200.0, 200.0, 200.2, 7.0)];
        let (one, size) = renko_bars(&level, 0.0, false);
        assert!((size - 1.0).abs() < 1e-9);
        assert!(one.len() == 1 && one[0].o == 200.0 && one[0].c == 200.2 && (one[0].v - 12.0).abs() < 1e-9);

        let huge = [bar(1, 100.0, 100.0, 100.0, 100.0, 0.0), bar(2, 100.0, 1e9, 100.0, 1e9, 0.0)];
        assert_eq!(renko_bars(&huge, 1.0, false).0.len(), MAX_RENKO_BRICKS);
    }
}
