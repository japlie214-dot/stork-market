//! cell.go: a cell is one chart of the layout, a market in bars of an interval,
//! how it is scrolled and scaled, the drawing being drawn on it and its
//! indicators.

use std::{
    collections::HashMap,
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};

use parking_lot::Mutex;
use rb_market as market;
use rb_market::Bar;

use crate::{
    chart::{Axis, Glide, Prices, View, default_view},
    charttypes::DisplayBarCache,
    compare::{CompareSeries, CompareSpec},
    derivs::DerivFeed,
    drawing::CellDraw,
    footprint::Footprint,
    geom::{Pos, Rect},
    indicator::{Indicator, Series},
    liqmap::LiqMapState,
    measure::Ruler,
    model::Model,
    pane::PaneView,
    paper_chart::{PaperGrab, PaperHit},
    replay::ReplayState,
    settings::ChartSettings,
    spawn::Task,
    spotperp::SpotPerp,
    style::{Color, Style},
};

/// A cell's name for as long as it lives: background work and other cells
/// refer to it, never by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellId(pub u64);

impl CellId {
    pub fn next() -> CellId {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        CellId(SEQ.fetch_add(1, Ordering::Relaxed))
    }
}

/// The stream's state, for the toolbar (`Cell::stream`).
pub const CONNECTING: i32 = 0;
pub const LIVE: i32 = 1;
pub const RECONNECTING: i32 = 2;

/// What the pointer drags (`Cell::drag`).
pub const DRAG_NONE: i32 = 0;
pub const DRAG_CHART: i32 = 1;
/// The price axis.
pub const DRAG_AXIS: i32 = 2;
/// A drawing being drawn.
pub const DRAG_CREATE: i32 = 3;
/// A drawing, or one of its points.
pub const DRAG_DRAWING: i32 = 4;
/// The line above an indicator's pane.
pub const DRAG_SEP: i32 = 5;
/// An indicator's pane's price axis.
pub const DRAG_PANE_AXIS: i32 = 6;
/// The measure being stretched.
pub const DRAG_MEASURE: i32 = 7;
/// A paper position's stop-loss or take-profit.
pub const DRAG_PAPER: i32 = 8;

/// A live history shared by the cells of one feed: each delivery merges into
/// it once, however many charts hold it.
#[derive(Debug, Clone, Default)]
pub struct FeedPage {
    pub bars: Arc<Vec<Bar>>,
    pub revision: u64,
    pub added: usize,
    pub reset: bool,
}

pub type SharedPage = Arc<Mutex<FeedPage>>;

pub fn new_page(bars: Arc<Vec<Bar>>) -> SharedPage {
    Arc::new(Mutex::new(FeedPage { bars, ..FeedPage::default() }))
}

impl FeedPage {
    pub fn update(&mut self, revision: u64, got: &[Bar], refetch: bool) {
        if self.revision == revision {
            return;
        }
        self.revision = revision;
        self.reset = refetch
            && !got.is_empty()
            && self.bars.last().is_none_or(|last| got[0].t > last.t);
        if self.reset {
            self.bars = Arc::new(got.to_vec());
            return;
        }
        self.added = crate::chart::merge(Arc::make_mut(&mut self.bars), got);
    }
}

pub struct Cell {
    pub id: CellId,
    /// The chart. `gen` counts the symbol and interval switches: an answer for
    /// an earlier one arrives with an older `gen` and is dropped.
    pub symbol: String,
    pub interval: String,
    pub r#gen: u64,
    pub bars: Arc<Vec<Bar>>,
    /// The shared live history `bars` comes from; `None` for a replay's cut or
    /// a history with older pages of its own.
    pub feed_page: Option<SharedPage>,
    /// The feed bringing its bars (`Model::feeds`).
    pub share: Option<u64>,
    /// The first page is on its way.
    pub loading: bool,
    /// A page further back is on its way, and the task asking for it.
    pub older: bool,
    pub older_task: Task,
    /// The market's first bar is loaded.
    pub at_start: bool,
    /// Unix ms, 0 for never.
    pub older_failed: i64,
    pub err: String,
    /// CONNECTING, LIVE or RECONNECTING.
    pub stream: i32,
    /// Counts what changed in the data and in what the legend shows.
    pub data_revision: u64,
    pub legend_revision: u64,

    /// The window has laid this chart out (Go's `chartEl.Valid()`): only then
    /// does a change to its history ask for more.
    pub built: bool,
    pub view: View,
    /// The mouse wheel's zoom or pan easing in.
    pub glide: Glide,
    /// The candles' pane.
    pub plot_w: f32,
    pub plot_h: f32,
    /// The whole chart, the time axis too.
    pub box_h: f32,
    /// The device pixels a point is, as the last frame drew it.
    pub dpi: f32,
    /// The chart in the window, as the last frame had it.
    pub bounds: Rect,
    pub hovered_bar: i64,
    /// The legend row under the pointer, by its key, and where in the window
    /// the pointer was last there.
    pub legend_row: String,
    pub legend_pointer: Pos,
    /// The legend over the candles in the chart, as the last frame had it.
    pub legend_box: Rect,

    /// DRAG_NONE, DRAG_CHART…
    pub drag: i32,
    pub drag_x: f32,
    pub drag_y: f32,
    /// The indicator whose pane, or its price axis, is dragged.
    pub drag_pane: i64,
    /// The pane whose top line is dragged.
    pub sep: usize,
    /// The price axis as set: automatic unless scaled by hand.
    pub scale: Prices,
    /// The prices the last frame showed, and how it laid them out.
    pub shown: Prices,
    pub axis: Axis,
    /// The scale the prices were set by hand on.
    pub scale_mode: String,
    pub home_shown: f32,
    /// The perpetual on the chart's, once in, and whose it is.
    pub funding: market::Funding,
    pub funding_of: String,

    pub pine_history_from: i64,
    pub pine_history_pages: i32,
    pub pine_history_stopped: bool,

    /// The drawing being drawn, the one selected, undo and redo.
    pub draw: CellDraw,
    /// The measure across the chart, kept with no drawing.
    pub ruler: Ruler,
    pub replay: ReplayState,
    /// The paper positions' tags as the last frame drew them, and the stop of
    /// one being dragged.
    pub paper_hits: Vec<PaperHit>,
    pub grab: PaperGrab,

    /// What waits for the bars: a range of the bottom bar's to fit, by key,
    /// and a time to go to (Unix ms, 0 for none).
    pub pending_fit: String,
    /// The stretch of time to show once its bars are in, Unix ms.
    pub pending_span: Option<(i64, i64)>,
    pub goto_at: i64,
    /// The gen whose session 分时 fitted the view to.
    pub iv_fit: u64,
    /// The close 分时's prices are spread around, 0 for none.
    pub iv_ref: f64,

    pub indicators: Vec<Indicator>,
    pub series: HashMap<i64, Series>,
    /// The indicators' panes' prices.
    pub pane_views: HashMap<i64, PaneView>,
    /// The rows of those over the candles folded away.
    pub ind_collapsed: bool,

    pub compares: Vec<CompareSeries>,
    /// Adding a compare auto-switched the linear scale to percent.
    pub compare_auto_pct: bool,

    pub disp_cache: DisplayBarCache,
    /// The footprint chart's trades, while it shows one or an order flow kind.
    pub fp: Option<Footprint>,
    /// A perpetual's open interest, while something on the chart reads it.
    pub deriv: Option<DerivFeed>,
    /// The estimated liquidation levels' map, while the chart has one.
    pub lmap: Option<LiqMapState>,
    pub sp: Option<SpotPerp>,
    /// What stops when the cell's chart changes: its own requests.
    pub tasks: Vec<Task>,
}

impl Cell {
    pub fn new(cs: ChartSettings, st: &Style) -> Cell {
        let compares = cs
            .compares
            .iter()
            .enumerate()
            .map(|(i, sp)| {
                let colors = crate::compare::COMPARE_COLORS;
                let color = if sp.color.is_set() { sp.color.clone() } else { Color::hex(colors[i % colors.len()]).into() };
                CompareSeries { symbol: sp.symbol.clone(), color, hidden: sp.hidden, ..CompareSeries::default() }
            })
            .collect();
        Cell {
            id: CellId::next(),
            symbol: cs.symbol,
            interval: cs.interval,
            r#gen: 0,
            bars: Arc::default(),
            feed_page: None,
            share: None,
            loading: false,
            older: false,
            older_task: Task::none(),
            at_start: false,
            older_failed: 0,
            err: String::new(),
            stream: CONNECTING,
            data_revision: 0,
            legend_revision: 0,
            built: false,
            view: default_view(),
            glide: Glide::default(),
            plot_w: 0.0,
            plot_h: 0.0,
            box_h: 0.0,
            dpi: 0.0,
            bounds: Rect::default(),
            hovered_bar: -1,
            legend_row: String::new(),
            legend_pointer: Pos::default(),
            legend_box: Rect::default(),
            drag: DRAG_NONE,
            drag_x: 0.0,
            drag_y: 0.0,
            drag_pane: 0,
            sep: 0,
            scale: Prices::default(),
            shown: Prices::default(),
            axis: Axis::default(),
            scale_mode: st.scale.clone(),
            home_shown: st.right_bars as f32,
            funding: market::Funding::default(),
            funding_of: String::new(),
            pine_history_from: 0,
            pine_history_pages: 0,
            pine_history_stopped: false,
            draw: CellDraw::default(),
            ruler: Ruler::default(),
            replay: ReplayState::default(),
            paper_hits: Vec::new(),
            grab: PaperGrab::default(),
            pending_fit: String::new(),
            pending_span: None,
            goto_at: 0,
            iv_fit: 0,
            iv_ref: 0.0,
            indicators: cs.indicators,
            series: HashMap::new(),
            pane_views: HashMap::new(),
            ind_collapsed: cs.ind_collapsed,
            compares,
            compare_auto_pct: cs.compare_auto_pct,
            disp_cache: DisplayBarCache::default(),
            fp: None,
            deriv: None,
            lmap: None,
            sp: None,
            tasks: Vec::new(),
        }
    }

    /// What the settings keep of the cell.
    pub fn saved(&self) -> ChartSettings {
        ChartSettings {
            symbol: self.symbol.clone(),
            interval: self.interval.clone(),
            indicators: self.indicators.clone(),
            compares: self
                .compares
                .iter()
                .map(|c| CompareSpec { symbol: c.symbol.clone(), color: c.color.clone(), hidden: c.hidden })
                .collect(),
            ind_collapsed: self.ind_collapsed,
            compare_auto_pct: self.compare_auto_pct,
        }
    }

    /// The data changed: what draws it from a cache draws it again.
    pub fn repaint_data(&mut self) {
        self.data_revision += 1;
    }
}

impl Model {
    /// Sync chart subscriptions after a range, type, or indicator edit.
    pub fn history_changed(&mut self) {
        if self.c().is_some_and(|c| c.built) {
            self.seek_pending();
            self.sync_chart();
        }
    }

    pub fn sync_chart(&mut self) {
        self.load_older();
        self.sync_footprint();
        self.sync_derivs();
        self.sync_liq_map();
        self.sync_spot_perp();
    }
}
