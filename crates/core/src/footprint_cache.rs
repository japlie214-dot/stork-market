//! footprint_cache.go: the footprint's closed bars kept on disk. Owner: order
//! flow.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, LazyLock},
};

use parking_lot::Mutex;
use rb_market::Trade;
use serde::{Deserialize, Serialize};

use crate::{
    footprint::{DAY_MS, FpBar, FpCell, FpIsland, FpRow, Footprint},
    model::Model,
    spawn::Spawner,
};

/// How many UTC days of a market's footprint the cache keeps, the newest.
pub const FP_CACHE_DAYS: i64 = 7;
/// The cache's layout: a file of another is read as none. 2 added the bars'
/// order flow.
pub const FP_CACHE_VERSION: i64 = 2;

/// The bars of a footprint whose every trade was in and which had closed, one
/// stretch [from, to) of them, as the cache keeps it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FpCacheFile {
    pub v: i64,
    pub step: f64,
    #[serde(rename = "ivMs")]
    pub iv_ms: i64,
    pub from: i64,
    pub to: i64,
    pub bars: Vec<FpCacheBar>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FpCacheBar {
    pub t: i64,
    /// The oldest trade's id and time.
    #[serde(rename = "f")]
    pub first: [i64; 2],
    /// price/step, sold, bought.
    #[serde(rename = "r")]
    pub rows: Vec<[f64; 3]>,
    pub n: usize,
    /// Σ price×qty, Σ price²×qty.
    pub pq: [f64; 2],
    /// The largest trade bought, then sold: time, price, qty.
    #[serde(rename = "b")]
    pub big: [[f64; 3]; 2],
}

// While a write is pending, reopening the chart can read the latest snapshot.
static WRITES: LazyLock<Mutex<HashMap<String, Arc<FpCacheFile>>>> = LazyLock::new(Default::default);

/// The cached stretch of bars in `file`, as an island, if it is of bars `iv_ms`
/// long and rows `step` high.
pub fn read_footprint_cache(file: &str, iv_ms: i64, step: f64) -> Option<(FpIsland, HashMap<i64, FpBar>)> {
    if file.is_empty() {
        return None;
    }
    let pending = WRITES.lock().get(file).cloned();
    let c = match pending {
        Some(c) => c,
        None => Arc::new(serde_json::from_slice::<FpCacheFile>(&std::fs::read(file).ok()?).ok()?),
    };
    if c.v != FP_CACHE_VERSION || c.step != step || c.iv_ms != iv_ms || c.from >= c.to || c.bars.is_empty() {
        return None;
    }
    let mut s = FpIsland { from: c.from, to: c.to, first: Trade::default() };
    let mut bars = HashMap::with_capacity(c.bars.len());
    for cb in &c.bars {
        if cb.t < c.from || cb.t >= c.to || cb.t % iv_ms != 0 {
            return None;
        }
        let mut b = FpBar {
            first: Trade { id: cb.first[0], t: cb.first[1], ..Default::default() },
            n: cb.n,
            pq: cb.pq[0],
            p2q: cb.pq[1],
            ..Default::default()
        };
        let big = |big: [f64; 3], buy| Trade { t: big[0] as i64, price: big[1], qty: big[2], buy, ..Default::default() };
        if cb.big[0][2] > 0.0 {
            b.big_buy = big(cb.big[0], true);
        }
        if cb.big[1][2] > 0.0 {
            b.big_sell = big(cb.big[1], false);
        }
        for r in &cb.rows {
            b.cells.push(FpCell { key: r[0] as i64, row: FpRow { bid: r[1], ask: r[2] } });
            b.sell += r[1];
            b.buy += r[2];
        }
        // Version 2 files written from maps can have rows in any order.
        b.cells.sort_unstable_by_key(|c| c.key);
        if s.first.id == 0 || b.first.id != 0 && b.first.id < s.first.id {
            s.first = b.first;
        }
        bars.insert(cb.t, b);
    }
    Some((s, bars))
}

impl Footprint {
    /// The stretch of bars the footprint has every trade of and that have
    /// closed: from the first bar after since to the one the newest trade is
    /// in, the last a dropped stream's hole leaves whole, the newest
    /// FP_CACHE_DAYS UTC days of them.
    pub fn cacheable(&self) -> (i64, i64) {
        let iv = self.iv_ms;
        if iv <= 0 || self.since == i64::MAX {
            return (0, 0);
        }
        let mut to = self.newest - self.newest % iv;
        if self.holes > 0 {
            to = to.min(self.hole - self.hole % iv);
        }
        let mut from = i64::MIN;
        if self.since != i64::MIN {
            from = self.since + 1;
            let r = from % iv;
            if r != 0 {
                from += iv - r;
            }
        }
        let end = to - 1;
        from = from.max(end - end % DAY_MS - (FP_CACHE_DAYS - 1) * DAY_MS);
        (from, to)
    }
}

impl FpCacheFile {
    fn write(&self, file: &str) -> anyhow::Result<()> {
        let data = serde_json::to_vec(self)?;
        if let Some(dir) = Path::new(file).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::settings::write_atomic(Path::new(file), &data, 0o644)
    }
}

/// Writes the newest snapshot of `file` until none newer came meanwhile.
fn flush_footprint(file: &str) {
    loop {
        let Some(c) = WRITES.lock().get(file).cloned() else { return };
        let _ = c.write(file);
        let mut writes = WRITES.lock();
        if writes.get(file).is_some_and(|now| Arc::ptr_eq(now, &c)) {
            writes.remove(file);
            return;
        }
    }
}

impl Model {
    /// The file a market's footprint in bars `iv_ms` long, rows `step` high, is
    /// cached in, "" for none.
    pub fn footprint_cache(&self, sym: &str, iv_ms: i64, step: f64) -> String {
        let Some(dir) = &self.icons.dir else { return String::new() };
        let name = format!("footprint-{sym}-{iv_ms}-{}.json", rb_lang::go::format_float(step, 'g', -1));
        dir.join(name).to_string_lossy().into_owned()
    }

    /// Copies closed bars before their owner resumes receiving trades.
    pub fn save_footprint(&mut self, fp: &mut Footprint) {
        if fp.cache.is_empty() {
            return;
        }
        let (from, to) = fp.cacheable();
        if from >= to || [from, to] == fp.saved {
            return;
        }
        let mut c = FpCacheFile { v: FP_CACHE_VERSION, step: fp.step, iv_ms: fp.iv_ms, from, to, bars: Vec::new() };
        let mut t = from;
        while t < to {
            if let Some(b) = fp.bars.get_mut(&t) {
                b.seal();
                let big = |x: Trade| [x.t as f64, x.price, x.qty];
                c.bars.push(FpCacheBar {
                    t,
                    first: [b.first.id, b.first.t],
                    rows: b.cells.iter().map(|r| [r.key as f64, r.row.bid, r.row.ask]).collect(),
                    n: b.n,
                    pq: [b.pq, b.p2q],
                    big: [big(b.big_buy), big(b.big_sell)],
                });
            }
            t += fp.iv_ms;
        }
        if c.bars.is_empty() {
            return;
        }
        let file = fp.cache.clone();
        if matches!(self.spawner, Spawner::Drop) {
            if c.write(&file).is_err() {
                return;
            }
        } else {
            let running = WRITES.lock().insert(file.clone(), Arc::new(c)).is_some();
            if !running {
                self.spawn(async move { flush_footprint(&file) }).detach();
            }
        }
        (fp.saved, fp.saved_at) = ([from, to], self.now());
    }
}
