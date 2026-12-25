//! Types of the script's own: type name, its fields below it. name.new(…)
//! makes an object of one; a variable holding it holds its id, as for a
//! drawing, and p.price reads a field of it, p.price := x sets it. An object
//! lives while a var reaches it, through the objects and the arrays that var
//! holds (see sweep). Methods, method name(pivot this, …) =>, are functions
//! called on their first parameter, as p.name(…).

use std::sync::Arc;

use rb_lang::{t, tf};

use crate::builtins::{given, need};
use crate::compile::{
    CResult, COLL_MAP, COLL_MATRIX, Compiler, Cx, Ref, ScopeId, StmtFn, VKind, arith, concat, is_na_x, konst_x, na_x,
    num_x, str_x, text_x,
};
use crate::lex::{Text, Token, err_at};
use crate::obj::{Point, OBJ_BOX, OBJ_LABEL, OBJ_LINE, OBJ_LINE_FILL, OBJ_POINT, OBJ_POLYLINE, OBJ_TABLE};
use crate::parse::{AssignS, CallX, FuncS, TypeS};
use crate::run::Machine;

/// A type of the script's own.
#[derive(Clone)]
pub(crate) struct Udt {
    pub name: Text,
    pub fields: Vec<UdtField>,
    /// how many of its fields hold numbers, and how many text
    pub nums: usize,
    pub strs: usize,
    /// its type statement has compiled: new can give its fields' defaults
    pub defined: bool,
}

/// A field: what its values are, where an object keeps it, and what it holds
/// when new is not given it.
#[derive(Clone)]
pub(crate) struct UdtField {
    pub name: Text,
    pub r: Ref,
    /// text; else a number
    pub str: bool,
    /// its place among the numbers, or the texts
    pub at: usize,
    pub def: Cx,
}

/// An object of a type of the script's own: its fields' values.
#[derive(Clone)]
pub(crate) struct Inst {
    pub t: Arc<Udt>,
    pub nums: Vec<f64>,
    pub strs: Vec<Text>,
}

impl Udt {
    pub(crate) fn new(name: Text) -> Udt {
        Udt { name, fields: Vec::new(), nums: 0, strs: 0, defined: false }
    }

    pub(crate) fn field(&self, name: &str) -> Option<&UdtField> {
        self.fields.iter().find(|f| &*f.name == name)
    }
}

impl Compiler {
    /// What a value of the type typ, as written, refers to, and whether it is
    /// text.
    pub(crate) fn type_ref(&self, typ: &str, tk: &Token) -> CResult<(Ref, bool)> {
        if let Some(elem) = typ.strip_prefix("array<") {
            let elem = elem.strip_suffix('>').unwrap_or(elem);
            self.type_ref(elem, tk)?;
            return Ok((Ref::array(elem), false));
        }
        if let Some(args) = typ.strip_prefix("map<") {
            let args = args.strip_suffix('>').unwrap_or(args);
            let (key, elem) = args.split_once(',').unwrap_or((args, ""));
            let (kr, _) = self.type_ref(key, tk)?;
            if kr != Ref::default() && !self.enums.contains_key(&kr.obj) {
                return Err(err_at(tk, t("map 的键要是数值、文字或 enum")));
            }
            let (er, _) = self.type_ref(elem, tk)?;
            if er.arr {
                return Err(err_at(tk, t("map 的值不能是数组、matrix 或 map")));
            }
            return Ok((Ref { coll: COLL_MAP, key: key.into(), ..Ref::array(elem) }, false));
        }
        if let Some(elem) = typ.strip_prefix("matrix<") {
            let elem = elem.strip_suffix('>').unwrap_or(elem);
            let (er, _) = self.type_ref(elem, tk)?;
            if er != Ref::default() {
                return Err(err_at(tk, t("OpenBar 的 matrix 只装数值和文字")));
            }
            return Ok((Ref { coll: COLL_MATRIX, ..Ref::array(elem) }, false));
        }
        match typ {
            "string" => Ok((Ref::default(), true)),
            "int" | "float" | "bool" | "color" => Ok((Ref::default(), false)),
            OBJ_LABEL | OBJ_LINE | OBJ_BOX | OBJ_LINE_FILL | OBJ_POLYLINE | OBJ_TABLE | OBJ_POINT => {
                Ok((Ref::obj(typ), false))
            }
            _ if self.types.contains_key(typ) || self.enums.contains_key(typ) => Ok((Ref::obj(typ), false)),
            _ => Err(err_at(tk, tf!("不认识类型 %s", typ))),
        }
    }

    /// Lays out the fields of the type st defines, before any code compiles: a
    /// field can be of a type defined below.
    pub(crate) fn declare_type(&mut self, st: &TypeS) -> CResult<()> {
        for fd in &st.fields {
            if self.types[&st.name].field(&fd.t.text).is_some() {
                return Err(err_at(&fd.t, tf!("字段 %s 重复了", &*fd.t.text)));
            }
            let (r, str) = self.type_ref(&fd.typ, &fd.t)?;
            let Some(u) = self.types.get_mut(&st.name) else { break };
            let u = Arc::make_mut(u);
            let count = if str { &mut u.strs } else { &mut u.nums };
            let at = *count;
            *count += 1;
            u.fields.push(UdtField { name: fd.t.text.clone(), r, str, at, def: Cx::default() });
        }
        Ok(())
    }

    /// Compiles the defaults of st's fields where st stands, in sc: as int
    /// barIndex = bar_index, they are worked out as new runs.
    pub(crate) fn define_type(&mut self, st: &TypeS, sc: ScopeId) -> CResult<()> {
        let u = self.types[&st.name].clone();
        let mut defs = Vec::with_capacity(st.fields.len());
        for (fd, f) in st.fields.iter().zip(&u.fields) {
            defs.push(match &fd.def {
                Some(x) => {
                    let v = self.expr(x, sc)?;
                    fit(f, v, x.at())?
                }
                None if f.str => str_x(""),
                None if &*fd.typ == "bool" => konst_x(0.0), // false, as version 6 has it
                None => na_x(),
            });
        }
        drop(u);
        if let Some(u) = self.types.get_mut(&st.name) {
            let u = Arc::make_mut(u);
            for (f, def) in u.fields.iter_mut().zip(defs) {
                f.def = def;
            }
            u.defined = true;
        }
        Ok(())
    }

    /// head.path := x, and += and the others: a field of an object set. Of na,
    /// nothing is.
    pub(crate) fn assign_field(&mut self, st: &AssignS, head: &str, path: &str, sc: ScopeId) -> CResult<StmtFn> {
        let mut tk = st.t.clone();
        tk.text = head.into();
        tk.end = tk.start + head.len();
        let mut recv = self.name(&tk, sc)?;
        let mut name = path;
        if let Some(i) = path.rfind('.') {
            recv = self.fields(recv, &path[..i], &st.t)?;
            name = &path[i + 1..];
        }
        let u = self.types.get(&recv.r.obj).filter(|_| recv.k == VKind::Float && !recv.r.arr).cloned();
        let Some(u) = u else {
            return Err(err_at(&st.t, t("OpenBar 只能给自定义类型（type）的字段赋值")));
        };
        let Some(f) = u.field(name) else {
            return Err(err_at(&st.t, tf!("%s 没有字段 %s", &*u.name, name)));
        };
        let v = self.value(&st.x, sc)?;
        let v = fit(f, v, &st.t)?;
        let (id, at) = (recv.num(), f.at);
        if f.str {
            if &*st.op != ":=" && &*st.op != "+=" {
                return Err(err_at(&st.t, t("文字只能用 := 和 +=")));
            }
            let add = &*st.op == "+=";
            let v = v.text();
            return Ok(Arc::new(move |m: &mut Machine| {
                let mut s = v(m);
                let h = id(m);
                if let Some(o) = m.obj.udts.editable(h) {
                    if add {
                        s = concat(&o.strs[at], &s);
                    }
                    o.strs[at] = s;
                }
            }));
        }
        if f.r.arr && &*st.op != ":=" {
            return Err(err_at(&st.t, tf!("%s 是数组，只能用 := 换成另一个数组", &*st.name)));
        }
        let op = arith(&st.op[..1]);
        let v = v.num();
        Ok(Arc::new(move |m: &mut Machine| {
            let mut x = v(m);
            let h = id(m);
            if let Some(o) = m.obj.udts.editable(h) {
                if let Some(op) = op {
                    x = op(o.nums[at], x);
                }
                o.nums[at] = x;
            }
        }))
    }

    /// recv.path, as p.price or set.settings.htf: the fields of objects of the
    /// script's own types, or of chart.points.
    pub(crate) fn fields(&mut self, mut recv: Cx, path: &str, tk: &Token) -> CResult {
        for name in path.split('.') {
            recv = self.field(recv, name, tk)?;
        }
        Ok(recv)
    }

    fn field(&mut self, recv: Cx, name: &str, tk: &Token) -> CResult {
        let number = recv.k == VKind::Float && !recv.r.arr;
        let Some(u) = self.types.get(&recv.r.obj).filter(|_| number).cloned() else {
            let get: fn(&Point) -> f64 = match name {
                "index" => |p| p.index,
                "time" => |p| p.time,
                "price" => |p| p.price,
                _ => return Ok(na_x()), // a field of a table, or of what OpenBar skips
            };
            if !number || !recv.r.obj.is_empty() && &*recv.r.obj != OBJ_POINT {
                return Ok(na_x());
            }
            let id = recv.num();
            return Ok(num_x(move |m| {
                let h = id(m);
                m.obj.points.get(h).map_or(f64::NAN, get)
            }));
        };
        let Some(f) = u.field(name) else {
            return Err(err_at(tk, tf!("%s 没有字段 %s", &*u.name, name)));
        };
        let (id, at) = (recv.num(), f.at);
        if f.str {
            return Ok(text_x(move |m| {
                let h = id(m);
                m.obj.udts.get(h).map(|o| o.strs[at].clone()).unwrap_or_default()
            }));
        }
        let mut out = num_x(move |m| {
            let h = id(m);
            m.obj.udts.get(h).map_or(f64::NAN, |o| o.nums[at])
        });
        out.r = f.r.clone();
        Ok(out)
    }

    /// u.new(…) and u.copy(p), or, of recv, an object of u, recv.copy().
    pub(crate) fn udt_call(&mut self, u: &Arc<Udt>, name: &str, recv: Option<Cx>, x: &CallX, sc: ScopeId) -> CResult {
        match name {
            "new" if recv.is_none() => self.udt_new(u, x, sc),
            "copy" => {
                let params: &[&str] = if recv.is_none() { &["object"] } else { &[] };
                let mut a = self.args(x, params, sc)?;
                if let Some(recv) = recv {
                    a = vec![recv];
                }
                need(x, &a, &["object"], &["object"])?;
                let id = a[0].num();
                (self.s.objects, self.s.udts) = (true, true);
                let mut out = num_x(move |m| {
                    let h = id(m);
                    let Some(o) = m.obj.udts.get(h).cloned() else { return f64::NAN };
                    m.add_inst(o)
                });
                out.r = Ref::obj(u.name.clone());
                Ok(out)
            }
            _ => Err(err_at(&x.t, tf!("OpenBar 不认识函数 %s", format!("{}.{name}", u.name)))),
        }
    }

    fn udt_new(&mut self, u: &Arc<Udt>, x: &CallX, sc: ScopeId) -> CResult {
        // Read afresh: u may have been cloned before its type statement
        // compiled its defaults.
        let u = self.types.get(&u.name).cloned().unwrap_or_else(|| u.clone());
        if !u.defined {
            return Err(err_at(&x.t, tf!("类型 %s 要先定义再用", &*u.name)));
        }
        let params: Vec<&str> = u.fields.iter().map(|f| &*f.name).collect();
        let a = self.args(x, &params, sc)?;
        let mut nums = Vec::new();
        let mut strs = Vec::new();
        // In the fields' order, so that their values are worked out in it.
        for (v, f) in a.into_iter().zip(&u.fields) {
            let v = if given(&v) {
                let tk = v.tok.clone();
                fit(f, v, &tk)?
            } else {
                f.def.clone()
            };
            if f.str {
                strs.push((f.at, v.text()));
            } else {
                nums.push((f.at, v.num()));
            }
        }
        (self.s.objects, self.s.udts) = (true, true);
        let kind = u.clone();
        let mut out = num_x(move |m| {
            let mut o = Inst { t: kind.clone(), nums: vec![0.0; kind.nums], strs: vec![Text::default(); kind.strs] };
            for (at, f) in &strs {
                o.strs[*at] = f(m);
            }
            for (at, f) in &nums {
                o.nums[*at] = f(m);
            }
            m.add_inst(o)
        });
        out.r = Ref::obj(u.name.clone());
        Ok(out)
    }

    /// The script's method name to call on recv: of those of that name, the
    /// first whose first parameter takes recv, by the type OpenBar followed it
    /// to be, else loosely, and which the call's arguments fit, so that a
    /// method fill(array<float> a, …) of four more parameters leaves a.fill(x)
    /// the built-in one.
    pub(crate) fn user_method(&mut self, name: &str, recv: &Cx, x: &CallX) -> Option<Arc<FuncS>> {
        let methods = self.methods.get(name)?;
        [false, true].into_iter().find_map(|loose| {
            methods.iter().find(|f| self.takes(&f.params[0].typ, recv, loose) && fits_args(f, x)).cloned()
        })
    }

    /// Whether a parameter of the type typ takes v: loosely, an array or an
    /// object OpenBar did not follow the type of fits any.
    fn takes(&self, typ: &str, v: &Cx, loose: bool) -> bool {
        let Ok((r, str)) = self.type_ref(typ, &Token::default()) else { return false };
        if str || v.k == VKind::Str {
            str && v.k == VKind::Str
        } else if v.k != VKind::Float || r.arr != v.r.arr || r.coll != v.r.coll {
            false
        } else if r.arr && v.r.elem.is_empty() {
            loose
        } else if r.arr {
            r.elem_ref() == v.r.elem_ref() // of numbers both, as int and float, or of one kind
        } else if r.obj.is_empty() {
            v.r.obj.is_empty()
        } else if v.r.obj.is_empty() {
            loose
        } else {
            r.obj == v.r.obj
        }
    }
}

/// v as the field f takes it, or why f cannot.
fn fit(f: &UdtField, v: Cx, tk: &Token) -> CResult {
    if f.str && is_na_x(&v) {
        return Ok(str_x(""));
    }
    if f.str && v.k != VKind::Str {
        return Err(err_at(tk, tf!("字段 %s 要是文字", &*f.name)));
    }
    if !f.str && v.k != VKind::Float {
        return Err(err_at(tk, tf!("字段 %s 要是数值", &*f.name)));
    }
    if f.r.arr && !v.r.arr && !is_na_x(&v) {
        return Err(err_at(tk, tf!("字段 %s 要是数组", &*f.name)));
    }
    Ok(v)
}

/// Whether the call x gives the method f, past its first parameter, no more
/// arguments than it takes and those it has no default for.
fn fits_args(f: &FuncS, x: &CallX) -> bool {
    let params = &f.params[1..];
    if x.args.len() > params.len() {
        return false;
    }
    let by_place = x.args.iter().filter(|a| a.name.is_empty()).count();
    params
        .iter()
        .enumerate()
        .all(|(i, p)| p.def.is_some() || i < by_place || x.args.iter().any(|a| a.name == p.t.text))
}

impl Machine {
    pub(crate) fn add_inst(&mut self, o: Inst) -> f64 {
        let id = self.new_id();
        self.obj.udts.add(id, o, 0);
        id as f64
    }
}

#[cfg(test)]
#[path = "udt_tests.rs"]
pub(crate) mod udt_tests;
