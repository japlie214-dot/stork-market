//! vpvr.go: the volume profile's numbers. Owner: indicators.

use rb_market::Bar;

use crate::{charttypes::BarStamp, model::Model, style::Color};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VpvrBin {
    pub lo: f64,
    pub hi: f64,
    pub up: f64,
    pub down: f64,
    pub total: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VpvrProfile {
    pub bins: Vec<VpvrBin>,
    pub poc_idx: usize,
    pub vah_idx: usize,
    pub val_idx: usize,
    pub poc: f64,
    pub vah: f64,
    pub val: f64,
    pub max_vol: f64,
    pub total_vol: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VpvrKey {
    pub bars: BarStamp,
    pub generation: u64,
    pub from: i64,
    pub to: i64,
    pub rows: usize,
    pub va_pct: f64,
}

#[derive(Debug, Clone, Default)]
pub struct VpvrMemo {
    pub key: VpvrKey,
    pub profile: VpvrProfile,
}

/// How a profile is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProfileLook {
    pub up: Color,
    pub down: Color,
    pub poc: Color,
    pub va: Color,
    pub poc_w: f32,
    pub va_w: f32,
    pub width_pct: f64,
    pub show_va: bool,
    pub right: bool,
    /// The POC line's: LINE_SOLID, LINE_DASHED, LINE_DOTTED.
    pub poc_style: i64,
}

/// The fixed range profile's rows, value area and width.
pub const FRVP_ROWS: usize = 24;
pub const FRVP_VALUE_AREA: f64 = 70.0;
pub const FRVP_WIDTH: f64 = 30.0;

/// The volume traded at each price of `bars`, its point of control and the
/// value area around it holding `va_pct` percent.
pub fn compute_vpvr(bars: &[Bar], rows: usize, va_pct: f64) -> VpvrProfile {
    if bars.is_empty() || rows == 0 {
        return VpvrProfile::default();
    }
    let va_pct = va_pct.clamp(0.0, 100.0);
    let (mut min_l, mut max_h) = (bars[0].l, bars[0].h);
    for b in &bars[1..] {
        if b.l < min_l {
            min_l = b.l;
        }
        if b.h > max_h {
            max_h = b.h;
        }
    }
    if min_l >= max_h || min_l.is_nan() || max_h.is_nan() {
        return VpvrProfile::default();
    }
    let step = (max_h - min_l) / rows as f64;
    let mut bins = vec![VpvrBin::default(); rows];
    bins[0].lo = min_l;
    for i in 0..rows {
        if i > 0 {
            bins[i].lo = bins[i - 1].hi;
        }
        bins[i].hi = if i == rows - 1 { max_h } else { min_l + (i + 1) as f64 * step };
    }
    let at = |p: f64| (((p - min_l) / step).floor().max(0.0) as usize).min(rows - 1);
    let add = |bin: &mut VpvrBin, up: bool, v: f64| if up { bin.up += v } else { bin.down += v };
    for b in bars {
        if b.v <= 0.0 || b.v.is_nan() {
            continue;
        }
        let up = b.c >= b.o;
        if b.h <= b.l {
            add(&mut bins[at(b.c)], up, b.v);
            continue;
        }
        let (mut i0, mut i1) = (at(b.l), at(b.h));
        while i0 > 0 && b.l < bins[i0].lo {
            i0 -= 1;
        }
        while i0 < rows - 1 && b.l >= bins[i0].hi {
            i0 += 1;
        }
        while i1 < rows - 1 && b.h > bins[i1].hi {
            i1 += 1;
        }
        while i1 > i0 && b.h <= bins[i1].lo {
            i1 -= 1;
        }
        if i0 == i1 {
            add(&mut bins[i0], up, b.v);
            continue;
        }
        let span = b.h - b.l;
        for bin in &mut bins[i0..=i1] {
            let (lo, hi) = (b.l.max(bin.lo), b.h.min(bin.hi));
            if hi > lo {
                add(bin, up, b.v * ((hi - lo) / span));
            }
        }
    }
    let (mut total, mut max_vol, mut poc) = (0.0, 0.0, 0usize);
    let mid = (rows - 1) as f64 / 2.0;
    for (i, bin) in bins.iter_mut().enumerate() {
        bin.total = bin.up + bin.down;
        total += bin.total;
        if bin.total > max_vol || (bin.total == max_vol && (i as f64 - mid).abs() < (poc as f64 - mid).abs()) {
            (max_vol, poc) = (bin.total, i);
        }
    }
    if total <= 0.0 {
        return VpvrProfile::default();
    }
    // The value area grows from the POC by comparing the two bins above and
    // below, one at the edges, until it holds enough.
    let (mut lo, mut hi) = (poc, poc);
    let mut acc = bins[poc].total;
    let target = total * va_pct / 100.0;
    while acc < target && (lo > 0 || hi < rows - 1) {
        let above: Vec<f64> = bins.iter().skip(hi + 1).take(2).map(|b| b.total).collect();
        let below: Vec<f64> = bins[..lo].iter().rev().take(2).map(|b| b.total).collect();
        if below.is_empty() || (!above.is_empty() && above.iter().sum::<f64>() >= below.iter().sum::<f64>()) {
            for _ in 0..above.len() {
                if acc >= target {
                    break;
                }
                hi += 1;
                acc += bins[hi].total;
            }
        } else {
            for _ in 0..below.len() {
                if acc >= target {
                    break;
                }
                lo -= 1;
                acc += bins[lo].total;
            }
        }
    }
    VpvrProfile {
        poc_idx: poc,
        vah_idx: hi,
        val_idx: lo,
        poc: (bins[poc].lo + bins[poc].hi) / 2.0,
        vah: bins[hi].hi,
        val: bins[lo].lo,
        max_vol,
        total_vol: total,
        bins,
    }
}

impl Model {}
