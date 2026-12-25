//! heatmap.go: the order book's history as a heatmap, its numbers and pixels.
//! Owner: order flow.
//!
//! A column a second of what rests on the book within DEPTH_BAND of the mid, in
//! rows a footprint row high, drawn behind the candles. Binance keeps no history
//! of the book: it begins when the book begins streaming.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use rb_market::book::Book;

use crate::book::BookFeed;

/// The book a column holds: within ±3% of the mid.
pub const DEPTH_BAND: f64 = 0.03;
/// The columns kept: two hours.
pub const DEPTH_CAP: usize = 7200;
/// The columns a tile of the picture holds.
pub const HEAT_TILE_W: i64 = 120;
/// The rows drawn past those seen, of their span.
pub const HEAT_MARGIN: f64 = 0.25;
pub const HEAT_MAX_ROWS: i64 = 4000;
/// The quantity the colors reach their end at.
pub const HEAT_PCT: f64 = 0.97;
/// The columns that percentile is taken over, at most.
pub const HEAT_SAMPLES: usize = 240;
/// The columns between checks of the scale.
pub const HEAT_EVERY: usize = 30;
/// The scale is redone once the percentile moves this much.
pub const HEAT_DRIFT: f64 = 0.35;
/// Typical rows stay mid-ramp; only walls reach its end.
pub const HEAT_GAMMA: f64 = 0.85;
pub const HEAT_ALPHA: f64 = 0.72;
/// The rows of margin at least.
pub const HEAT_MIN_RANGE: i64 = 20;

/// (stop, r, g, b, a)
pub const HEAT_DARK: [[f64; 5]; 6] = [[0.0, 20.0, 24.0, 34.0, 0.0], [0.1, 30.0, 38.0, 58.0, 0.28], [0.35, 46.0, 70.0, 112.0, 0.5],
    [0.65, 92.0, 134.0, 190.0, 0.72], [0.88, 180.0, 210.0, 240.0, 0.9], [1.0, 246.0, 250.0, 255.0, 1.0]];
pub const HEAT_LIGHT: [[f64; 5]; 6] = [[0.0, 220.0, 228.0, 240.0, 0.0], [0.1, 196.0, 210.0, 232.0, 0.3], [0.35, 140.0, 168.0, 214.0, 0.5],
    [0.65, 70.0, 108.0, 170.0, 0.7], [0.88, 32.0, 58.0, 110.0, 0.88], [1.0, 14.0, 26.0, 56.0, 1.0]];

/// One second's book.
#[derive(Debug, Clone, Default)]
pub struct DepthCol {
    /// The second's start, Unix ms.
    pub t: i64,
    /// Sampled band, including empty rows.
    pub lo: i32,
    pub hi: i32,
    /// First stored quantity.
    pub first: i32,
    pub q: Vec<f32>,
    /// Empty for a contiguous run, otherwise offsets from `first`.
    pub offsets: Vec<u16>,
}

/// A tile of the picture: a column a pixel and a row a pixel, each an index
/// into `heat_lut`'s 256 colors.
#[derive(Debug, Clone, Default)]
pub struct HeatTile {
    /// Changes when the tile is painted anew.
    pub id: u64,
    /// `width` × `height`, row by row from the top; empty for a tile with no
    /// columns.
    pub indices: Vec<u8>,
    pub width: usize,
    pub top: i32,
    pub height: i32,
}

/// The colors of the columns' seconds, in tiles HEAT_TILE_W columns wide: tile
/// k holds the seconds from k×HEAT_TILE_W on. Colors scale to the HEAT_PCT
/// quantity of recent columns and are redone, all, when it drifts, as when a
/// column falls outside the rows drawn.
#[derive(Debug, Clone, Default)]
pub struct Heatmap {
    /// The rows drawn.
    pub lo: i32,
    pub hi: i32,
    pub scale: f32,
    pub dark: bool,
    /// The newest column painted.
    pub built: i64,
    /// The columns painted since the scale was checked.
    pub checked: usize,
    pub tiles: HashMap<i64, HeatTile>,
    /// The tiles have been painted at all.
    pub painted: bool,
}

/// The ramp's 256 colors, (r, g, b, a in 0..=1).
pub fn heat_lut(stops: &[[f64; 5]]) -> [(u8, u8, u8, f32); 256] {
    std::array::from_fn(|i| {
        let t = i as f64 / 255.0;
        let mut k = 1;
        while k < stops.len() - 1 && stops[k][0] < t {
            k += 1;
        }
        let (s0, s1) = (stops[k - 1], stops[k]);
        let f = (t - s0[0]) / (s1[0] - s0[0]);
        let at = |j: usize| (s0[j] + (s1[j] - s0[j]) * f).round() as u8;
        (at(1), at(2), at(3), (s0[4] + (s1[4] - s0[4]) * f) as f32)
    })
}

/// Sums the book within DEPTH_BAND of `mid` into rows `step` high.
pub fn depth_column(b: &Book, mid: f64, step: f64, t: i64) -> DepthCol {
    let lo = (mid * (1.0 - DEPTH_BAND) / step).round() as i32;
    let hi = (mid * (1.0 + DEPTH_BAND) / step).round() as i32;
    let mut c = DepthCol { t, lo, hi, ..Default::default() };
    let mut dense = vec![0.0_f32; (hi - lo + 1).max(0) as usize];
    for (p, &q) in b.bids.iter().chain(&b.asks) {
        let k = (p.0 / step).round() as i32;
        if k >= lo && k <= hi {
            dense[(k - lo) as usize] += q as f32;
        }
    }
    let (mut start, mut end, mut n) = (dense.len(), 0, 0);
    for (i, &q) in dense.iter().enumerate() {
        if q != 0.0 {
            start = start.min(i);
            end = i + 1;
            n += 1;
        }
    }
    if n == 0 {
        return c;
    }
    c.first = lo + start as i32;
    let span = &dense[start..end];
    if span.len() <= usize::from(u16::MAX) + 1 && n * 6 < span.len() * 4 {
        for (i, &q) in span.iter().enumerate().filter(|(_, q)| **q != 0.0) {
            c.offsets.push(i as u16);
            c.q.push(q);
        }
    } else {
        c.q = span.to_vec();
    }
    c
}

impl BookFeed {
    /// Keeps the columns of the last DEPTH_CAP seconds, oldest first; a second
    /// sampled again takes the place of its column.
    pub fn add_depth(&mut self, cols: Vec<DepthCol>) {
        for c in cols {
            if let Some(last) = self.depth.last_mut()
                && last.t >= c.t
            {
                if last.t == c.t {
                    self.heat.tiles.remove(&(c.t / (HEAT_TILE_W * 1000)));
                    if c.lo < self.heat.lo || c.hi > self.heat.hi {
                        self.heat.painted = false;
                    }
                    *last = c;
                }
                continue;
            }
            self.depth.push(c);
        }
        let Some(newest) = self.depth.last().map(|c| c.t) else { return };
        let i = self.depth.partition_point(|c| c.t < newest - DEPTH_CAP as i64 * 1000);
        self.depth.drain(..i);
    }
}

/// The HEAT_PCT quantity of the rows with orders of the newest columns,
/// HEAT_SAMPLES of them at most, spread over the last 300.
fn depth_percentile(cols: &[DepthCol]) -> f32 {
    let cols = &cols[cols.len().saturating_sub(300)..];
    let step = (cols.len() / HEAT_SAMPLES).max(1);
    let mut vals: Vec<f32> = cols.iter().step_by(step).flat_map(|c| c.q.iter().copied().filter(|&q| q > 0.0)).collect();
    if vals.is_empty() {
        return 1.0;
    }
    vals.sort_by(f32::total_cmp);
    vals[(vals.len() - 1).min((vals.len() as f64 * HEAT_PCT) as usize)]
}

impl Heatmap {
    /// Brings the picture up to date with the feed's columns.
    pub fn update(&mut self, cols: &[DepthCol], dark: bool) {
        let Some(newest) = cols.last().map(|c| c.t) else { return };
        let from = cols.partition_point(|c| c.t <= self.built);
        let mut rebuild = !self.painted || dark != self.dark || cols[from..].iter().any(|c| c.lo < self.lo || c.hi > self.hi);
        if !rebuild && self.checked >= HEAT_EVERY {
            self.checked = 0;
            let s = depth_percentile(cols);
            rebuild = f64::from((s - self.scale).abs() / self.scale) > HEAT_DRIFT;
        }
        if rebuild {
            self.rebuild(cols, dark);
            return;
        }
        for c in &cols[from..] {
            self.tiles.remove(&(c.t / (HEAT_TILE_W * 1000)));
        }
        self.checked += cols.len() - from;
        self.built = newest;
    }

    fn rebuild(&mut self, cols: &[DepthCol], dark: bool) {
        let (lo, hi) = cols.iter().fold((i32::MAX, i32::MIN), |(lo, hi), c| (lo.min(c.lo), hi.max(c.hi)));
        let margin = (HEAT_MIN_RANGE as i32).max((f64::from(hi - lo) * HEAT_MARGIN).ceil() as i32);
        (self.lo, self.hi) = (lo - margin, hi + margin);
        let max_rows = HEAT_MAX_ROWS as i32;
        if self.hi - self.lo + 1 > max_rows {
            // price went far: the newest column's rows
            let c = &cols[cols.len() - 1];
            let mid = c.lo + (c.hi - c.lo + 1) / 2;
            (self.lo, self.hi) = (mid - max_rows / 2, mid + max_rows / 2 - 1);
        }
        self.scale = depth_percentile(cols);
        self.checked = cols.len();
        self.dark = dark;
        self.tiles = HashMap::new();
        self.painted = true;
        self.built = cols[cols.len() - 1].t;
    }

    /// Tile `k`, painted when first asked for.
    pub fn tile(&mut self, k: i64, cols: &[DepthCol]) -> &HeatTile {
        if !self.tiles.contains_key(&k) {
            let tile = self.paint(k, cols);
            self.tiles.insert(k, tile);
        }
        &self.tiles[&k]
    }

    fn paint(&self, k: i64, cols: &[DepthCol]) -> HeatTile {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let start = k * HEAT_TILE_W * 1000;
        let i = cols.partition_point(|c| c.t < start);
        let part: Vec<&DepthCol> = cols[i..].iter().take_while(|c| c.t < start + HEAT_TILE_W * 1000).collect();
        if part.is_empty() {
            return HeatTile::default();
        }
        let width = HEAT_TILE_W as usize;
        let rows = (self.hi - self.lo + 1) as usize;
        let mut indices = vec![0_u8; width * rows];
        let inv = 1.0 / self.scale;
        for c in part {
            let x = ((c.t - start) / 1000) as usize;
            for (i, &q) in c.q.iter().enumerate() {
                let off = c.offsets.get(i).map_or(i, |&o| usize::from(o));
                let y = i64::from(self.hi - c.first) - off as i64;
                if q > 0.0 && y >= 0 && (y as usize) < rows {
                    indices[y as usize * width + x] = (f64::from(q * inv).powf(HEAT_GAMMA).min(1.0) * 255.0).round() as u8;
                }
            }
        }
        HeatTile { id: IDS.fetch_add(1, Ordering::Relaxed), indices, width, top: 0, height: rows as i32 }
    }
}
