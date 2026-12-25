//! layout.go: the layouts, TradingView's: up to eight charts in a window, split
//! into rows and columns as its Select Layout menu has them, by its names and
//! with the charts in its order. A layout with fewer charts hides the rest,
//! which come back as they were with one with more. The building of them is the
//! app crate's.

use rb_market as market;
use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{
    cell::{Cell, CellId},
    model::Model,
};

pub const MAX_CELLS: usize = 8;
/// Points between charts, the line between them in the middle.
pub const SPLIT_GAP: f32 = 4.0;
/// What a chart keeps at least across, dragging the lines, and down.
pub const MIN_CELL_W: f32 = 160.0;
pub const MIN_CELL_H: f32 = 110.0;

/// What the layout's charts follow of the active one, as TradingView's Sync in
/// layout: its market, its bars, where the pointer is (the crosshair) and the
/// time in sight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SyncSettings {
    pub symbol: bool,
    pub interval: bool,
    pub crosshair: bool,
    pub time: bool,
}

/// The layouts by how many charts they show, in the order TradingView's menu has
/// them: the name, and how it splits the chart area, as a tree of rows (r) and
/// columns (c) of charts by their number: "c(0,r(1,2))" is the first chart on
/// the left, the second and third stacked on the right.
pub const LAYOUT_KINDS: [&[(&str, &str)]; MAX_CELLS] = [
    &[("s", "0")],
    &[("2h", "c(0,1)"), ("2v", "r(0,1)")],
    &[("3h", "c(0,1,2)"), ("3s", "c(0,r(1,2))"), ("3r", "c(r(0,1),2)"), ("2-1", "r(c(0,2),1)"), ("1-2", "r(0,c(1,2))"), ("3v", "r(0,1,2)")],
    &[
        ("4", "r(c(0,2),c(1,3))"), ("4h", "c(0,1,2,3)"), ("1-3", "r(0,c(1,2,3))"), ("3-1", "r(c(0,1,2),3)"),
        ("4s", "c(0,r(1,2,3))"), ("4s-l", "c(r(1,2,3),0)"), ("2-2-l", "c(0,1,r(2,3))"), ("2-2-r", "c(r(0,1),2,3)"),
        ("2-2", "r(c(0,1),2,3)"), ("4v", "r(0,1,2,3)"),
    ],
    &[
        ("1-4", "r(0,c(1,2,3,4))"), ("5h", "c(0,1,2,3,4)"), ("4-1", "r(c(0,1,2,3),4)"), ("2-3", "r(c(0,1),c(2,3,4))"),
        ("3-2", "r(c(0,1,2),c(3,4))"), ("5s", "c(0,r(1,2,3,4))"), ("5s-l", "c(r(1,2,3,4),0)"), ("2-3-l", "c(0,1,r(2,3,4))"),
        ("2-3-r", "c(r(0,1,2),3,4)"), ("5v", "r(0,1,2,3,4)"),
    ],
    &[
        ("6", "r(c(0,2,4),c(1,3,5))"), ("6h", "c(0,1,2,3,4,5)"), ("6c", "r(c(0,1),c(2,3),c(4,5))"),
        ("2-4", "r(c(0,1),c(2,3,4,5))"), ("4-2", "r(c(0,1,2,3),c(4,5))"), ("6v", "r(0,1,2,3,4,5)"),
    ],
    &[("4-3", "r(c(0,1,2,3),c(4,5,6))"), ("7h", "c(0,1,2,3,4,5,6)"), ("7s", "c(0,r(1,2,3,4,5,6))")],
    &[("8", "r(c(0,2,4,6),c(1,3,5,7))"), ("8c", "r(c(0,1),c(2,3),c(4,5),c(6,7))"), ("8h", "c(0,1,2,3,4,5,6,7)"), ("8v", "r(0,1,2,3,4,5,6,7)")],
];

/// A node of a layout's tree: a chart (`kids` empty), or charts side by side
/// (`across`) or stacked. `node` is its place among the layout's splits that
/// hold others, depth first, for the sizes the settings keep.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Split {
    pub chart: usize,
    pub across: bool,
    pub kids: Vec<Split>,
    pub node: usize,
}

/// The layout named `id`, and how many charts it shows; one chart for a name it
/// does not know.
pub fn layout_of(id: &str) -> (Split, usize) {
    for (n, kinds) in LAYOUT_KINDS.iter().enumerate() {
        for &(k, tree) in kinds.iter() {
            if k == id {
                let mut nodes = 0;
                return (parse_split(tree, &mut nodes).0, n + 1);
            }
        }
    }
    (Split::default(), 1)
}

/// How many charts the layout named `id` shows.
pub fn layout_cells(id: &str) -> usize {
    LAYOUT_KINDS.iter().position(|kinds| kinds.iter().any(|k| k.0 == id)).map_or(1, |n| n + 1)
}

/// Reads a tree as `LAYOUT_KINDS` writes it, numbering the splits that hold
/// others from `nodes` on; returns what is left of `s`.
fn parse_split<'a>(mut s: &'a str, nodes: &mut usize) -> (Split, &'a str) {
    if s.starts_with('c') || s.starts_with('r') {
        let mut sp = Split { across: s.starts_with('c'), node: *nodes, ..Split::default() };
        *nodes += 1;
        s = &s[2..]; // past "c("
        loop {
            let (kid, rest) = parse_split(s, nodes);
            sp.kids.push(kid);
            let sep = rest.as_bytes()[0];
            s = &rest[1..];
            if sep == b')' {
                return (sp, s);
            }
        }
    }
    let end = s.find([',', ')']).unwrap_or(s.len());
    (Split { chart: s[..end].parse().unwrap_or(0), ..Split::default() }, &s[end..])
}

/// The layout's name, "s" for the one chart.
pub fn layout_id_of(id: &str) -> &str {
    if id.is_empty() { "s" } else { id }
}

/// The bar holding time `t`: the last to open at `t` or before, not the newest
/// once it has closed.
pub fn bar_at(bars: &[Bar], t: i64, iv_ms: i64) -> Option<usize> {
    let i = bars.partition_point(|b| b.t <= t).checked_sub(1)?;
    if i == bars.len() - 1 && t >= bars[i].t + iv_ms {
        return None;
    }
    Some(i)
}

/// The time at a bar, fractional: as far between two bars as it is, before the
/// first or after the newest as many bars' lengths. `bars` is not empty.
pub fn time_at(bars: &[Bar], i: f32, iv_ms: i64) -> i64 {
    let n = bars.len();
    if i <= 0.0 {
        return bars[0].t + (f64::from(i) * iv_ms as f64) as i64;
    }
    if i >= (n - 1) as f32 {
        return bars[n - 1].t + (f64::from(i - (n - 1) as f32) * iv_ms as f64) as i64;
    }
    let j = i as usize;
    bars[j].t + (f64::from(i - j as f32) * (bars[j + 1].t - bars[j].t) as f64) as i64
}

/// The bar at time `t`, fractional: `time_at`'s inverse.
pub fn index_at(bars: &[Bar], t: i64, iv_ms: i64) -> f32 {
    let n = bars.len();
    if t <= bars[0].t {
        return ((t - bars[0].t) as f64 / iv_ms as f64) as f32;
    }
    if t >= bars[n - 1].t {
        return (n - 1) as f32 + ((t - bars[n - 1].t) as f64 / iv_ms as f64) as f32;
    }
    let j = bars.partition_point(|b| b.t <= t) - 1;
    j as f32 + ((t - bars[j].t) as f64 / (bars[j + 1].t - bars[j].t) as f64) as f32
}

/// Whether `sym` has ETH and RTH to choose: a CME future or a US stock.
pub fn has_sessions(sym: &str) -> bool {
    sym.starts_with("CME:") || market::is_us_stock(sym)
}

impl Model {
    /// How many charts the layout shows.
    pub fn shown_cells(&self) -> usize {
        layout_cells(&self.set.layout).min(self.cells().len())
    }

    /// The charts the layout shows, or the one maximized.
    pub fn visible_cells(&self) -> Vec<CellId> {
        let n = self.shown_cells();
        match self.maxed {
            Some(i) if i < n => vec![self.cells()[i].id],
            _ => self.cells()[..n].iter().map(|c| c.id).collect(),
        }
    }

    pub fn layout_id(&self) -> String {
        layout_id_of(&self.set.layout).to_string()
    }

    /// The bar slot on this chart at the time of the crosshair on another, when
    /// the layout syncs the crosshair: the bar holding that time, or before the
    /// first bar or after the newest the slot it falls in.
    pub fn synced_slot(&mut self) -> Option<i64> {
        if !self.set.sync.crosshair || self.cross.from.is_none_or(|from| from == self.cur) {
            return None;
        }
        let (bars, _) = self.display_bars();
        if bars.is_empty() {
            return None;
        }
        let iv = self.interval_ms();
        Some(match bar_at(&bars, self.cross.t, iv) {
            Some(i) => i as i64,
            None => f64::from(index_at(&bars, self.cross.t, iv)).floor() as i64,
        })
    }

    /// Brings the layout's other charts to the time this one shows, as the
    /// layout syncs the time: showing its newest bar, they show theirs; looking
    /// back, they have the time at its right edge at theirs. Those in bars as
    /// long take its zoom too.
    pub fn sync_time(&mut self) {
        let (src_bars, _) = self.display_bars();
        let n = src_bars.len();
        let Some(c) = self.c() else { return };
        if !self.set.sync.time || self.shown_cells() < 2 || n == 0 || c.plot_w <= 0.0 {
            return;
        }
        let (src, src_iv, plot_w, mut v) = (self.cur, c.interval.clone(), c.plot_w, c.view);
        let mut clamped = v;
        self.clamp_view(&mut clamped, plot_w, n);
        let (_, to) = clamped.span(plot_w, n);
        let newest = to >= n as i64 - 1;
        v = self.c().map_or(v, |c| c.view);
        let edge = time_at(&src_bars, v.right(n), self.interval_ms());
        let renko = self.set.chart.kind == "renko";
        let others: Vec<CellId> = self.cells()[..self.shown_cells()]
            .iter()
            .filter(|c| c.id != src && !c.bars.is_empty() && c.plot_w > 0.0)
            .map(|c| c.id)
            .collect();
        for id in others {
            self.on(id, |m| {
                let (bars, _) = m.display_bars();
                let len = bars.len();
                if len == 0 {
                    return;
                }
                let Some(c) = m.c() else { return };
                let same = c.interval == src_iv;
                let (mut view, plot_w) = (c.view, c.plot_w);
                if same {
                    view.spacing = v.spacing;
                }
                if same && (newest || (!renko && bars[len - 1].t == src_bars[n - 1].t)) {
                    view.offset = v.offset;
                } else if newest {
                    view.offset = m.home();
                } else {
                    view.offset = index_at(&bars, edge, m.interval_ms()) - (len - 1) as f32;
                }
                m.clamp_view(&mut view, plot_w, len);
                if let Some(c) = m.c_mut() {
                    c.view = view;
                }
            });
        }
    }

    /// The shares `sp`'s parts take, as dragged, else alike.
    pub fn split_sizes(&self, sp: &Split) -> Vec<f64> {
        self.set
            .splits
            .get(layout_id_of(&self.set.layout))
            .and_then(|all| all.get(sp.node))
            .and_then(|w| w.as_ref())
            .filter(|w| w.len() == sp.kids.len())
            .cloned()
            .unwrap_or_else(|| vec![1.0; sp.kids.len()])
    }

    /// Keeps the shares of `sp`'s parts, `None` for alike.
    pub fn set_split(&mut self, sp: &Split, w: Option<Vec<f64>>) {
        let all = self.set.splits.entry(self.layout_id()).or_default();
        if all.len() <= sp.node {
            all.resize(sp.node + 1, None);
        }
        all[sp.node] = w;
    }

    /// Drags the line between parts `i` and `i+1` of `sp` by `d` points, `room`
    /// points long together: the two give and take the room, each keeping
    /// `MIN_CELL_W` (or `MIN_CELL_H`) at least.
    pub fn drag_split(&mut self, sp: &Split, i: usize, d: f32, room: f32) {
        if d == 0.0 || room <= 0.0 {
            return;
        }
        let mut w = self.split_sizes(sp);
        let sum: f64 = w.iter().sum();
        let least = if sp.across { MIN_CELL_W } else { MIN_CELL_H };
        // a short window: halves at least
        let least = (f64::from(least) / f64::from(room) * sum).min((w[i] + w[i + 1]) / 2.0);
        let d = (f64::from(d) / f64::from(room) * sum).max(least - w[i]).min(w[i + 1] - least);
        w[i] += d;
        w[i + 1] -= d;
        self.set_split(sp, Some(w));
        self.publish_ui();
    }

    /// Shows the charts as layout `id` has them. Charts it shows that were not
    /// there show the active chart's market, bars and indicators, as
    /// TradingView's do; those it hides stop asking for their bars.
    pub fn set_layout(&mut self, id: &str) {
        let id = if id == "s" { "" } else { id };
        let before = self.shown_cells();
        let n = layout_cells(id);
        while self.cells().len() < n {
            let cell = Cell::new(self.active_cell().saved(), &self.set.chart);
            self.cells_mut().push(cell);
        }
        self.set.layout = id.to_string();
        self.maxed = None;
        let ids = self.cell_ids();
        for &c in ids.iter().take(before).skip(n) {
            self.on(c, |m| {
                m.park();
                if let Some(c) = m.c_mut() {
                    c.bars = Default::default(); // loaded again when it shows
                }
            });
        }
        for &c in ids.iter().take(n).skip(before) {
            self.open_cell(c);
        }
        if self.active >= n {
            self.set_active(0);
        }
        self.sync_replays();
        self.save();
    }

    /// Opens cell `id` on the market and bars it has.
    pub(crate) fn open_cell(&mut self, id: CellId) {
        self.on(id, |m| {
            let Some(c) = m.c() else { return };
            let (sym, iv) = (c.symbol.clone(), c.interval.clone());
            m.open(&sym, &iv);
        });
    }

    /// Shows `sym` in bars of `iv` on the active chart, and on the others too as
    /// the layout syncs their markets and their bars.
    pub fn open_synced(&mut self, sym: &str, iv: &str) {
        let act = self.active_cell();
        let (id, new_sym, new_iv) = (act.id, sym != act.symbol, iv != act.interval);
        self.on(id, |m| m.open(sym, iv));
        self.sync_charts(new_sym, new_iv);
    }

    /// Has the other charts take the active one's market (`sym`), its bars
    /// (`iv`) or both, as the layout syncs them.
    pub fn sync_charts(&mut self, sym: bool, iv: bool) {
        let act = self.active_cell();
        let (act_id, act_sym, act_iv) = (act.id, act.symbol.clone(), act.interval.clone());
        let shown: Vec<CellId> = self.cells()[..self.shown_cells()].iter().map(|c| c.id).collect();
        for id in shown {
            let Some(c) = self.cell(id) else { continue };
            let s = if sym && self.set.sync.symbol { act_sym.clone() } else { c.symbol.clone() };
            let v = if iv && self.set.sync.interval { act_iv.clone() } else { c.interval.clone() };
            if id != act_id && (s != c.symbol || v != c.interval) {
                self.on(id, |m| m.open(&s, &v));
            }
        }
    }

    /// Loads the charts of the markets `of` says, again, for the settings as
    /// they are now: the trading hours, or the prices adjusted or not.
    pub fn reopen(&mut self, of: impl Fn(&str) -> bool) {
        let ids: Vec<CellId> = self.cells()[..self.shown_cells()].iter().filter(|c| of(&c.symbol)).map(|c| c.id).collect();
        for id in ids {
            self.open_cell(id);
        }
    }

    /// Shows chart `i` alone, or with it maximized, the layout again.
    pub fn maximize(&mut self, i: usize) {
        if self.maxed.is_some() {
            self.maxed = None;
        } else {
            self.maxed = Some(i);
            self.set_active(i);
        }
        self.publish_ui();
    }
}
