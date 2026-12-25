//! The declarations: indicator, the inputs, what a script draws, the built-in
//! variables and constants, and the functions written in Pine.

use std::collections::HashMap;
use std::f64::consts::{E, PI};
use std::sync::{Arc, LazyLock};

use rb_lang::{t, tf};

use crate::builtins::{alpha_of, bar_x, given, need, or, past, true_range};
use crate::compile::{
    Bfn, CResult, Compiler, Cx, NumFn, Registry, ScopeId, VKind, bool_f, konst_x, missing, nothing, num_x,
    registry, str_x, text_x, truth, void_x,
};
use crate::lex::{Text, err_at};
use crate::obj::{DEFAULT_OBJECTS, MAX_OBJECTS, MAX_POLYLINES, ObjArgs, bind_args};
use crate::parse::{CallX, Expr, FuncS, Stmt, TupleX, parse};
use crate::run::*;
use crate::timeformat::{compile_format_time, time_part};

/// Every display of an item.
const DISPLAY_ALL: i64 = 31;
// Where an item shows, of its display.
pub const DISPLAY_PANE: i64 = 4;
pub const DISPLAY_PRICE_SCALE: i64 = 8;
pub const DISPLAY_STATUS_LINE: i64 = 16;

/// color.*, by name.
pub const COLORS: [(&str, u32); 17] = [
    ("aqua", 0x00bcd4ff),
    ("black", 0x363a45ff),
    ("blue", 0x2196f3ff),
    ("fuchsia", 0xe040fbff),
    ("gray", 0x787b86ff),
    ("green", 0x4caf50ff),
    ("lime", 0x00e676ff),
    ("maroon", 0x880e4fff),
    ("navy", 0x311b92ff),
    ("olive", 0x808000ff),
    ("orange", 0xff9800ff),
    ("purple", 0x9c27b0ff),
    ("red", 0xff5252ff),
    ("silver", 0xb2b5beff),
    ("teal", 0x00897bff),
    ("white", 0xffffffff),
    ("yellow", 0xffeb3bff),
];

/// The color color.name is.
pub(crate) fn color(name: &str) -> u32 {
    COLORS.iter().find(|(n, _)| *n == name).map_or(0, |c| c.1)
}

pub(crate) const DEFAULT_PLOT_COLOR: u32 = 0x2962ffff;
const DEFAULT_HLINE_COLOR: u32 = 0x787b86ff;

/// The text of a constant argument, def when not given; false when it is not
/// a constant text.
pub(crate) fn konst_str(a: &Cx, def: &str) -> (String, bool) {
    if !given(a) {
        return (def.into(), true);
    }
    if a.k == VKind::Str && a.konst {
        return (a.ks.to_string(), true);
    }
    (String::new(), false)
}

pub(crate) fn konst_num(a: &Cx, def: f64) -> (f64, bool) {
    if !given(a) {
        return (def, true);
    }
    if a.k == VKind::Float && a.konst {
        return (a.kv, true);
    }
    (0.0, false)
}

type AtStart = Box<dyn Fn(&mut Machine) + Send + Sync>;

/// Reads the display and show_last arguments of the item key ("plot:0"):
/// hidden when display is fixed and leaves out the pane, and at_start, which
/// the item calls on the first bar to put key in m.display with where the
/// inputs show it (display = show ? display.all : display.none), and in
/// m.show_last with the newest bars it is drawn on.
pub(crate) fn draw_args(key: String, disp: &Cx, last: &Cx) -> (bool, AtStart) {
    let (v, fixed) = konst_num(disp, DISPLAY_ALL as f64);
    let mut hidden = false;
    let mut mask_of: Option<NumFn> = None;
    let mut mask = DISPLAY_ALL;
    if fixed {
        hidden = v as i64 & DISPLAY_PANE == 0;
        mask = v as i64;
    } else if disp.k == VKind::Float {
        mask_of = disp.f.clone();
    }
    let bars = (given(last) && last.k == VKind::Float).then(|| last.f.clone()).flatten();
    let at_start = move |m: &mut Machine| {
        let d = mask_of.as_ref().map_or(mask, |f| f(m) as i64);
        set_key(&mut m.display, &key, d, d & DISPLAY_ALL != DISPLAY_ALL);
        let n = bars.as_ref().map_or(f64::NAN, |f| f(m));
        set_key(&mut m.show_last, &key, n as i64, n >= 1.0);
    };
    (hidden, Box::new(at_start))
}

/// Puts key in keys with v, or takes it out when not on.
fn set_key(keys: &mut HashMap<String, i64>, key: &str, v: i64, on: bool) {
    if !on {
        keys.remove(key);
    } else if let Some(at) = keys.get_mut(key) {
        *at = v;
    } else {
        keys.insert(key.into(), v);
    }
}

fn compile_indicator(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    if c.s.declared {
        return Err(err_at(&x.t, t("indicator 只能写一次")));
    }
    let (title, ok) = konst_str(&a[0], "");
    if !ok || title.is_empty() {
        return Err(err_at(&x.t, t("indicator 的第一个参数要是指标名字，如 indicator(\"我的指标\")")));
    }
    let (short, _) = konst_str(&a[1], "");
    let (overlay, ok) = konst_num(&a[2], 0.0);
    if !ok {
        return Err(err_at(&a[2].tok, t("overlay 要写 true 或 false")));
    }
    let s = &mut c.s;
    let (format, ok) = konst_str(&a[3], "inherit");
    if ok {
        s.format = if format == "mintick" { "price".into() } else { format };
    }
    for (i, max) in [&mut s.max_labels, &mut s.max_lines, &mut s.max_boxes].into_iter().enumerate() {
        let (n, ok) = konst_num(&a[5 + i], DEFAULT_OBJECTS as f64);
        if ok && !n.is_nan() {
            *max = (n as i64).clamp(1, MAX_OBJECTS as i64) as usize;
        }
    }
    let (n, ok) = konst_num(&a[8], DEFAULT_OBJECTS as f64);
    if ok && !n.is_nan() {
        s.max_polylines = (n as i64).clamp(1, MAX_POLYLINES as i64) as usize;
    }
    let (p, ok) = konst_num(&a[4], -1.0);
    if ok && p >= 0.0 {
        s.precision = (p as i64).min(10);
    }
    (s.title, s.short, s.overlay, s.declared) = (title, short, truth(overlay), true);
    Ok(nothing())
}

/// The newest of choices the setting v names, held to them.
fn choice(v: f64, n: usize) -> usize {
    (v as i64).clamp(0, n as i64 - 1) as usize
}

fn index_of<S: AsRef<str>>(xs: &[S], s: &str) -> Option<usize> {
    xs.iter().position(|x| x.as_ref() == s)
}

/// input.int, input.float and the others; kind "" is input(), which takes its
/// kind from its default.
fn input_fn(kind: &'static str) -> Bfn {
    let params: &'static [&'static str] = match kind {
        "bool" | "color" | "source" | "fixed" | "fixedNum" => &["defval", "title", "tooltip", "display", "group", "inline"],
        "string" | "timeframe" | "enum" => &["defval", "title", "options", "tooltip", "display", "group", "inline"],
        _ => &["defval", "title", "minval", "maxval", "step", "options", "tooltip", "type", "display", "group", "inline"],
    };
    Bfn::new(params, move |c, a, x| input(c, a, x, kind, params))
}

fn input(c: &mut Compiler, a: &[Cx], x: &CallX, kind: &str, params: &[&str]) -> CResult {
    let none = missing();
    let get = |n: &str| index_of(params, n).map_or(&none, |i| &a[i]);
    let def = get("defval");
    if !given(def) {
        return Err(err_at(&x.t, tf!("%s 少了默认值", &*x.func)));
    }
    let mut k: &str = kind;
    let typ = get("type");
    if given(typ) && typ.k == VKind::Str {
        // version 4's input(…, type = input.integer)
        k = match &*typ.ks {
            "integer" => "int",
            "float" => "float",
            "bool" => "bool",
            "source" => "source",
            "string" => "string",
            "color" => "color",
            "resolution" => "timeframe",
            _ => "",
        };
    }
    if k.is_empty() {
        k = if !def.source.is_empty() {
            "source"
        } else if def.konst && !def.lit.is_empty() {
            def.lit // input(true), input(#089981), input(GREEN)
        } else if def.k == VKind::Str {
            "string"
        } else if def.k == VKind::Float && def.konst && def.kv == def.kv.trunc() && !def.tok.text.contains('.') {
            "int"
        } else {
            "float"
        };
    }
    let mut input = Input { kind: k.into(), ..Input::default() };
    let (title, ok) = konst_str(get("title"), &c.hint);
    if !ok {
        return Err(err_at(&get("title").tok, t("输入的标题要是固定的文字")));
    }
    input.group = konst_str(get("group"), "").0;
    input.inline = konst_str(get("inline"), "").0;
    input.title = if title.is_empty() && input.inline.is_empty() {
        // one on a line of others goes by theirs
        tf!("参数 %d", c.s.inputs.len() + 1)
    } else {
        title
    };
    input.tooltip = konst_str(get("tooltip"), "").0;
    let (d, ok) = konst_num(get("display"), DISPLAY_ALL as f64);
    if ok {
        input.quiet = d as i64 & DISPLAY_STATUS_LINE == 0;
    }
    for (name, to) in [("minval", &mut input.min), ("maxval", &mut input.max), ("step", &mut input.step)] {
        let v = get(name);
        if given(v) {
            if !v.konst || v.k != VKind::Float {
                return Err(err_at(&v.tok, tf!("%s 要是固定的数", name)));
            }
            *to = v.kv;
        }
    }
    match k {
        "fixed" | "fixedNum" => {
            let at = c.s.inputs.len();
            if k == "fixed" && def.k == VKind::Str {
                c.s.fixed.push(FixedDef { input, at, text: def.text() });
            } else if k == "fixedNum" && def.k == VKind::Float {
                let f = def.num();
                let text = Arc::new(move |m: &mut Machine| -> Text {
                    let v = f(m);
                    if v.is_nan() {
                        return "na".into();
                    }
                    m.env.loc.stamp(v as i64).into()
                });
                c.s.fixed.push(FixedDef { input, at, text });
            }
            if def.konst {
                return Ok(if def.k == VKind::Str { str_x(def.ks.clone()) } else { konst_x(def.kv) });
            }
            return Ok(def.clone());
        }
        "source" => {
            let src = def.source;
            if src.is_empty() {
                return Err(err_at(&def.tok, t("源的默认值要是 close、open、hl2 这类")));
            }
            input.def = index_of(&SOURCES, src).unwrap_or(0) as f64;
            let j = c.add_input(input);
            let mut v = num_x(move |m| m.source(SOURCES[choice(m.inputs[j], SOURCES.len())]));
            v.hist = Some(Arc::new(move |m: &mut Machine, k: i64| {
                if k > m.i as i64 {
                    return f64::NAN;
                }
                source_of(m.bars[(m.i as i64 - k) as usize], SOURCES[choice(m.inputs[j], SOURCES.len())])
            }));
            (v.has_input_src, v.input_src) = (true, j);
            return Ok(v);
        }
        "timeframe" => {
            if !def.konst || def.k != VKind::Str {
                return Err(err_at(&def.tok, t("文字输入的默认值要是固定的文字")));
            }
            let mut opts: Vec<String> = [
                "", "1", "3", "5", "15", "30", "45", "60", "120", "180", "240", "360", "720", "D", "2D", "3D", "W", "M",
            ]
            .map(String::from)
            .to_vec();
            if given(get("options")) {
                opts = c.options(x, index_of(params, "options").unwrap_or(0))?;
            } else if index_of(&opts, &def.ks).is_none() {
                opts.push(def.ks.to_string());
            }
            return Ok(c.text_choice(input, opts, &def.ks));
        }
        "string" => {
            if !def.konst || def.k != VKind::Str {
                return Err(err_at(&def.tok, t("文字输入的默认值要是固定的文字")));
            }
            if given(get("options")) {
                let opts = c.options(x, index_of(params, "options").unwrap_or(0))?;
                return Ok(c.text_choice(input, opts, &def.ks));
            }
            input.fixed = def.ks.to_string();
            c.add_input(input);
            return Ok(str_x(def.ks.clone()));
        }
        "enum" => {
            // a pick of the enum's fields, by their titles
            let e = c.enums.get(&def.r.obj).cloned();
            let Some(e) = e.filter(|_| def.konst) else {
                return Err(err_at(&def.tok, t("input.enum 的默认值要是 enum 的一个字段，如 tz.utc")));
            };
            let mut options = Vec::new();
            let o = get("options");
            if given(o) {
                options = c.num_options(x, index_of(params, "options").unwrap_or(0))?;
                for &v in &options {
                    if v != v.trunc() || v < 0.0 || v as usize >= e.fields.len() {
                        return Err(err_at(&o.tok, tf!("input.enum 的 options 要是 %s 的字段", &*e.name)));
                    }
                }
            }
            let (fields, labels, at) = e.enum_input(&options, def.kv);
            (input.kind, input.options, input.def) = ("string".into(), labels, at as f64);
            let j = c.add_input(input);
            let mut v = num_x(move |m| fields[choice(m.inputs[j], fields.len())] as f64);
            v.simple = true;
            v.r.obj = e.name.clone();
            return Ok(v);
        }
        _ => {}
    }
    if !def.konst || def.k != VKind::Float {
        return Err(err_at(&def.tok, t("输入的默认值要是固定的数")));
    }
    input.def = def.kv;
    if given(get("options")) {
        input.num_options = c.num_options(x, index_of(params, "options").unwrap_or(0))?;
    }
    let j = c.add_input(input);
    let mut v = num_x(move |m| m.inputs[j]);
    v.simple = true;
    Ok(v)
}

/// The options argument's ["a", "b"], which the parser left as a tuple: named,
/// or in its place at, as input.string("A", "Mode", ["A", "B"]).
fn options_list(x: &CallX, at: usize) -> Option<&TupleX> {
    for (i, a) in x.args.iter().enumerate() {
        if &*a.name == "options" || a.name.is_empty() && i == at {
            return match &a.x {
                Expr::Tuple(tu) => Some(tu),
                _ => None,
            };
        }
    }
    None
}

impl Compiler {
    pub(crate) fn add_input(&mut self, input: Input) -> usize {
        self.s.inputs.push(input);
        self.s.inputs.len() - 1
    }

    /// An input of one of opts, texts, def among them.
    fn text_choice(&mut self, mut input: Input, opts: Vec<String>, def: &str) -> Cx {
        input.options = opts.clone();
        input.def = index_of(&opts, def).unwrap_or(0) as f64;
        let j = self.add_input(input);
        let opts: Vec<Text> = opts.into_iter().map(Text::from).collect();
        let mut v = text_x(move |m| opts[choice(m.inputs[j], opts.len())].clone());
        v.simple = true;
        v
    }

    /// The options of the input whose params have them at at.
    fn options(&mut self, x: &CallX, at: usize) -> CResult<Vec<String>> {
        let Some(tu) = options_list(x, at) else {
            return Err(err_at(&x.t, t("options 要写成 options = [\"A\", \"B\"]")));
        };
        let mut out = Vec::new();
        for e in &tu.xs {
            // A literal, or a global holding one, as PRESENT = 'Present'.
            let global = self.global;
            match self.expr(e, global) {
                Ok(v) if v.k == VKind::Str && v.konst => out.push(v.ks.to_string()),
                _ => return Err(err_at(e.at(), t("options 里要是固定的文字"))),
            }
        }
        Ok(out)
    }

    fn num_options(&mut self, x: &CallX, at: usize) -> CResult<Vec<f64>> {
        let Some(tu) = options_list(x, at) else {
            return Err(err_at(&x.t, t("options 要写成 options = [1, 2, 3]")));
        };
        let mut out = Vec::new();
        for e in &tu.xs {
            let global = self.global;
            match self.expr(e, global) {
                Ok(v) if v.konst && v.k == VKind::Float => out.push(v.kv),
                _ => return Err(err_at(e.at(), t("options 里要是固定的数"))),
            }
        }
        Ok(out)
    }

    /// Reads a force_overlay argument, true marking the script as drawing over
    /// the candles.
    pub(crate) fn forced(&mut self, a: &Cx) -> bool {
        let (v, ok) = konst_num(a, 0.0);
        if ok && truth(v) {
            self.s.force_overlay = true;
            return true;
        }
        false
    }

    pub(crate) fn compile_fill(&mut self, x: &CallX, sc: ScopeId) -> CResult {
        let mut raw = self.raw_args(x, sc)?;
        let mut gradient = raw.len() >= 4 && raw[3].name.is_empty() && raw[3].v.k == VKind::Float;
        for a in &mut raw {
            match &*a.name {
                "plot1" => a.name = "hline1".into(),
                "plot2" => a.name = "hline2".into(),
                "top_value" | "bottom_value" | "top_color" | "bottom_color" => gradient = true,
                _ => {}
            }
        }
        let params: &[&'static str] = if gradient {
            &["hline1", "hline2", "top_value", "bottom_value", "top_color", "bottom_color", "title", "display", "editable", "fillgaps", "show_last"]
        } else {
            &["hline1", "hline2", "color", "title", "editable", "show_last", "fillgaps", "display"]
        };
        let a = bind_args(self, &x.func, &raw, params)?;
        let (p1, p2) = (&a[0], &a[1]);
        if !given(p1) || !given(p2) {
            return Err(err_at(&x.t, t("fill 要两个 plot 或两个 hline")));
        }
        if p1.k != p2.k || p1.k != VKind::Plot && p1.k != VKind::Hline {
            return Err(err_at(&x.t, t("fill 的前两个参数要都是 plot() 的结果，或都是 hline() 的结果")));
        }
        for (i, p) in params.iter().enumerate() {
            if matches!(*p, "color" | "top_value" | "bottom_value" | "top_color" | "bottom_color")
                && given(&a[i])
                && a[i].k != VKind::Float
            {
                return Err(err_at(&a[i].tok, tf!("%s 的参数 %s 要是数值", &*x.func, *p)));
            }
        }
        let o = ObjArgs { params: params.to_vec(), a: a.clone() };
        let (title, _) = konst_str(&o.get("title"), "Fill");
        let j = self.s.fills.len();
        let (hidden, shown) = draw_args(format!("fill:{j}"), &o.get("display"), &o.get("show_last"));
        self.s.fills.push(Fill { title, a: p1.id, b: p2.id, levels: p1.k == VKind::Hline, gradient, hidden });
        if gradient {
            let (tv, bv) = (or(&a[2], f64::NAN).num(), or(&a[3], f64::NAN).num());
            let (tc, bc) = (or(&a[4], f64::NAN).num(), or(&a[5], f64::NAN).num());
            return Ok(void_x(move |m| {
                if m.i == 0 {
                    shown(m);
                }
                let i = m.i;
                m.fill_top_val[j][i] = tv(m);
                m.fill_bot_val[j][i] = bv(m);
                m.fill_top_col[j][i] = tc(m);
                m.fill_bot_col[j][i] = bc(m);
            }));
        }
        let col = or(&a[2], f64::from(0x2962ff1au32)).num();
        Ok(void_x(move |m| {
            if m.i == 0 {
                shown(m);
            }
            let i = m.i;
            m.fill_colors[j][i] = col(m);
        }))
    }

    /// Adds sh, drawn where series holds in col; text_col, when given, is its
    /// text's color on each bar in place of sh.text_color.
    fn add_shape(&mut self, sh: Shape, series: &Cx, col: &Cx, off: &Cx, disp: &Cx, last: &Cx, text_col: &Cx) -> Cx {
        let (_, shown) = draw_args(format!("shape:{}", self.s.shapes.len()), disp, last);
        self.s.shapes.push(sh);
        let j = self.s.shapes.len() - 1;
        let (series, col, off) = (series.num(), col.num(), off.num());
        let text_col = given(text_col).then(|| text_col.num());
        void_x(move |m| {
            let i = m.i;
            m.shape_vals[j][i] = series(m);
            m.shape_cols[j][i] = col(m);
            if let Some(text_col) = &text_col {
                m.shape_text_cols[j][i] = text_col(m);
            }
            if i == 0 {
                shown(m);
                m.shape_off[j] = off(m).round() as i64;
            }
        })
    }

    fn volume_index(&mut self, sign: f64) -> Cx {
        let o = self.previous_slot();
        num_x(move |m| {
            let mut v = 1.0;
            if m.i > 0 {
                v = m.history(o, 1);
                let (b, p) = (m.bars[m.i], m.bars[m.i - 1]);
                if (b.v - p.v) * sign > 0.0 && p.c != 0.0 {
                    v += (b.c - p.c) / p.c * v;
                }
            }
            m.regs[o] = v;
            v
        })
    }
}

/// Puts version 4's transp, 0 opaque to 100 clear, in the colors of params:
/// bgcolor(color.red, transp = 90).
pub(crate) fn fold_transp(c: &Compiler, params: &[&str], out: &mut [Cx], tr: &Cx) {
    if !given(tr) || tr.k != VKind::Float {
        return;
    }
    for (j, p) in params.iter().enumerate() {
        if !matches!(*p, "color" | "colorup" | "colordown") || !given(&out[j]) || out[j].k != VKind::Float {
            continue;
        }
        let (col, t) = (out[j].num(), tr.num());
        let both = out[j].konst && tr.konst;
        let set = move |m: &mut Machine| {
            let (c, t) = (col(m), t(m));
            match unpack(c) {
                Some((r, g, b, _)) if !t.is_nan() => pack(r, g, b, alpha_of(t)),
                _ => c,
            }
        };
        out[j] = if both { konst_x(c.fold(&(Arc::new(set) as NumFn))) } else { num_x(set) };
    }
}

/// A call's color argument: its closure, its value now and whether that
/// changes from bar to bar.
pub(crate) fn color_arg(a: &Cx, def: u32) -> (Cx, u32, bool) {
    if !given(a) {
        return (konst_x(f64::from(def)), def, false);
    }
    if a.konst {
        if a.kv.is_nan() {
            return (a.clone(), 0, false);
        }
        return (a.clone(), a.kv as u32, false);
    }
    (a.clone(), 0, true)
}

fn compile_plot(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    need(x, a, &["series"], &["series"])?;
    let (mut title, ok) = konst_str(&a[1], "");
    if !ok {
        return Err(err_at(&a[1].tok, t("plot 的 title 要是固定的文字")));
    }
    if title.is_empty() {
        title = if c.hint.is_empty() { "Plot".into() } else { c.hint.to_string() };
    }
    let (col, first, dynamic) = color_arg(&a[2], DEFAULT_PLOT_COLOR);
    let (style, ok) = konst_num(&a[4], STYLE_LINE as f64);
    if !ok {
        return Err(err_at(&a[4].tok, t("plot 的 style 要是固定的，如 plot.style_line")));
    }
    let (width, ok) = konst_num(&a[3], 1.0);
    if !ok && !a[3].simple {
        return Err(err_at(&a[3].tok, t("linewidth 要是固定的数")));
    }
    let (histbase, ok) = konst_num(&a[6], 0.0);
    if !ok {
        return Err(err_at(&a[6].tok, t("histbase 要是固定的数")));
    }
    let (hidden, shown) = draw_args(format!("plot:{}", c.s.plots.len()), &a[11], &a[10]);
    let force_overlay = c.forced(&a[14]);
    c.s.uniform_plots.push(false);
    c.s.plot_colors.push(col.kv);
    c.s.plots.push(Plot { title, color: first, dynamic, style: style as i64, width, histbase, hidden, force_overlay });
    let j = c.s.plots.len() - 1;
    let off = or(&a[7], 0.0);
    if !off.simple {
        return Err(err_at(&a[7].tok, t("offset 要是固定的数")));
    }
    let (series, col, off) = (a[0].num(), col.num(), off.num());
    let lw = given(&a[3]).then(|| a[3].num());
    Ok(Cx {
        k: VKind::Plot,
        id: j,
        f: Some(Arc::new(move |m| {
            let i = m.i;
            m.plots[j][i] = series(m);
            if !m.s.uniform_plots[j] {
                m.plot_colors[j][i] = col(m);
            }
            if i == 0 {
                shown(m);
                m.plot_offset[j] = off(m).round() as i64;
                if let Some(lw) = &lw {
                    m.plot_width[j] = lw(m);
                }
            }
            f64::NAN
        })),
        ..Cx::default()
    })
}

fn compile_hline(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    need(x, a, &["price"], &["price"])?;
    let price = &a[0];
    if !price.simple {
        return Err(err_at(&price.tok, t("hline 的价格要是固定的数（可以是输入）")));
    }
    let (title, _) = konst_str(&a[1], "Hline");
    let (mut color, mut col, dynamic) = color_arg(&a[2], DEFAULT_HLINE_COLOR);
    if dynamic {
        col = DEFAULT_HLINE_COLOR;
        if !color.simple || color.f.is_none() {
            color = konst_x(f64::from(col));
        }
    }
    let (st, ok) = konst_num(&a[3], LINE_DASHED as f64);
    if !ok {
        return Err(err_at(&a[3].tok, t("linestyle 要是固定的，如 hline.style_dashed")));
    }
    let (w, _) = konst_num(&a[4], 1.0);
    let (_, shown) = draw_args(format!("hline:{}", c.s.hlines.len()), &a[6], &missing());
    c.s.hlines.push(Hline { title, color: col, style: st as i64, width: w });
    let j = c.s.hlines.len() - 1;
    let (price, color) = (price.num(), color.num());
    Ok(Cx {
        k: VKind::Hline,
        id: j,
        f: Some(Arc::new(move |m| {
            if m.i == 0 {
                shown(m);
                m.hline_price[j] = price(m);
                m.hline_color[j] = color(m);
            }
            f64::NAN
        })),
        ..Cx::default()
    })
}

fn compile_bg(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    if !given(&a[0]) {
        return Err(err_at(&x.t, t("bgcolor 少了颜色")));
    }
    let (title, _) = konst_str(&a[4], "Background");
    let (_, shown) = draw_args(format!("bg:{}", c.s.bgs.len()), &a[5], &a[3]);
    let force_overlay = c.forced(&a[7]);
    c.s.bgs.push(Bg { title, force_overlay });
    let j = c.s.bgs.len() - 1;
    let (col, off) = (a[0].num(), or(&a[1], 0.0).num());
    Ok(void_x(move |m| {
        if m.i == 0 {
            shown(m);
            m.bg_off[j] = off(m).round() as i64;
        }
        let i = m.i;
        m.bg_colors[j][i] = col(m);
    }))
}

fn compile_barcolor(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    if !given(&a[0]) {
        return Err(err_at(&x.t, t("barcolor 少了颜色")));
    }
    let (title, _) = konst_str(&a[4], "");
    let (_, shown) = draw_args(format!("barcolor:{}", c.s.barcolors.len()), &a[5], &a[3]);
    c.s.barcolors.push(Barcolor { title });
    let j = c.s.barcolors.len() - 1;
    let (col, off) = (a[0].num(), or(&a[1], 0.0).num());
    Ok(void_x(move |m| {
        if m.i == 0 {
            shown(m);
            m.bar_color_off[j] = off(m).round() as i64;
        }
        let i = m.i;
        m.bar_colors[j][i] = col(m);
    }))
}

/// plotshape, or plotchar when char.
fn shape_fn(c: &mut Compiler, a: &[Cx], x: &CallX, char: bool) -> CResult {
    need(x, a, &["series"], &["series"])?;
    let (title, _) = konst_str(&a[1], "Shape");
    let mut sh = Shape {
        title,
        style: SHAPE_X_CROSS,
        location: LOC_ABOVE_BAR,
        text_color: DEFAULT_PLOT_COLOR,
        ..Shape::default()
    };
    if char {
        (sh.style, sh.char) = (SHAPE_CHAR, "★".into());
        let (ch, ok) = konst_str(&a[2], "★");
        if ok && !ch.is_empty() {
            sh.char = ch;
        }
    } else {
        let (st, ok) = konst_num(&a[2], SHAPE_X_CROSS as f64);
        if !ok {
            return Err(err_at(&a[2].tok, t("style 要是固定的，如 shape.triangleup")));
        }
        sh.style = st as i64;
    }
    let (loc, ok) = konst_num(&a[3], LOC_ABOVE_BAR as f64);
    if !ok {
        return Err(err_at(&a[3].tok, t("location 要是固定的，如 location.abovebar")));
    }
    sh.location = loc as i64;
    sh.text = konst_str(&a[6], "").0;
    let mut text_col = missing();
    let (tc, ok) = konst_num(&a[7], f64::from(DEFAULT_PLOT_COLOR));
    if ok && !tc.is_nan() {
        sh.text_color = tc as u32;
    } else if !ok && a[7].k == VKind::Float {
        // input.color(color.white), or a color by the bar
        text_col = a[7].clone();
    }
    let (sz, ok) = konst_num(&a[9], 0.0);
    if ok {
        sh.size = sz as i64;
    }
    let (col, fixed, dynamic) = color_arg(&a[4], DEFAULT_PLOT_COLOR);
    if !dynamic {
        sh.color = fixed;
    }
    sh.force_overlay = c.forced(&a[14]);
    Ok(c.add_shape(sh, &a[0], &col, &or(&a[5], 0.0), &a[11], &a[10], &text_col))
}

fn compile_arrow(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    need(x, a, &["series"], &["series"])?;
    let (title, _) = konst_str(&a[1], "Arrow");
    let up = color_arg(&a[2], 0x4caf50ff).0.num();
    let down = color_arg(&a[3], 0xff5252ff).0.num();
    let series = a[0].num();
    let col = {
        let series = series.clone();
        num_x(move |m| if series(m) >= 0.0 { up(m) } else { down(m) })
    };
    let force_overlay = c.forced(&a[12]);
    let sh = Shape { title, arrow: true, style: SHAPE_ARROW_UP, force_overlay, ..Shape::default() };
    Ok(c.add_shape(sh, &a[0], &col, &or(&a[4], 0.0), &a[9], &a[8], &missing()))
}

fn compile_alert_cond(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    need(x, a, &["condition"], &["condition"])?;
    let (mut title, _) = konst_str(&a[1], "");
    if title.is_empty() {
        title = tf!("警报条件 %d", c.s.alerts.len() + 1);
    }
    let (message, _) = konst_str(&a[2], "");
    c.s.alerts.push(AlertCond { title, message });
    let j = c.s.alerts.len() - 1;
    let cond = a[0].num();
    Ok(void_x(move |m| {
        let i = m.i;
        m.alert_vals[j][i] = bool_f(truth(cond(m)));
    }))
}

fn compile_alert_call(c: &mut Compiler, a: &[Cx], _: &CallX) -> CResult {
    c.s.has_alert_call = true;
    let msg = if given(&a[0]) && a[0].k == VKind::Str { a[0].text() } else { str_x("").text() };
    let freq = or(&a[1], 1.0).num();
    Ok(void_x(move |m| {
        let close_only = freq(m).round() == 2.0;
        let message = msg(m);
        let call = AlertCall { bar: m.i, message, close_only };
        match m.alert_calls.last_mut() {
            Some(last) if last.bar == call.bar => *last = call,
            _ => m.alert_calls.push(call),
        }
    }))
}

fn tf_multiplier(e: &Env) -> i64 {
    let ms = e.interval_ms;
    if ms <= 0 {
        1
    } else if ms < 86_400_000 {
        (ms / 60_000).max(1)
    } else if ms < 7 * 86_400_000 {
        ms / 86_400_000
    } else if ms < 28 * 86_400_000 {
        ms / (7 * 86_400_000)
    } else {
        1
    }
}

type Series = fn(&mut Machine) -> f64;
type TextSeries = fn(&mut Machine) -> Text;

fn session_first(m: &mut Machine) -> f64 {
    if m.i == 0 {
        return 1.0;
    }
    let (now, before) = (m.bars[m.i].t, m.bars[m.i - 1].t);
    bool_f(m.day_of(now) != m.day_of(before))
}

/// The declarations, the inputs, the outputs, and the built-in variables and
/// constants.
pub(crate) fn register(r: &mut Registry) {
    for k in ["open", "high", "low", "close", "volume", "hl2", "hlc3", "ohlc4", "hlcc4"] {
        r.var(k, move |_| bar_x(k));
    }
    let consts: &[(&str, f64)] = &[
        ("math.pi", PI),
        ("math.e", E),
        ("math.phi", 1.618033988749895),
        ("math.rphi", 0.6180339887498948),
        ("plot.style_line", STYLE_LINE as f64),
        ("plot.style_linebr", STYLE_LINE_BR as f64),
        ("plot.style_stepline", STYLE_STEP as f64),
        ("plot.style_stepline_diamond", STYLE_STEP as f64),
        ("plot.style_steplinebr", STYLE_STEP_BR as f64),
        ("plot.style_histogram", STYLE_HISTOGRAM as f64),
        ("plot.style_columns", STYLE_COLUMNS as f64),
        ("plot.style_circles", STYLE_CIRCLES as f64),
        ("plot.style_cross", STYLE_CROSS as f64),
        ("plot.style_area", STYLE_AREA as f64),
        ("plot.style_areabr", STYLE_AREA_BR as f64),
        ("hline.style_solid", LINE_SOLID as f64),
        ("hline.style_dashed", LINE_DASHED as f64),
        ("hline.style_dotted", LINE_DOTTED as f64),
        ("display.none", 0.0),
        ("display.all", DISPLAY_ALL as f64),
        ("display.data_window", 2.0),
        ("display.pane", DISPLAY_PANE as f64),
        ("display.price_scale", DISPLAY_PRICE_SCALE as f64),
        ("display.status_line", DISPLAY_STATUS_LINE as f64),
        ("dayofweek.sunday", 1.0),
        ("dayofweek.monday", 2.0),
        ("dayofweek.tuesday", 3.0),
        ("dayofweek.wednesday", 4.0),
        ("dayofweek.thursday", 5.0),
        ("dayofweek.friday", 6.0),
        ("dayofweek.saturday", 7.0),
        ("syminfo.pointvalue", 1.0),
        ("barmerge.gaps_on", 1.0),
        ("barmerge.gaps_off", 0.0),
        ("barmerge.lookahead_on", 1.0),
        ("barmerge.lookahead_off", 0.0),
        ("alert.freq_all", 0.0),
        ("alert.freq_once_per_bar", 1.0),
        ("alert.freq_once_per_bar_close", 2.0),
    ];
    for &(k, v) in consts {
        r.var(k, move |_| konst_x(v));
    }
    for (name, col) in COLORS {
        r.var(format!("color.{name}"), move |_| {
            let mut v = konst_x(f64::from(col));
            v.lit = "color";
            v
        });
    }
    for (k, v) in [
        ("format.inherit", "inherit"),
        ("format.price", "price"),
        ("format.volume", "volume"),
        ("format.percent", "percent"),
        ("format.mintick", "mintick"),
        ("input.integer", "integer"),
        ("input.float", "float"),
        ("input.bool", "bool"),
        ("input.source", "source"),
        ("input.string", "string"),
        ("input.color", "color"),
        ("input.resolution", "resolution"),
        ("input.session", "string"),
    ] {
        r.var(k, move |_| str_x(v));
    }
    // bar_index and the times have their history of their own: bar_index[5]
    // in an if is the bar's, though the if did not run on it.
    let times: [(&str, fn(&Machine, usize) -> f64); 3] = [
        ("bar_index", |_, i| i as f64),
        ("time", |m, i| m.bars[i].t as f64),
        ("time_close", |m, i| (m.bars[i].t + m.env.interval_ms) as f64),
    ];
    for (name, of) in times {
        r.var(name, move |_| {
            let mut v = num_x(move |m| of(m, m.i));
            v.hist = Some(Arc::new(move |m: &mut Machine, k: i64| {
                if k > m.i as i64 { f64::NAN } else { of(m, (m.i as i64 - k) as usize) }
            }));
            v
        });
    }
    let series: &[(&str, Series)] = &[
        ("chart.bg_color", |m| m.env.chart_bg),
        ("chart.fg_color", |m| m.env.chart_fg),
        ("last_bar_index", |m| (m.n - 1) as f64),
        ("last_bar_time", |m| m.bars[m.n - 1].t as f64),
        ("timenow", |_| now_ms() as f64),
        ("syminfo.mintick", |m| m.tick()),
        ("barstate.isfirst", |m| bool_f(m.i == 0)),
        ("barstate.islast", |m| bool_f(m.i + 1 == m.n)),
        ("barstate.isnew", |_| 1.0),
        ("barstate.isconfirmed", |m| bool_f(m.i + 1 < m.n || m.env.last_closed)),
        ("barstate.isrealtime", |m| bool_f(m.i + 1 == m.n && !m.env.last_closed)),
        ("barstate.ishistory", |m| bool_f(m.i + 1 < m.n || m.env.last_closed)),
        ("barstate.islastconfirmedhistory", |m| {
            bool_f(if m.env.last_closed { m.i + 1 == m.n } else { m.i + 2 == m.n })
        }),
        ("session.isfirstbar", session_first),
        ("session.isfirstbar_regular", session_first),
        ("session.islastbar", |m| {
            if m.i + 1 >= m.n {
                return 0.0;
            }
            let (now, next) = (m.bars[m.i].t, m.bars[m.i + 1].t);
            bool_f(m.day_of(now) != m.day_of(next))
        }),
        ("session.ismarket", |_| 1.0),
        ("timeframe.multiplier", |m| tf_multiplier(&m.env) as f64),
        ("timeframe.isintraday", |m| bool_f(m.env.interval_ms < 86_400_000)),
        ("timeframe.isdaily", |m| bool_f(m.env.interval_ms == 86_400_000)),
        ("timeframe.isweekly", |m| bool_f(m.env.interval_ms == 7 * 86_400_000)),
        ("timeframe.ismonthly", |m| bool_f(m.env.interval_ms > 7 * 86_400_000)),
        ("timeframe.isdwm", |m| bool_f(m.env.interval_ms >= 86_400_000)),
        ("timeframe.isminutes", |m| bool_f(m.env.interval_ms < 86_400_000 && m.env.interval_ms >= 60_000)),
        ("timeframe.isseconds", |m| bool_f(m.env.interval_ms < 60_000)),
        ("timeframe.isticks", |_| 0.0),
        ("ta.tr", |m| true_range(m, false)),
    ];
    for &(k, f) in series {
        r.var(k, move |_| num_x(f));
    }
    for part in ["year", "month", "dayofmonth", "dayofweek", "hour", "minute", "second", "weekofyear"] {
        r.var(part, move |_| num_x(move |m| time_part(&m.env.loc.civil(m.bars[m.i].t), part)));
    }
    let texts: &[(&str, TextSeries)] = &[
        ("syminfo.ticker", |m| m.env.ticker.clone()),
        ("syminfo.tickerid", |m| m.env.ticker.clone()),
        ("syminfo.description", |m| m.env.ticker.clone()),
        ("syminfo.timezone", |m| m.env.loc.name().into()),
        ("syminfo.currency", |_| Text::default()),
        ("syminfo.basecurrency", |_| Text::default()),
        ("syminfo.type", |_| Text::default()),
        ("syminfo.session", |_| Text::default()),
        ("timeframe.period", |m| m.env.period.clone()),
        ("timeframe.main_period", |m| m.root_period().clone()),
    ];
    for &(k, f) in texts {
        r.var(k, move |_| text_x(f));
    }
    r.var("ta.obv", |c| {
        let (rec, b) = c.record(&bar_x("close"));
        c.cum(num_x(move |m| {
            let ch = rec(m) - past(m, b, 1);
            let s = if ch > 0.0 {
                1.0
            } else if ch < 0.0 {
                -1.0
            } else if ch.is_nan() {
                return f64::NAN;
            } else {
                0.0
            };
            s * m.bars[m.i].v
        }))
    });
    r.var("ta.accdist", |c| {
        c.cum(num_x(|m| {
            let b = m.bars[m.i];
            if b.c == b.h && b.c == b.l || b.h == b.l {
                return 0.0;
            }
            (2.0 * b.c - b.l - b.h) / (b.h - b.l) * b.v
        }))
    });
    r.var("ta.vwap", |c| c.vwap(bar_x("hlc3"), missing(), missing()));
    r.var("ta.nvi", |c| c.volume_index(-1.0));
    r.var("ta.pvi", |c| c.volume_index(1.0));
    r.skipped.extend([
        "xloc", "yloc", "extend", "text", "font", "label", "line", "box", "shape", "order", "alert", "barmerge",
        "currency", "scale", "adjustment", "backadjustment", "settlement_as_close", "splits", "dividends", "earnings",
        "session", "strategy",
    ]);

    for (name, kind) in [
        ("input.int", "int"),
        ("input.float", "float"),
        ("input.bool", "bool"),
        ("input.source", "source"),
        ("input.string", "string"),
        ("input.enum", "enum"),
        ("input.color", "color"),
        ("input", ""),
        ("input.price", "float"),
        ("input.timeframe", "timeframe"),
        ("input.session", "fixed"),
        ("input.symbol", "fixed"),
        ("input.text_area", "fixed"),
        ("input.time", "fixedNum"),
    ] {
        r.func(name, input_fn(kind));
    }
    r.func(
        "indicator",
        Bfn::new(
            &["title", "shorttitle", "overlay", "format", "precision", "max_labels_count", "max_lines_count", "max_boxes_count", "max_polylines_count"],
            compile_indicator,
        )
        .global(),
    );
    r.func(
        "plot",
        Bfn::new(
            &["series", "title", "color", "linewidth", "style", "trackprice", "histbase", "offset", "join", "editable", "show_last", "display", "format", "precision", "force_overlay"],
            compile_plot,
        )
        .global(),
    );
    r.func(
        "plotcandle",
        Bfn::new(
            &["open", "high", "low", "close", "title", "color", "wickcolor", "editable", "show_last", "bordercolor", "display", "format", "precision", "force_overlay"],
            crate::candle::compile_candle,
        )
        .global(),
    );
    r.func(
        "plotbar",
        Bfn::new(
            &["open", "high", "low", "close", "title", "color", "editable", "show_last", "display", "format", "precision", "force_overlay"],
            crate::candle::compile_bar,
        )
        .global(),
    );
    r.func(
        "hline",
        Bfn::new(&["price", "title", "color", "linestyle", "linewidth", "editable", "display"], compile_hline).global(),
    );
    r.func(
        "barcolor",
        Bfn::new(&["color", "offset", "editable", "show_last", "title", "display"], compile_barcolor).global(),
    );
    r.func(
        "bgcolor",
        Bfn::new(&["color", "offset", "editable", "show_last", "title", "display", "overlay", "force_overlay"], compile_bg)
            .global(),
    );
    r.func(
        "plotshape",
        Bfn::new(
            &["series", "title", "style", "location", "color", "offset", "text", "textcolor", "editable", "size", "show_last", "display", "format", "precision", "force_overlay"],
            |c, a, x| shape_fn(c, a, x, false),
        )
        .global(),
    );
    r.func(
        "plotchar",
        Bfn::new(
            &["series", "title", "char", "location", "color", "offset", "text", "textcolor", "editable", "size", "show_last", "display", "format", "precision", "force_overlay"],
            |c, a, x| shape_fn(c, a, x, true),
        )
        .global(),
    );
    r.func(
        "plotarrow",
        Bfn::new(
            &["series", "title", "colorup", "colordown", "offset", "minheight", "maxheight", "editable", "show_last", "display", "format", "precision", "force_overlay"],
            compile_arrow,
        )
        .global(),
    );
    r.func("alertcondition", Bfn::new(&["condition", "title", "message"], compile_alert_cond).global());
    r.func("alert", Bfn::new(&["message", "freq"], compile_alert_call));
    r.func("str.format_time", Bfn::new(&["time", "format", "timezone"], compile_format_time));
}

/// The functions written in Pine, as TradingView's reference has them.
const PRELUDE: &str = r#"
ta.bb(series, length, mult) =>
    basis = ta.sma(series, length)
    dev = mult * ta.stdev(series, length)
    [basis, basis + dev, basis - dev]
ta.bbw(series, length, mult) =>
    basis = ta.sma(series, length)
    dev = mult * ta.stdev(series, length)
    ((basis + dev) - (basis - dev)) / basis
ta.kc(series, length, mult, useTrueRange = true) =>
    basis = ta.ema(series, length)
    span = useTrueRange ? ta.tr(true) : high - low
    rangeEma = ta.ema(span, length)
    [basis, basis + rangeEma * mult, basis - rangeEma * mult]
ta.kcw(series, length, mult, useTrueRange = true) =>
    basis = ta.ema(series, length)
    span = useTrueRange ? ta.tr(true) : high - low
    rangeEma = ta.ema(span, length)
    (rangeEma * mult * 2) / basis
ta.mfi(series, length) =>
    ch = ta.change(series)
    upper = math.sum(volume * (ch <= 0.0 ? 0.0 : series), length)
    lower = math.sum(volume * (ch >= 0.0 ? 0.0 : series), length)
    100.0 - (100.0 / (1.0 + upper / lower))
ta.wpr(length) =>
    hi = ta.highest(length)
    lo = ta.lowest(length)
    100 * (close - hi) / (hi - lo)
ta.cmo(series, length) =>
    mom = ta.change(series)
    sm1 = math.sum(mom >= 0 ? mom : 0.0, length)
    sm2 = math.sum(mom >= 0 ? 0.0 : -mom, length)
    100 * (sm1 - sm2) / (sm1 + sm2)
ta.tsi(source, short_length, long_length) =>
    pc = ta.change(source)
    ds = ta.ema(ta.ema(pc, long_length), short_length)
    dsa = ta.ema(ta.ema(math.abs(pc), long_length), short_length)
    ds / dsa
ta.dmi(diLength, adxSmoothing) =>
    up = ta.change(high)
    down = -ta.change(low)
    plusDM = na(up) ? na : (up > down and up > 0 ? up : 0)
    minusDM = na(down) ? na : (down > up and down > 0 ? down : 0)
    trur = ta.rma(ta.tr, diLength)
    plus = fixnan(100 * ta.rma(plusDM, diLength) / trur)
    minus = fixnan(100 * ta.rma(minusDM, diLength) / trur)
    sum = plus + minus
    adx = 100 * ta.rma(math.abs(plus - minus) / (sum == 0 ? 1 : sum), adxSmoothing)
    [plus, minus, adx]
ta.supertrend(factor, atrPeriod) =>
    src = hl2
    atr = ta.atr(atrPeriod)
    upperBand = src + factor * atr
    lowerBand = src - factor * atr
    prevLowerBand = nz(lowerBand[1])
    prevUpperBand = nz(upperBand[1])
    lowerBand := lowerBand > prevLowerBand or close[1] < prevLowerBand ? lowerBand : prevLowerBand
    upperBand := upperBand < prevUpperBand or close[1] > prevUpperBand ? upperBand : prevUpperBand
    int direction = na
    float superTrend = na
    prevSuperTrend = superTrend[1]
    if na(atr[1])
        direction := 1
    else if prevSuperTrend == prevUpperBand
        direction := close > upperBand ? -1 : 1
    else
        direction := close < lowerBand ? 1 : -1
    superTrend := direction == -1 ? lowerBand : upperBand
    [superTrend, direction]
ta.sar(start, inc, maximum) =>
    var float result = na
    var float maxMin = na
    var float acceleration = na
    var bool isBelow = false
    bool isFirstTrendBar = false
    if bar_index == 1
        if close > close[1]
            isBelow := true
            maxMin := high
            result := low[1]
        else
            isBelow := false
            maxMin := low
            result := high[1]
        isFirstTrendBar := true
        acceleration := start
    result := result + acceleration * (maxMin - result)
    if isBelow
        if result > low
            isFirstTrendBar := true
            isBelow := false
            result := math.max(high, maxMin)
            maxMin := low
            acceleration := start
    else
        if result < high
            isFirstTrendBar := true
            isBelow := true
            result := math.min(low, maxMin)
            maxMin := high
            acceleration := start
    if not isFirstTrendBar
        if isBelow
            if high > maxMin
                maxMin := high
                acceleration := math.min(acceleration + inc, maximum)
        else
            if low < maxMin
                maxMin := low
                acceleration := math.min(acceleration + inc, maximum)
    if isBelow
        result := math.min(result, low[1])
        if bar_index > 1
            result := math.min(result, low[2])
    else
        result := math.max(result, high[1])
        if bar_index > 1
            result := math.max(result, high[2])
    result
"#;

pub(crate) fn prelude_funcs() -> &'static HashMap<Text, Arc<FuncS>> {
    static FUNCS: LazyLock<HashMap<Text, Arc<FuncS>>> = LazyLock::new(|| {
        let body = parse(PRELUDE).unwrap_or_else(|e| panic!("pine prelude: {e}"));
        body.into_iter()
            .map(|st| match st {
                Stmt::Func(f) => (f.name.clone(), f),
                other => panic!("pine prelude: {other:?}"),
            })
            .collect()
    });
    &FUNCS
}

/// The functions and variables scripts can use, for completions: a function's
/// name ends with "(".
pub fn names() -> Vec<String> {
    let reg = registry();
    let mut out: Vec<String> = reg.funcs.keys().map(|n| format!("{n}(")).collect();
    out.extend(prelude_funcs().keys().map(|n| format!("{n}(")));
    out.extend(reg.vars.keys().cloned());
    out.sort();
    out
}
