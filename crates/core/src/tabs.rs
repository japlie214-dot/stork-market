//! tabs.go: a tab is one chart area, kept while another shows: a layout with its
//! charts, the one the toolbar acts on, what they sync and the splits as
//! dragged. Its cells stay built and fed, so coming back to it asks for nothing
//! and shows the bars that came meanwhile. The strip is the app crate's.

use rb_lang::tf;
use rb_market as market;
use serde::{Deserialize, Serialize};

use crate::{
    cell::{Cell, CellId},
    charttypes::DisplayBarCache,
    layout::{MAX_CELLS, SyncSettings, layout_cells, layout_id_of},
    model::Model,
    settings::{ChartSettings, Settings},
    workspace::Workspace,
};

/// How much the strip of tabs takes at the window's top, the title bar's height.
/// A tab is `TAB_HEIGHT` of it, standing on its bottom, as wide as every other:
/// `TAB_WIDTH`, narrower as the strip fills, as a browser's.
pub const TAB_BAR_HEIGHT: f32 = 40.0;
pub const TAB_HEIGHT: f32 = 34.0;
pub const TAB_WIDTH: f32 = 168.0;
pub const TAB_MIN_WIDTH: f32 = 96.0;
/// The tab shown's top corners, and the curves into the toolbar.
pub const TAB_ROUND: f32 = 8.0;
/// Has the 14 tall macOS traffic lights halfway down the strip.
pub const TRAFFIC_LIGHT_Y: f32 = (TAB_BAR_HEIGHT - 14.0) / 2.0;

/// What the settings keep of a tab: the settings' own fields, one tab's worth.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TabSettings {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub layout: String,
    pub charts: Vec<ChartSettings>,
    pub active: i64,
    pub sync: SyncSettings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<Option<Vec<f64>>>,
}

pub struct Tab {
    pub settings: TabSettings,
    pub cells: Vec<Cell>,
}

/// Fits what a damaged file holds: no tab at all (the one chart area from before
/// the tabs), charts too few for the layout or more than there can be, the one
/// shown past the last.
pub fn fix_tabs(s: &mut Settings) {
    if s.tabs.is_empty() {
        s.tabs = tabs_of(s);
        s.tab = 0;
        return;
    }
    s.tab = s.tab.clamp(0, s.tabs.len() as i64 - 1);
    for t in &mut s.tabs {
        t.charts.truncate(MAX_CELLS);
        if t.charts.is_empty() {
            t.charts = vec![ChartSettings::new("BTCUSDT", "1h")];
        }
        for c in &mut t.charts {
            c.fix();
        }
        let n = layout_cells(&t.layout);
        if n == 1 {
            t.layout.clear(); // one chart, or a name this version does not know
        }
        while t.charts.len() < n {
            t.charts.push(t.charts[0].clone());
        }
        t.active = t.active.clamp(0, n as i64 - 1);
    }
    // The fields above are the tab shown's: a file torn between the two keeps
    // the charts it has.
    let splits = s.splits.get(layout_id_of(&s.layout)).cloned().unwrap_or_default();
    let t = &mut s.tabs[s.tab as usize];
    t.layout = s.layout.clone();
    t.charts = s.charts.clone();
    t.active = s.active;
    t.sync = s.sync;
    t.splits = splits;
}

/// `set`'s tabs, the one chart area for settings from before them.
pub fn tabs_of(set: &Settings) -> Vec<TabSettings> {
    if !set.tabs.is_empty() {
        return set.tabs.clone();
    }
    vec![TabSettings {
        layout: set.layout.clone(),
        charts: set.charts.clone(),
        active: set.active,
        sync: set.sync,
        splits: set.splits.get(layout_id_of(&set.layout)).cloned().unwrap_or_default(),
    }]
}

impl Model {
    /// What tab `i` is called: the market it shows, or 标签 and its number for
    /// one with no market at all.
    pub fn tab_label(&self, i: usize) -> String {
        let sym = self.tab_symbol(i);
        if sym.is_empty() { tf!("标签 %d", i + 1) } else { self.names(&sym).0 }
    }

    /// Keeps the chart area as the tab shown has it, for the file and for coming
    /// back to it.
    pub fn capture_tab(&mut self) {
        let i = self.tab_index();
        let splits = self.set.splits.get(layout_id_of(&self.set.layout)).cloned().unwrap_or_default();
        let ts = TabSettings {
            layout: self.set.layout.clone(),
            charts: self.cells().iter().map(Cell::saved).collect(),
            active: self.active as i64,
            sync: self.set.sync,
            splits,
        };
        self.tabs[i].settings = ts.clone();
        if let Some(t) = self.set.tabs.get_mut(i) {
            *t = ts;
        }
    }

    /// Makes tab `i` the one shown: the layout, the charts and what they sync
    /// are its own, and its charts, kept while it was away, show again.
    pub fn show_tab(&mut self, i: usize) {
        if i >= self.tabs.len() || i == self.tab_index() {
            return;
        }
        self.capture_tab();
        self.show_captured(i);
    }

    /// Shows tab `i`, the one shown kept already.
    fn show_captured(&mut self, i: usize) {
        if let Some(t) = self.tabs.get_mut(self.set.tab as usize) {
            for c in &mut t.cells {
                c.disp_cache = DisplayBarCache::default();
                c.draw.text_box.clear();
                c.pane_views.retain(|_, pv| pv.scale.manual);
                // Shipped studies replay from bars. Keep strategy orders and
                // custom machines, which may have sampled the wall clock.
                c.series.retain(|_, s| {
                    s.script.as_ref().is_some_and(|sc| sc.is_strategy || s.kind.starts_with("pine:"))
                });
            }
        }
        let ts = self.tabs[i].settings.clone();
        self.set.tab = i as i64;
        self.set.layout = ts.layout.clone();
        self.set.sync = ts.sync;
        let id = self.layout_id();
        if ts.splits.is_empty() {
            self.set.splits.remove(&id);
        } else {
            self.set.splits.insert(id, ts.splits);
        }
        self.active = (ts.active.max(0) as usize).min(self.cells().len() - 1);
        self.maxed = None;
        self.cur = self.active_id();
        self.keep_tab_fed(i);
        self.save();
    }

    /// Gives a tab's charts the feeds they lost while it was away: a tab shows no
    /// chart frozen at the market it left. A chart with no market yet, a tab
    /// just left blank, has nothing to ask for.
    fn keep_tab_fed(&mut self, i: usize) {
        let ids: Vec<CellId> = self.tabs[i]
            .cells
            .iter()
            .take(layout_cells(&self.tabs[i].settings.layout))
            .filter(|c| c.share.is_none() && !c.symbol.is_empty())
            .map(|c| c.id)
            .collect();
        for id in ids {
            self.open_cell(id);
        }
    }

    /// The tab shown, as its settings would keep it now.
    pub fn tab_shown(&self) -> TabSettings {
        TabSettings {
            layout: self.set.layout.clone(),
            charts: self.cells().iter().map(Cell::saved).collect(),
            active: self.active as i64,
            sync: self.set.sync,
            splits: self.set.splits.get(layout_id_of(&self.set.layout)).cloned().unwrap_or_default(),
        }
    }

    /// A tab as workspace `w` has it.
    pub fn tab_from(&self, w: &Workspace) -> TabSettings {
        let n = w.charts.len().min(layout_cells(&w.layout));
        TabSettings {
            layout: w.layout.clone(),
            charts: w.charts[..n].to_vec(),
            active: w.active,
            sync: w.sync,
            splits: w.splits.clone(),
        }
    }

    /// Makes a tab of `ts`, shows it and returns its place.
    pub fn add_tab(&mut self, mut ts: TabSettings) -> usize {
        if ts.charts.is_empty() {
            let c = self.active_cell();
            ts.charts = vec![ChartSettings::new(&c.symbol, &c.interval)];
        }
        let cells = ts.charts.iter().map(|cs| Cell::new(cs.clone(), &self.set.chart)).collect();
        self.capture_tab();
        self.tabs.push(Tab { settings: ts.clone(), cells });
        self.set.tabs.push(ts);
        self.opening = true; // its charts ask for their bars: nothing new to keep yet
        self.show_captured(self.tabs.len() - 1);
        self.opening = false;
        self.save();
        self.tabs.len() - 1
    }

    pub(crate) fn replace_current_tab(&mut self, ts: TabSettings) {
        let i = self.tab_index();
        let old: Vec<_> = self.cells().iter().map(|c| c.id).collect();
        for id in old {
            self.on(id, Model::park);
        }
        let cells = ts.charts.iter().map(|cs| Cell::new(cs.clone(), &self.set.chart)).collect();
        self.tabs[i] = Tab { settings: ts, cells };
        self.opening = true;
        self.show_captured(i);
        self.opening = false;
        self.save();
        self.watch_quotes();
    }

    pub fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return;
        }
        let shown = self.tab_index();
        if i == shown {
            self.capture_tab();
        }
        let ids: Vec<CellId> = self.tabs[i].cells.iter().map(|c| c.id).collect();
        for id in ids {
            self.on(id, Model::park);
        }
        self.tabs.remove(i);
        if i < self.set.tabs.len() {
            self.set.tabs.remove(i);
        }
        if i < shown {
            // the one shown moved left
            self.set.tab -= 1;
        } else if i == shown {
            // the next shows, or the one before the last
            self.set.tab = -1;
            self.show_captured(i.min(self.tabs.len() - 1));
            self.watch_quotes(); // the closed tab's market, no longer followed
            return;
        }
        self.save();
        self.watch_quotes();
    }

    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from.max(to) >= self.tabs.len() {
            return;
        }
        self.capture_tab();
        let mut shown = self.tab_index();
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.set.tabs = self.tabs.iter().map(|t| t.settings.clone()).collect();
        if shown == from {
            shown = to;
        } else {
            if from < shown {
                shown -= 1;
            }
            if to <= shown {
                shown += 1;
            }
        }
        self.set.tab = shown as i64;
        self.save();
    }

    /// Picks a market for tab `i`: it shows, and the search opens for it.
    pub fn open_symbol_for_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i != self.tab_index() {
            self.show_tab(i);
        }
        self.search.tab = i as i64;
        self.open_sym_search("");
    }

    pub fn tab_add_blank(&mut self) {
        self.capture_tab();
        let interval = self.active_cell().interval.clone();
        let chart = ChartSettings { interval, ..Default::default() };
        self.tab_adds(TabSettings { sync: self.set.sync, charts: vec![chart], ..Default::default() });
    }

    pub fn tab_add(&mut self) {
        self.capture_tab();
        let ts = self.tab_shown();
        self.tab_adds(ts);
    }

    pub fn tab_add_as(&mut self, w: &Workspace) {
        self.capture_tab();
        let ts = self.tab_from(w);
        self.tab_adds(ts);
    }

    fn tab_adds(&mut self, ts: TabSettings) {
        self.search.pend_tab = Some(ts);
        self.search.tab = -1;
        self.open_sym_search("");
    }

    /// The market tab `i` shows, "" for none.
    pub fn tab_symbol(&self, i: usize) -> String {
        let Some(t) = self.tabs.get(i) else { return String::new() };
        if i == self.tab_index() {
            return self.active_cell().symbol.clone();
        }
        let charts = &t.settings.charts;
        if charts.is_empty() {
            return String::new();
        }
        charts[(t.settings.active.max(0) as usize).min(charts.len() - 1)].symbol.clone()
    }

    pub fn tab_symbols(&self) -> Vec<String> {
        (0..self.tabs.len()).map(|i| self.tab_symbol(i)).filter(|s| !s.is_empty()).collect()
    }

    /// Tab `i`'s market's last price and the day's move, if known: the price,
    /// and the move as a fraction.
    pub fn tab_move(&self, i: usize) -> (Option<f64>, Option<f64>) {
        let (sym, last, mut chg) = if i == self.tab_index() {
            let p = self.last_price();
            (self.active_cell().symbol.clone(), p.ok.then_some(p.last), p.moved.then_some(p.chg))
        } else {
            let sym = self.tab_symbol(i);
            match self.quotes.get(&sym) {
                Some(q) if !sym.is_empty() => {
                    let (last, chg) = (q.last, self.change(&sym, q));
                    (sym, Some(last), chg)
                }
                _ => return (None, None),
            }
        };
        if last.is_some() && chg.is_none() {
            chg = self.quotes.get(&sym).filter(|q| q.open > 0.0).map(market::Ticker::change);
        }
        (last, chg)
    }
}
