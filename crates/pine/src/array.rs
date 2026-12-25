//! Go's array.go: a machine's arrays by id. A variable holding an array holds
//! its id; ids are never used again, so an id kept from a bar whose arrays are
//! gone finds nothing. An array lives while a var reaches it (see sweep).
//!

use std::collections::{HashMap, HashSet};

use rb_lang::{t, tf};

use crate::builtins::{given, need};
use crate::compile::{
    CResult, COLL_MAP, COLL_MATRIX, Compiler, Cx, JUMP_BREAK, Ref, Registry, ScopeId, StmtFn, VKind, Variable, bool_f,
    is_na_x, konst_x, num_x, run_block, text_x,
};
use crate::lex::{Text, err_at};
use crate::obj::OBJ_POINT;
use crate::numformat::num_text;
use crate::parse::{CallX, ForInS};
use crate::run::{Machine, RunError, throw};

/// Pine's limit on an array's size.
pub(crate) const MAX_ARRAY: usize = 100_000;

pub(crate) struct ArrayPrior {
    id: i64,
    /// None for the whole array
    index: Option<(usize, f64)>,
    /// the array as it was (a bulk change), else None: it is as long again
    /// after `len` or grows from it
    backup: Option<Vec<f64>>,
    len: usize,
    refs: bool,
}

#[derive(Default)]
pub(crate) struct Arrays {
    pub by_id: HashMap<i64, Vec<f64>>,
    /// those of chart.points or objects of the script's own types, which live
    /// while they do
    pub refs: HashSet<i64>,
    pub next: i64,
    pub recording: bool,
    pub cutoff: i64,
    before: Vec<ArrayPrior>,
    /// The texts they hold, each held as its place here: one text, one number,
    /// so that comparing the numbers compares the texts.
    texts: Vec<Text>,
    text_ids: HashMap<Text, f64>,
}

impl Arrays {
    /// Restores the arrays as the last checkpoint(false) found them, or starts
    /// recording changes.
    pub(crate) fn checkpoint(&mut self, restore: bool) {
        if restore {
            for id in self.cutoff + 1..=self.next {
                self.by_id.remove(&id);
                self.refs.remove(&id);
            }
            let Arrays { before, by_id, refs, .. } = self;
            for p in before.drain(..).rev() {
                let a = by_id.entry(p.id).or_default();
                match p.backup {
                    Some(old) => *a = old,
                    // Appends and pops since: cut back to the length it had.
                    None => a.resize(p.len, f64::NAN),
                }
                if let Some((i, v)) = p.index {
                    a[i] = v;
                }
                if p.refs {
                    refs.insert(p.id);
                }
            }
            self.next = self.cutoff;
        }
        self.before.clear();
        self.cutoff = self.next;
        self.recording = !restore;
    }

    /// Notes array id before a change: of its element at index, or, bulk, of
    /// the whole of it; neither for appends.
    pub(crate) fn changing(&mut self, id: i64, index: Option<usize>, bulk: bool) {
        if !self.recording || id > self.cutoff {
            return;
        }
        let a = self.by_id.get(&id).map(Vec::as_slice).unwrap_or_default();
        let p = ArrayPrior {
            id,
            index: index.and_then(|i| a.get(i).map(|&v| (i, v))),
            backup: bulk.then(|| a.to_vec()),
            len: a.len(),
            refs: self.refs.contains(&id),
        };
        self.before.push(p);
    }
}

impl Machine {
    /// The number a container holds s as.
    pub(crate) fn intern(&mut self, s: &str) -> f64 {
        if let Some(&id) = self.arrs.text_ids.get(s) {
            return id;
        }
        let id = self.arrs.texts.len() as f64;
        let s: Text = s.into();
        self.arrs.text_ids.insert(s.clone(), id);
        self.arrs.texts.push(s);
        id
    }

    /// The text a container holds as id; na, "".
    pub(crate) fn text(&self, id: f64) -> Text {
        if id.is_nan() || id < 0.0 {
            return Text::default();
        }
        self.arrs.texts.get(id as usize).cloned().unwrap_or_default()
    }

    /// An element of a container of elem as text, as str.tostring writes a
    /// number.
    pub(crate) fn elem_text(&self, elem: &str, v: f64) -> Text {
        if elem == "string" { self.text(v) } else { num_text(v).into() }
    }

    /// A new array of v; refs when it holds points or objects.
    pub(crate) fn new_array(&mut self, v: Vec<f64>, refs: bool) -> f64 {
        if v.len() > MAX_ARRAY {
            self.run_err(tf!("数组最多 %d 个元素", MAX_ARRAY));
        }
        self.arrs.next += 1;
        self.arrs.by_id.insert(self.arrs.next, v);
        if refs {
            self.arrs.refs.insert(self.arrs.next);
        }
        self.arrs.next as f64
    }

    pub(crate) fn array(&self, id: f64) -> &[f64] {
        match self.arrs.by_id.get(&(id as i64)) {
            Some(v) if !id.is_nan() => v,
            _ => self.run_err(t("数组是 na")),
        }
    }

    /// i of an array of n elements, from the end when negative from v6 on;
    /// before v6 a negative i is out of range. upto is one past the last index
    /// allowed.
    pub(crate) fn index(&self, i: f64, n: usize, upto: usize) -> usize {
        let mut k = i as i64;
        if k < 0 && self.s.version >= 6 {
            k += n as i64;
        }
        if i.is_nan() || k < 0 || k >= upto as i64 {
            // More elements fit any index but na, and a negative one before v6
            // unless the array is empty, as for pop or last.
            let short = !i.is_nan() && (i >= 0.0 || self.s.version >= 6 || n == 0);
            let mut e = RunError::new(self.i, tf!("数组下标 %v 超出范围（数组有 %d 个元素）", i, n));
            e.array_index_out_of_bounds = short;
            throw(e);
        }
        k as usize
    }
}

/// v as a container of elem holds it: a text by its number.
pub(crate) fn elem_in(elem: &str, v: Cx, func: &str) -> CResult {
    if !given(&v) || is_na_x(&v) {
        return Ok(v);
    }
    if elem == "string" {
        if v.k != VKind::Str {
            return Err(err_at(&v.tok, tf!("%s 这里要文字", func)));
        }
        let s = v.text();
        return Ok(num_x(move |m| {
            let s = s(m);
            m.intern(&s)
        }));
    }
    if v.k != VKind::Float {
        return Err(err_at(&v.tok, tf!("%s 这里要数值", func)));
    }
    Ok(v)
}

/// An element of a container r, f its number, as a value.
pub(crate) fn elem_out(r: &Ref, f: impl Fn(&mut Machine) -> f64 + Send + Sync + 'static) -> Cx {
    if &*r.elem == "string" {
        return text_x(move |m| {
            let v = f(m);
            m.text(v)
        });
    }
    let mut out = num_x(f);
    out.r = r.elem_ref();
    out
}

fn numbers(a: &[f64]) -> Vec<f64> {
    a.iter().copied().filter(|v| !v.is_nan()).collect()
}

fn sorted(a: &[f64]) -> Vec<f64> {
    let mut s = numbers(a);
    s.sort_by(f64::total_cmp);
    s
}

/// TradingView's percentile p of a by linear interpolation, as PyneCore
/// measured it: the 1-based rank n·p/100 + 0.5 of a sorted with its na last,
/// held to the ends. A rank between two values is na where a holds any na; an
/// empty a or na p is na.
pub(crate) fn percentile_linear(a: &[f64], p: f64) -> f64 {
    let n = a.len();
    if n == 0 || p.is_nan() {
        return f64::NAN;
    }
    let s = sorted(a);
    let mut pos = n as f64 * p / 100.0 + 0.5;
    let r = pos.round();
    if (pos - r).abs() < 1e-9 {
        pos = r;
    }
    if pos <= 1.0 {
        return s.first().copied().unwrap_or(f64::NAN);
    }
    if pos >= n as f64 {
        return if s.len() < n { f64::NAN } else { s[n - 1] };
    }
    let lo = pos as usize;
    let frac = pos - lo as f64;
    if frac == 0.0 && lo <= s.len() {
        s[lo - 1]
    } else if frac == 0.0 || s.len() < n {
        f64::NAN
    } else {
        s[lo - 1] * (1.0 - frac) + s[lo] * frac
    }
}

fn variance(a: &[f64], biased: f64) -> f64 {
    let s = numbers(a);
    let n = s.len() as f64;
    if n == 0.0 || biased == 0.0 && n < 2.0 {
        return f64::NAN;
    }
    let mean = s.iter().fold(0.0, |t, v| t + v) / n;
    let sq = s.iter().fold(0.0, |t, v| t + (v - mean) * (v - mean));
    if biased == 0.0 { sq / (n - 1.0) } else { sq / n }
}

pub(crate) fn eq_na(a: f64, b: f64) -> bool {
    a == b || a.is_nan() && b.is_nan()
}

pub(crate) fn nz_or(v: f64, d: f64) -> f64 {
    if v.is_nan() { d } else { v }
}

/// Orders two numbers as a sort by Pine has them: na last either way.
pub(crate) fn cmp_na_last(x: f64, y: f64, desc: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    if x.is_nan() || y.is_nan() {
        x.is_nan().cmp(&y.is_nan())
    } else if desc {
        y.partial_cmp(&x).unwrap_or(Equal)
    } else {
        x.partial_cmp(&y).unwrap_or(Equal)
    }
}

/// Where value is in a, sorted ascending, or would be; na sorts first, as Go's
/// slices.BinarySearch has it.
fn search(a: &[f64], value: f64) -> (usize, bool) {
    let i = a.partition_point(|&x| x.is_nan() && !value.is_nan() || x < value);
    (i, i < a.len() && eq_na(a[i], value))
}

/// The min, max, avg, median and the like of numbers, for arrays and matrices.
pub(crate) fn stat(name: &str, a: &[f64], nth: f64) -> f64 {
    match name {
        "min" | "max" => {
            let s = sorted(a);
            let k = nz_or(nth, 0.0) as i64;
            if k < 0 || k >= s.len() as i64 {
                return f64::NAN;
            }
            let k = k as usize;
            if name == "min" { s[k] } else { s[s.len() - 1 - k] }
        }
        "range" => {
            let s = sorted(a);
            match (s.first(), s.last()) {
                (Some(lo), Some(hi)) => hi - lo,
                _ => f64::NAN,
            }
        }
        "sum" => numbers(a).iter().fold(0.0, |t, v| t + v),
        "avg" => {
            let s = numbers(a);
            if s.is_empty() { f64::NAN } else { s.iter().fold(0.0, |t, v| t + v) / s.len() as f64 }
        }
        "median" => {
            let s = sorted(a);
            let n = s.len();
            if n == 0 {
                f64::NAN
            } else if n % 2 == 1 {
                s[n / 2]
            } else {
                (s[n / 2 - 1] + s[n / 2]) / 2.0
            }
        }
        _ => unreachable!("stat {name}"),
    }
}

/// A function on an array: what it is given after the array, how many of those
/// a call must give, and what its value is.
struct ArrOp {
    name: &'static str,
    params: &'static [&'static str],
    required: usize,
    gives: Gives,
}

#[derive(Clone, Copy, PartialEq)]
enum Gives {
    /// a number
    Num,
    /// nothing
    Void,
    /// an array's id, of what the array holds
    New,
    /// one of its elements
    Elem,
}

const fn op(name: &'static str, params: &'static [&'static str], gives: Gives) -> ArrOp {
    ArrOp { name, params, required: 0, gives }
}

const ARR_OPS: &[ArrOp] = &[
    op("size", &[], Gives::Num),
    op("get", &["index"], Gives::Elem),
    op("set", &["index", "value"], Gives::Void),
    op("push", &["value"], Gives::Void),
    op("unshift", &["value"], Gives::Void),
    op("insert", &["index", "value"], Gives::Void),
    op("pop", &[], Gives::Elem),
    op("shift", &[], Gives::Elem),
    op("remove", &["index"], Gives::Elem),
    op("clear", &[], Gives::Void),
    op("first", &[], Gives::Elem),
    op("last", &[], Gives::Elem),
    op("indexof", &["value"], Gives::Num),
    op("lastindexof", &["value"], Gives::Num),
    // On an array sorted ascending: where value is, or -1;
    // binary_search_leftmost the element left of where it would be,
    // binary_search_rightmost right of it.
    op("binary_search", &["val"], Gives::Num),
    op("binary_search_leftmost", &["val"], Gives::Num),
    op("binary_search_rightmost", &["val"], Gives::Num),
    op("includes", &["value"], Gives::Num),
    op("min", &["nth"], Gives::Num),
    op("max", &["nth"], Gives::Num),
    op("range", &[], Gives::Num),
    op("sum", &[], Gives::Num),
    op("avg", &[], Gives::Num),
    op("median", &[], Gives::Num),
    ArrOp { name: "percentile_linear_interpolation", params: &["percentage"], required: 1, gives: Gives::Num },
    op("variance", &["biased"], Gives::Num),
    op("stdev", &["biased"], Gives::Num),
    op("reverse", &[], Gives::Void),
    op("sort", &["order"], Gives::Void),
    op("fill", &["value", "index_from", "index_to"], Gives::Void),
    op("copy", &[], Gives::New),
    // slice is a copy of the part: changing it leaves the array as it was,
    // where Pine's is the part itself.
    op("slice", &["index_from", "index_to"], Gives::New),
    op("concat", &["id2"], Gives::New),
    // the separator is text; its value is made apart
    op("join", &["separator"], Gives::Num),
];

impl Machine {
    /// The array id to change, which `array` has found.
    pub(crate) fn array_mut(&mut self, id: f64) -> &mut Vec<f64> {
        self.arrs.by_id.entry(id as i64).or_default()
    }

    /// Stops the run when the array id has grown past the limit.
    pub(crate) fn check_size(&self, n: usize) {
        if n > MAX_ARRAY {
            self.run_err(tf!("数组最多 %d 个元素", MAX_ARRAY));
        }
    }

    /// What the array function name does to the array id, with its other
    /// arguments v.
    fn arr_run(&mut self, name: &str, id: f64, v: [f64; 3]) -> f64 {
        let n = self.array(id).len();
        match name {
            "size" => n as f64,
            "get" => {
                let k = self.index(v[0], n, n);
                self.array(id)[k]
            }
            "set" => {
                let k = self.index(v[0], n, n);
                self.array_mut(id)[k] = v[1];
                f64::NAN
            }
            "push" => {
                self.check_size(n + 1);
                self.array_mut(id).push(v[0]);
                f64::NAN
            }
            "unshift" => {
                self.check_size(n + 1);
                self.array_mut(id).insert(0, v[0]);
                f64::NAN
            }
            "insert" => {
                let k = self.index(v[0], n, n + 1);
                self.check_size(n + 1);
                self.array_mut(id).insert(k, v[1]);
                f64::NAN
            }
            "pop" => {
                self.index(n as f64 - 1.0, n, n);
                self.array_mut(id).pop().unwrap_or(f64::NAN)
            }
            "shift" => {
                self.index(0.0, n, n);
                self.array_mut(id).remove(0)
            }
            "remove" => {
                let k = self.index(v[0], n, n);
                self.array_mut(id).remove(k)
            }
            "clear" => {
                self.array_mut(id).clear();
                f64::NAN
            }
            "first" => {
                let k = self.index(0.0, n, n);
                self.array(id)[k]
            }
            "last" => {
                let k = self.index(n as f64 - 1.0, n, n);
                self.array(id)[k]
            }
            "indexof" => self.array(id).iter().position(|&x| eq_na(x, v[0])).map_or(-1.0, |k| k as f64),
            "lastindexof" => self.array(id).iter().rposition(|&x| eq_na(x, v[0])).map_or(-1.0, |k| k as f64),
            "binary_search" => {
                let (i, found) = search(self.array(id), v[0]);
                if found { i as f64 } else { -1.0 }
            }
            "binary_search_leftmost" => {
                let (i, found) = search(self.array(id), v[0]);
                if found { i as f64 } else { i as f64 - 1.0 }
            }
            "binary_search_rightmost" => {
                let a = self.array(id);
                let j = a.partition_point(|&x| x <= v[0]); // the first greater than value
                if j > 0 && a[j - 1] == v[0] { (j - 1) as f64 } else { j as f64 }
            }
            "includes" => bool_f(self.array(id).iter().any(|&x| eq_na(x, v[0]))),
            "min" | "max" | "range" | "sum" | "avg" | "median" => stat(name, self.array(id), v[0]),
            "percentile_linear_interpolation" => {
                let p = v[0];
                if p < 0.0 || p > 100.0 {
                    self.run_err(tf!(
                        "%s 的 percentage 要在 0 到 100 之间，这里是 %v",
                        "array.percentile_linear_interpolation",
                        p
                    ));
                }
                percentile_linear(self.array(id), p)
            }
            "variance" => variance(self.array(id), nz_or(v[0], 1.0)),
            "stdev" => variance(self.array(id), nz_or(v[0], 1.0)).sqrt(),
            "reverse" => {
                self.array_mut(id).reverse();
                f64::NAN
            }
            "sort" => {
                let desc = v[0] < 0.0;
                self.array_mut(id).sort_by(|&x, &y| cmp_na_last(x, y, desc));
                f64::NAN
            }
            "fill" => {
                let (mut from, mut to) = (0, n);
                if !v[1].is_nan() {
                    from = self.index(v[1], n, n + 1);
                }
                if !v[2].is_nan() {
                    to = self.index(v[2], n, n + 1);
                }
                if from < to {
                    self.array_mut(id)[from..to].fill(v[0]);
                }
                f64::NAN
            }
            "copy" => {
                let a = self.array(id).to_vec();
                let refs = self.arrs.refs.contains(&(id as i64));
                self.new_array(a, refs)
            }
            "slice" => {
                let (from, to) = (self.index(v[0], n, n + 1), self.index(v[1], n, n + 1));
                if to < from {
                    self.run_err(tf!("数组下标 %v 超出范围（数组有 %d 个元素）", v[1], n));
                }
                let a = self.array(id)[from..to].to_vec();
                let refs = self.arrs.refs.contains(&(id as i64));
                self.new_array(a, refs)
            }
            "concat" => {
                let other = self.array(v[0]).to_vec();
                self.check_size(n + other.len());
                self.array_mut(id).extend(other);
                id
            }
            _ => unreachable!("array.{name}"),
        }
    }
}

/// The element types an array.new_… can hold, and what one holds unset: every
/// one but string is kept as numbers, drawings as na.
fn array_elem(elem: &str) -> Option<f64> {
    match elem {
        "bool" => Some(0.0),
        "float" | "int" | "color" | "line" | "label" | "box" | "linefill" | "table" | "polyline" | OBJ_POINT => {
            Some(f64::NAN)
        }
        _ => None,
    }
}

impl Compiler {
    /// array.name(…), or recv.name(…) for an array recv.
    pub(crate) fn array_call(&mut self, name: &str, recv: Option<Cx>, x: &CallX, sc: ScopeId) -> CResult {
        self.s.arrays = true;
        let func = format!("array.{name}");
        let unknown = || err_at(&x.t, tf!("OpenBar 不认识函数 %s", func));
        let new = name.strip_prefix("new_");
        if new.is_some() || name == "from" {
            if recv.is_some() {
                return Err(unknown());
            }
            let from = name == "from";
            let mut elem: Text = new.unwrap_or(name).into();
            let mut params: &[&str] = &["size", "initial_value"];
            let mut def = array_elem(&elem);
            if self.types.contains_key(&*elem) || &*elem == "string" {
                def = Some(f64::NAN);
            }
            if from {
                (params, def) = (&["value…"], Some(f64::NAN));
            }
            let Some(def) = def else { return Err(unknown()) };
            let a = self.args(x, params, sc)?;
            if from && let Some(first) = a.first() {
                elem = if first.k == VKind::Str { "string".into() } else { first.r.obj.clone() };
            }
            let a = self.array_args(x, &elem, params, a)?;
            let refs = &*elem == OBJ_POINT || self.types.contains_key(&*elem);
            let mut out = if from {
                let fs: Vec<_> = a.iter().map(Cx::num).collect();
                num_x(move |m| {
                    let v = fs.iter().map(|f| f(m)).collect();
                    m.new_array(v, refs)
                })
            } else {
                let size = given(&a[0]).then(|| a[0].num());
                let init = given(&a[1]).then(|| a[1].num());
                num_x(move |m| {
                    let n = size.as_ref().map_or(0.0, |f| f(m));
                    let init = init.as_ref().map_or(def, |f| f(m));
                    if n.is_nan() || n < 0.0 || n > MAX_ARRAY as f64 {
                        m.run_err(tf!("数组的大小 %v 不对", n));
                    }
                    m.new_array(vec![init; n as usize], refs)
                })
            };
            out.r = Ref::array(elem);
            return Ok(out);
        }
        let Some(op) = ARR_OPS.iter().find(|o| o.name == name) else { return Err(unknown()) };
        let mut params: Vec<&str> = op.params.to_vec();
        if recv.is_none() {
            params.insert(0, "id");
        }
        let mut a = self.args(x, &params, sc)?;
        if let Some(recv) = recv {
            a.insert(0, recv);
        }
        need(x, &a[1..], op.params, &op.params[..op.required])?;
        if !given(&a[0]) || (!a[0].r.arr || !a[0].r.coll.is_empty()) && !is_na_x(&a[0]) {
            return Err(err_at(&x.t, tf!("%s 的第一个参数要是数组", func)));
        }
        let rest = a.split_off(1);
        let id = a.remove(0);
        let rest = self.array_args(x, &id.r.elem, op.params, rest)?;
        for (i, p) in op.params.iter().enumerate() {
            if (*p == "id2") != rest[i].r.arr && given(&rest[i]) && !is_na_x(&rest[i]) {
                return Err(err_at(&rest[i].tok, tf!("%s 的参数 %s 不对", func, *p)));
            }
        }
        let h = id.num();
        if name == "join" {
            let elem = id.r.elem.clone();
            let sep = given(&rest[0]).then(|| rest[0].text());
            return Ok(text_x(move |m| {
                let at = h(m);
                let parts: Vec<Text> = m.array(at).iter().map(|&v| m.elem_text(&elem, v)).collect();
                let s = sep.as_ref().map(|s| s(m)).unwrap_or_default();
                let parts: Vec<&str> = parts.iter().map(|p| &**p).collect();
                parts.join(&*s).into()
            }));
        }
        let name = op.name;
        let by_text = name == "sort" && &*id.r.elem == "string"; // by the texts, not their numbers
        let args: Vec<_> = rest.iter().map(|e| given(e).then(|| e.num())).collect();
        let run = move |m: &mut Machine| {
            let mut v = [f64::NAN; 3];
            for (i, f) in args.iter().enumerate() {
                if let Some(f) = f {
                    v[i] = f(m);
                }
            }
            let id = h(m);
            let n = m.array(id).len();
            if m.arrs.recording {
                let key = id as i64;
                match name {
                    "push" | "concat" => m.arrs.changing(key, None, false),
                    "pop" => m.arrs.changing(key, n.checked_sub(1), false),
                    "set" => {
                        let k = m.index(v[0], n, n);
                        m.arrs.changing(key, Some(k), false);
                    }
                    "clear" | "shift" | "remove" | "sort" | "fill" | "reverse" | "insert" | "unshift" => {
                        m.arrs.changing(key, None, true)
                    }
                    _ => {}
                }
            }
            if by_text {
                let desc = v[0] < 0.0;
                let mut a: Vec<(Text, f64)> = m.array(id).iter().map(|&x| (m.text(x), x)).collect();
                a.sort_by(|x, y| if desc { y.0.cmp(&x.0) } else { x.0.cmp(&y.0) });
                *m.array_mut(id) = a.into_iter().map(|p| p.1).collect();
                return f64::NAN;
            }
            m.arr_run(name, id, v)
        };
        Ok(match op.gives {
            Gives::Void => {
                let mut out = num_x(run);
                out.k = VKind::Void;
                out
            }
            Gives::Elem => elem_out(&id.r, run),
            Gives::New => {
                let mut out = num_x(run);
                out.r = id.r.clone();
                out
            }
            Gives::Num => num_x(run),
        })
    }

    /// A call's arguments to params as an array of elem takes them: an element
    /// as the array holds it, separator text, the rest numbers.
    fn array_args(&mut self, x: &CallX, elem: &str, params: &[&str], mut a: Vec<Cx>) -> CResult<Vec<Cx>> {
        for (i, v) in a.iter_mut().enumerate() {
            let p = params[i.min(params.len() - 1)];
            match p {
                "value" | "val" | "initial_value" | "value…" => *v = elem_in(elem, std::mem::take(v), &x.func)?,
                "separator" => {
                    if given(v) && v.k != VKind::Str {
                        return Err(err_at(&v.tok, tf!("%s 的参数 %s 要是文字", &*x.func, p)));
                    }
                }
                _ => {
                    if given(v) && v.k != VKind::Float {
                        return Err(err_at(&v.tok, tf!("%s 的参数要是数值", &*x.func)));
                    }
                }
            }
        }
        Ok(a)
    }

    /// for x in a and for [i, x] in a.
    pub(crate) fn for_in(&mut self, st: &ForInS, sc: ScopeId) -> CResult<StmtFn> {
        let arr = self.expr(&st.arr, sc)?;
        let is_map = arr.r.coll == COLL_MAP;
        if !arr.r.arr || arr.r.coll == COLL_MATRIX {
            return Err(err_at(st.arr.at(), t("for … in 后面要是数组或 map")));
        }
        if is_map && st.idx.is_empty() {
            return Err(err_at(&st.t, t("map 要写成 for [key, value] in m")));
        }
        let inner = self.new_scope(sc);
        let mut set_idx = None;
        if !st.idx.is_empty() {
            let key = if is_map { arr.r.key.clone() } else { Text::default() };
            set_idx = Some(self.bind_loop(inner, st, st.idx.clone(), &key, Ref::default()));
        }
        let set_val = self.bind_loop(inner, st, st.v.clone(), &arr.r.elem, arr.r.elem_ref());
        self.local += 1;
        self.loops += 1;
        let body = self.block(&st.body, inner);
        self.local -= 1;
        self.loops -= 1;
        let body = body?;
        let step = if is_map { 2 } else { 1 }; // its keys and values in turn
        let id = arr.num();
        Ok(std::sync::Arc::new(move |m: &mut Machine| {
            let id = id(m);
            for n in 0.. {
                let a = m.array(id);
                let at = n * step;
                if at >= a.len() {
                    return;
                }
                let (first, val) = (a[at], a[at + step - 1]);
                m.check_loop(n);
                if let Some(set) = &set_idx {
                    set(m, if is_map { first } else { n as f64 });
                }
                set_val(m, val);
                run_block(m, &body);
                if m.jump == JUMP_BREAK {
                    m.jump = 0;
                    return;
                }
                m.jump = 0;
            }
        }))
    }

    /// Declares name in sc, a loop variable of type elem, and gives what sets it.
    fn bind_loop(
        &mut self,
        sc: ScopeId,
        st: &ForInS,
        name: Text,
        elem: &str,
        r: Ref,
    ) -> Box<dyn Fn(&mut Machine, f64) + Send + Sync> {
        if elem == "string" {
            let slot = self.new_str();
            self.declare(sc, name, Variable::new(VKind::Str, slot, st.t.clone()));
            return Box::new(move |m, v| m.strs[slot] = m.text(v));
        }
        let slot = self.new_local(false);
        let mut var = Variable::new(VKind::Float, slot, st.t.clone());
        var.r = r;
        self.declare(sc, name, var);
        Box::new(move |m, v| m.regs[slot] = v)
    }
}

pub(crate) fn register(r: &mut Registry) {
    r.var("order.ascending", |_| konst_x(1.0));
    r.var("order.descending", |_| konst_x(-1.0));
}

#[cfg(test)]
#[path = "array_tests.rs"]
pub(crate) mod array_tests;
