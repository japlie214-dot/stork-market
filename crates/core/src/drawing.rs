//! drawing.go: the drawings, their tools, and turning anchors into places on a
//! plot. Owner: drawings.
//!
//! Ported by the lead: the types, `DRAW_TOOLS`, `tool_of`, `star_tool_of`,
//! `clone_drawings`, `max_drawing_id`.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{
    chart::{Axis, Prices, View},
    drawing_style::{FibLevel, Tri, back_on, fib_price, level_share, mid_on, shown_levels},
    geom::Rect,
    style::HexColor,
};

/// An anchor: a time (Unix ms) and a price.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Point {
    pub t: i64,
    pub p: f64,
}

fn no(v: &bool) -> bool {
    !*v
}
fn zero_i(v: &i64) -> bool {
    *v == 0
}
fn zero_f(v: &f64) -> bool {
    *v == 0.0
}
fn unset(v: &HexColor) -> bool {
    !v.is_set()
}
fn tri_default(v: &Tri) -> bool {
    *v == Tri::default()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Drawing {
    #[serde(rename = "ID")]
    pub id: i64,
    /// A [`DrawTool`]'s kind.
    pub kind: String,
    pub pts: Vec<Point>,
    /// Unset, the accent.
    pub color: HexColor,
    pub width: f64,
    /// A text's, a callout's, an arrow's label.
    pub text: String,
    /// A text's, 0 for 14; an arrow's height, 0 for 18.
    pub size: f64,
    /// Kept from being moved.
    pub locked: bool,
    /// Hidden from the chart by the object tree's eye.
    #[serde(skip_serializing_if = "no")]
    pub hidden: bool,
    /// Drawn under the candles, sent there by 视觉顺序 (stack.go).
    #[serde(skip_serializing_if = "no")]
    pub behind: bool,
    // A position's account and risk (position.go).
    #[serde(skip_serializing_if = "zero_f")]
    pub account: f64,
    #[serde(skip_serializing_if = "zero_f")]
    pub risk: f64,
    #[serde(skip_serializing_if = "no")]
    pub risk_amt: bool,
    // The style (drawing_style.go).
    /// LINE_SOLID, LINE_DASHED, LINE_DOTTED.
    #[serde(skip_serializing_if = "zero_i")]
    pub style: i64,
    /// The line runs on to the left.
    #[serde(skip_serializing_if = "no")]
    pub ext_l: bool,
    /// And to the right.
    #[serde(skip_serializing_if = "no")]
    pub ext_r: bool,
    /// The background.
    #[serde(skip_serializing_if = "tri_default")]
    pub back: Tri,
    /// Its color.
    #[serde(skip_serializing_if = "unset")]
    pub fill: HexColor,
    /// A retracement's bands'.
    #[serde(skip_serializing_if = "zero_f")]
    pub opacity: f64,
    /// A middle line.
    #[serde(skip_serializing_if = "tri_default")]
    pub mid: Tri,
    /// Its prices and times on the axes.
    #[serde(skip_serializing_if = "tri_default")]
    pub labels: Tri,
    /// What it measures, read out.
    #[serde(skip_serializing_if = "tri_default")]
    pub stats: Tri,
    /// A path's start, plain by default.
    #[serde(skip_serializing_if = "tri_default")]
    pub start_head: Tri,
    /// A path's end, an arrow by default.
    #[serde(skip_serializing_if = "tri_default")]
    pub end_head: Tri,
    /// A range's falling, a position's loss, a text's border.
    #[serde(skip_serializing_if = "unset")]
    pub color2: HexColor,
    /// A text's.
    #[serde(skip_serializing_if = "no")]
    pub border: bool,
    /// A line's text's.
    #[serde(skip_serializing_if = "unset")]
    pub text_color: HexColor,
    #[serde(skip_serializing_if = "no")]
    pub bold: bool,
    #[serde(skip_serializing_if = "no")]
    pub italic: bool,
    /// TEXT_LEFT…
    #[serde(skip_serializing_if = "zero_i")]
    pub text_h: i64,
    /// TEXT_ABOVE…
    #[serde(skip_serializing_if = "zero_i")]
    pub text_v: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<FibLevel>,
    #[serde(skip_serializing_if = "no")]
    pub one_color: bool,
    #[serde(skip_serializing_if = "no")]
    pub reverse: bool,
    #[serde(skip_serializing_if = "zero_i")]
    pub level_text: i64,
    #[serde(skip_serializing_if = "zero_i")]
    pub label_side: i64,
    #[serde(skip_serializing_if = "tri_default")]
    pub price_levels: Tri,
    #[serde(skip_serializing_if = "tri_default")]
    pub time_levels: Tri,
    #[serde(skip_serializing_if = "tri_default")]
    pub diagonals: Tri,
    #[serde(skip_serializing_if = "tri_default")]
    pub trend: Tri,
    /// An anchored VWAP's ±Nσ band multiplier (0 for none).
    #[serde(skip_serializing_if = "zero_f")]
    pub band_mult: f64,
    /// The intervals it is hidden on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hide_on: Vec<String>,
}

/// A tool on the left of the chart: what it draws and how many points that
/// takes, 0 for a brush's as many as the pointer leaves, [`MANY_POINTS`] for a
/// path's as many as are clicked. `icon` is the SVG body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawTool {
    pub kind: &'static str,
    pub label: &'static str,
    pub points: i32,
    pub icon: &'static str,
}

pub const MANY_POINTS: i32 = -1;

pub const DRAW_TOOLS: [DrawTool; 27] = [
    DrawTool { kind: "trend", label: "趋势线", points: 2, icon: "<path d='M4.4 11.6 11.6 4.4'/><circle cx='3.4' cy='12.6' r='1.4'/><circle cx='12.6' cy='3.4' r='1.4'/>" },
    DrawTool { kind: "ray", label: "射线", points: 2, icon: "<circle cx='3.4' cy='12.6' r='1.4'/><path d='M4.4 11.6 14 2M10 2h4v4'/>" },
    DrawTool { kind: "hline", label: "水平线", points: 1, icon: "<path d='M1.5 8h4.6M9.9 8h4.6'/><circle cx='8' cy='8' r='1.6'/>" },
    DrawTool { kind: "hray", label: "水平射线", points: 1, icon: "<circle cx='3.5' cy='8' r='1.6'/><path d='M5.3 8h9.2'/>" },
    DrawTool { kind: "vline", label: "垂直线", points: 1, icon: "<path d='M8 1.5v4.6M8 9.9v4.6'/><circle cx='8' cy='8' r='1.6'/>" },
    DrawTool { kind: "channel", label: "平行通道", points: 3, icon: "<path d='M2 9.5 9.5 2M6.5 14 14 6.5'/><path d='M4.5 11.5l7-7' stroke-dasharray='1.4 1.8'/>" },
    DrawTool { kind: "rect", label: "矩形", points: 2, icon: "<rect x='2.5' y='4' width='11' height='8' rx='1'/>" },
    DrawTool { kind: "rotrect", label: "旋转矩形", points: 3, icon: "<path d='M2.5 9.5 8.5 3.5l5 5-6 6z'/>" },
    DrawTool { kind: "circle", label: "圆形", points: 2, icon: "<circle cx='8' cy='8' r='5.5'/>" },
    DrawTool { kind: "ellipse", label: "椭圆", points: 2, icon: "<ellipse cx='8' cy='8' rx='5.5' ry='4'/>" },
    DrawTool { kind: "triangle", label: "三角形", points: 3, icon: "<path d='M8 2.8 13.5 13H2.5z'/>" },
    DrawTool { kind: "curve", label: "曲线", points: 3, icon: "<path d='M2.5 12Q8 2 13.5 12'/>" },
    DrawTool { kind: "double_curve", label: "双曲线", points: 4, icon: "<path d='M2 12C5 2 11 14 14 4'/>" },
    DrawTool { kind: "fib", label: "斐波那契回撤", points: 2, icon: "<path d='M2 3h12M2 6h12M2 8.5h12M2 13h12'/>" },
    DrawTool { kind: "fib_channel", label: "斐波那契通道", points: 3, icon: "<path d='M2 7.5 7.5 2M2 11 11 2M2 14.5 14.5 2M5.5 14.5 14.5 5.5'/>" },
    DrawTool { kind: "gann_box", label: "江恩箱", points: 2, icon: "<rect x='2.5' y='2.5' width='11' height='11'/><path d='M2.5 13.5 13.5 2.5M2.5 2.5l11 11M8 2.5v11M2.5 8h11' stroke-width='.8'/>" },
    DrawTool { kind: "avwap", label: "锚定 VWAP", points: 1, icon: "<circle cx='3' cy='11.5' r='1.7' fill='currentColor'/><path d='M4.5 10.6C7 9.6 10 8 14 5.5'/><path d='M5 8.2C7.8 6.8 10.8 5 14 2.5' stroke-dasharray='1.6 1.8' stroke-width='1.1'/><path d='M5 13C7.8 12.2 10.8 10.8 14 8.6' stroke-dasharray='1.6 1.8' stroke-width='1.1'/>" },
    DrawTool { kind: "vprange", label: "固定范围成交量分布", points: 2, icon: "<path d='M2.5 2v12M13.5 2v12'/><path d='M4.5 4.5h4M4.5 7h7M4.5 9.5h5M4.5 12h2.5'/>" },
    DrawTool { kind: "range", label: "价格区间", points: 2, icon: "<path d='M8 3.5v9M5.8 5.5 8 3.2l2.2 2.3M5.8 10.5 8 12.8l2.2-2.3M3 2.5h10M3 13.5h10'/>" },
    DrawTool { kind: "text", label: "文字", points: 1, icon: "<path d='M3 3.5h10M8 3.5v10M6 13.5h4'/>" },
    DrawTool { kind: "long", label: "多头盈亏比", points: 4, icon: "<rect x='2' y='2.5' width='12' height='11' rx='1'/><path d='M2 9.5h12M8 7.5v-3M6.3 6 8 4.3 9.7 6'/>" },
    DrawTool { kind: "short", label: "空头盈亏比", points: 4, icon: "<rect x='2' y='2.5' width='12' height='11' rx='1'/><path d='M2 6.5h12M8 8.5v3M6.3 10 8 11.7 9.7 10'/>" },
    DrawTool { kind: "arrow_up", label: "向上箭头", points: 1, icon: "<path d='M8 2.5 13 8h-3v5.5H6V8H3z'/>" },
    DrawTool { kind: "arrow_down", label: "向下箭头", points: 1, icon: "<path d='M8 13.5 13 8h-3V2.5H6V8H3z'/>" },
    DrawTool { kind: "callout", label: "标注", points: 2, icon: "<path d='M3.5 2.5h9a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H8l-3 3v-3H3.5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1z'/><path d='M5.5 5.5h5'/>" },
    DrawTool { kind: "brush", label: "画笔", points: 0, icon: "<path d='M13.5 2.5 7.8 8.2'/><path d='M7.2 8.8c-1.6-.3-3 .7-3.1 2.2-.1 1.3-.9 2-1.6 2.5 2.4.5 5.5-.3 5.9-2.8z'/>" },
    DrawTool { kind: "path", label: "路径", points: MANY_POINTS, icon: "<path d='M2.5 13 6 7.5l3.5 3L13.5 3'/><path d='M10.2 3.4l3.3-.4-.4 3.3'/>" },
];

/// The ruler, which leaves no drawing: the last of [`star_tools`].
pub const MEASURE_TOOL: DrawTool = DrawTool { kind: "measure", label: "测量", points: 0, icon: "<path d='M2 11.3 11.3 2 14 4.7 4.7 14z'/><path d='M5.2 8.1l1.3 1.3M7.1 6.2l.9.9M9 4.3l1.3 1.3'/>" };

pub fn tool_of(kind: &str) -> Option<DrawTool> {
    DRAW_TOOLS.iter().copied().find(|t| t.kind == kind)
}

/// The tools the bar of favorites can hold: the drawing tools and, last as in
/// the column, the ruler.
pub fn star_tools() -> impl Iterator<Item = DrawTool> {
    DRAW_TOOLS.iter().copied().chain([MEASURE_TOOL])
}

pub fn star_tool_of(kind: &str) -> Option<DrawTool> {
    star_tools().find(|t| t.kind == kind)
}

/// Turns anchors into places on a plot and back, as a frame lays the chart
/// out. x and y are relative to the plot's top left.
#[derive(Debug, Clone)]
pub struct Mapper {
    pub v: View,
    pub w: f32,
    pub h: f32,
    pub bars: Arc<Vec<Bar>>,
    /// The bar size, ms.
    pub iv: i64,
    pub sc: Prices,
    pub ax: Axis,
}

/// How near, in points, a price must be to an open, high, low or close for the
/// weak magnet to take it there.
pub const MAGNET_RANGE: f32 = 20.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MagnetStrength {
    #[default]
    Off,
    Weak,
    Strong,
}

/// How an anchor snaps to prices, as TradingView's: off, weak (to a price
/// within [`MAGNET_RANGE`]) or strong (to the nearest price however far). The
/// prices are the bar's open, high, low and close, and, when `more` is set,
/// the values it gives for the bar: the overlays', to snap to indicators.
#[derive(Default)]
pub struct Magnet {
    pub strength: MagnetStrength,
    pub more: Option<Box<dyn Fn(usize) -> Vec<f64>>>,
}

pub const HIT_TOLERANCE: f32 = 6.0;
pub const HANDLE_RADIUS: f32 = 5.0;

/// A handle that moves a drawing's points: it sets the time of pts[t] and the
/// price of pts[p], -1 for neither, and stands midway between the first two
/// points along the axis it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grip {
    pub t: i32,
    pub p: i32,
}

/// A rectangle's grips, as TradingView's: its corners, and its edges' middles,
/// which move one edge.
pub const RECT_GRIPS: [Grip; 8] = [
    Grip { t: 0, p: 0 }, Grip { t: 1, p: 1 }, Grip { t: 0, p: 1 }, Grip { t: 1, p: 0 },
    Grip { t: 0, p: -1 }, Grip { t: 1, p: -1 }, Grip { t: -1, p: 0 }, Grip { t: -1, p: 1 },
];

pub fn clone_drawings(ds: &[Drawing]) -> Vec<Drawing> {
    ds.to_vec()
}

pub fn max_drawing_id(all: &BTreeMap<String, Vec<Drawing>>) -> i64 {
    all.values().flatten().map(|d| d.id).max().unwrap_or(0).max(0)
}

/// The drawings' state that is not a chart's own.
#[derive(Default)]
pub struct DrawState {
    /// The tool in hand, "" the pointer.
    pub tool: String,
    pub next_id: i64,
    /// What Ctrl+C copied, and on which market.
    pub clip: Option<Drawing>,
    pub clip_sym: String,
    // The column's menus: the text tools', the line and projection tools',
    // those under 画笔, 斐波那契回撤 and 矩形, and the magnet's.
    pub text_menu: bool,
    pub line_menu: bool,
    pub proj_menu: bool,
    pub brush_menu: bool,
    pub fib_menu: bool,
    pub shape_menu: bool,
    pub magnet_menu: bool,
    /// The object tree is open.
    pub tree_open: bool,
    // A drawing's settings: the dialog, the drawing and its market's drawings
    // as they were, for 取消 and 撤销, the tab, and its points' times as typed
    // (by the field's key).
    pub draw_dialog: bool,
    pub draw_editing: bool,
    pub draw_edit: i64,
    pub draw_before: Vec<Drawing>,
    /// And as the dialog opened, its defaults made plain.
    pub draw_opened: Vec<Drawing>,
    pub draw_tab: usize,
    pub pt_times: HashMap<String, String>,
    /// The drawing right-clicked, 0 for none: the menu puts it over or under
    /// the others and the candles.
    pub menu_drawing: i64,
}

/// A chart's drawing state (the Go `cell`'s fields for drawing).
#[derive(Default)]
pub struct CellDraw {
    /// The drawing being drawn and the point it is at.
    pub creating: Option<Drawing>,
    pub stage: usize,
    /// The one selected, and the grip of it being dragged, -1 for the whole
    /// drawing.
    pub sel: i64,
    pub handle: i32,
    /// The drawing the last click finished, till the next press.
    pub just_drawn: i64,
    pub press_x: f32,
    pub press_y: f32,
    pub dragged: bool,
    pub orig: Vec<Point>,
    pub edit_text: bool,
    /// Texts as the last frame drew them.
    pub text_box: HashMap<i64, crate::geom::Rect>,
    /// When the trash was first clicked, 0 for not.
    pub trash_armed: i64,
    /// The drawing the bar showed last frame.
    pub bar_for: i64,
    /// The market's drawings before each change, and after each undo.
    pub undo: Vec<Vec<Drawing>>,
    pub redo: Vec<Vec<Drawing>>,
    /// The key of the last remembered change.
    pub last_edit: String,
    /// The drawings as a drag of one began.
    pub drag_before: Vec<Drawing>,
}


pub const HX: f32 = HIT_TOLERANCE;

impl Mapper {
    /// The bar at time `t`, fractional: between bars it is where `t` falls
    /// between their opening times, and past either end it counts bar sizes.
    pub fn idx(&self, t: i64) -> f64 {
        let b = &self.bars;
        let n = b.len();
        let i = b.partition_point(|x| x.t < t);
        if i < n && b[i].t == t {
            i as f64
        } else if i == n {
            (n - 1) as f64 + (t - b[n - 1].t) as f64 / self.iv as f64
        } else if i == 0 {
            (t - b[0].t) as f64 / self.iv as f64
        } else {
            let (a, c) = (b[i - 1].t, b[i].t);
            (i - 1) as f64 + (t - a) as f64 / (c - a) as f64
        }
    }
    /// The inverse of [`Mapper::idx`].
    pub fn time_at(&self, f: f64) -> i64 {
        let b = &self.bars;
        let n = b.len();
        if f >= (n - 1) as f64 {
            return b[n - 1].t + ((f - (n - 1) as f64) * self.iv as f64).round() as i64;
        }
        if f <= 0.0 {
            return b[0].t + (f * self.iv as f64).round() as i64;
        }
        let i = f.floor() as usize;
        let (a, c) = (b[i].t, b[i + 1].t);
        a + ((f - i as f64) * (c - a) as f64).round() as i64
    }
    pub fn x(&self, t: i64) -> f32 {
        self.v.xf(self.idx(t) as f32, self.w, self.bars.len())
    }
    pub fn y(&self, p: f64) -> f32 {
        self.sc.y(p, self.ax)
    }
    pub fn xy(&self, p: Point) -> (f32, f32) {
        (self.x(p.t), self.y(p.p))
    }
    /// The anchor at x, y: on the nearest bar, and with the magnet on, on the
    /// price of that bar it takes.
    pub fn snap(&self, x: f32, y: f32, mg: &Magnet) -> Point {
        let n = self.bars.len();
        let i = self.v.index(x, self.w, n).round() as i64;
        let mut pt = Point { t: self.time_at(i as f64), p: self.sc.at(y, self.ax) };
        if mg.strength == MagnetStrength::Off || i < 0 || i >= n as i64 {
            return pt;
        }
        let b = &self.bars[i as usize];
        let mut prices = vec![b.o, b.h, b.l, b.c];
        if let Some(more) = &mg.more {
            prices.extend(more(i as usize));
        }
        let mut best = if mg.strength == MagnetStrength::Strong { f32::INFINITY } else { MAGNET_RANGE };
        for p in prices {
            let d = (self.y(p) - y).abs();
            if d < best {
                (pt.p, best) = (p, d);
            }
        }
        pt
    }
    /// The anchor on a line from `from` held, as Shift holds it, across, down
    /// or at 45 degrees on the screen, whichever is nearest.
    pub fn angle_snap(&self, from: Point, x: f32, y: f32) -> Point {
        let (x0, y0) = self.xy(from);
        let (dx, dy) = ((x - x0).abs(), (y - y0).abs());
        let tan = (std::f32::consts::PI / 8.0).tan(); // halfway to the next 45
        let none = Magnet::default();
        if dy <= dx * tan {
            return Point { t: self.snap(x, y, &none).t, p: from.p };
        }
        if dx <= dy * tan {
            return Point { t: from.t, p: self.sc.at(y, self.ax) };
        }
        let t = self.snap(x, y, &none).t;
        let mut rise = (self.x(t) - x0).abs();
        if y < y0 {
            rise = -rise;
        }
        Point { t, p: self.sc.at(y0 + rise, self.ax) }
    }
    /// The anchor at x, y as it is, between bars too, with no magnet.
    pub fn free(&self, x: f32, y: f32) -> Point {
        Point { t: self.time_at(self.v.index(x, self.w, self.bars.len()) as f64), p: self.sc.at(y, self.ax) }
    }
    /// Anchors moved by whole bars and `dy` points.
    pub fn moved(&self, orig: &[Point], bars: i64, dy: f32) -> Vec<Point> {
        orig.iter().map(|p| Point { t: self.time_at(self.idx(p.t) + bars as f64), p: self.sc.at(self.y(p.p) + dy, self.ax) }).collect()
    }
}

/// How far x, y is from the segment a - b.
pub fn dist_seg(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 { (((x - a.0) * dx + (y - a.1) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
    (x - a.0 - t * dx).hypot(y - a.1 - t * dy)
}

/// How far down the second line of a channel runs from its first.
pub fn channel_offset(m: &Mapper, d: &Drawing) -> f32 {
    let ((x0, y0), (x1, y1), (x2, y2)) = (m.xy(d.pts[0]), m.xy(d.pts[1]), m.xy(d.pts[2]));
    if x1 == x0 { y2 - y0 } else { y2 - (y0 + (y1 - y0) * (x2 - x0) / (x1 - x0)) }
}

/// The line a - b run on to the sides of a plot `w` wide where `d` extends.
pub fn extended(d: &Drawing, w: f32, a: (f32, f32), b: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    let (l, r) = (d.ext_l, d.ext_r || d.kind == "ray");
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    if dx.abs() < 1e-3 {
        let far = |p: (f32, f32), s: f32| (p.0, p.1 + s * 1e5);
        let s = if dy >= 0.0 { 1.0 } else { -1.0 };
        return (if l { far(a, -s) } else { a }, if r { far(b, s) } else { b });
    }
    let at = |x: f32| (x, a.1 + dy * (x - a.0) / dx);
    // "left" runs past the first point, "right" past the second.
    let (mut p, mut q) = (a, b);
    if l {
        p = at(if dx > 0.0 { -4.0f32.min(a.0) } else { (w + 4.0).max(a.0) });
    }
    if r {
        q = at(if dx > 0.0 { (w + 4.0).max(b.0) } else { -4.0f32.min(b.0) });
    }
    (p, q)
}

/// The line a shape runs along, and whether it closes on itself.
pub fn shape_outline(xy: impl Fn(Point) -> (f32, f32), d: &Drawing) -> (Vec<(f32, f32)>, bool) {
    let (p0, p1) = (xy(d.pts[0]), xy(d.pts[1]));
    let mut pts = Vec::new();
    let mut round = |cx: f32, cy: f32, rx: f32, ry: f32| {
        for i in 0..=64 {
            let a = std::f32::consts::TAU * i as f32 / 64.0;
            pts.push((cx + rx * a.cos(), cy + ry * a.sin()));
        }
    };
    match d.kind.as_str() {
        "circle" => {
            let r = (p1.0 - p0.0).hypot(p1.1 - p0.1);
            round(p0.0, p0.1, r, r);
            (pts, true)
        }
        "ellipse" => {
            round((p0.0 + p1.0) / 2.0, (p0.1 + p1.1) / 2.0, (p1.0 - p0.0).abs() / 2.0, (p1.1 - p0.1).abs() / 2.0);
            (pts, true)
        }
        "triangle" => (vec![p0, p1, xy(d.pts[2]), p0], true),
        "rotrect" => {
            // the first two points' edge, moved square to it as far as the third
            let p2 = xy(d.pts[2]);
            let l = (p1.0 - p0.0).hypot(p1.1 - p0.1);
            let (mut ox, mut oy) = (0.0, 0.0);
            if l > 0.0 {
                let (nx, ny) = (-(p1.1 - p0.1) / l, (p1.0 - p0.0) / l);
                let dist = (p2.0 - p0.0) * nx + (p2.1 - p0.1) * ny;
                (ox, oy) = (nx * dist, ny * dist);
            }
            (vec![p0, p1, (p1.0 + ox, p1.1 + oy), (p0.0 + ox, p0.1 + oy), p0], true)
        }
        "curve" | "double_curve" => {
            let mut ctrl = vec![p0];
            ctrl.extend(d.pts[2..].iter().map(|&p| xy(p)));
            ctrl.push(p1);
            for i in 0..=40 {
                let t = i as f32 / 40.0;
                let mut q = ctrl.clone();
                for n in (1..q.len()).rev() {
                    for j in 0..n {
                        q[j] = (q[j].0 + (q[j + 1].0 - q[j].0) * t, q[j].1 + (q[j + 1].1 - q[j].1) * t);
                    }
                }
                pts.push(q[0]);
            }
            (pts, false)
        }
        _ => (pts, false),
    }
}

/// Whether x, y is inside the closed line (even-odd).
pub fn in_polygon(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1) {
            inside = !inside;
        }
    }
    inside
}

/// A handle's place.
pub fn grip_xy(g: Grip, m: &Mapper, d: &Drawing) -> (f32, f32) {
    let (mut x, mut y) = m.xy(d.pts[0]);
    x = if g.t >= 0 { m.x(d.pts[g.t as usize].t) } else { (x + m.x(d.pts[1].t)) / 2.0 };
    y = if g.p >= 0 { m.y(d.pts[g.p as usize].p) } else { (y + m.y(d.pts[1].p)) / 2.0 };
    (x, y)
}

/// Moves what `g` holds of `d` to `pt`.
pub fn grip_set(g: Grip, d: &mut Drawing, pt: Point) {
    if g.t >= 0 {
        d.pts[g.t as usize].t = pt.t;
    }
    if g.p >= 0 {
        d.pts[g.p as usize].p = pt.p;
    }
}

pub fn grips(d: &Drawing) -> Vec<Grip> {
    let point = |i: usize| Grip { t: i as i32, p: i as i32 };
    match d.kind.as_str() {
        "rect" | "gann_box" => RECT_GRIPS.to_vec(),
        "brush" => vec![point(0), point(d.pts.len().saturating_sub(1))],
        _ => (0..d.pts.len()).map(point).collect(),
    }
}

/// Whether x, y is on `d`; `boxes` are the texts as the last frame drew them.
pub fn hits(m: &Mapper, d: &Drawing, boxes: &HashMap<i64, Rect>, x: f32, y: f32) -> bool {
    let (x0, y0) = m.xy(d.pts[0]);
    let near = |a: (f32, f32), b: (f32, f32)| dist_seg(x, y, a, b) <= HX;
    let inside = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0.min(x1) - HX && x <= x0.max(x1) + HX && y >= y0.min(y1) - HX && y <= y0.max(y1) + HX;
    let in_box = || boxes.get(&d.id).is_some_and(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h);
    let line = |a: (f32, f32), b: (f32, f32)| {
        let (p, q) = extended(d, m.w, a, b);
        near(p, q)
    };
    let chain = |pts: &[(f32, f32)]| pts.windows(2).any(|w| near(w[0], w[1]));
    match d.kind.as_str() {
        "hline" => return (y - y0).abs() <= HX,
        "hray" => return x >= x0 - HX && (y - y0).abs() <= HX,
        "vline" | "avwap" => return (x - x0).abs() <= HX,
        "text" | "arrow_up" | "arrow_down" => return in_box(),
        "brush" | "path" => return chain(&d.pts.iter().map(|&p| m.xy(p)).collect::<Vec<_>>()),
        _ => {}
    }
    let (x1, y1) = m.xy(d.pts[1]);
    let back = back_on(d);
    let span = |a: f32, b: f32| (if d.ext_l { 0.0 } else { a.min(b) }, if d.ext_r { m.w } else { a.max(b) });
    match d.kind.as_str() {
        "callout" => in_box() || boxes.get(&d.id).is_some_and(|r| near((x0, y0), (r.x + r.w / 2.0, r.y + r.h / 2.0))),
        "trend" | "ray" => line((x0, y0), (x1, y1)),
        "channel" | "fib_channel" => {
            let off = channel_offset(m, d);
            let (p, q) = extended(d, m.w, (x0, y0), (x1, y1));
            let shares: Vec<f32> = if d.kind == "channel" { vec![0.0, 1.0] } else { shown_levels(d).iter().map(|l| level_share(d, l.v)).collect() };
            if shares.iter().any(|s| near((p.0, p.1 + s * off), (q.0, q.1 + s * off))) {
                return true;
            }
            if !back || p.0 == q.0 || x < p.0.min(q.0) || x > p.0.max(q.0) || shares.is_empty() {
                return false;
            }
            let yl = p.1 + (q.1 - p.1) * (x - p.0) / (q.0 - p.0);
            let lo = shares.iter().map(|s| s * off).fold(f32::INFINITY, f32::min);
            let hi = shares.iter().map(|s| s * off).fold(f32::NEG_INFINITY, f32::max);
            y >= yl + lo && y <= yl + hi
        }
        "rect" => {
            // inside where its background shows, else on its edges and middle
            let (l, r) = span(x0, x1);
            let ym = (y0 + y1) / 2.0;
            if back {
                return inside(l, y0, r, y1);
            }
            near((l, y0), (r, y0)) || near((l, y1), (r, y1)) || near((l, y0), (l, y1)) || near((r, y0), (r, y1)) || (mid_on(d) && near((l, ym), (r, ym)))
        }
        "rotrect" | "circle" | "ellipse" | "triangle" | "curve" | "double_curve" => {
            let (pts, closed) = shape_outline(|p| m.xy(p), d);
            (closed && back && in_polygon(x, y, &pts)) || chain(&pts)
        }
        "range" | "vprange" => inside(x0, y0, x1, y1),
        "long" | "short" => inside(x0, m.y(d.pts[1].p), m.x(d.pts[3].t), m.y(d.pts[2].p)),
        "fib" => {
            if d.trend.on(true) && near((x0, y0), (x1, y1)) {
                return true;
            }
            let (l, r) = span(x0, x1);
            x >= l - HX && x <= r + HX && shown_levels(d).iter().any(|lv| (y - m.y(fib_price(d, lv.v))).abs() <= HX)
        }
        "gann_box" => {
            if back && inside(x0, y0, x1, y1) {
                return true;
            }
            let (prices, times) = (d.price_levels.on(true), d.time_levels.on(true));
            (prices && (near((x0, y0), (x1, y0)) || near((x0, y1), (x1, y1))))
                || (times && (near((x0, y0), (x0, y1)) || near((x1, y0), (x1, y1))))
                || (d.diagonals.on(true) && (near((x0, y0), (x1, y1)) || near((x0, y1), (x1, y0))))
                || shown_levels(d).iter().any(|lv| {
                    let f = level_share(d, lv.v);
                    let (gx, gy) = (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
                    (times && near((gx, y0), (gx, y1))) || (prices && near((x0, gy), (x1, gy)))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_bars() -> Mapper {
        let bars = vec![
            Bar { t: 0, o: 100.0, h: 110.0, l: 90.0, c: 105.0, ..Default::default() },
            Bar { t: 60_000, o: 105.0, h: 120.0, l: 100.0, c: 115.0, ..Default::default() },
        ];
        Mapper {
            v: View { spacing: 20.0, offset: 0.0 },
            w: 200.0,
            h: 400.0,
            bars: Arc::new(bars),
            iv: 60_000,
            sc: Prices { manual: false, lo: 80.0, hi: 130.0 },
            ax: Axis { h: 400.0, top: 0.0, bottom: 1.0, log: false },
        }
    }

    #[test]
    fn times_past_the_bars_and_within_a_bar() {
        const H: i64 = 3_600_000;
        let bars: Vec<Bar> = (0..10).map(|i| Bar { t: i * H, ..Default::default() }).collect();
        let last = bars[9].t;
        let m = Mapper { bars: Arc::new(bars), iv: H, ..two_bars() };
        for f in [0.0, 3.0, 9.0, 12.0, -4.0] {
            assert!((m.idx(m.time_at(f)) - f).abs() < 1e-9, "idx(time_at({f}))");
        }
        assert_eq!(m.time_at(12.0), last + 3 * H);
        let days: Vec<Bar> = (0..5).map(|i| Bar { t: i * 24 * H, ..Default::default() }).collect();
        let sixth = days[2].t + 6 * H;
        let m = Mapper { bars: Arc::new(days), iv: 24 * H, ..two_bars() };
        assert!((m.idx(sixth) - 2.25).abs() < 1e-9);
    }

    #[test]
    fn the_weak_magnet_takes_a_near_price_the_strong_one_any() {
        let m = two_bars();
        let mg = |strength, ma: bool| Magnet { strength, more: ma.then(|| Box::new(|_: usize| vec![86.5]) as Box<dyn Fn(usize) -> Vec<f64>>) };
        let x = m.v.x(1, m.w, 2) + 3.0;
        let y = m.y(118.5);
        assert_eq!(m.snap(x, y, &mg(MagnetStrength::Weak, false)), Point { t: 60_000, p: 120.0 });
        let loose = m.snap(x, y, &Magnet::default());
        assert!(loose.t == 60_000 && (loose.p - 118.5).abs() < 1e-4);
        let far = m.y(85.0);
        assert!((m.snap(x, far, &mg(MagnetStrength::Weak, false)).p - 85.0).abs() < 1e-4);
        assert_eq!(m.snap(x, far, &mg(MagnetStrength::Strong, false)).p, 100.0);
        assert_eq!(m.snap(x, far, &mg(MagnetStrength::Weak, true)).p, 86.5);
        assert_eq!(m.snap(x, m.y(95.0), &mg(MagnetStrength::Strong, true)).p, 100.0);
    }
}
