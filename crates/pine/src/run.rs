//! A compiled [`Script`], the [`Machine`] that runs it, and the bar loop with
//! its incremental re-runs of the newest bar.

use std::any::Any;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rb_lang::tf;

use crate::Bar;
use crate::array::Arrays;
use crate::compile::{StmtFn, compile, on_deep_stack, run_block};
use crate::lex::{Error, Text};
use crate::obj::{DEFAULT_OBJECTS, Objects, Reach};
use crate::prefix::{bit_equal, same_bars};
use crate::runtime::LogEntry;
use crate::security::{SecRun, SecurityError};
use crate::strategy::{StrategyConfig, StrategyResult, StrategyState};
use crate::timeformat::Zone;

/// A compiled indicator: what it declares, and its code.
pub struct Script {
    pub title: String,
    pub short: String,
    pub overlay: bool,
    /// decimals of its values, -1 as the chart's
    pub precision: i64,
    /// "inherit", "price", "volume" or "percent"
    pub format: String,
    pub version: i64,
    pub inputs: Vec<Input>,
    pub plots: Vec<Plot>,
    pub hlines: Vec<Hline>,
    pub fills: Vec<Fill>,
    pub bgs: Vec<Bg>,
    pub barcolors: Vec<Barcolor>,
    pub shapes: Vec<Shape>,
    pub alerts: Vec<AlertCond>,
    pub has_alert_call: bool,
    /// Something it draws is drawn over the candles, though the script has a
    /// pane of its own: see the items' force_overlay.
    pub force_overlay: bool,
    pub has_lines: bool,
    pub has_boxes: bool,
    pub has_labels: bool,
    pub has_polylines: bool,
    pub has_line_fills: bool,
    pub has_tables: bool,
    /// the labels, lines and boxes it keeps: see obj.rs
    pub max_labels: usize,
    pub max_lines: usize,
    pub max_boxes: usize,
    pub max_polylines: usize,
    pub is_strategy: bool,
    pub strategy: StrategyConfig,
    /// what OpenBar skips
    pub warnings: Vec<Error>,

    pub(crate) fixed: Vec<FixedDef>,
    /// compile_lazy's script, compiled on first use
    pub(crate) late: Option<OnceLock<Arc<Script>>>,
    pub(crate) global_tail: bool,
    pub(crate) last_history: bool,
    pub(crate) security_lookahead: bool,
    pub(crate) uniform_plots: Vec<bool>,
    pub(crate) plot_colors: Vec<f64>,
    pub(crate) src: Text,
    pub(crate) declared: bool,
    pub(crate) run: Vec<StmtFn>,
    pub(crate) slots: Vec<SlotLayout>,
    pub(crate) nstr: usize,
    /// it makes arrays
    pub(crate) arrays: bool,
    /// the var buffers that hold arrays: what they reach lives on to the next bar
    pub(crate) arr_slots: Vec<usize>,
    /// it makes labels, lines, boxes, points or objects of its own types
    pub(crate) objects: bool,
    pub(crate) points: bool,
    /// objects of its own types
    pub(crate) udts: bool,
    /// the var buffers that hold points or objects of its own types
    pub(crate) obj_slots: Vec<usize>,
    /// its request.security calls
    pub(crate) nsec: usize,
    /// a line of it nests deep enough to run on a deep stack
    pub(crate) deep: bool,
}

/// A slot directly addressed by window functions and security outputs.
pub(crate) const SERIES_BUFFER: i64 = -2;

#[derive(Clone, Copy, Debug)]
pub(crate) struct SlotLayout {
    /// -1 for dynamic indexing, zero for a scalar, SERIES_BUFFER
    pub lookback: i64,
    /// a var starts each bar at its previous value
    pub carry: bool,
}

/// A setting the script asks for. Its value is a number: a bool's 1 or 0, a
/// source's or a string's place in [`SOURCES`] or options, a color packed as
/// [`pack`] does.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// "int", "float", "bool", "source", "string", "color"
    pub kind: String,
    pub title: String,
    pub def: f64,
    /// NaN when not given, as max and step
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub options: Vec<String>,
    pub num_options: Vec<f64>,
    /// a string input without options: not to be set
    pub fixed: String,
    pub tooltip: String,
    /// its display leaves out the status line: not listed in the legend
    pub quiet: bool,
    /// group heads the inputs it is given to in the settings; those of one
    /// inline share a line there
    pub group: String,
    pub inline: String,
}

impl Default for Input {
    fn default() -> Self {
        Input {
            kind: String::new(),
            title: String::new(),
            def: 0.0,
            min: f64::NAN,
            max: f64::NAN,
            step: f64::NAN,
            options: Vec::new(),
            num_options: Vec::new(),
            fixed: String::new(),
            tooltip: String::new(),
            quiet: false,
            group: String::new(),
            inline: String::new(),
        }
    }
}

/// An input.time, input.session, input.symbol or input.text_area: not to be
/// set, so not one of inputs.
pub(crate) struct FixedDef {
    pub input: Input,
    /// how many of inputs come before it
    pub at: usize,
    pub text: crate::compile::StrFn,
}

/// An input that is not to be set: `input.fixed` is its value as text, a time
/// in the exchange's zone, and `at` how many of the inputs come before it.
#[derive(Clone, Debug)]
pub struct FixedInput {
    pub input: Input,
    pub at: usize,
}

/// What input.source picks from.
pub const SOURCES: [&str; 9] = ["close", "open", "high", "low", "hl2", "hlc3", "ohlc4", "hlcc4", "volume"];

// Plot styles.
pub const STYLE_LINE: i64 = 0;
pub const STYLE_LINE_BR: i64 = 1;
pub const STYLE_STEP: i64 = 2;
pub const STYLE_HISTOGRAM: i64 = 3;
pub const STYLE_COLUMNS: i64 = 4;
pub const STYLE_CIRCLES: i64 = 5;
pub const STYLE_CROSS: i64 = 6;
pub const STYLE_AREA: i64 = 7;
pub const STYLE_AREA_BR: i64 = 8;
pub const STYLE_STEP_BR: i64 = 9;
pub const STYLE_CANDLES: i64 = 10;
pub const STYLE_BARS: i64 = 11;

/// A series the script draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plot {
    pub title: String,
    /// the color it starts with, when it has one color
    pub color: u32,
    /// its color changes from bar to bar
    pub dynamic: bool,
    pub style: i64,
    pub width: f64,
    pub histbase: f64,
    /// display.none: worked out, not drawn
    pub hidden: bool,
    /// draws it over the candles, its script in a pane
    pub force_overlay: bool,
}

impl Plot {
    /// A plotcandle or plotbar, whose open, high and low are in
    /// [`Machine::plot_candles`].
    pub fn ohlc(&self) -> bool {
        self.style == STYLE_CANDLES || self.style == STYLE_BARS
    }
}

#[derive(Clone, Debug, Default)]
pub struct CandleSeries {
    pub open: Vec<f64>,
    pub high: Vec<f64>,
    pub low: Vec<f64>,
    pub wick: Vec<f64>,
    pub border: Vec<f64>,
}

// Line styles.
pub const LINE_SOLID: i64 = 0;
pub const LINE_DASHED: i64 = 1;
pub const LINE_DOTTED: i64 = 2;

/// A level across the pane.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hline {
    pub title: String,
    pub color: u32,
    pub style: i64,
    pub width: f64,
}

/// Shades the space between two plots, or two levels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fill {
    pub title: String,
    pub a: usize,
    pub b: usize,
    /// a and b are hlines
    pub levels: bool,
    pub gradient: bool,
    pub hidden: bool,
}

/// Colors the bars' background.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bg {
    pub title: String,
    /// over the candles, its script in a pane
    pub force_overlay: bool,
}

/// Colors the candles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Barcolor {
    pub title: String,
}

/// One alertcondition declared by the script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlertCond {
    pub title: String,
    pub message: String,
}

/// A bar on which the script called alert().
#[derive(Clone, Debug, PartialEq)]
pub struct AlertCall {
    pub bar: usize,
    pub message: Text,
    pub close_only: bool,
}

// Shape kinds, locations and sizes.
pub const SHAPE_TRIANGLE_UP: i64 = 0;
pub const SHAPE_TRIANGLE_DOWN: i64 = 1;
pub const SHAPE_CIRCLE: i64 = 2;
pub const SHAPE_CROSS: i64 = 3;
pub const SHAPE_X_CROSS: i64 = 4;
pub const SHAPE_ARROW_UP: i64 = 5;
pub const SHAPE_ARROW_DOWN: i64 = 6;
pub const SHAPE_LABEL_UP: i64 = 7;
pub const SHAPE_LABEL_DOWN: i64 = 8;
pub const SHAPE_SQUARE: i64 = 9;
pub const SHAPE_DIAMOND: i64 = 10;
pub const SHAPE_FLAG: i64 = 11;
pub const SHAPE_CHAR: i64 = 12;

pub const LOC_ABOVE_BAR: i64 = 0;
pub const LOC_BELOW_BAR: i64 = 1;
pub const LOC_TOP: i64 = 2;
pub const LOC_BOTTOM: i64 = 3;
pub const LOC_ABSOLUTE: i64 = 4;

/// Marks bars where its series holds, as plotshape, plotchar and plotarrow do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub title: String,
    pub style: i64,
    pub char: String,
    pub location: i64,
    /// 0 auto, 1 tiny … 5 huge
    pub size: i64,
    /// its fixed color; 0 when it changes by the bar
    pub color: u32,
    pub text: String,
    pub text_color: u32,
    /// plotarrow's: up below the bar when positive, down above it when negative
    pub arrow: bool,
    /// draws it over the candles, its script in a pane
    pub force_overlay: bool,
}

/// Which trading day the bar opening at t is in.
pub type DayOf = Arc<dyn Fn(i64) -> i64 + Send + Sync>;

/// request.security's bars of a market (as OpenBar names it) at a bar size
/// (as Pine writes it) when the chart's cannot give them.
pub type SecurityFn = Arc<dyn Fn(&str, &str) -> Result<Arc<Vec<Bar>>, SecurityError> + Send + Sync>;

/// What a script knows of the chart it runs on.
#[derive(Clone, Default)]
pub struct Env {
    /// chart.bg_color, packed RGBA
    pub chart_bg: f64,
    /// chart.fg_color, packed RGBA
    pub chart_fg: f64,
    /// syminfo.mintick
    pub tick: f64,
    pub ticker: Text,
    pub interval_ms: i64,
    /// timeframe.period: "1", "60", "240", "D", "W"
    pub period: Text,
    pub loc: Zone,
    pub day_of: Option<DayOf>,
    /// whether the newest bar is complete
    pub last_closed: bool,
    /// None where there is no data source, as in pinecheck.
    pub security: Option<SecurityFn>,
}

/// A problem met running a script, on a bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunError {
    pub bar: usize,
    pub msg: String,
    /// an index past an array that more elements, as from more bars, could
    /// reach
    pub array_index_out_of_bounds: bool,
}

impl RunError {
    pub(crate) fn new(bar: usize, msg: impl Into<String>) -> RunError {
        RunError { bar, msg: msg.into(), array_index_out_of_bounds: false }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for RunError {}

/// Stops the run, as Go's panic(&RunError{…}): unwinds to [`Script::run`],
/// without the panic hook printing anything.
pub(crate) fn throw(e: RunError) -> ! {
    resume_unwind(Box::new(e))
}

fn run_error(payload: Box<dyn Any + Send>, bar: usize) -> RunError {
    match payload.downcast::<RunError>() {
        Ok(e) => *e,
        Err(p) => {
            let what = p
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| p.downcast_ref::<&str>().copied())
                .unwrap_or("panic");
            RunError::new(bar, tf!("脚本出错：%v", what))
        }
    }
}

const LOOP_LIMIT: usize = 200_000;

/// A column of one value per bar: its own, or one shared by every column that
/// holds that constant.
#[derive(Clone, Debug)]
pub enum Column {
    Own(Vec<f64>),
    Const { row: Arc<Vec<f64>>, len: usize },
}

impl Default for Column {
    fn default() -> Self {
        Column::Own(Vec::new())
    }
}

impl Deref for Column {
    type Target = [f64];
    fn deref(&self) -> &[f64] {
        match self {
            Column::Own(v) => v,
            Column::Const { row, len } => &row[..*len],
        }
    }
}

impl DerefMut for Column {
    fn deref_mut(&mut self) -> &mut [f64] {
        if let Column::Const { row, len } = self {
            *self = Column::Own(row[..*len].to_vec());
        }
        match self {
            Column::Own(v) => v,
            Column::Const { .. } => unreachable!("made its own above"),
        }
    }
}

/// What request.security's expression reads of the script around it (Go's
/// parent pointer): moved in while the sub machine runs, moved back after.
pub(crate) struct Outer {
    pub regs: Vec<f64>,
    pub strs: Vec<Text>,
    pub inputs: Vec<f64>,
    pub period: Text,
    pub used_day: bool,
    pub trading_days: HashMap<i64, i64>,
    pub projected_time: bool,
}

/// Runs a script on bars and holds what it worked out.
pub struct Machine {
    /// by plot then bar, NaN for none
    pub plots: Vec<Vec<f64>>,
    /// packed colors, NaN for none: not drawn
    pub plot_colors: Vec<Column>,
    /// bars to the right each plot is drawn
    pub plot_offset: Vec<i64>,
    pub plot_width: Vec<f64>,
    pub plot_candles: Vec<CandleSeries>,
    pub hline_price: Vec<f64>,
    pub hline_color: Vec<f64>,
    pub fill_colors: Vec<Column>,
    pub fill_top_val: Vec<Column>,
    pub fill_bot_val: Vec<Column>,
    pub fill_top_col: Vec<Column>,
    pub fill_bot_col: Vec<Column>,
    pub bg_colors: Vec<Vec<f64>>,
    /// bars to the right each background is drawn
    pub bg_off: Vec<i64>,
    pub bar_colors: Vec<Vec<f64>>,
    pub bar_color_off: Vec<i64>,
    pub shape_vals: Vec<Vec<f64>>,
    pub shape_cols: Vec<Vec<f64>>,
    /// the shapes' text colors by bar, NaN where the shape's text_color holds
    pub shape_text_cols: Vec<Vec<f64>>,
    pub shape_off: Vec<i64>,
    pub alert_vals: Vec<Vec<f64>>,
    /// where this run shows the plots, levels, fills, backgrounds and shapes
    /// whose display leaves something out, by key ("plot:0", "hline:1"): bits
    /// of DISPLAY_PANE and the others. See [`Machine::shows`].
    pub display: HashMap<String, i64>,
    /// the newest bars the items given show_last are drawn on, by key
    pub show_last: HashMap<String, i64>,
    pub alert_calls: Vec<AlertCall>,
    /// the newest MAX_LOGS, oldest first
    pub logs: Vec<LogEntry>,
    pub strategy: Option<StrategyResult>,
    /// what stopped it
    pub err: Option<RunError>,

    pub(crate) s: Arc<Script>,
    pub(crate) bars: Vec<Bar>,
    pub(crate) sec_from: usize,
    pub(crate) generation: u64,
    /// request.security's: it runs inside another machine
    pub(crate) is_sub: bool,
    pub(crate) outer: Option<Box<Outer>>,
    pub(crate) last_time: i64,
    pub(crate) used_day: bool,
    pub(crate) trading_days: HashMap<i64, i64>,
    pub(crate) projected_time: bool,
    saved_strings: Vec<Text>,
    saved_logs: Vec<LogEntry>,
    pub(crate) env: Env,
    pub(crate) inputs: Vec<f64>,
    pub(crate) i: usize,
    pub(crate) n: usize,
    pub(crate) regs: Vec<f64>,
    histories: Vec<usize>,
    masks: Vec<usize>,
    constants: HashMap<u64, Arc<Vec<f64>>>,
    pub(crate) buf: Vec<Vec<f64>>,
    pub(crate) strs: Vec<Text>,
    pub(crate) jump: u8,
    pub(crate) strat: Option<Box<StrategyState>>,
    /// by id
    pub(crate) arrs: Arrays,
    pub(crate) obj: Objects,
    saved_object_id: i64,
    pub(crate) marks: Reach,
    /// working orders and summary as the newest bar began
    saved_strat: Option<Box<StrategyState>>,
    /// bar to which the live journal rolls back
    pub(crate) saved_at: i64,
    /// actual start bar of the last run, for tests
    pub(crate) last_from: usize,
    /// request.security's longer bars and values, by call
    pub(crate) secs: HashMap<usize, SecRun>,
}

impl Script {
    pub(crate) fn new(src: &str) -> Script {
        Script {
            title: String::new(),
            short: String::new(),
            overlay: false,
            precision: -1,
            format: "inherit".into(),
            version: 0,
            inputs: Vec::new(),
            plots: Vec::new(),
            hlines: Vec::new(),
            fills: Vec::new(),
            bgs: Vec::new(),
            barcolors: Vec::new(),
            shapes: Vec::new(),
            alerts: Vec::new(),
            has_alert_call: false,
            force_overlay: false,
            has_lines: false,
            has_boxes: false,
            has_labels: false,
            has_polylines: false,
            has_line_fills: false,
            has_tables: false,
            max_labels: DEFAULT_OBJECTS,
            max_lines: DEFAULT_OBJECTS,
            max_boxes: DEFAULT_OBJECTS,
            max_polylines: DEFAULT_OBJECTS,
            is_strategy: false,
            strategy: StrategyConfig::default(),
            warnings: Vec::new(),
            fixed: Vec::new(),
            late: None,
            global_tail: false,
            last_history: false,
            security_lookahead: false,
            uniform_plots: Vec::new(),
            plot_colors: Vec::new(),
            src: src.into(),
            declared: false,
            run: Vec::new(),
            slots: Vec::new(),
            nstr: 0,
            arrays: false,
            arr_slots: Vec::new(),
            objects: false,
            points: false,
            udts: false,
            obj_slots: Vec::new(),
            nsec: 0,
            deep: false,
        }
    }

    /// The declarations alone: the code is compiled again on first use.
    pub(crate) fn into_lazy(mut self) -> Script {
        self.run = Vec::new();
        self.slots = Vec::new();
        self.uniform_plots = Vec::new();
        self.plot_colors = Vec::new();
        self.arr_slots = Vec::new();
        self.obj_slots = Vec::new();
        self.late = Some(OnceLock::new());
        self
    }

    /// The script's text.
    pub fn source(&self) -> &str {
        &self.src
    }

    /// Works the script out on bars with the inputs given, from bar `from` on:
    /// the bars before it must be those m ran on last. No machine, or one of
    /// another script, starts again from the first bar.
    pub fn run(self: &Arc<Self>, m: Option<Machine>, bars: &[Bar], inputs: &[f64], from: usize, env: Env) -> Machine {
        if let Some(late) = &self.late {
            let compiled = late.get_or_init(|| compile(&self.src).unwrap_or_else(|e| panic!("{e}")));
            return compiled.run(m, bars, inputs, from, env);
        }
        if self.deep {
            return on_deep_stack(move || self.run_bars(m, bars, inputs, from, env));
        }
        self.run_bars(m, bars, inputs, from, env)
    }

    fn run_bars(self: &Arc<Self>, m: Option<Machine>, bars: &[Bar], inputs: &[f64], from: usize, mut env: Env) -> Machine {
        let (mut m, mut from) = match m {
            Some(m) if Arc::ptr_eq(&m.s, self) && m.err.is_none() && from <= m.n => (m, from),
            old => {
                let mut m = Machine::new(self.clone());
                if let Some(old) = old {
                    (m.is_sub, m.outer) = (old.is_sub, old.outer);
                }
                (m, 0)
            }
        };
        if env.chart_bg == 0.0 && env.chart_fg == 0.0 {
            (env.chart_bg, env.chart_fg) = (f64::from(0x131722ffu32), f64::from(0xffffffffu32));
        }
        let same_inputs = m.set_inputs(self, inputs);
        #[allow(clippy::float_cmp)]
        if m.env.chart_bg != env.chart_bg || m.env.chart_fg != env.chart_fg {
            from = 0;
        } else if from == 0 && same_inputs && m.same_prefix(bars, &env) {
            from = m.n - 1;
        }
        let n = bars.len();
        let resized = n != m.n;
        let redraw_history = self.last_history && (resized || m.env.last_closed != env.last_closed);
        if from > 0
            && (from + 1 < m.n || n < m.n || resized && (self.global_tail || m.projected_time) || redraw_history)
        {
            from = 0;
        }
        if from == m.n && from > 0 {
            from -= 1;
        }
        if from > 0 && m.secs_changed(&env) {
            from = 0;
        }
        m.sec_from = from;
        m.generation += 1;
        // A developing lookahead value can repaint earlier chart bars in its
        // bucket.
        if from > 0 && self.security_lookahead {
            let repaints = m.secs.values().any(|r| {
                r.sub.as_ref().is_some_and(|sub| sub.s.security_lookahead)
                    || r.of.len() > 1 && r.of[r.of.len() - 1] == r.of[r.of.len() - 2]
            });
            if repaints {
                from = 0;
            }
        }
        // Arrays, objects, and strategy state change in place: the newest bar
        // runs again from them as they were saved when it began.
        let keep_ao = self.arrays || self.objects;
        let keeps = keep_ao || self.is_strategy;
        if keeps && from > 0 {
            if from as i64 == m.saved_at {
                if keep_ao {
                    for id in m.arrs.cutoff + 1..=m.arrs.next {
                        m.marks.arrs.remove(&id);
                    }
                    for id in m.saved_object_id + 1..=m.obj.next {
                        m.marks.objs.remove(&id);
                    }
                    m.arrs.checkpoint(true);
                    m.obj.checkpoint(true);
                    m.obj.next = m.saved_object_id;
                }
                if self.is_strategy
                    && let Some(saved) = &m.saved_strat
                {
                    m.strat = Some(saved.checkpoint(m.strat.take()));
                }
            } else {
                from = 0;
            }
        }
        if from == 0 {
            m.arrs = Arrays::default();
            m.obj = Objects::default();
            (m.saved_strat, m.saved_at) = (None, -1);
            m.marks = Reach::default();
            m.strategy = None;
            m.alert_calls.clear();
            m.logs.clear();
            if m.sec_from == 0 {
                m.used_day = false;
                m.trading_days.clear();
                m.projected_time = false;
            }
            m.strat = self.is_strategy.then(|| StrategyState::new(self.strategy.clone(), n));
        } else {
            if let Some(st) = &mut m.strat {
                st.ensure_len(n, from);
            }
            for (to, saved) in m.strs.iter_mut().zip(&m.saved_strings) {
                to.clone_from(saved);
            }
            m.logs.clone_from(&m.saved_logs);
            while m.alert_calls.last().is_some_and(|a| a.bar >= from) {
                m.alert_calls.pop();
            }
        }
        m.last_from = from;
        m.bars.clear();
        m.bars.extend_from_slice(bars);
        m.env = env;
        m.n = n;
        if n > 0 {
            m.last_time = bars[n - 1].t;
        }
        if from == 0 {
            m.strs = vec![Text::default(); self.nstr];
            if m.sec_from == 0 {
                m.secs.clear();
            }
        }
        m.prepare(self, from);
        let ran = catch_unwind(AssertUnwindSafe(|| m.bar_loop(self, from)));
        if let Err(p) = ran {
            m.err = Some(run_error(p, m.i));
        }
        m
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        if self.deep {
            // Dropping closures nested this deep recurses as running them does.
            let run = std::mem::take(&mut self.run);
            on_deep_stack(move || drop(run));
        }
    }
}

fn grow(b: &mut Vec<f64>, n: usize) {
    if b.capacity() < n {
        let capacity = if b.is_empty() { n } else { n + n / 4 + 64 };
        b.reserve_exact(capacity - b.len());
    }
    b.resize(n, 0.0);
}

fn grow_all(rows: &mut Vec<Vec<f64>>, k: usize, n: usize) {
    if rows.len() != k {
        *rows = vec![Vec::new(); k];
    }
    for row in rows {
        grow(row, n);
    }
}

fn columns(cols: &mut Vec<Column>, k: usize) {
    if cols.len() != k {
        *cols = (0..k).map(|_| Column::default()).collect();
    }
}

/// Makes col the column of this run: the constant v's shared one, or its own.
/// Repeated constant columns (including unused gradient channels) need only one
/// backing row per value.
fn column(constants: &mut HashMap<u64, Arc<Vec<f64>>>, col: &mut Column, n: usize, constant: bool, v: f64) {
    if constant {
        let row = constants.entry(v.to_bits()).or_default();
        if row.len() < n {
            *col = Column::default(); // lets go of the row before it grows
            Arc::make_mut(row).resize(n, v);
        }
        *col = Column::Const { row: row.clone(), len: n };
        return;
    }
    if let Column::Const { row, len } = col {
        *col = Column::Own(row[..*len].to_vec());
    }
    if let Column::Own(own) = col {
        grow(own, n);
    }
}

fn grow_ring(b: &[f64], n: usize, from: usize) -> Vec<f64> {
    let mut out = vec![0.0; n];
    for i in from.saturating_sub(b.len())..from {
        out[i % n] = b[i % b.len()];
    }
    out
}

impl Machine {
    pub(crate) fn new(s: Arc<Script>) -> Machine {
        Machine {
            plots: Vec::new(),
            plot_colors: Vec::new(),
            plot_offset: Vec::new(),
            plot_width: Vec::new(),
            plot_candles: Vec::new(),
            hline_price: Vec::new(),
            hline_color: Vec::new(),
            fill_colors: Vec::new(),
            fill_top_val: Vec::new(),
            fill_bot_val: Vec::new(),
            fill_top_col: Vec::new(),
            fill_bot_col: Vec::new(),
            bg_colors: Vec::new(),
            bg_off: Vec::new(),
            bar_colors: Vec::new(),
            bar_color_off: Vec::new(),
            shape_vals: Vec::new(),
            shape_cols: Vec::new(),
            shape_text_cols: Vec::new(),
            shape_off: Vec::new(),
            alert_vals: Vec::new(),
            display: HashMap::new(),
            show_last: HashMap::new(),
            alert_calls: Vec::new(),
            logs: Vec::new(),
            strategy: None,
            err: None,
            s,
            bars: Vec::new(),
            sec_from: 0,
            generation: 0,
            is_sub: false,
            outer: None,
            last_time: 0,
            used_day: false,
            trading_days: HashMap::new(),
            projected_time: false,
            saved_strings: Vec::new(),
            saved_logs: Vec::new(),
            env: Env::default(),
            inputs: Vec::new(),
            i: 0,
            n: 0,
            regs: Vec::new(),
            histories: Vec::new(),
            masks: Vec::new(),
            constants: HashMap::new(),
            buf: Vec::new(),
            strs: Vec::new(),
            jump: 0,
            strat: None,
            arrs: Arrays::default(),
            obj: Objects::default(),
            saved_object_id: 0,
            marks: Reach::default(),
            saved_strat: None,
            saved_at: 0,
            last_from: 0,
            secs: HashMap::new(),
        }
    }

    /// A machine of no script, for the closures of constants.
    pub(crate) fn empty() -> Machine {
        static NONE: LazyLock<Arc<Script>> = LazyLock::new(|| Arc::new(Script::new("")));
        Machine::new(NONE.clone())
    }

    /// Whether item key shows in `where_` (DISPLAY_PANE, DISPLAY_STATUS_LINE,
    /// DISPLAY_PRICE_SCALE) on this run.
    pub fn shows(&self, key: &str, where_: i64) -> bool {
        self.display.get(key).is_none_or(|d| d & where_ != 0)
    }

    /// How many bars the machine has run on.
    pub fn bars(&self) -> usize {
        self.n
    }

    /// Bar i the machine ran on.
    pub fn bar(&self, i: usize) -> Bar {
        self.bars[i]
    }

    /// Counts the machine's runs: its drawings stay as they are between two.
    pub fn runs(&self) -> u64 {
        self.generation
    }

    /// The script the machine runs.
    pub fn script(&self) -> &Arc<Script> {
        &self.s
    }

    /// The inputs the script leaves out of its inputs, as the last run had
    /// them.
    pub fn fixed_inputs(&mut self) -> Vec<FixedInput> {
        if self.n == 0 {
            return Vec::new();
        }
        let s = self.s.clone();
        s.fixed
            .iter()
            .map(|f| {
                let mut input = f.input.clone();
                input.fixed = (f.text)(self).to_string();
                FixedInput { input, at: f.at }
            })
            .collect()
    }

    /// Stops the run when a loop has gone round n times.
    pub(crate) fn check_loop(&self, n: usize) {
        if n >= LOOP_LIMIT {
            self.run_err(tf!("循环跑了 %d 次还没停，OpenBar 把它停下了", LOOP_LIMIT));
        }
    }

    /// Stops the run with msg, on the bar it is at.
    pub(crate) fn run_err(&self, msg: String) -> ! {
        throw(RunError::new(self.i, msg))
    }

    fn same_prefix(&self, bars: &[Bar], env: &Env) -> bool {
        if self.is_sub || self.n < 2 || bars.len() < self.n || bars[self.n - 1].t != self.last_time {
            return false;
        }
        let e = &self.env;
        if e.ticker != env.ticker
            || e.interval_ms != env.interval_ms
            || e.period != env.period
            || e.loc != env.loc
            || !bit_equal(e.tick, env.tick)
        {
            return false;
        }
        same_bars(&self.bars[..self.n - 1], &bars[..self.n - 1]) && (!self.used_day || self.same_calendar(env))
    }

    /// Closures with the same code can capture different calendars. Verify the
    /// dates the script actually used. A failing callback is rerun at its bar
    /// so the run reports the ordinary script error and location.
    fn same_calendar(&self, env: &Env) -> bool {
        let (Some(new), Some(_)) = (&env.day_of, &self.env.day_of) else {
            return env.day_of.is_none() && self.env.day_of.is_none();
        };
        catch_unwind(AssertUnwindSafe(|| self.trading_days.iter().all(|(&t, &day)| new(t) == day))).unwrap_or(false)
    }

    /// The effective values, kept independently of the caller's.
    fn set_inputs(&mut self, s: &Script, given: &[f64]) -> bool {
        let mut same = self.inputs.len() == s.inputs.len();
        if !same {
            self.inputs = vec![0.0; s.inputs.len()];
        }
        for (j, d) in s.inputs.iter().enumerate() {
            let v = match given.get(j) {
                Some(&v) if !v.is_nan() => v,
                _ => d.def,
            };
            same = same && bit_equal(v, self.inputs[j]);
            self.inputs[j] = v;
        }
        same
    }

    /// Sizes the buffers and the outputs for a run from bar from.
    fn prepare(&mut self, s: &Script, from: usize) {
        let n = self.n;
        if self.buf.len() != s.slots.len() {
            self.regs = vec![0.0; s.slots.len()];
            self.masks = vec![0; s.slots.len()];
            self.buf = vec![Vec::new(); s.slots.len()];
            self.histories = (0..s.slots.len())
                .filter(|&j| s.slots[j].lookback != 0 && s.slots[j].lookback != SERIES_BUFFER)
                .collect();
        }
        for (j, slot) in s.slots.iter().enumerate() {
            let k = slot.lookback;
            if k < 0 {
                grow(&mut self.buf[j], n);
                self.masks[j] = usize::MAX;
            } else if k > 0 && n > 0 {
                let deepest = (k as usize).min(n - 1);
                if self.buf[j].len() <= deepest {
                    let size = 1usize << (usize::BITS - deepest.leading_zeros());
                    self.buf[j] = grow_ring(&self.buf[j], size, from);
                    self.masks[j] = size - 1;
                }
            }
        }
        grow_all(&mut self.plots, s.plots.len(), n);
        if self.plot_candles.len() != s.plots.len() {
            self.plot_candles = vec![CandleSeries::default(); s.plots.len()];
        }
        for (c, p) in self.plot_candles.iter_mut().zip(&s.plots) {
            if p.ohlc() {
                for row in [&mut c.open, &mut c.high, &mut c.low, &mut c.wick, &mut c.border] {
                    grow(row, n);
                }
            }
        }
        columns(&mut self.plot_colors, s.plots.len());
        let constants = &mut self.constants;
        for (j, col) in self.plot_colors.iter_mut().enumerate() {
            column(constants, col, n, s.uniform_plots[j], s.plot_colors[j]);
        }
        let k = s.fills.len();
        let bounds = [&mut self.fill_top_val, &mut self.fill_bot_val, &mut self.fill_top_col, &mut self.fill_bot_col];
        columns(&mut self.fill_colors, k);
        for (col, f) in self.fill_colors.iter_mut().zip(&s.fills) {
            column(constants, col, n, f.gradient, f64::NAN);
        }
        for cols in bounds {
            columns(cols, k);
            for (col, f) in cols.iter_mut().zip(&s.fills) {
                column(constants, col, n, !f.gradient, f64::NAN);
            }
        }
        grow_all(&mut self.bg_colors, s.bgs.len(), n);
        grow_all(&mut self.bar_colors, s.barcolors.len(), n);
        grow_all(&mut self.shape_vals, s.shapes.len(), n);
        grow_all(&mut self.shape_cols, s.shapes.len(), n);
        grow_all(&mut self.shape_text_cols, s.shapes.len(), n);
        grow_all(&mut self.alert_vals, s.alerts.len(), n);
        if self.plot_offset.len() != s.plots.len() {
            self.plot_offset = vec![0; s.plots.len()];
            self.plot_width = s.plots.iter().map(|p| p.width).collect();
        }
        if self.hline_price.len() != s.hlines.len() {
            self.hline_price = vec![0.0; s.hlines.len()];
            self.hline_color = vec![0.0; s.hlines.len()];
        }
        if self.shape_off.len() != s.shapes.len() {
            self.shape_off = vec![0; s.shapes.len()];
        }
        if self.bg_off.len() != s.bgs.len() {
            self.bg_off = vec![0; s.bgs.len()];
        }
        if self.bar_color_off.len() != s.barcolors.len() {
            self.bar_color_off = vec![0; s.barcolors.len()];
        }
    }

    /// na in every output of bar i, before the script writes it.
    fn clear_outputs(&mut self, i: usize) {
        for rows in [
            &mut self.plots,
            &mut self.bg_colors,
            &mut self.bar_colors,
            &mut self.shape_vals,
            &mut self.shape_cols,
            &mut self.shape_text_cols,
            &mut self.alert_vals,
        ] {
            for row in rows {
                row[i] = f64::NAN;
            }
        }
        for c in &mut self.plot_candles {
            for row in [&mut c.open, &mut c.high, &mut c.low, &mut c.wick, &mut c.border] {
                if let Some(x) = row.get_mut(i) {
                    *x = f64::NAN;
                }
            }
        }
        for cols in [
            &mut self.plot_colors,
            &mut self.fill_colors,
            &mut self.fill_top_val,
            &mut self.fill_bot_val,
            &mut self.fill_top_col,
            &mut self.fill_bot_col,
        ] {
            for col in cols {
                if let Column::Own(row) = col {
                    row[i] = f64::NAN;
                }
            }
        }
    }

    fn bar_loop(&mut self, s: &Script, from: usize) {
        let n = self.n;
        let keep_ao = s.arrays || s.objects;
        let keeps = keep_ao || s.is_strategy;
        for i in from..n {
            self.i = i;
            for (b, slot) in s.slots.iter().enumerate() {
                if slot.lookback == SERIES_BUFFER {
                    self.buf[b][i] = f64::NAN;
                } else if slot.carry && i > 0 {
                    self.regs[b] = self.history(b, 1);
                } else {
                    self.regs[b] = f64::NAN;
                }
            }
            self.clear_outputs(i);
            self.jump = 0;
            if i == n - 1 {
                self.saved_strings.clone_from(&self.strs);
                self.saved_logs.clone_from(&self.logs);
            }
            if keeps && i == n - 1 {
                self.saved_at = i as i64;
                if keep_ao {
                    self.arrs.checkpoint(false);
                    self.obj.checkpoint(false);
                    self.saved_object_id = self.obj.next;
                }
                if let Some(st) = &self.strat {
                    self.saved_strat = Some(st.checkpoint(self.saved_strat.take()));
                }
            }
            if self.strat.is_some() {
                let (bar, tick) = (self.bars[i], self.tick());
                if let Some(st) = &mut self.strat {
                    st.before_bar(i, bar, tick);
                }
            }
            run_block(self, &s.run);
            for &j in &self.histories {
                self.buf[j][i & self.masks[j]] = self.regs[j];
            }
            if self.strat.is_some() {
                let (bar, tick) = (self.bars[i], self.tick());
                if let Some(st) = &mut self.strat {
                    st.after_bar(i, bar, tick);
                }
            }
            if s.arrays || s.points || s.udts {
                self.sweep();
            }
        }
        if let Some(mut st) = self.strat.take() {
            let prev = self.strategy.take();
            let result = st.finalize(&self.bars, &self.env, prev, from);
            self.strat = Some(st);
            self.strategy = Some(result);
        }
    }

    /// A slot's value k bars back; k must be no more than i.
    pub(crate) fn history(&self, slot: usize, k: i64) -> f64 {
        if k == 0 {
            return self.regs[slot];
        }
        self.buf[slot][((self.i as i64 - k) as usize) & self.masks[slot]]
    }

    /// The series key names, on the bar the machine is at.
    pub(crate) fn source(&self, key: &str) -> f64 {
        source_of(self.bars[self.i], key)
    }

    pub(crate) fn tick(&self) -> f64 {
        if self.env.tick > 0.0 { self.env.tick } else { 0.01 }
    }

    /// The trading day the bar opening at t is in.
    pub(crate) fn day_of(&mut self, t: i64) -> i64 {
        let day = self.env.day_of.clone().map(|f| f(t));
        let (used_day, trading_days) = match &mut self.outer {
            Some(o) => (&mut o.used_day, &mut o.trading_days),
            None => (&mut self.used_day, &mut self.trading_days),
        };
        *used_day = true;
        match day {
            Some(day) => {
                trading_days.insert(t, day);
                day
            }
            // UTC days, as Go's Truncate of 24 hours.
            None => t.div_euclid(86_400_000) * 86_400_000,
        }
    }

    // What Go reads through m.root(): the script's own machine, around a
    // request.security's.

    pub(crate) fn root_inputs(&self) -> &[f64] {
        self.outer.as_ref().map_or(&self.inputs, |o| &o.inputs)
    }

    pub(crate) fn root_regs(&self) -> &[f64] {
        self.outer.as_ref().map_or(&self.regs, |o| &o.regs)
    }

    pub(crate) fn root_strs(&self) -> &[Text] {
        self.outer.as_ref().map_or(&self.strs, |o| &o.strs)
    }

    pub(crate) fn root_period(&self) -> &Text {
        self.outer.as_ref().map_or(&self.env.period, |o| &o.period)
    }

    /// Notes that a time past the newest bar was used.
    pub(crate) fn note_projected_time(&mut self) {
        match &mut self.outer {
            Some(o) => o.projected_time = true,
            None => self.projected_time = true,
        }
    }

    /// Go's `call.sub.Run(r.sub, …)` of a machine with this one as parent:
    /// runs request.security's script s on bars, this machine's root state
    /// lent to it for the run.
    pub(crate) fn run_sub(&mut self, s: &Arc<Script>, sub: Option<Machine>, bars: &[Bar], from: usize, env: Env) -> Machine {
        use std::mem::take;
        let outer = match self.outer.take() {
            Some(o) => o,
            None => Box::new(Outer {
                regs: take(&mut self.regs),
                strs: take(&mut self.strs),
                inputs: take(&mut self.inputs),
                period: self.env.period.clone(),
                used_day: self.used_day,
                trading_days: take(&mut self.trading_days),
                projected_time: self.projected_time,
            }),
        };
        let mut sub = sub.unwrap_or_else(|| Machine::new(s.clone()));
        sub.is_sub = true;
        sub.outer = Some(outer);
        let mut sub = s.run(Some(sub), bars, &[], from, env);
        if let Some(o) = sub.outer.take() {
            if self.is_sub {
                self.outer = Some(o);
            } else {
                let o = *o;
                self.regs = o.regs;
                self.strs = o.strs;
                self.inputs = o.inputs;
                self.used_day = o.used_day;
                self.trading_days = o.trading_days;
                self.projected_time = o.projected_time;
            }
        }
        sub
    }
}

/// The bar value key names, close where it names none.
pub(crate) fn source_of(b: Bar, key: &str) -> f64 {
    match key {
        "open" => b.o,
        "high" => b.h,
        "low" => b.l,
        "hl2" => (b.h + b.l) / 2.0,
        "hlc3" => (b.h + b.l + b.c) / 3.0,
        "ohlc4" => (b.o + b.h + b.l + b.c) / 4.0,
        "hlcc4" => (b.h + b.l + 2.0 * b.c) / 4.0,
        "volume" => b.v,
        _ => b.c,
    }
}

/// Unix milliseconds now.
pub(crate) fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

/// A color as scripts keep it.
pub fn pack(r: u8, g: u8, b: u8, a: u8) -> f64 {
    f64::from(u32::from_be_bytes([r, g, b, a]))
}

/// A packed color's channels; None for na.
pub fn unpack(v: f64) -> Option<(u8, u8, u8, u8)> {
    if v.is_nan() || v < 0.0 || v > f64::from(u32::MAX) {
        return None;
    }
    let [r, g, b, a] = (v as u32).to_be_bytes();
    Some((r, g, b, a))
}

/// Whether a value counts as true: neither 0 nor na.
pub fn is_true(v: f64) -> bool {
    crate::compile::truth(v)
}

#[cfg(test)]
#[path = "tests/gc.rs"]
mod gc_tests;
