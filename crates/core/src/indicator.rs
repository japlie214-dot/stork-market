//! indicator.go: the kinds of indicator, the indicators on a chart and their
//! values. Owner: indicators.
//!
//! The built-in calculations are in `indicator_calc.rs`, the scripts as kinds
//! in `scripts.rs`, the user's folder in `custom.rs`, the fundamentals in
//! `fundamentals.rs`.

use std::{collections::BTreeMap, sync::Arc};

use rb_market::Bar;
use serde::{Deserialize, Serialize};

use rb_lang::{t, tf};

use crate::{
    model::Model,
    style::{Choice, HexColor, opt},
};

/// How a plot draws its values.
pub const PLOT_LINE: i64 = 0;
/// Bars up or down from zero, as MACD's histogram.
pub const PLOT_HIST: i64 = 1;
/// Bars up from the pane's bottom, rising or falling as the candles.
pub const PLOT_VOLUME: i64 = 2;
/// A dot at its value, on the few bars it has one.
pub const PLOT_MARK: i64 = 3;

/// The colors of the bars, of the position boxes and of the price range,
/// TradingView's: of their own, not the candles'.
pub const BAR_UP: &str = "#26a69a";
pub const BAR_DOWN: &str = "#ef5350";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlotDef {
    /// As the legend and the settings name it.
    pub name: String,
    /// The default; a bar plot's above zero, or rising.
    pub color: String,
    /// A bar plot's below zero, or falling.
    pub down: String,
    pub style: i64,
    /// Left out of the price scale's range, as bands far from the candles.
    pub free: bool,
    /// A script's plots: their width, whether they are worked out only
    /// (display.none), and whether their color changes from bar to bar.
    pub width: f64,
    pub hidden: bool,
    pub dynamic: bool,
}

/// What a parameter is.
pub const PARAM_NUMBER: i64 = 0;
/// 1 or 0.
pub const PARAM_BOOL: i64 = 1;
/// The place of one of opts.
pub const PARAM_CHOICE: i64 = 2;
/// A color packed as pine's pack does.
pub const PARAM_COLOR: i64 = 3;
/// A script's text input without choices: not set.
pub const PARAM_FIXED: i64 = 4;
/// A number, one of opts, keyed by its text.
pub const PARAM_NUM_CHOICE: i64 = 5;
/// A pane's dashed level; set in the dialog, not listed in the legend.
pub const PARAM_LEVEL: i64 = 6;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParamDef {
    pub name: String,
    pub def: f64,
    pub lo: f64,
    pub hi: f64,
    pub step: f64,
    pub kind: i64,
    /// A choice's, keyed by place: (key, label).
    pub opts: Vec<(String, String)>,
    pub tip: String,
    /// A script's input whose display leaves it out of the legend.
    pub quiet: bool,
    /// A script's input's group, and the line it shares with others of its
    /// inline.
    pub group: String,
    pub inline: String,
}

/// Works a built-in kind's values out from bar `from` on: the bars, the
/// source's value by bar, the parameters, and the plots' then the state's
/// arrays.
pub type Calc = fn(b: &[Bar], src: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize);

/// A kind worked out from what streams in besides the bars, as open interest,
/// trades or liquidations do, for the chart being drawn (`cur`). `rev` starts
/// what it needs coming, if not yet, and is the revision of what has come for
/// the chart, which changes as more does: the values are worked out again, all
/// of them, by `fill`, when it changes or the bars do. `fill` leaves NaN where
/// nothing has come for a bar.
pub trait LiveKind: Send + Sync {
    fn rev(&self, m: &mut Model) -> i64;
    fn fill(&self, m: &mut Model, bars: &[Bar], p: &[f64], out: &mut [Vec<f64>]);

    /// What keeps the kind from drawing, "" for nothing, which the legend
    /// shows, and whether the market can have it at all: the list of
    /// indicators greys it out where not.
    fn status(&self, _m: &Model) -> (String, bool) {
        (String::new(), true)
    }
    /// More to say in its legend row, after the values.
    fn legend(&self, _m: &Model, _k: &crate::style::Palette) -> Vec<(String, crate::style::Color)> {
        Vec::new()
    }
    /// What it needs streaming for its chart's market.
    fn wants(&self) -> crate::flow::LiveWant {
        crate::flow::LiveWant::default()
    }
    fn reads_derivs(&self) -> bool {
        false
    }
    fn reads_liqs(&self) -> bool {
        false
    }
}

/// A kind of indicator.
#[derive(Clone, Default)]
pub struct IndKind {
    pub key: String,
    pub short: String,
    pub name: String,
    /// More words the search finds it by.
    pub alias: String,
    /// Drawn in a pane of its own, else over the candles.
    pub pane: bool,
    pub params: Vec<ParamDef>,
    /// First params, one per instance, so that MA comes as MA5, MA10…
    pub presets: Vec<f64>,
    pub plots: Vec<PlotDef>,
    /// Arrays of working values kept after the plots'.
    pub state: usize,
    /// Dashed lines across the pane, and whether the space between the two is
    /// shaded.
    pub levels: Vec<f64>,
    pub band: bool,
    /// Two plots the space between is shaded.
    pub fill: Vec<usize>,
    /// The values': -1 the prices', -2 volumes, else fixed.
    pub decimals: i64,
    /// What it is worked out from can be picked; it can be drawn shifted.
    pub source: bool,
    pub offset: bool,
    pub calc: Option<Calc>,
    /// In place of calc, for a kind worked out from what streams in.
    pub live: Option<&'static dyn LiveKind>,
    /// Paint draws behind the candles (the painting is the app's, by key).
    pub under: bool,
    /// The section of the list of indicators it is in.
    pub category: String,
    /// A Pine script's, which works it out in place of calc.
    pub script: Option<Arc<rb_pine::Script>>,
    /// A script of the user's: its file; else "".
    pub custom: String,
    /// Why a script of the user's cannot run: it has an error, or is gone.
    pub broken: String,
    /// A script of the user's: its file's time and size when read.
    pub rev: i64,
}

impl IndKind {
    /// The places of its parameters that are on or off, a script's
    /// input.bool, in order.
    pub fn switches(&self) -> Vec<usize> {
        self.params.iter().enumerate().filter(|(_, p)| p.kind == PARAM_BOOL).map(|(j, _)| j).collect()
    }
}

/// The sections of the list of indicators, in order.
pub const CATEGORIES: [&str; 11] = ["自定义", "策略", "形态", "均线", "通道", "趋势", "震荡", "波动", "成交量", "订单流", "基本面"];

/// What a kind can be worked out from, after TradingView's.
pub const SOURCES: [Choice; 7] = [opt("", "收盘价"), opt("open", "开盘价"), opt("high", "最高价"), opt("low", "最低价"),
    opt("hl2", "(高+低)/2"), opt("hlc3", "(高+低+收)/3"), opt("ohlc4", "(开+高+低+收)/4")];

pub const LINE_COLORS: [&str; 6] = ["#f0b90b", "#e040fb", "#2962ff", "#00bcd4", "#ff7043", "#66bb6a"];

fn no(v: &bool) -> bool {
    !*v
}
fn zi(v: &i64) -> bool {
    *v == 0
}
fn zf(v: &f64) -> bool {
    *v == 0.0
}

/// One on the chart, as settings.json keeps it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Indicator {
    #[serde(rename = "ID")]
    pub id: i64,
    pub kind: String,
    pub params: Vec<f64>,
    /// By plot; unset, the kind's.
    pub colors: Vec<HexColor>,
    /// By plot, a bar plot's second color.
    pub downs: Vec<HexColor>,
    /// By plot.
    pub widths: Vec<f64>,
    /// By plot: LINE_SOLID, LINE_DASHED or LINE_DOTTED; empty, all solid.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<i64>,
    /// By plot; true hides plot j.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plot_off: Vec<bool>,
    /// Script layer keys hidden.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hide: BTreeMap<String, bool>,
    pub hidden: bool,
    /// The intervals it is hidden on, as TradingView's 可见范围.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hide_on: Vec<String>,
    /// The shapes' locations over the script's own, encoded as the location
    /// plus one; zero leaves the script's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shape_locs: Vec<i64>,
    /// The shapes' colors; unset, the script's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shape_colors: Vec<HexColor>,
    /// The drawing objects' colors by layer key; unset, the script's.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub draw_colors: BTreeMap<String, HexColor>,
    /// Hides its newest values on the axes.
    #[serde(skip_serializing_if = "no")]
    pub no_labels: bool,
    /// Hides the values in the legend's status line.
    #[serde(skip_serializing_if = "no")]
    pub no_status_values: bool,
    /// The inputs in the legend's status line: "" as the chart's 指标输入
    /// says, "show" or "hide" whatever it says.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub legend_inputs: String,
    /// The inputs' switch of a file from before `legend_inputs`.
    #[serde(rename = "NoStatusInputs", skip_serializing_if = "no")]
    pub legacy_no_inputs: bool,
    /// The decimals of its values, encoded as the decimals plus one; zero is
    /// the kind's system preset.
    #[serde(skip_serializing_if = "zi")]
    pub precision: i64,
    /// A pane's share of the chart's height.
    #[serde(skip_serializing_if = "zf")]
    pub height: f64,
    /// A key of [`SOURCES`], "" the close.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// Bars the plots are drawn to the right.
    #[serde(skip_serializing_if = "zf")]
    pub offset: f64,
    /// Its switches shown under its legend row.
    #[serde(skip_serializing_if = "no")]
    pub toggles: bool,
    /// Keeps an overlay out of the price axis's auto scale.
    #[serde(skip_serializing_if = "no")]
    pub no_scale: bool,
}

pub const DEFAULT_PANE_HEIGHT: f64 = 0.2;
pub const MAX_LINE_WIDTH: f64 = 4.0;
pub const MAX_OFFSET: f64 = 500.0;

impl Indicator {
    /// Whether it is set not to show on bars of `iv`.
    pub fn hidden_on_interval(&self, iv: &str) -> bool {
        self.hide_on.iter().any(|h| h == iv)
    }
    /// Whether it is drawn on bars of `iv`: not hidden by its legend's eye,
    /// and not hidden on `iv` by its 可见范围.
    pub fn shows_on(&self, iv: &str) -> bool {
        !self.hidden && !self.hidden_on_interval(iv)
    }
}

pub fn clone_indicator(ind: &Indicator) -> Indicator {
    ind.clone()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObiRange {
    /// The book feed it was from (its address), and the absolute sample index
    /// of its oldest.
    pub feed: usize,
    pub base: i64,
    pub first: i64,
    pub last: i64,
}

/// An indicator's values on the bars, by plot then by bar, NaN where there is
/// none. It remembers what it was worked out from: while the bars before the
/// newest one it had stay the same, only that one and the ones after it are
/// worked out again.
#[derive(Default)]
pub struct Series {
    pub kind: String,
    pub src: String,
    pub params: Vec<f64>,
    /// The script it was worked out by, for a script's kind.
    pub script: Option<Arc<rb_pine::Script>>,
    pub vm: Option<rb_pine::Machine>,
    /// What the script's last run left drawn.
    pub objects: Arc<crate::script_draw::PineDrawObjects>,
    /// What the script knew of the chart.
    pub env: String,
    /// Derived series key (e.g. "heikin", "renko:<size>").
    pub bars_tag: String,
    pub generation: u64,
    pub n: usize,
    /// A live kind's data's, as it was worked out from.
    pub rev: i64,
    pub obi: ObiRange,
    pub first: i64,
    /// The bars before and at the newest one it had.
    pub prev: Bar,
    pub last: Bar,
    pub out: Vec<Vec<f64>>,
    /// Where the last update began, for the tests.
    pub from: usize,
}

/// The indicators' list and dialog, what of them is not a chart's own.
#[derive(Default)]
pub struct IndState {
    /// The list to add them from.
    pub list: bool,
    pub query: String,
    pub seen: String,
    pub idx: usize,
    pub reveal: bool,
    pub focus: bool,
    /// The dialog's page: 收藏, a category…; "" until it opens.
    pub page: String,
    /// The dialog setting one, with it as it was, for 取消.
    pub dialog: bool,
    pub editing: bool,
    pub edit: i64,
    pub before: Indicator,
    /// The settings dialog's tab.
    pub tab: usize,
    /// The fundamental figures fetched, by (symbol, metric, period).
    pub funds: std::collections::HashMap<(String, String, String), crate::fundamentals::Fund>,
    /// Grows as figures arrive.
    pub fund_rev: i64,
    /// Where they come from; the window sets it, without one there are none.
    pub edgar: Option<rb_edgar::Client>,
    // A template or a workspace being named, to keep.
    pub tpl_naming: bool,
    pub tpl_focus: bool,
    pub tpl_name: String,
}


/// Fits `v` to what the parameter can take.
impl ParamDef {
    pub fn fit(&self, v: f64) -> f64 {
        match self.kind {
            PARAM_BOOL => f64::from(u8::from(v != 0.0)),
            PARAM_CHOICE => v.round().max(0.0).min(self.opts.len() as f64 - 1.0),
            PARAM_COLOR => if rb_pine::unpack(v).is_some() { v } else { self.def },
            PARAM_FIXED => self.def,
            PARAM_NUM_CHOICE => if self.opts.iter().any(|o| o.0 == format_float(v)) { v } else { self.def },
            _ => v.max(self.lo).min(self.hi),
        }
    }
}

/// strconv.FormatFloat(v, 'f', -1, 64).
pub fn format_float(v: f64) -> String {
    format!("{v}")
}

impl Indicator {
    /// Fits what a damaged or older file holds to the kind, and reports
    /// whether the kind is one this program knows.
    pub fn fix(&mut self) -> bool {
        if self.legacy_no_inputs && self.legend_inputs.is_empty() {
            self.legend_inputs = "hide".into();
        }
        self.legacy_no_inputs = false;
        if !(0..=9).contains(&self.precision) {
            self.precision = 0;
        }
        self.draw_colors.retain(|_, h| h.is_set());
        for v in &mut self.shape_locs {
            if *v < 0 || *v > 6 {
                *v = 0;
            }
        }
        if self.shape_locs.iter().all(|v| *v == 0) {
            self.shape_locs.clear();
        }
        let mut seen = std::collections::HashSet::new();
        self.hide_on.retain(|iv| !iv.is_empty() && seen.insert(iv.clone()));
        let Some(k) = kind_of(&self.kind) else { return false };
        let bad_height = !(0.02..=0.9).contains(&self.height);
        if !k.broken.is_empty() {
            if bad_height {
                self.height = DEFAULT_PANE_HEIGHT;
            }
            return true;
        }
        self.params = k
            .params
            .iter()
            .enumerate()
            .map(|(j, pd)| match self.params.get(j) {
                Some(&v) if !v.is_nan() => pd.fit(v),
                _ => pd.def,
            })
            .collect();
        let n = k.plots.len();
        self.colors.resize(n, HexColor::default());
        self.downs.resize(n, HexColor::default());
        self.widths = (0..n)
            .map(|j| match self.widths.get(j) {
                Some(&w) if (1.0..=MAX_LINE_WIDTH).contains(&w) => w.round(),
                _ => k.plots[j].width.round().max(1.0).min(MAX_LINE_WIDTH),
            })
            .collect();
        if !self.styles.is_empty() {
            self.styles.resize(n, 0);
            for s in &mut self.styles {
                if !(0..=2).contains(s) {
                    *s = 0;
                }
            }
            if self.styles.iter().all(|s| *s == 0) {
                self.styles.clear();
            }
        }
        if !self.plot_off.is_empty() {
            self.plot_off.resize(n, false);
            if !self.plot_off.contains(&true) {
                self.plot_off.clear();
            }
        }
        self.hide.retain(|_, off| *off);
        if !k.source || !SOURCES.iter().any(|o| o.key == self.source) {
            self.source.clear();
        }
        if !k.offset || self.offset.is_nan() {
            self.offset = 0.0;
        }
        self.offset = self.offset.round().max(-MAX_OFFSET).min(MAX_OFFSET);
        if !k.pane {
            self.height = 0.0;
        } else if bad_height {
            self.height = DEFAULT_PANE_HEIGHT;
        }
        true
    }

    pub fn plot_hidden(&self, k: &IndKind, j: usize) -> bool {
        k.plots.get(j).is_some_and(|p| p.hidden) || self.plot_off.get(j) == Some(&true)
    }
    pub fn set_plot_hidden(&mut self, n: usize, j: usize, off: bool) {
        if self.plot_off.len() < n {
            self.plot_off.resize(n, false);
        }
        if let Some(p) = self.plot_off.get_mut(j) {
            *p = off;
        }
        if !self.plot_off.contains(&true) {
            self.plot_off.clear();
        }
    }
    /// The decimals its values show, -1 for the kind's system preset.
    pub fn precision_of(&self) -> i64 {
        if (1..=9).contains(&self.precision) { self.precision - 1 } else { -1 }
    }
    /// The pane's dashed levels: those set, else the kind's.
    pub fn levels(&self, k: &IndKind) -> Vec<f64> {
        let out: Vec<f64> = k.params.iter().zip(&self.params).filter(|(p, _)| p.kind == PARAM_LEVEL).map(|(_, v)| *v).collect();
        if out.is_empty() { k.levels.clone() } else { out }
    }
    /// As TradingView's legend: the numbers and the choices.
    pub fn param_text(&self) -> String {
        let k = kind_of(&self.kind);
        let mut parts = Vec::new();
        for (i, &p) in self.params.iter().enumerate() {
            if let Some(k) = &k
                && k.broken.is_empty()
                && let Some(pd) = k.params.get(i)
            {
                if pd.quiet || matches!(pd.kind, PARAM_BOOL | PARAM_COLOR | PARAM_FIXED | PARAM_LEVEL) {
                    continue;
                }
                if pd.kind == PARAM_CHOICE {
                    if let Some((_, label)) = pd.opts.get(p as usize)
                        && !label.is_empty()
                        && label != "图表周期"
                    {
                        parts.push(t(label));
                    }
                    continue;
                }
            }
            parts.push(format_float(p));
        }
        if !self.source.is_empty()
            && let Some(o) = SOURCES.iter().find(|o| o.key == self.source)
        {
            parts.push(t(o.label));
        }
        if self.offset != 0.0 {
            parts.push(tf!("偏移 %s", format_float(self.offset)));
        }
        parts.join(" ")
    }
}

/// Drops what cannot be drawn and gives every one an ID of its own.
pub fn fix_indicators(list: Vec<Indicator>) -> Vec<Indicator> {
    let mut top = list.iter().map(|i| i.id).max().unwrap_or(0).max(0);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(list.len());
    for mut ind in list {
        if !ind.fix() {
            continue;
        }
        if ind.id <= 0 || seen.contains(&ind.id) {
            top += 1;
            ind.id = top;
        }
        seen.insert(ind.id);
        out.push(ind);
    }
    out
}

/// A new one of kind `k` beside `list`: a one-line kind takes the next preset
/// and color.
pub fn new_indicator(k: &IndKind, id: i64, list: &[Indicator]) -> Indicator {
    let mut ind = Indicator { id, kind: k.key.clone(), ..Default::default() };
    ind.fix();
    let same: Vec<&Indicator> = list.iter().filter(|o| o.kind == k.key).collect();
    if !k.presets.is_empty() {
        if let Some(&p) = k.presets.iter().find(|p| !same.iter().any(|o| o.params.first() == Some(p))) {
            ind.params[0] = p;
        }
        ind.colors[0] = HexColor::parse(LINE_COLORS[same.len() % LINE_COLORS.len()]).unwrap_or_default();
    }
    ind
}

/// The kind keyed `key`: built in, a fundamental figure, or a script of the
/// user's. A script of the user's that is gone is a kind that draws nothing,
/// so that the indicator keeps its settings till it comes back.
pub fn kind_of(key: &str) -> Option<Arc<IndKind>> {
    built_in_kinds().iter().find(|k| k.key == key).cloned().or_else(|| crate::custom::custom_kind(key))
}

/// Every kind the program ships, in the list's order.
pub fn built_in_kinds() -> &'static [Arc<IndKind>] {
    static KINDS: std::sync::OnceLock<Vec<Arc<IndKind>>> = std::sync::OnceLock::new();
    KINDS.get_or_init(|| {
        let mut all = crate::indicator_calc::native_kinds();
        all.extend(crate::scripts::script_kinds());
        all.extend(crate::fundamentals::fund_kinds());
        all.into_iter().map(Arc::new).collect()
    })
}

impl Series {
    pub fn at(&self, j: usize, i: i64) -> f64 {
        if i < 0 {
            return f64::NAN;
        }
        self.out.get(j).and_then(|o| o.get(i as usize)).copied().unwrap_or(f64::NAN)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, k: &IndKind, params: &[f64], src: &str, bars: &[Bar], generation: u64, env: rb_pine::Env, env_key: &str, mut m: Option<&mut Model>) {
        let n = bars.len();
        let mut from = 0;
        let rev = match (k.live, m.as_deref_mut()) {
            (Some(live), Some(m)) => live.rev(m),
            _ => 0,
        };
        let same_script = match (&self.script, &k.script) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) && self.env == env_key,
            (None, None) => true,
            _ => false,
        };
        if self.kind == k.key && self.src == src && self.params == params && self.generation == generation && self.n > 0 && n >= self.n && same_script
            && bars[0].t == self.first && bars[self.n - 1].t == self.last.t && (self.n < 2 || bars[self.n - 2] == self.prev)
        {
            if self.rev == rev && n == self.n && bars[n - 1] == self.last {
                return;
            }
            if k.live.is_none() {
                from = self.n - 1;
            }
        }
        if k.script.is_some() || !k.broken.is_empty() {
            self.out = Vec::new();
            self.objects = Arc::default();
            if let Some(script) = &k.script {
                let mut vm = script.run(self.vm.take(), bars, params, from, env);
                // stopped part way: nothing of it shows, as on TradingView
                if vm.err.is_none() {
                    self.out = vm.plots.clone();
                    self.objects = crate::script_draw::drawing_objects(&mut vm);
                }
                self.vm = Some(vm);
            }
            self.script = k.script.clone();
            env_key.clone_into(&mut self.env);
        } else {
            (self.script, self.vm) = (None, None);
            self.objects = Arc::default();
            let arrays = k.plots.len() + k.state;
            if self.out.len() != arrays {
                self.out = vec![Vec::new(); arrays];
                from = 0;
            }
            for o in &mut self.out {
                o.resize(n, f64::NAN);
            }
            if n > 0 {
                if let Some(calc) = k.calc {
                    let pick = crate::indicator_calc::source(bars, src);
                    calc(bars, &pick, params, &mut self.out, from);
                } else {
                    for o in &mut self.out {
                        o[from..].fill(f64::NAN);
                    }
                    if let (Some(live), Some(m)) = (k.live, m) {
                        live.fill(m, bars, params, &mut self.out);
                    }
                }
            }
        }
        self.rev = rev;
        if n > 0 {
            (self.first, self.last) = (bars[0].t, bars[n - 1]);
        }
        if n > 1 {
            self.prev = bars[n - 2];
        }
        (self.n, self.from, self.generation) = (n, from, generation);
        k.key.clone_into(&mut self.kind);
        src.clone_into(&mut self.src);
        self.params = params.to_vec();
    }
}

/// A pair's day starts at midnight UTC.
fn midnights() -> rb_pine::DayOf {
    Arc::new(|t: i64| t - t.rem_euclid(86_400_000))
}

/// A bar size as TradingView's timeframe.period has it.
pub fn tv_period(ms: i64) -> String {
    match ms {
        _ if ms >= 30 * 86_400_000 => "M".into(),
        _ if ms >= 7 * 86_400_000 => "W".into(),
        _ if ms >= 86_400_000 => "D".into(),
        _ if ms < 60_000 => format!("{}S", ms / 1000),
        _ => (ms / 60_000).to_string(),
    }
}

impl Model {
    /// What a script knows of the cell's chart, a key that changes with it,
    /// and what will note the other markets its run asks for. PORT-GAP: chart
    /// colors are the theme's default (the theme is the window's).
    pub(crate) fn pine_env(&self, bars: &[Bar]) -> (rb_pine::Env, String, crate::security_feed::SecurityAsks) {
        let ms = self.interval_ms();
        let sym = self.c().map_or("", |c| c.symbol.as_str()).to_string();
        let closed = ms > 0 && bars.last().is_some_and(|b| self.now() >= b.t + ms);
        let tick = self.tick(&sym);
        let end = self.c().is_some_and(|c| c.replay.active).then(|| self.replay_end_at());
        let (security, asks) = self.security_source(end);
        let mut env = rb_pine::Env {
            tick,
            ticker: sym.as_str().into(),
            interval_ms: ms,
            period: tv_period(ms).into(),
            day_of: Some(midnights()),
            last_closed: closed,
            security: Some(security),
            ..Default::default()
        };
        if let Some(inst) = rb_market::instrument_of(&sym) {
            let zone = inst.loc.unwrap_or(if inst.future { chrono_tz::America::Chicago } else { chrono_tz::America::New_York });
            env.loc = rb_pine::Zone::Tz(zone);
            env.day_of = Some(Arc::new(move |t| inst.session_start(t)));
        }
        let key = format!("{sym} {ms} {tick} {closed} {} {end:?}", self.sec.rev);
        (env, key, asks)
    }

    /// Brings the values of indicator `ind` of the current cell up to date;
    /// they are then in `c().series[ind.id]`.
    pub fn update_series(&mut self, ind: &Indicator) {
        let Some(k) = kind_of(&ind.kind) else { return };
        let (bars, brick) = self.display_bars();
        let (env, key, asks) = self.pine_env(&bars);
        let chart = self.bars_tag(brick);
        let Some(c) = self.c_mut() else { return };
        let (id, generation) = (c.id, c.r#gen);
        let mut s = c.series.remove(&ind.id).unwrap_or_default();
        if s.bars_tag != chart {
            s.n = 0;
            s.bars_tag = chart;
        }
        s.update(&k, &ind.params, &ind.source, &bars, generation, env, &key, Some(self));
        self.security_take(&asks);
        self.on(id, |m| {
            if let Some(c) = m.c_mut() {
                c.series.insert(ind.id, s);
            }
            m.want_pine_history(k.script.as_ref(), ind.id, bars.len());
        });
    }

    /// Adds one of kind `key` to the current cell and keeps the settings.
    pub fn add_indicator(&mut self, key: &str) -> Option<i64> {
        let k = kind_of(key)?;
        let c = self.c_mut()?;
        let id = c.indicators.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        let ind = new_indicator(&k, id, &c.indicators);
        c.indicators.push(ind);
        self.save();
        self.publish_ui();
        Some(id)
    }

    pub fn remove_indicator(&mut self, id: i64) {
        let Some(c) = self.c_mut() else { return };
        c.indicators.retain(|i| i.id != id);
        c.series.remove(&id);
        c.pane_views.remove(&id);
        self.save();
        self.publish_ui();
    }
}
