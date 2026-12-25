//! The objects a script draws (labels, lines, boxes, line fills, polylines and
//! tables, table.rs) and the chart points that place them. A variable holding
//! one holds its id, na once deleted. The ids of all of them come from one
//! count, so an id tells what it is.
//!
//! A script keeps max_labels_count labels, max_lines_count lines and
//! max_boxes_count boxes, 50 unless it says (500 at most), the oldest going as
//! more come. Points, like arrays and objects of the script's own types
//! (udt.rs), live while a var reaches them (see sweep). Like arrays, all are
//! put back as the newest bar began when it runs again.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use rb_lang::{t, tf};

use crate::builtins::given;
use crate::compile::{
    CResult, Compiler, Cx, NumFn, Ref, Registry, ScopeId, StrFn, VKind, ignored_arg, is_na_x, konst_x, missing, na_x,
    num_x, str_x, text_x, truth, void_x,
};
use crate::decl::{DEFAULT_PLOT_COLOR, color};
use crate::lex::{Text, Token, err_at};
use crate::parse::CallX;
use crate::run::*;
use crate::table::*;
use crate::udt::Inst;

// The kinds of objects, as Pine names their types.
pub(crate) const OBJ_LABEL: &str = "label";
pub(crate) const OBJ_LINE: &str = "line";
pub(crate) const OBJ_BOX: &str = "box";
pub(crate) const OBJ_LINE_FILL: &str = "linefill";
pub(crate) const OBJ_POLYLINE: &str = "polyline";
pub(crate) const OBJ_TABLE: &str = "table";
pub(crate) const OBJ_POINT: &str = "chart.point";

pub(crate) const DRAWING_KINDS: [&str; 6] = [OBJ_LABEL, OBJ_LINE, OBJ_BOX, OBJ_LINE_FILL, OBJ_POLYLINE, OBJ_TABLE];

pub(crate) const DEFAULT_OBJECTS: usize = 50;
pub(crate) const MAX_OBJECTS: usize = 500;
pub(crate) const MAX_POLYLINES: usize = 100;

// Label styles past the shapes, which a label takes too.
pub const LABEL_NONE: i64 = SHAPE_CHAR + 1;
pub const LABEL_CENTER: i64 = SHAPE_CHAR + 2;
pub const LABEL_LEFT: i64 = SHAPE_CHAR + 3;
pub const LABEL_RIGHT: i64 = SHAPE_CHAR + 4;

// Line styles past solid, dashed and dotted: solid with an arrow at the first
// point, the second, or both.
pub const LINE_ARROW_LEFT: i64 = 10;
pub const LINE_ARROW_RIGHT: i64 = 11;
pub const LINE_ARROW_BOTH: i64 = 12;

// How a line or a box runs on past its points.
pub const EXTEND_NONE: i64 = 0;
pub const EXTEND_LEFT: i64 = 1;
pub const EXTEND_RIGHT: i64 = 2;
pub const EXTEND_BOTH: i64 = 3;

// Where a box's text goes in it.
pub const ALIGN_LEFT: i64 = 0;
pub const ALIGN_CENTER: i64 = 1;
pub const ALIGN_RIGHT: i64 = 2;
pub const ALIGN_TOP: i64 = 3;
pub const ALIGN_BOTTOM: i64 = 4;

pub(crate) const XLOC_INDEX: f64 = 0.0;
pub(crate) const XLOC_TIME: f64 = 1.0;

/// The bar of an x that is na.
pub const NO_BAR: i64 = i32::MIN as i64;

/// A label as it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Label {
    /// the bar
    pub x: i64,
    /// the price, when yloc is absolute
    pub y: f64,
    /// LOC_ABSOLUTE, LOC_ABOVE_BAR or LOC_BELOW_BAR
    pub yloc: i64,
    pub text: Text,
    /// a shape kind, or LABEL_NONE…
    pub style: i64,
    /// packed, NaN for none
    pub color: f64,
    pub text_color: f64,
    /// as plotshape's: 0 auto … 5 huge, past that points
    pub size: i64,
    /// force_overlay: over the candles, its script in a pane of its own
    pub overlay: bool,
    /// placed by time: its getters give times
    pub(crate) time: bool,
}

/// A line as it stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Segment {
    /// the bars
    pub x1: i64,
    pub x2: i64,
    pub y1: f64,
    pub y2: f64,
    pub extend: i64,
    pub color: f64,
    pub style: i64,
    pub width: f64,
    pub overlay: bool,
    pub(crate) time: bool,
}

impl Segment {
    pub fn has_endpoints(&self) -> bool {
        self.x1 != NO_BAR && self.x2 != NO_BAR && self.y1.is_finite() && self.y2.is_finite()
    }
}

/// A color and the current geometry of its two lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineFill {
    pub first: Segment,
    pub second: Segment,
    pub color: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct LineFillRef {
    pub first: i64,
    pub second: i64,
    pub color: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolylinePoint {
    pub bar: i64,
    pub price: f64,
}

/// A path through chart points resolved to bars.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Polyline {
    pub points: Vec<PolylinePoint>,
    pub curved: bool,
    pub closed: bool,
    pub line_color: f64,
    pub fill_color: f64,
    pub line_style: i64,
    pub line_width: f64,
    pub overlay: bool,
}

#[derive(Clone)]
pub(crate) struct PolylineRef {
    pub style: Polyline,
    /// copied at creation and immutable
    pub points: Vec<Point>,
    pub xloc: f64,
}

/// A box as it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Box {
    /// the bars
    pub left: i64,
    pub right: i64,
    pub top: f64,
    pub bottom: f64,
    /// packed colors, NaN for none
    pub border: f64,
    pub bg: f64,
    pub border_width: f64,
    pub border_style: i64,
    pub extend: i64,
    pub text: Text,
    pub text_color: f64,
    pub text_size: i64,
    pub h_align: i64,
    pub v_align: i64,
    pub overlay: bool,
    pub(crate) time: bool,
}

/// A chart.point: a bar, by its index or its time, and a price.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Point {
    pub index: f64,
    pub time: f64,
    pub price: f64,
}

/// The objects of a kind by id, and the ids by age.
pub(crate) struct Kept<T> {
    pub by_id: HashMap<i64, T>,
    pub order: Vec<i64>,
    recording: bool,
    /// what an id held at the checkpoint, None for nothing
    before: HashMap<i64, Option<T>>,
    old_order: Vec<i64>,
    order_changed: bool,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept {
            by_id: HashMap::new(),
            order: Vec::new(),
            recording: false,
            before: HashMap::new(),
            old_order: Vec::new(),
            order_changed: false,
        }
    }
}

impl<T: Clone> Kept<T> {
    pub(crate) fn checkpoint(&mut self, restore: bool) {
        if restore {
            for (id, prior) in self.before.drain() {
                match prior {
                    Some(v) => {
                        self.by_id.insert(id, v);
                    }
                    None => {
                        self.by_id.remove(&id);
                    }
                }
            }
            if self.order_changed {
                self.order.clone_from(&self.old_order);
            }
        }
        self.before.clear();
        self.order_changed = false;
        self.recording = !restore;
    }

    /// Notes what id holds before it changes.
    pub(crate) fn changing(&mut self, id: i64) {
        if self.recording && !self.before.contains_key(&id) {
            self.before.insert(id, self.by_id.get(&id).cloned());
        }
    }

    pub(crate) fn changing_order(&mut self) {
        if self.recording && !self.order_changed {
            self.old_order.clone_from(&self.order);
            self.order_changed = true;
        }
    }

    /// Keeps v as id, the oldest going past keep; keep 0 keeps no order, for
    /// points, which go as nothing holds them.
    pub(crate) fn add(&mut self, id: i64, v: T, keep: usize) {
        self.changing(id);
        self.by_id.insert(id, v);
        if keep == 0 {
            return;
        }
        self.changing_order();
        self.order.push(id);
        if self.order.len() > keep {
            let over = self.order.len() - keep;
            for k in 0..over {
                let old = self.order[k];
                self.changing(old);
                self.by_id.remove(&old);
            }
            self.order.drain(..over);
        }
    }

    /// The object id holds; None for na or one deleted.
    pub(crate) fn get(&self, id: f64) -> Option<&T> {
        if id.is_nan() {
            return None;
        }
        self.by_id.get(&(id as i64))
    }

    /// The object id holds, to change.
    pub(crate) fn editable(&mut self, id: f64) -> Option<&mut T> {
        if id.is_nan() || !self.by_id.contains_key(&(id as i64)) {
            return None;
        }
        self.changing(id as i64);
        self.by_id.get_mut(&(id as i64))
    }

    pub(crate) fn del(&mut self, id: f64) {
        if self.get(id).is_some() {
            let i = id as i64;
            self.changing(i);
            self.changing_order();
            self.by_id.remove(&i);
            self.order.retain(|&o| o != i);
        }
    }

    /// The objects kept, the oldest first.
    pub(crate) fn list(&self) -> Vec<T> {
        self.order.iter().filter_map(|id| self.by_id.get(id).cloned()).collect()
    }
}

#[derive(Default)]
pub(crate) struct Objects {
    pub next: i64,
    pub labels: Kept<Label>,
    pub lines: Kept<Segment>,
    pub boxes: Kept<Box>,
    pub fills: Kept<LineFillRef>,
    pub polylines: Kept<PolylineRef>,
    pub tables: Kept<Table>,
    pub points: Kept<Point>,
    pub udts: Kept<Inst>,
}

impl Objects {
    pub(crate) fn checkpoint(&mut self, restore: bool) {
        self.labels.checkpoint(restore);
        self.lines.checkpoint(restore);
        self.boxes.checkpoint(restore);
        self.fills.checkpoint(restore);
        self.polylines.checkpoint(restore);
        self.points.checkpoint(restore);
        self.tables.checkpoint(restore);
        self.udts.checkpoint(restore);
    }
}

/// Marks, by id, the arrays and the objects a sweep has reached.
#[derive(Default)]
pub(crate) struct Reach {
    pub epoch: u64,
    pub arrs: HashMap<i64, u64>,
    pub objs: HashMap<i64, u64>,
    pub next_sweep: usize,
}

impl Machine {
    pub(crate) fn new_id(&mut self) -> i64 {
        self.obj.next += 1;
        self.obj.next
    }

    /// The labels, lines and boxes the script left that have a place on the
    /// chart, the oldest first: one made with na, as box.new(na, na, na, na)
    /// to be placed later, shows once it is.
    pub fn labels(&self) -> Vec<Label> {
        let mut out = self.obj.labels.list();
        out.retain(|l| !(l.x == NO_BAR || l.yloc == LOC_ABSOLUTE && l.y.is_nan()));
        out
    }

    pub fn lines(&self) -> Vec<Segment> {
        let mut out = self.obj.lines.list();
        out.retain(Segment::has_endpoints);
        out
    }

    pub fn boxes(&self) -> Vec<Box> {
        let mut out = self.obj.boxes.list();
        out.retain(|b| !(b.left == NO_BAR || b.right == NO_BAR || b.top.is_nan() || b.bottom.is_nan()));
        out
    }

    /// The line fill id holds, while both its lines live.
    fn fill_ref(&self, id: i64) -> Option<LineFillRef> {
        self.obj.live_fill(id)
    }

    pub fn line_fills(&self) -> Vec<LineFill> {
        let o = &self.obj;
        o.fills
            .order
            .iter()
            .filter_map(|&id| self.fill_ref(id))
            .map(|f| LineFill {
                first: o.lines.by_id[&f.first],
                second: o.lines.by_id[&f.second],
                color: f.color,
            })
            .collect()
    }

    pub fn polylines(&mut self) -> Vec<Polyline> {
        let mut out = Vec::new();
        for id in self.obj.polylines.order.clone() {
            let Some(r) = self.obj.polylines.by_id.get(&id).cloned() else { continue };
            let mut pl = r.style;
            for p in r.points {
                let bar = self.point_bar(p, r.xloc);
                if bar != NO_BAR && p.price.is_finite() {
                    pl.points.push(PolylinePoint { bar, price: p.price });
                }
            }
            if pl.points.len() >= 2 {
                out.push(pl);
            }
        }
        out
    }

    /// The kind of the object id holds, "" for none.
    pub(crate) fn kind_of(&self, id: f64) -> &'static str {
        if id.is_nan() {
            return "";
        }
        let i = id as i64;
        let o = &self.obj;
        if o.labels.by_id.contains_key(&i) {
            OBJ_LABEL
        } else if o.lines.by_id.contains_key(&i) {
            OBJ_LINE
        } else if o.boxes.by_id.contains_key(&i) {
            OBJ_BOX
        } else if o.fills.by_id.contains_key(&i) {
            if o.live_fill(i).is_some() { OBJ_LINE_FILL } else { "" }
        } else if o.polylines.by_id.contains_key(&i) {
            OBJ_POLYLINE
        } else if o.tables.by_id.contains_key(&i) {
            OBJ_TABLE
        } else if o.points.by_id.contains_key(&i) {
            OBJ_POINT
        } else {
            ""
        }
    }

    /// Drops arrays, points and instances that no var reaches, directly or
    /// through an array or a field. Historical bars collect after enough
    /// allocations; the last bar always collects, recording deletions for
    /// rollback.
    pub(crate) fn sweep(&mut self) {
        let allocated = self.arrs.by_id.len() + self.obj.points.by_id.len() + self.obj.udts.by_id.len();
        if allocated == 0 || (self.i + 1 < self.n && allocated < self.marks.next_sweep) {
            return;
        }
        self.marks.epoch += 1;
        let s = self.s.clone();
        let mut arrs: Vec<f64> = s.arr_slots.iter().map(|&k| self.regs[k]).collect();
        let mut objs: Vec<f64> = s.obj_slots.iter().map(|&k| self.regs[k]).collect();
        let epoch = self.marks.epoch;
        loop {
            if let Some(v) = arrs.pop() {
                let id = v as i64;
                if v.is_nan() || self.marks.arrs.get(&id) == Some(&epoch) {
                    continue;
                }
                if let Some(a) = self.arrs.by_id.get(&id) {
                    self.marks.arrs.insert(id, epoch);
                    if self.arrs.refs.contains(&id) {
                        objs.extend_from_slice(a);
                    }
                }
            } else if let Some(v) = objs.pop() {
                let id = v as i64;
                if v.is_nan() || self.marks.objs.get(&id) == Some(&epoch) {
                    continue;
                }
                let inst = self.obj.udts.by_id.get(&id);
                if inst.is_none() && !self.obj.points.by_id.contains_key(&id) {
                    continue;
                }
                self.marks.objs.insert(id, epoch);
                for f in inst.iter().flat_map(|o| o.t.fields.iter().map(move |f| (f, o))) {
                    let (f, o) = f;
                    if f.str {
                        continue;
                    }
                    if f.r.arr {
                        arrs.push(o.nums[f.at]);
                    } else if !f.r.obj.is_empty() {
                        objs.push(o.nums[f.at]);
                    }
                }
            } else {
                break;
            }
        }
        let marks = &mut self.marks;
        let dead: Vec<i64> =
            self.arrs.by_id.keys().copied().filter(|id| marks.arrs.get(id) != Some(&epoch)).collect();
        for id in dead {
            // The whole of it: a rollback has nothing else to bring it back from.
            self.arrs.changing(id, None, true);
            marks.arrs.remove(&id);
            self.arrs.by_id.remove(&id);
            self.arrs.refs.remove(&id);
        }
        let dead: Vec<i64> =
            self.obj.points.by_id.keys().copied().filter(|id| marks.objs.get(id) != Some(&epoch)).collect();
        for id in dead {
            self.obj.points.changing(id);
            marks.objs.remove(&id);
            self.obj.points.by_id.remove(&id);
        }
        let dead: Vec<i64> =
            self.obj.udts.by_id.keys().copied().filter(|id| marks.objs.get(id) != Some(&epoch)).collect();
        for id in dead {
            self.obj.udts.changing(id);
            marks.objs.remove(&id);
            self.obj.udts.by_id.remove(&id);
        }
        let live = self.arrs.by_id.len() + self.obj.points.by_id.len() + self.obj.udts.by_id.len();
        self.marks.next_sweep = live + (live / 2).max(64);
    }

    /// The bar opening at t, or the one it falls in; past the newest, counted
    /// on in the chart's interval.
    fn bar_of_time(&mut self, t: f64) -> i64 {
        let n = self.bars.len();
        if n == 0 || t.is_nan() {
            return NO_BAR;
        }
        let last = self.bars[n - 1].t;
        if t as i64 > last && self.env.interval_ms > 0 {
            self.projects();
            return n as i64 - 1 + (t as i64 - last) / self.env.interval_ms;
        }
        let i = self.bars.partition_point(|b| b.t <= t as i64);
        (i as i64 - 1).max(0)
    }

    /// Notes that a time past the newest bar was used.
    fn projects(&mut self) {
        if self.i + 1 < self.n && self.err.is_none() {
            self.note_projected_time();
        }
    }

    /// When bar i opens; past the newest, counted on.
    fn time_of_bar(&mut self, i: i64) -> f64 {
        let n = self.bars.len() as i64;
        if i == NO_BAR || n == 0 {
            return f64::NAN;
        }
        if i < 0 {
            return (self.bars[0].t + i * self.env.interval_ms) as f64;
        }
        if i < n {
            return self.bars[i as usize].t as f64;
        }
        self.projects();
        (self.bars[n as usize - 1].t + (i - n + 1) * self.env.interval_ms) as f64
    }

    /// The bar x names, as a bar index or a time; NO_BAR for na.
    fn bar_at(&mut self, x: f64, xloc: f64) -> i64 {
        if xloc == XLOC_TIME {
            self.bar_of_time(x)
        } else if x.is_nan() {
            NO_BAR
        } else {
            x.round() as i64
        }
    }

    /// What a getter gives of bar i: its index, or its time.
    fn x_of(&mut self, i: i64, by_time: bool) -> f64 {
        if by_time { self.time_of_bar(i) } else { i as f64 }
    }

    /// The bar and the price the point id holds, by xloc; None for na, or a
    /// point with no bar.
    fn point_at(&mut self, id: f64, xloc: f64) -> Option<(i64, f64)> {
        let p = *self.obj.points.get(id)?;
        let bar = self.point_bar(p, xloc);
        (bar != NO_BAR).then_some((bar, p.price))
    }

    fn point_bar(&mut self, p: Point, xloc: f64) -> i64 {
        if xloc == XLOC_TIME && !p.time.is_nan() || p.index.is_nan() {
            return self.bar_of_time(p.time);
        }
        p.index.round() as i64
    }

    fn add_point(&mut self, p: Point) -> f64 {
        let id = self.new_id();
        self.obj.points.add(id, p, 0);
        id as f64
    }
}

impl Objects {
    fn live_fill(&self, id: i64) -> Option<LineFillRef> {
        let f = *self.fills.by_id.get(&id)?;
        (self.lines.by_id.contains_key(&f.first) && self.lines.by_id.contains_key(&f.second)).then_some(f)
    }
}

/// An argument as written: its name, "" by place, and its value.
pub(crate) struct Argv {
    pub name: Text,
    pub v: Cx,
}

impl Compiler {
    /// Compiles a call's arguments, to be lined up with the parameters once it
    /// is known which of a function's forms they are.
    pub(crate) fn raw_args(&mut self, x: &CallX, sc: ScopeId) -> CResult<Vec<Argv>> {
        let mut out = Vec::with_capacity(x.args.len());
        let mut named = false;
        for a in &x.args {
            if !a.name.is_empty() {
                named = true;
            } else if named {
                return Err(err_at(&a.t, t("带名字的参数后面不能再跟不带名字的")));
            }
            let mut v = self.expr(&a.x, sc)?;
            v.tok = a.x.at().clone();
            out.push(Argv { name: a.name.clone(), v });
        }
        Ok(out)
    }

    /// kind.name with the arguments raw, or the method name of recv: of the
    /// kind given, or, "" for one OpenBar did not follow, of whichever kind the
    /// object turns out to be.
    pub(crate) fn obj_call(&mut self, kind: &str, name: &str, recv: Option<Cx>, raw: Vec<Argv>, tk: &Token) -> CResult {
        let methods = obj_methods();
        let kinds: Vec<&str> = if kind.is_empty() {
            DRAWING_KINDS.into_iter().filter(|k| methods[k].contains_key(name)).collect()
        } else {
            DRAWING_KINDS.into_iter().filter(|&k| k == kind).collect()
        };
        if kinds.is_empty() {
            return Ok(na_x());
        }
        let mut built = Vec::with_capacity(kinds.len());
        for &k in &kinds {
            let func = format!("{k}.{name}");
            let Some(meth) = methods.get(k).and_then(|m| m.get(name)) else {
                if !obj_ignored(&func) {
                    self.warn(tk, tf!("OpenBar 还不支持 %s，会被跳过", func));
                }
                return Ok(na_x());
            };
            self.s.objects = true;
            if !kind.is_empty() {
                match k {
                    OBJ_LINE => self.s.has_lines = true,
                    OBJ_BOX => self.s.has_boxes = true,
                    OBJ_LABEL => self.s.has_labels = true,
                    OBJ_POLYLINE => self.s.has_polylines = true,
                    OBJ_LINE_FILL => self.s.has_line_fills = true,
                    OBJ_TABLE => self.s.has_tables = true,
                    _ => {}
                }
            }
            let mut params: &[&str] = &meth.params;
            let mut pts = false;
            if let Some(by_point) = &meth.by_point {
                let second = by_point.len() > 1 && !meth.params.contains(&by_point[1]);
                for (i, a) in raw.iter().enumerate() {
                    if &*a.name == by_point[0]
                        || second && &*a.name == by_point[1]
                        || a.name.is_empty() && i < 2 && &*a.v.r.obj == OBJ_POINT
                        // line.new(na, na, xloc.bar_time)
                        || a.name.is_empty() && a.v.k == VKind::Str && text_in_points_only(meth, i)
                    {
                        (params, pts) = (by_point, true);
                        break;
                    }
                }
            }
            if recv.is_some() {
                params = &params[1..];
            }
            let mut a = bind_args(self, &func, &raw, params)?;
            let mut params = params.to_vec();
            if let Some(recv) = &recv {
                a.insert(0, recv.clone());
                params.insert(0, "id");
            }
            let o = ObjArgs { params, a };
            if !o.fits() {
                self.warn(tk, tf!("OpenBar 画不了这个 %s（参数的写法还不支持），会被跳过", func));
                return Ok(na_x());
            }
            built.push((meth.build)(self, &o, pts));
        }
        // Of an object whose kind shows only as it runs: each kind's, by it.
        let Some(recv) = recv.filter(|_| built.len() > 1 && built.iter().all(|b| b.k == built[0].k)) else {
            return Ok(built.swap_remove(0));
        };
        let (k, r) = (built[0].k, built[0].r.clone());
        let id = recv.num();
        let pick = move |m: &mut Machine| {
            let h = id(m);
            let at = m.kind_of(h);
            kinds.iter().position(|&k| k == at)
        };
        if k == VKind::Str {
            let fs: Vec<StrFn> = built.iter().map(Cx::text).collect();
            return Ok(text_x(move |m| pick(m).map(|i| fs[i](m)).unwrap_or_default()));
        }
        let fs: Vec<NumFn> = built.iter().map(Cx::num).collect();
        let mut out = num_x(move |m| pick(m).map_or(f64::NAN, |i| fs[i](m)));
        out.k = k;
        if k != VKind::Void {
            out.r = Ref::obj(r.obj);
        }
        Ok(out)
    }

    /// chart.point.name.
    pub(crate) fn point_call(&mut self, name: &str, raw: Vec<Argv>, tk: &Token) -> CResult {
        let func = format!("chart.point.{name}");
        let params: &[&str] = match name {
            "new" => &["time", "index", "price"],
            "now" => &["price"],
            "from_index" => &["index", "price"],
            "from_time" => &["time", "price"],
            "copy" => &["id"],
            _ => {
                self.warn(tk, tf!("OpenBar 还不支持 %s，会被跳过", func));
                return Ok(na_x());
            }
        };
        let a = bind_args(self, &func, &raw, params)?;
        let o = ObjArgs { params: params.to_vec(), a };
        if !o.fits() {
            return Err(err_at(tk, tf!("chart.point.%s 的参数要是数值", name)));
        }
        (self.s.objects, self.s.points) = (true, true);
        let time = o.num("time", f64::NAN);
        let index = o.num("index", f64::NAN);
        let price = o.num("price", f64::NAN);
        Ok(match name {
            "now" => obj_x(OBJ_POINT, move |m| {
                let p = Point { index: m.i as f64, time: m.bars[m.i].t as f64, price: price(m) };
                m.add_point(p)
            }),
            "copy" => {
                let id = o.num("id", f64::NAN);
                obj_x(OBJ_POINT, move |m| {
                    let h = id(m);
                    let Some(p) = m.obj.points.get(h).copied() else { return f64::NAN };
                    m.add_point(p)
                })
            }
            _ => obj_x(OBJ_POINT, move |m| {
                let p = Point { index: index(m), time: time(m), price: price(m) };
                m.add_point(p)
            }),
        })
    }
}

/// Lines raw up with params, by place, then by name.
pub(crate) fn bind_args(c: &Compiler, func: &str, raw: &[Argv], params: &[&str]) -> CResult<Vec<Cx>> {
    let mut out: Vec<Cx> = params.iter().map(|_| missing()).collect();
    let mut transp = missing();
    for (i, a) in raw.iter().enumerate() {
        let mut at = i;
        if !a.name.is_empty() {
            let found = params.iter().position(|p| *p == &*a.name);
            if found.is_none() && &*a.name == "transp" {
                transp = a.v.clone();
                continue;
            }
            let Some(j) = found else {
                if ignored_arg(&a.name) {
                    continue;
                }
                return Err(err_at(&a.v.tok, tf!("%s 没有叫 %s 的参数", func, &*a.name)));
            };
            at = j;
        }
        if at >= params.len() {
            return Err(err_at(&a.v.tok, tf!("%s 最多 %d 个参数", func, params.len())));
        }
        out[at] = a.v.clone();
    }
    crate::decl::fold_transp(c, params, &mut out, &transp);
    Ok(out)
}

/// A call's arguments lined up with its parameters.
pub(crate) struct ObjArgs {
    pub params: Vec<&'static str>,
    pub a: Vec<Cx>,
}

type FlagFn = std::boxed::Box<dyn Fn(&mut Machine) -> bool + Send + Sync>;

impl ObjArgs {
    pub(crate) fn get(&self, p: &str) -> Cx {
        self.params.iter().position(|q| *q == p).map_or_else(missing, |i| self.a[i].clone())
    }

    /// The number parameter p, def when not given.
    pub(crate) fn num(&self, p: &str, def: f64) -> NumFn {
        let mut v = self.get(p);
        if ENUM_PARAMS.contains(&p) {
            v = enum_num(&v);
            if given(&v) && !v.konst {
                let f = v.num();
                // na, or text of none: the default
                return Arc::new(move |m| {
                    let n = f(m);
                    if n.is_nan() { def } else { n }
                });
            }
        }
        match v.f {
            Some(f) if v.k != VKind::Missing => f,
            _ => Arc::new(move |_| def),
        }
    }

    pub(crate) fn text(&self, p: &str) -> StrFn {
        let v = self.get(p);
        if v.k == VKind::Str {
            return v.text();
        }
        Arc::new(|_| Text::default())
    }

    /// Reads force_overlay, which also marks c's script as drawing over the
    /// candles.
    fn overlay(&self, c: &mut Compiler) -> FlagFn {
        if !given(&self.get("force_overlay")) {
            return std::boxed::Box::new(|_| false);
        }
        c.s.force_overlay = true;
        let f = self.num("force_overlay", 0.0);
        std::boxed::Box::new(move |m| truth(f(m)))
    }

    /// Whether the arguments are of the kinds the parameters take.
    fn fits(&self) -> bool {
        self.params.iter().zip(&self.a).all(|(&p, v)| {
            // those that take any, as OpenBar has no use for them
            let any = matches!(p, "text_font_family" | "text_formatting" | "force_overlay" | "text_wrap");
            if !given(v) || any || is_na_x(v) || ENUM_PARAMS.contains(&p) && v.k == VKind::Str {
                return true;
            }
            if p == "points" && (!v.r.arr || &*v.r.elem != OBJ_POINT) {
                return false;
            }
            text_param(p) == (v.k == VKind::Str) && matches!(v.k, VKind::Str | VKind::Float)
        })
    }
}

/// Those that take text; the rest take numbers.
fn text_param(p: &str) -> bool {
    matches!(p, "text" | "tooltip")
}

/// Whether the argument in place i is text in meth's form with points but a
/// number in the other: text there picks the form with points, its points na.
fn text_in_points_only(meth: &ObjMethod, i: usize) -> bool {
    let Some((by_xy, by_pt)) = meth.params.get(i).zip(meth.by_point.as_ref().and_then(|p| p.get(i))) else {
        return false;
    };
    let textual = |p: &str| text_param(p) || ENUM_PARAMS.contains(&p);
    !textual(by_xy) && textual(by_pt)
}

/// The functions that change nothing OpenBar draws.
fn obj_ignored(func: &str) -> bool {
    matches!(
        func,
        "label.set_tooltip"
            | "label.set_textalign"
            | "label.set_text_font_family"
            | "label.set_text_formatting"
            | "line.set_tooltip"
            | "box.set_tooltip"
            | "box.set_text_wrap"
            | "box.set_text_font_family"
            | "box.set_text_formatting"
            | "table.cell_set_tooltip"
            | "table.cell_set_text_font_family"
            | "table.cell_set_text_formatting"
    )
}

/// A value holding an object of kind.
pub(crate) fn obj_x(kind: &str, f: impl Fn(&mut Machine) -> f64 + Send + Sync + 'static) -> Cx {
    let mut out = num_x(f);
    out.r = Ref::obj(kind);
    out
}

pub(crate) type BuildFn = std::boxed::Box<dyn Fn(&mut Compiler, &ObjArgs, bool) -> Cx + Send + Sync>;

/// A function of a kind: its parameters, those of its form with points when it
/// has one, and what it compiles to.
pub(crate) struct ObjMethod {
    pub params: Vec<&'static str>,
    pub by_point: Option<Vec<&'static str>>,
    pub build: BuildFn,
}

pub(crate) type ObjMethods = HashMap<&'static str, HashMap<&'static str, ObjMethod>>;

/// objMethods: by kind, then by name. Every drawing kind has its entry.
pub(crate) fn obj_methods() -> &'static ObjMethods {
    static METHODS: LazyLock<ObjMethods> = LazyLock::new(|| {
        let mut methods: ObjMethods = DRAWING_KINDS.iter().map(|&k| (k, HashMap::new())).collect();
        register_methods(&mut methods);
        crate::table::register_methods(&mut methods);
        methods
    });
    &METHODS
}

/// Where new and the setters of a point take the bar and the price from: the
/// point argument, or the bar x and the price y.
enum At {
    Point(NumFn),
    Xy(NumFn, NumFn),
}

fn at(o: &ObjArgs, pts: bool, p: &str, x: &str, y: &str) -> At {
    if pts { At::Point(o.num(p, f64::NAN)) } else { At::Xy(o.num(x, f64::NAN), o.num(y, f64::NAN)) }
}

impl At {
    fn get(&self, m: &mut Machine, xloc: f64) -> (i64, f64) {
        match self {
            At::Point(p) => {
                let id = p(m);
                m.point_at(id, xloc).unwrap_or((NO_BAR, f64::NAN))
            }
            At::Xy(x, y) => {
                let x = x(m);
                (m.bar_at(x, xloc), y(m))
            }
        }
    }
}

fn xloc_of(by_time: bool) -> f64 {
    if by_time { XLOC_TIME } else { XLOC_INDEX }
}

/// The store of a kind.
type KeptFn<T> = fn(&mut Objects) -> &mut Kept<T>;
type SetFn<T> = fn(&mut Machine, &mut T, &[f64], &Text);
type GetFn<T> = fn(&mut Machine, &T) -> f64;

fn method(
    methods: &mut ObjMethods,
    kind: &'static str,
    name: &'static str,
    params: &[&'static str],
    build: impl Fn(&mut Compiler, &ObjArgs, bool) -> Cx + Send + Sync + 'static,
) {
    let m = ObjMethod { params: params.to_vec(), by_point: None, build: std::boxed::Box::new(build) };
    methods.entry(kind).or_default().insert(name, m);
}

/// The functions that set an object's field to an argument: by name, the
/// parameters past the id and what they set.
fn setters<T: Clone + 'static>(
    methods: &mut ObjMethods,
    kind: &'static str,
    kept: KeptFn<T>,
    table: &[(&'static str, &[&'static str], SetFn<T>)],
) {
    for &(name, params, set) in table {
        let mut all = vec!["id"];
        all.extend(params);
        let own = params.to_vec();
        method(methods, kind, name, &all, move |_, o, _| {
            let id = o.num("id", f64::NAN);
            let fs: Vec<NumFn> = own.iter().map(|p| o.num(p, f64::NAN)).collect();
            let text = o.text("text");
            void_x(move |m| {
                let v: Vec<f64> = fs.iter().map(|f| f(m)).collect();
                let s = text(m);
                let h = id(m);
                let Some(mut ob) = kept(&mut m.obj).editable(h).map(|ob| ob.clone()) else { return };
                set(m, &mut ob, &v, &s);
                kept(&mut m.obj).by_id.insert(h as i64, ob);
            })
        });
    }
}

/// Gives kind copy, delete and getters.
fn common<T: Clone + 'static>(
    methods: &mut ObjMethods,
    kind: &'static str,
    kept: KeptFn<T>,
    keep: fn(&Machine) -> usize,
    getters: &[(&'static str, GetFn<T>)],
) {
    method(methods, kind, "copy", &["id"], move |_, o, _| {
        let id = o.num("id", f64::NAN);
        obj_x(kind, move |m| {
            let h = id(m);
            let Some(v) = kept(&mut m.obj).get(h).cloned() else { return f64::NAN };
            let n = m.new_id();
            let keep = keep(m);
            kept(&mut m.obj).add(n, v, keep);
            n as f64
        })
    });
    method(methods, kind, "delete", &["id"], move |_, o, _| {
        let id = o.num("id", f64::NAN);
        void_x(move |m| {
            let h = id(m);
            kept(&mut m.obj).del(h);
        })
    });
    for &(name, get) in getters {
        method(methods, kind, name, &["id"], move |_, o, _| {
            let id = o.num("id", f64::NAN);
            num_x(move |m| {
                let h = id(m);
                let Some(v) = kept(&mut m.obj).get(h).cloned() else { return f64::NAN };
                get(m, &v)
            })
        });
    }
}

/// A setter of an object's end from a chart.point.
fn point_setter<T: Clone + 'static>(
    methods: &mut ObjMethods,
    kind: &'static str,
    name: &'static str,
    kept: KeptFn<T>,
    set: fn(&mut T, i64, f64),
) {
    method(methods, kind, name, &["id", "point"], move |_, o, _| {
        let id = o.num("id", f64::NAN);
        let pt = at(o, true, "point", "", "");
        void_x(move |m| {
            let (bar, price) = pt.get(m, XLOC_INDEX);
            if bar != NO_BAR {
                let h = id(m);
                if let Some(ob) = kept(&mut m.obj).editable(h) {
                    set(ob, bar, price);
                }
            }
        })
    });
}

fn labels_of(o: &mut Objects) -> &mut Kept<Label> {
    &mut o.labels
}

fn lines_of(o: &mut Objects) -> &mut Kept<Segment> {
    &mut o.lines
}

fn boxes_of(o: &mut Objects) -> &mut Kept<Box> {
    &mut o.boxes
}

fn fills_of(o: &mut Objects) -> &mut Kept<LineFillRef> {
    &mut o.fills
}

fn with_points(
    methods: &mut ObjMethods,
    kind: &'static str,
    params: Vec<&'static str>,
    by_point: Vec<&'static str>,
    build: impl Fn(&mut Compiler, &ObjArgs, bool) -> Cx + Send + Sync + 'static,
) {
    let m = ObjMethod { params, by_point: Some(by_point), build: std::boxed::Box::new(build) };
    methods.entry(kind).or_default().insert("new", m);
}

/// Labels, lines, line fills, boxes and polylines.
fn register_methods(methods: &mut ObjMethods) {
    register_labels(methods);
    register_lines(methods);
    register_fills(methods);
    register_boxes(methods);
    register_polylines(methods);
}

fn register_labels(methods: &mut ObjMethods) {
    let rest = [
        "text", "xloc", "yloc", "color", "style", "textcolor", "size", "textalign", "tooltip", "text_font_family",
        "force_overlay", "text_formatting",
    ];
    let params = [&["x", "y"][..], &rest[..]].concat();
    let by_point = [&["point"][..], &rest[..]].concat();
    with_points(methods, OBJ_LABEL, params, by_point, |c, o, pts| {
        let text_def = if c.version < 6 { color("black") } else { color("white") };
        let pt = at(o, pts, "point", "x", "y");
        let xl = o.num("xloc", XLOC_INDEX);
        let yl = o.num("yloc", LOC_ABSOLUTE as f64);
        let col = o.num("color", f64::from(color("blue")));
        let tcol = o.num("textcolor", f64::from(text_def));
        let st = o.num("style", SHAPE_LABEL_DOWN as f64);
        let sz = o.num("size", 0.0);
        let text = o.text("text");
        let ov = o.overlay(c);
        obj_x(OBJ_LABEL, move |m| {
            let xloc = xl(m);
            let (bar, y) = pt.get(m, xloc);
            let yloc = yl(m) as i64;
            let id = m.new_id();
            let label = Label {
                x: bar,
                y,
                yloc,
                text: text(m),
                style: st(m) as i64,
                color: col(m),
                text_color: tcol(m),
                size: sz(m) as i64,
                overlay: ov(m),
                time: xloc == XLOC_TIME,
            };
            let keep = m.s.max_labels;
            m.obj.labels.add(id, label, keep);
            id as f64
        })
    });
    common(
        methods,
        OBJ_LABEL,
        labels_of,
        |m| m.s.max_labels,
        &[("get_x", |m, l: &Label| m.x_of(l.x, l.time)), ("get_y", |_, l| l.y)],
    );
    method(methods, OBJ_LABEL, "get_text", &["id"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        text_x(move |m| {
            let h = id(m);
            m.obj.labels.get(h).map(|l| l.text.clone()).unwrap_or_default()
        })
    });
    setters::<Label>(
        methods,
        OBJ_LABEL,
        labels_of,
        &[
            ("set_text", &["text"], |_, l, _, s| l.text = s.clone()),
            ("set_x", &["x"], |m, l, v, _| l.x = m.bar_at(v[0], xloc_of(l.time))),
            ("set_y", &["y"], |_, l, v, _| l.y = v[0]),
            ("set_xy", &["x", "y"], |m, l, v, _| (l.x, l.y) = (m.bar_at(v[0], xloc_of(l.time)), v[1])),
            ("set_xloc", &["x", "xloc"], |m, l, v, _| (l.x, l.time) = (m.bar_at(v[0], v[1]), v[1] == XLOC_TIME)),
            ("set_yloc", &["yloc"], |_, l, v, _| l.yloc = v[0] as i64),
            ("set_color", &["color"], |_, l, v, _| l.color = v[0]),
            ("set_textcolor", &["textcolor"], |_, l, v, _| l.text_color = v[0]),
            ("set_style", &["style"], |_, l, v, _| l.style = v[0] as i64),
            ("set_size", &["size"], |_, l, v, _| l.size = v[0] as i64),
        ],
    );
    point_setter(methods, OBJ_LABEL, "set_point", labels_of, |l, bar, price| (l.x, l.y) = (bar, price));
}

fn register_lines(methods: &mut ObjMethods) {
    let rest = ["xloc", "extend", "color", "style", "width", "force_overlay"];
    let params = [&["x1", "y1", "x2", "y2"][..], &rest[..]].concat();
    let by_point = [&["first_point", "second_point"][..], &rest[..]].concat();
    with_points(methods, OBJ_LINE, params, by_point, |c, o, pts| {
        let p1 = at(o, pts, "first_point", "x1", "y1");
        let p2 = at(o, pts, "second_point", "x2", "y2");
        let xl = o.num("xloc", XLOC_INDEX);
        let ext = o.num("extend", EXTEND_NONE as f64);
        let col = o.num("color", f64::from(color("blue")));
        let st = o.num("style", LINE_SOLID as f64);
        let w = o.num("width", 1.0);
        let ov = o.overlay(c);
        obj_x(OBJ_LINE, move |m| {
            let xloc = xl(m);
            let (x1, y1) = p1.get(m, xloc);
            let (x2, y2) = p2.get(m, xloc);
            let id = m.new_id();
            let line = Segment {
                x1,
                y1,
                x2,
                y2,
                extend: ext(m) as i64,
                color: col(m),
                style: st(m) as i64,
                width: w(m),
                overlay: ov(m),
                time: xloc == XLOC_TIME,
            };
            let keep = m.s.max_lines;
            m.obj.lines.add(id, line, keep);
            id as f64
        })
    });
    common(
        methods,
        OBJ_LINE,
        lines_of,
        |m| m.s.max_lines,
        &[
            ("get_x1", |m, l: &Segment| m.x_of(l.x1, l.time)),
            ("get_x2", |m, l| m.x_of(l.x2, l.time)),
            ("get_y1", |_, l| l.y1),
            ("get_y2", |_, l| l.y2),
        ],
    );
    method(methods, OBJ_LINE, "get_price", &["id", "x"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        let x = o.num("x", f64::NAN);
        num_x(move |m| {
            let h = id(m);
            let Some(l) = m.obj.lines.get(h).copied() else { return f64::NAN };
            if l.x1 == l.x2 {
                return f64::NAN;
            }
            l.y1 + (l.y2 - l.y1) * (x(m) - l.x1 as f64) / (l.x2 - l.x1) as f64
        })
    });
    setters::<Segment>(
        methods,
        OBJ_LINE,
        lines_of,
        &[
            ("set_x1", &["x"], |m, l, v, _| l.x1 = m.bar_at(v[0], xloc_of(l.time))),
            ("set_x2", &["x"], |m, l, v, _| l.x2 = m.bar_at(v[0], xloc_of(l.time))),
            ("set_y1", &["y"], |_, l, v, _| l.y1 = v[0]),
            ("set_y2", &["y"], |_, l, v, _| l.y2 = v[0]),
            ("set_xy1", &["x", "y"], |m, l, v, _| (l.x1, l.y1) = (m.bar_at(v[0], xloc_of(l.time)), v[1])),
            ("set_xy2", &["x", "y"], |m, l, v, _| (l.x2, l.y2) = (m.bar_at(v[0], xloc_of(l.time)), v[1])),
            ("set_xloc", &["x1", "x2", "xloc"], |m, l, v, _| {
                (l.x1, l.x2, l.time) = (m.bar_at(v[0], v[2]), m.bar_at(v[1], v[2]), v[2] == XLOC_TIME)
            }),
            ("set_extend", &["extend"], |_, l, v, _| l.extend = v[0] as i64),
            ("set_color", &["color"], |_, l, v, _| l.color = v[0]),
            ("set_style", &["style"], |_, l, v, _| l.style = v[0] as i64),
            ("set_width", &["width"], |_, l, v, _| l.width = v[0]),
        ],
    );
    point_setter(methods, OBJ_LINE, "set_first_point", lines_of, |l, bar, price| (l.x1, l.y1) = (bar, price));
    point_setter(methods, OBJ_LINE, "set_second_point", lines_of, |l, bar, price| (l.x2, l.y2) = (bar, price));
}

fn register_fills(methods: &mut ObjMethods) {
    method(methods, OBJ_LINE_FILL, "new", &["line1", "line2", "color"], |_, o, _| {
        let line1 = o.num("line1", f64::NAN);
        let line2 = o.num("line2", f64::NAN);
        let color = o.num("color", f64::NAN);
        obj_x(OBJ_LINE_FILL, move |m| {
            let (a, b, col) = (line1(m), line2(m), color(m));
            if a == b || m.obj.lines.get(a).is_none() || m.obj.lines.get(b).is_none() {
                return f64::NAN;
            }
            let (first, second) = (a as i64, b as i64);
            m.obj.fills.changing_order();
            // The pair's fill before goes, and those whose lines are gone.
            for id in m.obj.fills.order.clone() {
                let same = |f: LineFillRef| {
                    f.first == first && f.second == second || f.first == second && f.second == first
                };
                if m.obj.live_fill(id).is_none_or(same) {
                    m.obj.fills.changing(id);
                    m.obj.fills.by_id.remove(&id);
                    m.obj.fills.order.retain(|&o| o != id);
                }
            }
            let id = m.new_id();
            let keep = m.obj.fills.order.len() + 1;
            m.obj.fills.add(id, LineFillRef { first, second, color: col }, keep);
            id as f64
        })
    });
    method(methods, OBJ_LINE_FILL, "copy", &["id"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        obj_x(OBJ_LINE_FILL, move |m| {
            let h = id(m);
            let Some(f) = m.fill_ref(h as i64).filter(|_| !h.is_nan()) else { return f64::NAN };
            let n = m.new_id();
            let keep = m.obj.fills.order.len() + 1;
            m.obj.fills.add(n, f, keep);
            n as f64
        })
    });
    method(methods, OBJ_LINE_FILL, "delete", &["id"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        void_x(move |m| {
            let h = id(m);
            m.obj.fills.del(h);
        })
    });
    let ends: [(&str, fn(LineFillRef) -> i64); 2] = [("get_line1", |f| f.first), ("get_line2", |f| f.second)];
    for (name, get) in ends {
        method(methods, OBJ_LINE_FILL, name, &["id"], move |_, o, _| {
            let id = o.num("id", f64::NAN);
            obj_x(OBJ_LINE, move |m| {
                let h = id(m);
                m.fill_ref(h as i64).filter(|_| !h.is_nan()).map_or(f64::NAN, |f| get(f) as f64)
            })
        });
    }
    setters::<LineFillRef>(methods, OBJ_LINE_FILL, fills_of, &[("set_color", &["color"], |_, f, v, _| f.color = v[0])]);
}

fn register_boxes(methods: &mut ObjMethods) {
    let rest = [
        "border_color", "border_width", "border_style", "extend", "xloc", "bgcolor", "text", "text_size", "text_color",
        "text_halign", "text_valign", "text_wrap", "text_font_family", "force_overlay", "text_formatting",
    ];
    let params = [&["left", "top", "right", "bottom"][..], &rest[..]].concat();
    let by_point = [&["top_left", "bottom_right"][..], &rest[..]].concat();
    with_points(methods, OBJ_BOX, params, by_point, |c, o, pts| {
        let lt = at(o, pts, "top_left", "left", "top");
        let rb = at(o, pts, "bottom_right", "right", "bottom");
        let xl = o.num("xloc", XLOC_INDEX);
        let ext = o.num("extend", EXTEND_NONE as f64);
        let border = o.num("border_color", f64::from(color("blue")));
        let bw = o.num("border_width", 1.0);
        let bs = o.num("border_style", LINE_SOLID as f64);
        let bg = o.num("bgcolor", f64::from(color("blue")));
        let text = o.text("text");
        let tc = o.num("text_color", f64::from(color("black")));
        let ts = o.num("text_size", 0.0);
        let ha = o.num("text_halign", ALIGN_CENTER as f64);
        let va = o.num("text_valign", ALIGN_CENTER as f64);
        let ov = o.overlay(c);
        obj_x(OBJ_BOX, move |m| {
            let xloc = xl(m);
            let (left, top) = lt.get(m, xloc);
            let (right, bottom) = rb.get(m, xloc);
            let id = m.new_id();
            let b = Box {
                left,
                top,
                right,
                bottom,
                border: border(m),
                border_width: bw(m),
                border_style: bs(m) as i64,
                extend: ext(m) as i64,
                bg: bg(m),
                text: text(m),
                text_color: tc(m),
                text_size: ts(m) as i64,
                h_align: ha(m) as i64,
                v_align: va(m) as i64,
                overlay: ov(m),
                time: xloc == XLOC_TIME,
            };
            let keep = m.s.max_boxes;
            m.obj.boxes.add(id, b, keep);
            id as f64
        })
    });
    common(
        methods,
        OBJ_BOX,
        boxes_of,
        |m| m.s.max_boxes,
        &[
            ("get_left", |m, b: &Box| m.x_of(b.left, b.time)),
            ("get_right", |m, b| m.x_of(b.right, b.time)),
            ("get_top", |_, b| b.top),
            ("get_bottom", |_, b| b.bottom),
        ],
    );
    setters::<Box>(
        methods,
        OBJ_BOX,
        boxes_of,
        &[
            ("set_left", &["left"], |m, b, v, _| b.left = m.bar_at(v[0], xloc_of(b.time))),
            ("set_right", &["right"], |m, b, v, _| b.right = m.bar_at(v[0], xloc_of(b.time))),
            ("set_top", &["top"], |_, b, v, _| b.top = v[0]),
            ("set_bottom", &["bottom"], |_, b, v, _| b.bottom = v[0]),
            ("set_lefttop", &["left", "top"], |m, b, v, _| {
                (b.left, b.top) = (m.bar_at(v[0], xloc_of(b.time)), v[1])
            }),
            ("set_rightbottom", &["right", "bottom"], |m, b, v, _| {
                (b.right, b.bottom) = (m.bar_at(v[0], xloc_of(b.time)), v[1])
            }),
            ("set_xloc", &["left", "right", "xloc"], |m, b, v, _| {
                (b.left, b.right, b.time) = (m.bar_at(v[0], v[2]), m.bar_at(v[1], v[2]), v[2] == XLOC_TIME)
            }),
            ("set_extend", &["extend"], |_, b, v, _| b.extend = v[0] as i64),
            ("set_border_color", &["color"], |_, b, v, _| b.border = v[0]),
            ("set_border_width", &["width"], |_, b, v, _| b.border_width = v[0]),
            ("set_border_style", &["style"], |_, b, v, _| b.border_style = v[0] as i64),
            ("set_bgcolor", &["color"], |_, b, v, _| b.bg = v[0]),
            ("set_text", &["text"], |_, b, _, s| b.text = s.clone()),
            ("set_text_color", &["text_color"], |_, b, v, _| b.text_color = v[0]),
            ("set_text_size", &["text_size"], |_, b, v, _| b.text_size = v[0] as i64),
            ("set_text_halign", &["text_halign"], |_, b, v, _| b.h_align = v[0] as i64),
            ("set_text_valign", &["text_valign"], |_, b, v, _| b.v_align = v[0] as i64),
        ],
    );
    method(methods, OBJ_BOX, "get_text", &["id"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        text_x(move |m| {
            let h = id(m);
            m.obj.boxes.get(h).map(|b| b.text.clone()).unwrap_or_default()
        })
    });
    point_setter(methods, OBJ_BOX, "set_top_left_point", boxes_of, |b, bar, price| (b.left, b.top) = (bar, price));
    point_setter(methods, OBJ_BOX, "set_bottom_right_point", boxes_of, |b, bar, price| {
        (b.right, b.bottom) = (bar, price)
    });
}

fn register_polylines(methods: &mut ObjMethods) {
    let params = [
        "points", "curved", "closed", "xloc", "line_color", "fill_color", "line_style", "line_width", "force_overlay",
    ];
    method(methods, OBJ_POLYLINE, "new", &params, |c, o, _| {
        let points = o.num("points", f64::NAN);
        let xloc = o.num("xloc", XLOC_INDEX);
        let curved = o.num("curved", 0.0);
        let closed = o.num("closed", 0.0);
        let lc = o.num("line_color", f64::from(DEFAULT_PLOT_COLOR));
        let fc = o.num("fill_color", f64::NAN);
        let style = o.num("line_style", LINE_SOLID as f64);
        let width = o.num("line_width", 1.0);
        let ov = o.overlay(c);
        obj_x(OBJ_POLYLINE, move |m| {
            let a = points(m);
            if a.is_nan() {
                return f64::NAN;
            }
            let pts = m.array(a).iter().filter_map(|&id| m.obj.points.get(id).copied()).collect();
            let pl = Polyline {
                points: Vec::new(),
                curved: truth(curved(m)),
                closed: truth(closed(m)),
                line_color: lc(m),
                fill_color: fc(m),
                line_style: style(m) as i64,
                line_width: width(m),
                overlay: ov(m),
            };
            let id = m.new_id();
            let r = PolylineRef { style: pl, points: pts, xloc: xloc(m) };
            let keep = m.s.max_polylines;
            m.obj.polylines.add(id, r, keep);
            id as f64
        })
    });
    method(methods, OBJ_POLYLINE, "delete", &["id"], |_, o, _| {
        let id = o.num("id", f64::NAN);
        void_x(move |m| {
            let h = id(m);
            m.obj.polylines.del(h);
        })
    });
}

/// The constants that TradingView has as text, as size.small and
/// line.style_dashed: by name, that text, TradingView's own, and the number
/// OpenBar draws by. Text, a script can keep one in a string, a field or an
/// input's options; the parameters of ENUM_PARAMS read it back as its number.
pub(crate) const TEXT_CONSTANTS: &[(&str, &str, i64)] = &[
    ("size.auto", "auto", 0),
    ("size.tiny", "tiny", 1),
    ("size.small", "small", 2),
    ("size.normal", "normal", 3),
    ("size.large", "large", 4),
    ("size.huge", "huge", 5),
    ("shape.triangleup", "shape_triangle_up", SHAPE_TRIANGLE_UP),
    ("shape.triangledown", "shape_triangle_down", SHAPE_TRIANGLE_DOWN),
    ("shape.circle", "shape_circle", SHAPE_CIRCLE),
    ("shape.cross", "shape_cross", SHAPE_CROSS),
    ("shape.xcross", "shape_xcross", SHAPE_X_CROSS),
    ("shape.arrowup", "shape_arrow_up", SHAPE_ARROW_UP),
    ("shape.arrowdown", "shape_arrow_down", SHAPE_ARROW_DOWN),
    ("shape.labelup", "shape_label_up", SHAPE_LABEL_UP),
    ("shape.labeldown", "shape_label_down", SHAPE_LABEL_DOWN),
    ("shape.square", "shape_square", SHAPE_SQUARE),
    ("shape.diamond", "shape_diamond", SHAPE_DIAMOND),
    ("shape.flag", "shape_flag", SHAPE_FLAG),
    ("location.abovebar", "AboveBar", LOC_ABOVE_BAR),
    ("location.belowbar", "BelowBar", LOC_BELOW_BAR),
    ("location.top", "Top", LOC_TOP),
    ("location.bottom", "Bottom", LOC_BOTTOM),
    ("location.absolute", "Absolute", LOC_ABSOLUTE),
    ("label.style_none", "none", LABEL_NONE),
    ("label.style_label_center", "label_center", LABEL_CENTER),
    ("label.style_label_left", "label_left", LABEL_LEFT),
    ("label.style_label_right", "label_right", LABEL_RIGHT),
    ("label.style_label_up", "label_up", SHAPE_LABEL_UP),
    ("label.style_label_down", "label_down", SHAPE_LABEL_DOWN),
    ("label.style_label_upper_left", "label_upper_left", SHAPE_LABEL_UP),
    ("label.style_label_upper_right", "label_upper_right", SHAPE_LABEL_UP),
    ("label.style_label_lower_left", "label_lower_left", SHAPE_LABEL_DOWN),
    ("label.style_label_lower_right", "label_lower_right", SHAPE_LABEL_DOWN),
    ("label.style_xcross", "xcross", SHAPE_X_CROSS),
    ("label.style_cross", "cross", SHAPE_CROSS),
    ("label.style_circle", "circle", SHAPE_CIRCLE),
    ("label.style_triangleup", "triangleup", SHAPE_TRIANGLE_UP),
    ("label.style_triangledown", "triangledown", SHAPE_TRIANGLE_DOWN),
    ("label.style_arrowup", "arrowup", SHAPE_ARROW_UP),
    ("label.style_arrowdown", "arrowdown", SHAPE_ARROW_DOWN),
    ("label.style_square", "square", SHAPE_SQUARE),
    ("label.style_diamond", "diamond", SHAPE_DIAMOND),
    ("label.style_flag", "flag", SHAPE_FLAG),
    ("line.style_solid", "solid", LINE_SOLID),
    ("line.style_dashed", "dashed", LINE_DASHED),
    ("line.style_dotted", "dotted", LINE_DOTTED),
    ("line.style_arrow_left", "arrow_left", LINE_ARROW_LEFT),
    ("line.style_arrow_right", "arrow_right", LINE_ARROW_RIGHT),
    ("line.style_arrow_both", "arrow_both", LINE_ARROW_BOTH),
    ("extend.none", "n", EXTEND_NONE),
    ("extend.left", "l", EXTEND_LEFT),
    ("extend.right", "r", EXTEND_RIGHT),
    ("extend.both", "b", EXTEND_BOTH),
    ("text.align_left", "left", ALIGN_LEFT),
    ("text.align_center", "center", ALIGN_CENTER),
    ("text.align_right", "right", ALIGN_RIGHT),
    ("text.align_top", "top", ALIGN_TOP),
    ("text.align_bottom", "bottom", ALIGN_BOTTOM),
    ("yloc.price", "pr", LOC_ABSOLUTE),
    ("yloc.abovebar", "ab", LOC_ABOVE_BAR),
    ("yloc.belowbar", "bl", LOC_BELOW_BAR),
    ("xloc.bar_index", "bi", 0),
    ("xloc.bar_time", "bt", 1),
    ("position.top_left", "top_left", POS_TOP_LEFT),
    ("position.top_center", "top_center", POS_TOP_CENTER),
    ("position.top_right", "top_right", POS_TOP_RIGHT),
    ("position.middle_left", "middle_left", POS_MIDDLE_LEFT),
    ("position.middle_center", "middle_center", POS_MIDDLE_CENTER),
    ("position.middle_right", "middle_right", POS_MIDDLE_RIGHT),
    ("position.bottom_left", "bottom_left", POS_BOTTOM_LEFT),
    ("position.bottom_center", "bottom_center", POS_BOTTOM_CENTER),
    ("position.bottom_right", "bottom_right", POS_BOTTOM_RIGHT),
];

/// The number of a text constant by its text.
pub(crate) fn enum_code(text: &str) -> Option<f64> {
    static CODES: LazyLock<HashMap<&str, i64>> =
        LazyLock::new(|| TEXT_CONSTANTS.iter().map(|&(_, text, code)| (text, code)).collect());
    CODES.get(text).map(|&c| c as f64)
}

/// The parameters that take one of the text constants.
pub(crate) const ENUM_PARAMS: [&str; 14] = [
    "style", "size", "shape", "location", "extend", "xloc", "yloc", "textalign", "text_size", "text_halign",
    "text_valign", "border_style", "line_style", "position",
];

/// v, a text constant, as its number; other values as they are. Other text is
/// as if not given, its parameter's default, or na when it is only known on a
/// bar.
pub(crate) fn enum_num(v: &Cx) -> Cx {
    if v.k != VKind::Str {
        return v.clone();
    }
    if v.konst {
        return match enum_code(&v.ks) {
            Some(n) => {
                let mut k = konst_x(n);
                k.tok = v.tok.clone();
                k
            }
            None => Cx { k: VKind::Missing, tok: v.tok.clone(), ..Cx::default() },
        };
    }
    let s = v.text();
    let mut out = num_x(move |m| enum_code(&s(m)).unwrap_or(f64::NAN));
    out.tok = v.tok.clone();
    out.simple = v.simple;
    out
}

pub(crate) fn register(r: &mut Registry) {
    for &(name, text, _) in TEXT_CONSTANTS {
        r.var(name, move |_| str_x(text));
    }
    // label.all and the others: an array of the ids, the oldest first.
    let all: [(&str, fn(&Objects) -> Vec<i64>); 6] = [
        (OBJ_LABEL, |o| o.labels.order.clone()),
        (OBJ_LINE, |o| o.lines.order.clone()),
        (OBJ_BOX, |o| o.boxes.order.clone()),
        (OBJ_POLYLINE, |o| o.polylines.order.clone()),
        (OBJ_TABLE, |o| o.tables.order.clone()),
        (OBJ_LINE_FILL, |o| o.fills.order.iter().copied().filter(|&id| o.live_fill(id).is_some()).collect()),
    ];
    for (kind, ids) in all {
        r.var(format!("{kind}.all"), move |c| {
            c.s.arrays = true;
            let mut out = num_x(move |m| {
                let v = ids(&m.obj).into_iter().map(|id| id as f64).collect();
                m.new_array(v, false)
            });
            out.r = Ref::array(kind);
            out
        });
    }
}

#[cfg(test)]
#[path = "obj_tests.rs"]
pub(crate) mod obj_tests;
