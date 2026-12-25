//! drawing_style.go: how drawings look, and the choices their settings
//! offer. Owner: drawings.

use serde::{Deserialize, Serialize};

use rb_lang::t;

use crate::{
    drawing::Drawing,
    model::Model,
    style::{Choice, HexColor, opt},
};

/// A switch a tool leaves at its own default, or the user set on or off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Tri(pub i8);

pub const TRI_DEFAULT: Tri = Tri(0);
pub const TRI_ON: Tri = Tri(1);
pub const TRI_OFF: Tri = Tri(2);

pub const LINE_SOLID: i64 = 0;
pub const LINE_DASHED: i64 = 1;
pub const LINE_DOTTED: i64 = 2;
pub const LINE_STYLES: [Choice; 3] = [opt("0", "实线"), opt("1", "虚线"), opt("2", "点线")];

pub const TEXT_LEFT: i64 = 1;
pub const TEXT_CENTER: i64 = 2;
pub const TEXT_RIGHT: i64 = 3;

/// Inside a box: at its top.
pub const TEXT_ABOVE: i64 = 1;
pub const TEXT_MIDDLE: i64 = 2;
pub const TEXT_BELOW: i64 = 3;

pub const TEXT_HS: [Choice; 3] = [opt("1", "左"), opt("2", "中"), opt("3", "右")];
pub const TEXT_VS: [Choice; 3] = [opt("1", "上方"), opt("2", "线上"), opt("3", "下方")];
pub const TEXT_BOX_VS: [Choice; 3] = [opt("1", "顶部"), opt("2", "中间"), opt("3", "底部")];
pub const OPACITIES: [Choice; 7] = [opt("0.05", "5%"), opt("0.1", "10%"), opt("0.15", "15%"), opt("0.2", "20%"), opt("0.3", "30%"), opt("0.4", "40%"), opt("0.5", "50%")];
pub const LEVEL_TEXTS: [Choice; 3] = [opt("0", "数值"), opt("1", "百分比"), opt("2", "不显示")];
pub const LABEL_SIDES: [Choice; 2] = [opt("0", "左边"), opt("1", "右边")];
pub const AVWAP_BANDS: [Choice; 6] = [opt("0", "关闭|标准差"), opt("1", "1σ"), opt("1.5", "1.5σ"), opt("2", "2σ"), opt("2.5", "2.5σ"), opt("3", "3σ")];

fn off(v: &bool) -> bool {
    !*v
}
fn unset(v: &HexColor) -> bool {
    !v.is_set()
}

/// One level of a retracement, a channel or a box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FibLevel {
    pub v: f64,
    #[serde(skip_serializing_if = "unset")]
    pub c: HexColor,
    #[serde(skip_serializing_if = "off")]
    pub off: bool,
}

impl Tri {
    pub fn on(self, def: bool) -> bool {
        match self {
            TRI_ON => true,
            TRI_OFF => false,
            _ => def,
        }
    }
    pub fn of(on: bool) -> Tri {
        if on { TRI_ON } else { TRI_OFF }
    }
}

fn hx(s: &str) -> HexColor {
    HexColor::parse(s).unwrap_or_default()
}

fn levels(list: &[(f64, &str)]) -> Vec<FibLevel> {
    list.iter().map(|&(v, c)| FibLevel { v, c: hx(c), off: false }).collect()
}

/// A Gann box's divisions, across its prices and its times alike.
pub fn gann_levels() -> Vec<FibLevel> {
    levels(&[(0.0, "#787b86"), (0.25, "#ff9800"), (0.382, "#00bcd4"), (0.5, "#4caf50"), (0.618, "#089981"), (0.75, "#2962ff"), (1.0, "#787b86")])
}

/// `d`'s levels: as set, else a Gann box's own, a retracement's as before
/// they could be.
pub fn fib_levels(d: &Drawing) -> Vec<FibLevel> {
    if !d.levels.is_empty() {
        d.levels.clone()
    } else if d.kind == "gann_box" {
        gann_levels()
    } else {
        legacy_fib()
    }
}

/// The levels that show, from the lowest value up.
pub fn shown_levels(d: &Drawing) -> Vec<FibLevel> {
    let mut on: Vec<FibLevel> = fib_levels(d).into_iter().filter(|l| !l.off).collect();
    on.sort_by(|a, b| a.v.total_cmp(&b.v));
    on
}

pub fn level_share(d: &Drawing, v: f64) -> f32 {
    (if d.reverse { 1.0 - v } else { v }) as f32
}

/// The price of level `v` of a retracement: 0 at its second point, 1 at its
/// first, or the other way reversed.
pub fn fib_price(d: &Drawing, v: f64) -> f64 {
    let (mut p0, mut p1) = (d.pts[0].p, d.pts[1].p);
    if d.reverse {
        std::mem::swap(&mut p0, &mut p1);
    }
    p1 + (p0 - p1) * v
}

pub fn has_levels(kind: &str) -> bool {
    matches!(kind, "fib" | "fib_channel" | "gann_box")
}
pub fn line_width(d: &Drawing) -> f32 {
    d.width.max(1.0) as f32
}
/// A box's, a channel's and a retracement's background shows unless turned
/// off, a text's when turned on.
pub fn back_on(d: &Drawing) -> bool {
    d.back.on(d.kind != "text")
}
pub fn mid_on(d: &Drawing) -> bool {
    d.mid.on(d.kind == "channel")
}
pub fn labels_on(d: &Drawing) -> bool {
    d.labels.on(matches!(d.kind.as_str(), "hline" | "hray" | "vline" | "avwap"))
}
pub fn stats_on(d: &Drawing) -> bool {
    d.stats.on(d.kind != "trend" && d.kind != "ray")
}
pub fn is_arrow(kind: &str) -> bool {
    matches!(kind, "arrow_up" | "arrow_down")
}
pub fn has_line_style(kind: &str) -> bool {
    !matches!(kind, "text" | "range" | "callout" | "arrow_up" | "arrow_down" | "long" | "short")
}
pub fn has_extend(kind: &str) -> bool {
    matches!(kind, "trend" | "ray" | "channel" | "rect" | "fib" | "fib_channel")
}
pub fn has_back(kind: &str) -> bool {
    has_levels(kind) || matches!(kind, "rect" | "rotrect" | "circle" | "ellipse" | "triangle" | "channel" | "avwap" | "text" | "range" | "callout")
}
pub fn has_mid(kind: &str) -> bool {
    matches!(kind, "channel" | "rect")
}
pub fn has_labels(kind: &str) -> bool {
    matches!(kind, "trend" | "ray" | "hline" | "hray" | "vline" | "rect" | "avwap" | "fib_channel" | "gann_box")
}
pub fn has_text(kind: &str) -> bool {
    is_arrow(kind) || matches!(kind, "trend" | "ray" | "hline" | "hray" | "vline" | "rect" | "text" | "callout")
}
/// Whether a drawing of `kind` is its text: drawn, it is typed next.
pub fn text_first(kind: &str) -> bool {
    matches!(kind, "text" | "callout")
}
pub fn hidden_on(d: &Drawing, iv: &str) -> bool {
    d.hide_on.iter().any(|h| h == iv)
}

/// The parts of a drawing that are its look, which a tool's default keeps.
pub fn style_of(mut d: Drawing) -> Drawing {
    d.id = 0;
    d.pts = Vec::new();
    d.locked = false;
    d.text = String::new();
    d.hidden = false;
    d.behind = false;
    d
}

/// A new drawing of `kind` as it comes.
pub fn builtin_drawing(kind: &str) -> Drawing {
    let mut d = Drawing { kind: kind.into(), width: 2.0, ..Default::default() };
    match kind {
        "fib" | "fib_channel" => (d.width, d.levels) = (1.0, default_fib_levels()),
        "gann_box" => (d.width, d.levels) = (1.0, gann_levels()),
        "avwap" => (d.color, d.band_mult, d.back, d.opacity) = (hx("#2962ff"), 1.0, TRI_ON, 0.1),
        "long" | "short" => d.width = 1.0,
        "vprange" => d.color = hx("#ff9800"),
        _ => {}
    }
    d
}

impl Model {
    /// A drawing of `kind` as its tool draws it: as the user kept its default,
    /// else as it comes.
    pub fn new_drawing(&mut self, kind: &str, n: usize) -> Drawing {
        let mut d = match self.set.draw_defaults.get(kind) {
            Some(d) => style_of(d.clone()),
            None => builtin_drawing(kind),
        };
        self.draw.next_id += 1;
        d.id = self.draw.next_id;
        d.kind = kind.into();
        d.pts = vec![Default::default(); n];
        if kind == "text" && d.text.is_empty() {
            d.text = t("文字");
        }
        d
    }

    /// Keeps a drawing's look as its tool's default, and saves.
    pub fn save_drawing_style(&mut self, d: &Drawing) {
        self.set.draw_defaults.insert(d.kind.clone(), style_of(d.clone()));
        self.save();
    }
}

/// TradingView's: the retracements and the extensions past them, those it
/// leaves off too.
pub fn default_fib_levels() -> Vec<FibLevel> {
    let mut l = levels(&[
        (0.0, "#787b86"), (0.236, "#f23645"), (0.382, "#ff9800"), (0.5, "#4caf50"), (0.618, "#089981"), (0.786, "#00bcd4"),
        (1.0, "#787b86"), (1.272, "#ff9800"), (1.414, "#4caf50"), (1.618, "#2962ff"), (2.0, "#089981"), (2.414, "#00bcd4"),
        (2.618, "#f23645"), (3.0, "#2962ff"), (3.618, "#9c27b0"), (4.236, "#e91e63"), (-0.272, "#9c27b0"), (-0.618, "#e91e63"),
    ]);
    for i in [7, 8, 10, 11, 13, 16, 17] {
        l[i].off = true;
    }
    l
}

/// The levels of a retracement drawn before they could be set: up to 1.
pub fn legacy_fib() -> Vec<FibLevel> {
    let mut l = default_fib_levels();
    for lv in &mut l {
        lv.off = lv.off || lv.v > 1.0;
        lv.c = HexColor::default();
    }
    l
}

/// A text's size, and a line's text's.
pub fn text_size(d: &Drawing) -> f64 {
    if d.size > 0.0 { d.size } else { 14.0 }
}
/// An arrow marker's height.
pub fn arrow_size(d: &Drawing) -> f64 {
    if d.size > 0.0 { d.size } else { 18.0 }
}
/// A retracement's labels'.
pub fn fib_size(d: &Drawing) -> f64 {
    if d.size > 0.0 { d.size } else { 11.0 }
}
pub fn text_h(d: &Drawing) -> i64 {
    match (d.text_h, d.kind.as_str()) {
        (h, _) if h > 0 => h,
        (_, "hline" | "hray") => TEXT_RIGHT,
        _ => TEXT_CENTER,
    }
}
pub fn text_v(d: &Drawing) -> i64 {
    match (d.text_v, d.kind.as_str()) {
        (v, _) if v > 0 => v,
        (_, "rect") => TEXT_MIDDLE,
        _ => TEXT_ABOVE,
    }
}
