//! The value model and the compiler: a script's statements and expressions
//! as closures over the slots of a [`Machine`].
//!
//! Every variable, and every value that keeps a history, is a numbered slot:
//! `m.regs[slot]` on the current bar, `m.history(slot, k)` k bars back, and
//! `m.strs[slot]` for text. A closure is what Go's func(m *Machine) is.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use rb_lang::{t, tf};
use regex::Regex;

use crate::builtins::V4_INPUTS;
use crate::enums::EnumT;
use crate::lex::{Error, Line, Text, TokKind, Token, err_at, lines};
use crate::obj::{self, DRAWING_KINDS, ENUM_PARAMS, OBJ_POINT, enum_num, obj_methods};
use crate::parse::{AssignS, CallX, DeclS, Expr, ForS, FuncS, IfX, Stmt, SwitchX, parse_lines};
use crate::run::{Machine, RunError, Script, SlotLayout, throw};
use crate::udt::Udt;

// ---- closures ----

pub(crate) type NumFn = Arc<dyn Fn(&mut Machine) -> f64 + Send + Sync>;
pub(crate) type StrFn = Arc<dyn Fn(&mut Machine) -> Text + Send + Sync>;
pub(crate) type TupleFn = Arc<dyn Fn(&mut Machine) -> Vec<f64> + Send + Sync>;
/// The value k bars back.
pub(crate) type HistFn = Arc<dyn Fn(&mut Machine, i64) -> f64 + Send + Sync>;
/// A statement.
pub(crate) type StmtFn = Arc<dyn Fn(&mut Machine) + Send + Sync>;

pub(crate) type CResult<T = Cx> = Result<T, Error>;

/// What a compiled expression gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VKind {
    /// numbers, bools (1, 0), colors (packed RGBA) and ids
    #[default]
    Float,
    Str,
    /// [a, b, …] of floats
    Tuple,
    /// what plot's siblings that give nothing give
    Void,
    /// a plot, for fill
    Plot,
    /// a level, for fill
    Hline,
    /// an argument not given
    Missing,
}

pub(crate) const COLL_MAP: &str = "map";
pub(crate) const COLL_MATRIX: &str = "matrix";

/// What a number refers to, as far as the compiler follows it: an array, of
/// elements of type elem, or an object of kind obj, a drawing, a chart.point
/// or of a type of the script's own (see obj.rs and udt.rs). The default is a
/// plain number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ref {
    /// the id of an array, a map or a matrix, kept among the machine's arrays
    pub arr: bool,
    /// COLL_MAP or COLL_MATRIX for those; "" an array's
    pub coll: &'static str,
    /// a map's keys' type
    pub key: Text,
    /// as written, as float or line; "" when not followed
    pub elem: Text,
    pub obj: Text,
}

impl Ref {
    pub fn obj(kind: impl Into<Text>) -> Ref {
        Ref { obj: kind.into(), ..Ref::default() }
    }

    /// An array of elements of type elem.
    pub fn array(elem: impl Into<Text>) -> Ref {
        Ref { arr: true, elem: elem.into(), ..Ref::default() }
    }

    /// self, with what it does not know taken from o.
    pub fn or(&self, o: &Ref) -> Ref {
        let pick = |a: &Text, b: &Text| if a.is_empty() { b.clone() } else { a.clone() };
        Ref {
            arr: self.arr || o.arr,
            coll: if self.coll.is_empty() { o.coll } else { self.coll },
            key: pick(&self.key, &o.key),
            elem: pick(&self.elem, &o.elem),
            obj: pick(&self.obj, &o.obj),
        }
    }

    /// What an element of the array refers to.
    pub fn elem_ref(&self) -> Ref {
        match &*self.elem {
            "" | "int" | "float" | "bool" | "color" | "table" | "string" => Ref::default(),
            _ => Ref::obj(self.elem.clone()),
        }
    }
}

/// A compiled expression.
#[derive(Clone, Default)]
pub(crate) struct Cx {
    /// local register plus one, for compile-time lookback tracking
    pub hist_slot: usize,
    pub k: VKind,
    pub f: Option<NumFn>,
    pub s: Option<StrFn>,
    pub tu: Option<TupleFn>,
    /// a tuple's size
    pub n: usize,
    /// what a tuple's numbers refer to, by place
    pub refs: Vec<Ref>,
    pub tok: Token,
    /// the value k bars back, for x[k], when it has one of its own
    pub hist: Option<HistFn>,
    /// a fixed positive history offset, independent of the current bar
    pub past: bool,

    /// known as it compiles: kv or ks
    pub konst: bool,
    pub kv: f64,
    pub ks: Text,
    /// "bool" or "color": what a constant was written as, for input()
    pub lit: &'static str,
    /// the same on every bar: built of constants and inputs
    pub simple: bool,
    /// which bar value a series is, for input.source
    pub source: &'static str,
    pub has_input_src: bool,
    /// input slot of an input.source
    pub input_src: usize,
    /// a plot's or level's index
    pub id: usize,
    /// what a number refers to
    pub r: Ref,
}

/// What a closure that was not there does: Go's nil function call.
fn nil_call(m: &mut Machine) -> ! {
    throw(RunError::new(m.i, tf!("脚本出错：%v", "invalid memory address or nil pointer dereference")))
}

impl Cx {
    /// The number's closure.
    pub fn num(&self) -> NumFn {
        self.f.clone().unwrap_or_else(|| Arc::new(|m: &mut Machine| nil_call(m)))
    }

    /// The text's closure.
    pub fn text(&self) -> StrFn {
        self.s.clone().unwrap_or_else(|| Arc::new(|m: &mut Machine| nil_call(m)))
    }

    /// The tuple's closure.
    pub fn tup(&self) -> TupleFn {
        self.tu.clone().unwrap_or_else(|| Arc::new(|m: &mut Machine| nil_call(m)))
    }

    /// The value as a statement, run for what it does; None when it does
    /// nothing.
    pub fn effect(&self) -> Option<StmtFn> {
        match self.k {
            VKind::Float | VKind::Plot | VKind::Hline | VKind::Void => {
                let f = self.f.clone()?;
                Some(Arc::new(move |m| {
                    f(m);
                }))
            }
            VKind::Str => {
                let s = self.text();
                Some(Arc::new(move |m| {
                    s(m);
                }))
            }
            VKind::Tuple => {
                let tu = self.tup();
                Some(Arc::new(move |m| {
                    tu(m);
                }))
            }
            VKind::Missing => None,
        }
    }
}

/// A number worked out on each bar.
pub(crate) fn num_x(f: impl Fn(&mut Machine) -> f64 + Send + Sync + 'static) -> Cx {
    Cx { f: Some(Arc::new(f)), ..Cx::default() }
}

/// A constant number.
pub(crate) fn konst_x(v: f64) -> Cx {
    Cx { f: Some(Arc::new(move |_| v)), konst: true, kv: v, simple: true, ..Cx::default() }
}

/// A constant text.
pub(crate) fn str_x(v: impl Into<Text>) -> Cx {
    let v: Text = v.into();
    let c = v.clone();
    Cx { k: VKind::Str, s: Some(Arc::new(move |_| c.clone())), konst: true, ks: v, simple: true, ..Cx::default() }
}

/// A text worked out on each bar.
pub(crate) fn text_x(f: impl Fn(&mut Machine) -> Text + Send + Sync + 'static) -> Cx {
    Cx { k: VKind::Str, s: Some(Arc::new(f)), ..Cx::default() }
}

/// Something run for what it does, which gives nothing.
pub(crate) fn void_x(f: impl Fn(&mut Machine) + Send + Sync + 'static) -> Cx {
    Cx {
        k: VKind::Void,
        f: Some(Arc::new(move |m| {
            f(m);
            f64::NAN
        })),
        ..Cx::default()
    }
}

/// [a, b, …] worked out together.
pub(crate) fn tuple_x(n: usize, f: impl Fn(&mut Machine) -> Vec<f64> + Send + Sync + 'static) -> Cx {
    Cx { k: VKind::Tuple, n, tu: Some(Arc::new(f)), ..Cx::default() }
}

pub(crate) fn na_x() -> Cx {
    konst_x(f64::NAN)
}

pub(crate) fn missing() -> Cx {
    Cx { k: VKind::Missing, ..Cx::default() }
}

/// A call that gives nothing and does nothing.
pub(crate) fn nothing() -> Cx {
    Cx { k: VKind::Void, ..Cx::default() }
}

pub(crate) fn is_na_x(v: &Cx) -> bool {
    v.k == VKind::Float && v.konst && v.kv.is_nan()
}

// ---- builtins ----

pub(crate) type CompileFn = Box<dyn Fn(&mut Compiler, &[Cx], &CallX) -> CResult + Send + Sync>;

/// A built-in function: its parameters by name, in order, and how a call of
/// it compiles. A last parameter ending in "…" repeats.
pub(crate) struct Bfn {
    pub params: Vec<&'static str>,
    /// the same arguments give the same value: constant for constants
    pub pure: bool,
    /// only at the top level of the script
    pub global: bool,
    pub compile: CompileFn,
}

impl Bfn {
    pub fn new(
        params: &[&'static str],
        compile: impl Fn(&mut Compiler, &[Cx], &CallX) -> CResult + Send + Sync + 'static,
    ) -> Bfn {
        Bfn { params: params.to_vec(), pure: false, global: false, compile: Box::new(compile) }
    }

    pub fn pure(mut self) -> Bfn {
        self.pure = true;
        self
    }

    pub fn global(mut self) -> Bfn {
        self.global = true;
        self
    }
}

pub(crate) type VarFn = Box<dyn Fn(&mut Compiler) -> Cx + Send + Sync>;

/// The built-in functions, variables and constants, Go's builtinFuncs,
/// builtinVars and skipped. Each module adds its own in its `register`.
#[derive(Default)]
pub(crate) struct Registry {
    pub funcs: HashMap<String, Bfn>,
    pub vars: HashMap<String, VarFn>,
    /// the namespaces whose constants only what OpenBar skips takes
    pub skipped: HashSet<&'static str>,
}

impl Registry {
    pub fn func(&mut self, name: impl Into<String>, f: Bfn) {
        self.funcs.insert(name.into(), f);
    }

    pub fn var(&mut self, name: impl Into<String>, f: impl Fn(&mut Compiler) -> Cx + Send + Sync + 'static) {
        self.vars.insert(name.into(), Box::new(f));
    }
}

pub(crate) fn registry() -> &'static Registry {
    static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
        let mut r = Registry::default();
        crate::decl::register(&mut r);
        crate::runtime::register(&mut r);
        crate::builtins::register(&mut r);
        crate::array::register(&mut r);
        crate::obj::register(&mut r);
        crate::strategy::register(&mut r);
        r
    });
    &REGISTRY
}

// ---- the compiler ----

pub(crate) type ScopeId = usize;
pub(crate) type VarId = usize;

pub(crate) struct Variable {
    pub k: VKind,
    /// a float buffer's, or a string's
    pub slot: usize,
    pub simple: bool,
    /// what the number it holds refers to
    pub r: Ref,
    pub tok: Token,
    /// The constant a global holds that is never assigned again, as GREEN =
    /// #089981: where it is used it is that constant, so that it can be an
    /// input's default or one of its options.
    pub konst: Option<Box<Cx>>,
    pub has_input_src: bool,
    pub input_src: usize,
    /// immutable top-level expression, for request.security
    pub init: Option<Arc<Expr>>,
}

impl Variable {
    pub fn new(k: VKind, slot: usize, tok: Token) -> Variable {
        Variable {
            k,
            slot,
            simple: false,
            r: Ref::default(),
            tok,
            konst: None,
            has_input_src: false,
            input_src: 0,
            init: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Scope {
    parent: Option<ScopeId>,
    vars: HashMap<Text, VarId>,
}

pub(crate) struct Compiler {
    pub s: Script,
    pub funcs: HashMap<Text, Arc<FuncS>>,
    /// by name, of each type they are of
    pub methods: HashMap<Text, Vec<Arc<FuncS>>>,
    pub types: HashMap<Text, Arc<Udt>>,
    pub enums: HashMap<Text, Arc<EnumT>>,
    /// the vars of numbers: what they hold lives on to the next bar
    pub held: Vec<VarId>,
    scopes: Vec<Scope>,
    pub vars: Vec<Variable>,
    pub global: ScopeId,
    /// functions being inlined
    pub depth: usize,
    /// blocks of if, for, switch and functions the code is in
    pub local: usize,
    /// loops the code is in
    pub loops: usize,
    /// and and or skip their right side when the left decides, as in version 6
    pub lazy: bool,
    pub hint: Text,
    pub version: i64,
    /// the names the script assigns with := and the like
    assigned: Option<HashSet<String>>,
    /// the scope around request.security, for its expression's compiler: see
    /// outer_name
    pub outer: Option<ScopeId>,
    pub pre_run: Vec<StmtFn>,
    pub in_outer: HashSet<Text>,
}

static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"//(?-u:\s)*@version(?-u:\s)*=(?-u:\s)*([0-9]+)").expect("version"));
static ASSIGN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([A-Za-z_][A-Za-z_0-9]*)(?-u:\s)*(?::=|\+=|-=|\*=|/=|%=)").expect("assign")
});

/// The stack compiling, and running, a script with long lines gets: the
/// parser, the compiler and its closures recurse as deep as a line nests.
/// Unoptimised frames are several times as large; the stack is only reserved.
pub(crate) const DEEP_STACK: usize = if cfg!(debug_assertions) { 1 << 30 } else { 256 << 20 };

/// Lines of more tokens than these take the deep stack to compile, and to run.
const DEEP_COMPILE: usize = 200;
const DEEP_RUN: usize = 500;

/// Runs f on a thread of its own with a deep stack, in this thread's language.
pub(crate) fn on_deep_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    let english = rb_lang::is_english();
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .stack_size(DEEP_STACK)
            .spawn_scoped(scope, move || {
                let _lang = rb_lang::scoped(if english { "en" } else { "zh" });
                f()
            })
            .expect("thread for a deep script");
        thread.join().unwrap_or_else(|p| std::panic::resume_unwind(p))
    })
}

/// Validates the source and keeps its public declarations available to the
/// indicator picker. The executable is compiled once on first use.
pub fn compile_lazy(src: &str) -> Result<Arc<Script>, Error> {
    Ok(Arc::new(compile_script(src)?.into_lazy()))
}

/// Reads a script.
pub fn compile(src: &str) -> Result<Arc<Script>, Error> {
    Ok(Arc::new(compile_script(src)?))
}

fn compile_script(src: &str) -> Result<Script, Error> {
    let ls = lines(src)?;
    let longest = ls.iter().map(|l| l.toks.len()).max().unwrap_or(0);
    let mut s = if longest > DEEP_COMPILE {
        on_deep_stack(move || compile_lines(src, ls))?
    } else {
        compile_lines(src, ls)?
    };
    s.deep = longest > DEEP_RUN;
    Ok(s)
}

fn compile_lines(src: &str, ls: Vec<Line>) -> Result<Script, Error> {
    let body = parse_lines(ls)?;
    let mut s = Script::new(src);
    if let Some(v) = VERSION_RE.captures(src) {
        s.version = v[1].parse().unwrap_or(i64::MAX);
    }
    let mut c = Compiler::new(s);
    for (name, f) in crate::decl::prelude_funcs() {
        c.funcs.insert(name.clone(), f.clone());
    }
    for st in &body {
        // functions and types can be used before they are defined
        match st {
            Stmt::Func(f) => {
                if f.method {
                    c.methods.entry(f.name.clone()).or_default().push(f.clone());
                } else {
                    c.funcs.insert(f.name.clone(), f.clone());
                }
            }
            Stmt::Type(ty) => {
                if c.types.contains_key(&ty.name) || c.enums.contains_key(&ty.name) {
                    return Err(err_at(&ty.t, tf!("类型 %s 已经定义过了", &*ty.name)));
                }
                c.types.insert(ty.name.clone(), Arc::new(Udt::new(ty.name.clone())));
            }
            Stmt::Enum(e) => c.declare_enum(e)?,
            _ => {}
        }
    }
    for st in &body {
        if let Stmt::Type(ty) = st {
            c.declare_type(ty)?;
        }
    }
    let global = c.global;
    let run = c.block(&body, global)?;
    if !c.s.declared {
        return Err(Error { start: 0, end: src.len().min(1), msg: t("缺少 indicator(\"名字\") 这一行") });
    }
    c.finish();
    let mut s = c.s;
    s.run = run;
    Ok(s)
}

impl Compiler {
    fn new(s: Script) -> Compiler {
        let version = s.version;
        Compiler {
            s,
            funcs: HashMap::new(),
            methods: HashMap::new(),
            types: HashMap::new(),
            enums: HashMap::new(),
            held: Vec::new(),
            scopes: vec![Scope::default()],
            vars: Vec::new(),
            global: 0,
            depth: 0,
            local: 0,
            loops: 0,
            lazy: version >= 6,
            hint: Text::default(),
            version,
            assigned: None,
            outer: None,
            pre_run: Vec::new(),
            in_outer: HashSet::new(),
        }
    }

    // ---- scopes ----

    pub fn new_scope(&mut self, parent: ScopeId) -> ScopeId {
        self.scopes.push(Scope { parent: Some(parent), vars: HashMap::new() });
        self.scopes.len() - 1
    }

    /// The variable name is in sc or one around it.
    pub fn find(&self, sc: ScopeId, name: &str) -> Option<VarId> {
        let mut at = Some(sc);
        while let Some(s) = at {
            let scope = &self.scopes[s];
            if let Some(&v) = scope.vars.get(name) {
                return Some(v);
            }
            at = scope.parent;
        }
        None
    }

    /// Whether sc itself declares name.
    pub fn declared_in(&self, sc: ScopeId, name: &str) -> bool {
        self.scopes[sc].vars.contains_key(name)
    }

    pub fn declare(&mut self, sc: ScopeId, name: Text, v: Variable) -> VarId {
        self.vars.push(v);
        let id = self.vars.len() - 1;
        self.scopes[sc].vars.insert(name, id);
        id
    }

    /// Go's `cc := &compiler{…}` for request.security: runs f with this
    /// compiler switched to build sub, its global scope new, reading the
    /// script around it through outer. Gives f's value, the sub script
    /// (finished, its run still to be set) and the statements to run before
    /// its expression.
    pub fn sub_compiler<T>(
        &mut self,
        sub: Script,
        outer: ScopeId,
        f: impl FnOnce(&mut Compiler) -> CResult<T>,
    ) -> CResult<(T, Script, Vec<StmtFn>)> {
        use std::mem::{replace, take};
        self.scopes.push(Scope::default());
        let global = self.scopes.len() - 1;
        let s = replace(&mut self.s, sub);
        let global = replace(&mut self.global, global);
        let outer = replace(&mut self.outer, Some(outer));
        let pre_run = take(&mut self.pre_run);
        let in_outer = take(&mut self.in_outer);
        let held = take(&mut self.held);
        let enums = take(&mut self.enums);
        let at = (take(&mut self.depth), take(&mut self.local), take(&mut self.loops), take(&mut self.hint));
        let out = f(self);
        if out.is_ok() {
            self.finish();
        }
        let sub = replace(&mut self.s, s);
        let run = replace(&mut self.pre_run, pre_run);
        self.global = global;
        self.outer = outer;
        self.in_outer = in_outer;
        self.held = held;
        self.enums = enums;
        (self.depth, self.local, self.loops, self.hint) = at;
        Ok((out?, sub, run))
    }

    /// The value of a closure of constants.
    pub fn fold(&self, f: &NumFn) -> f64 {
        f(&mut Machine::empty())
    }

    /// The text of a closure of constants.
    pub fn fold_text(&self, s: &StrFn) -> Text {
        s(&mut Machine::empty())
    }

    // ---- slots ----

    /// A direct plot statement runs on every bar, even when its value is na.
    fn direct_plot(&mut self, x: &Expr, v: &Cx) {
        if let Expr::Call(call) = x
            && &*call.func == "plot"
            && v.k == VKind::Plot
            && !self.s.plots[v.id].dynamic
        {
            self.s.uniform_plots[v.id] = true;
        }
    }

    /// Notes the var buffers whose arrays and objects live on.
    pub fn finish(&mut self) {
        for &id in &self.held {
            let v = &self.vars[id];
            if v.r.arr {
                self.s.arr_slots.push(v.slot);
            } else if &*v.r.obj == OBJ_POINT || self.types.contains_key(&v.r.obj) {
                self.s.obj_slots.push(v.slot);
            }
        }
    }

    pub fn previous_slot(&mut self) -> usize {
        self.slot(1, false)
    }

    pub fn new_local(&mut self, carry: bool) -> usize {
        if carry { self.slot(1, true) } else { self.slot(0, false) }
    }

    pub fn require_history(&mut self, slot: usize, off: &Cx) {
        let mut k = -1;
        if off.konst && off.kv >= 0.0 && off.kv < i64::MAX as f64 {
            k = off.kv as i64;
        }
        let prev = self.s.slots[slot].lookback;
        if prev >= 0 && (k < 0 || k > prev) {
            self.s.slots[slot].lookback = k;
        }
    }

    pub fn slot(&mut self, lookback: i64, carry: bool) -> usize {
        self.s.slots.push(SlotLayout { lookback, carry });
        self.s.slots.len() - 1
    }

    pub fn new_str(&mut self) -> usize {
        self.s.nstr += 1;
        self.s.nstr - 1
    }

    // ---- statements ----

    /// Compiles statements as statements.
    pub fn block(&mut self, body: &[Stmt], sc: ScopeId) -> CResult<Vec<StmtFn>> {
        let mut out = Vec::new();
        for st in body {
            if let Some(f) = self.stmt(st, sc)? {
                out.push(f);
            }
        }
        Ok(out)
    }

    /// Compiles a block whose last statement, an expression, is its value;
    /// without one it is na.
    pub fn block_value(&mut self, body: &[Stmt], sc: ScopeId) -> CResult<(Vec<StmtFn>, Cx)> {
        if body.is_empty() {
            return Ok((Vec::new(), na_x()));
        }
        let Some(Stmt::Expr(last)) = body.last() else {
            return Ok((self.block(body, sc)?, na_x()));
        };
        let mut ss = self.block(&body[..body.len() - 1], sc)?;
        let v = self.value(last, sc)?;
        if v.k == VKind::Void {
            // a call that gives nothing, as a.push(x): run for what it does
            ss.extend(v.effect());
            return Ok((ss, na_x()));
        }
        Ok((ss, v))
    }

    /// Compiles what a block ends with: an expression, or a tuple.
    pub fn value(&mut self, x: &Expr, sc: ScopeId) -> CResult {
        let Expr::Tuple(tu) = x else {
            return self.expr(x, sc);
        };
        let mut parts = Vec::with_capacity(tu.xs.len());
        let mut refs = Vec::with_capacity(tu.xs.len());
        for e in &tu.xs {
            let v = self.expr(e, sc)?;
            if v.k != VKind::Float {
                return Err(err_at(e.at(), t("[ ] 里只能放数值")));
            }
            parts.push(v.num());
            refs.push(v.r);
        }
        let mut out = tuple_x(parts.len(), move |m| parts.iter().map(|p| p(m)).collect());
        out.refs = refs;
        out.tok = tu.t.clone();
        Ok(out)
    }

    pub fn stmt(&mut self, st: &Stmt, sc: ScopeId) -> CResult<Option<StmtFn>> {
        let inner = self.local > 0 || self.depth > 0;
        match st {
            Stmt::Func(f) => {
                if inner {
                    return Err(err_at(&f.t, t("函数只能在最外层定义")));
                }
                Ok(None)
            }
            Stmt::Enum(e) => {
                if inner {
                    return Err(err_at(&e.t, t("enum 只能在最外层定义")));
                }
                Ok(None)
            }
            Stmt::Type(ty) => {
                if inner {
                    return Err(err_at(&ty.t, t("type 只能在最外层定义")));
                }
                self.define_type(ty, sc)?;
                Ok(None)
            }
            Stmt::Expr(x) => {
                let v = self.expr(x, sc)?;
                self.direct_plot(x, &v);
                Ok(v.effect())
            }
            Stmt::Decl(d) => self.decl(d, sc),
            Stmt::TupleDecl { t: tk, names, x } => {
                let v = self.value(x, sc)?;
                if v.k != VKind::Tuple {
                    return Err(err_at(tk, t("右边不是 [a, b] 这样的多个值")));
                }
                if v.n != names.len() {
                    return Err(err_at(tk, tf!("右边有 %d 个值，左边是 %d 个变量", v.n, names.len())));
                }
                let mut slots = Vec::with_capacity(names.len());
                for (i, n) in names.iter().enumerate() {
                    if &*n.text == "_" {
                        slots.push(None);
                        continue;
                    }
                    if self.declared_in(sc, &n.text) {
                        return Err(err_at(n, tf!("%s 已经声明过了，要改它的值请用 :=", &*n.text)));
                    }
                    let slot = self.new_local(false);
                    slots.push(Some(slot));
                    let mut var = Variable::new(VKind::Float, slot, n.clone());
                    if let Some(r) = v.refs.get(i) {
                        var.r = r.clone();
                    }
                    self.declare(sc, n.text.clone(), var);
                }
                let tu = v.tup();
                Ok(Some(Arc::new(move |m| {
                    let vals = tu(m);
                    for (i, s) in slots.iter().enumerate() {
                        if let Some(s) = *s {
                            m.regs[s] = vals[i];
                        }
                    }
                })))
            }
            Stmt::Assign(a) => self.assign(a, sc).map(Some),
            Stmt::For(f) => self.for_stmt(f, sc).map(Some),
            Stmt::ForIn(f) => self.for_in(f, sc).map(Some),
            Stmt::While { t: tk, cond, body } => {
                let cond = self.expr(cond, sc)?;
                if cond.k != VKind::Float {
                    return Err(err_at(tk, t("while 的条件要是真假值")));
                }
                self.local += 1;
                self.loops += 1;
                let inner = self.new_scope(sc);
                let body = self.block(body, inner);
                self.local -= 1;
                self.loops -= 1;
                let (body, cond) = (body?, cond.num());
                Ok(Some(Arc::new(move |m| {
                    let mut n = 0;
                    while truth(cond(m)) {
                        m.check_loop(n);
                        n += 1;
                        run_block(m, &body);
                        if m.jump == JUMP_BREAK {
                            m.jump = 0;
                            break;
                        }
                        m.jump = 0;
                    }
                })))
            }
            Stmt::Break(tk) | Stmt::Continue(tk) => {
                if self.loops == 0 {
                    return Err(err_at(tk, tf!("%s 只能用在循环里", &*tk.text)));
                }
                let j = if matches!(st, Stmt::Break(_)) { JUMP_BREAK } else { JUMP_CONTINUE };
                Ok(Some(Arc::new(move |m| m.jump = j)))
            }
        }
    }

    pub fn decl(&mut self, st: &DeclS, sc: ScopeId) -> CResult<Option<StmtFn>> {
        if &*st.name == "_" {
            // _ = f(): run for what it does, as often as written
            self.scopes[sc].vars.remove("_");
        }
        if self.declared_in(sc, &st.name) {
            return Err(err_at(&st.t, tf!("%s 已经声明过了，要改它的值请用 :=", &*st.name)));
        }
        self.hint = st.name.clone();
        let v = self.value(&st.x, sc);
        self.hint = Text::default();
        let mut v = v?;
        if !st.typ.is_empty() {
            let (r, str) = self.type_ref(&st.typ, &st.t)?;
            if str && is_na_x(&v) {
                v = str_x("");
            } else if r.arr && !v.r.arr && !is_na_x(&v) {
                return Err(err_at(&st.t, tf!("%s 是数组，右边也要是数组", &*st.name)));
            } else {
                v.r = r.or(&v.r);
            }
        }
        let var_mode = !st.mode.is_empty();
        let mut konst = None;
        let mut init_expr = None;
        if !var_mode && sc == self.global && !self.reassigned(&st.name) {
            init_expr = Some(st.x.clone());
            if v.konst && matches!(v.k, VKind::Float | VKind::Str) {
                konst = Some(Box::new(v.clone()));
            }
        }
        match v.k {
            VKind::Tuple => Err(err_at(&st.t, t("右边有好几个值，要写成 [a, b] = …"))),
            VKind::Void | VKind::Missing => Err(err_at(&st.t, t("右边没有值"))),
            VKind::Plot | VKind::Hline => {
                // p = plot(…), for fill: the name stands for the plot
                self.direct_plot(&st.x, &v);
                self.declare(sc, st.name.clone(), Variable::new(v.k, v.id, st.t.clone()));
                let f = v.num();
                Ok(Some(Arc::new(move |m| {
                    f(m);
                })))
            }
            VKind::Str => {
                let slot = self.new_str();
                let mut var = Variable::new(VKind::Str, slot, st.t.clone());
                var.simple = v.simple && !var_mode;
                var.konst = konst;
                var.init = init_expr;
                self.declare(sc, st.name.clone(), var);
                let s = v.text();
                if var_mode {
                    let init = self.new_local(true);
                    return Ok(Some(Arc::new(move |m| {
                        if m.regs[init] != 1.0 {
                            m.regs[init] = 1.0;
                            m.strs[slot] = s(m);
                        }
                    })));
                }
                Ok(Some(Arc::new(move |m| m.strs[slot] = s(m))))
            }
            VKind::Float => {
                let slot = self.new_local(var_mode);
                let mut var = Variable::new(VKind::Float, slot, st.t.clone());
                var.simple = v.simple && !var_mode;
                var.r = v.r.clone();
                var.konst = konst;
                var.has_input_src = v.has_input_src && !var_mode;
                var.input_src = v.input_src;
                var.init = init_expr;
                let id = self.declare(sc, st.name.clone(), var);
                let f = v.num();
                if var_mode {
                    self.held.push(id);
                    let init = self.new_local(true);
                    return Ok(Some(Arc::new(move |m| {
                        if m.regs[init] != 1.0 {
                            m.regs[init] = 1.0;
                            m.regs[slot] = f(m);
                        }
                    })));
                }
                Ok(Some(Arc::new(move |m| m.regs[slot] = f(m))))
            }
        }
    }

    fn assign(&mut self, st: &AssignS, sc: ScopeId) -> CResult<StmtFn> {
        let found = self.find(sc, &st.name);
        if found.is_none()
            && let Some((head, path)) = st.name.split_once('.')
            && self.find(sc, head).is_some()
        {
            return self.assign_field(st, head, path, sc);
        }
        let Some(id) = found else {
            if is_builtin_name(&st.name) {
                return Err(err_at(&st.t, tf!("%s 是内置的，不能改", &*st.name)));
            }
            return Err(err_at(&st.t, tf!("%s 还没声明，第一次给值要用 =", &*st.name)));
        };
        if matches!(self.vars[id].k, VKind::Plot | VKind::Hline) {
            return Err(err_at(&st.t, tf!("%s 是 plot/hline，不能改", &*st.name)));
        }
        let mut v = self.value(&st.x, sc)?;
        self.vars[id].simple = false;
        let slot = self.vars[id].slot;
        if self.vars[id].k == VKind::Str {
            if v.k != VKind::Str {
                if is_na_x(&v) {
                    v = str_x("");
                } else {
                    return Err(err_at(&st.t, tf!("%s 是文字，不能换成数值", &*st.name)));
                }
            }
            let s = v.text();
            return match &*st.op {
                ":=" => Ok(Arc::new(move |m| m.strs[slot] = s(m))),
                "+=" => Ok(Arc::new(move |m| {
                    let add = s(m);
                    m.strs[slot] = concat(&m.strs[slot], &add);
                })),
                _ => Err(err_at(&st.t, t("文字只能用 := 和 +="))),
            };
        }
        if v.k != VKind::Float {
            return Err(err_at(&st.t, tf!("%s 是数值，右边也要是数值", &*st.name)));
        }
        let arr = self.vars[id].r.arr;
        if arr != v.r.arr && !is_na_x(&v) || arr && &*st.op != ":=" {
            if arr {
                return Err(err_at(&st.t, tf!("%s 是数组，只能用 := 换成另一个数组", &*st.name)));
            }
            return Err(err_at(&st.t, tf!("%s 是数值，不能换成数组", &*st.name)));
        }
        self.vars[id].r = self.vars[id].r.or(&v.r);
        let f = v.num();
        if &*st.op == ":=" {
            return Ok(Arc::new(move |m| m.regs[slot] = f(m)));
        }
        let op = arith(&st.op[..1]).expect("assignment operator");
        Ok(Arc::new(move |m| {
            let x = f(m);
            m.regs[slot] = op(m.regs[slot], x);
        }))
    }

    fn for_stmt(&mut self, st: &ForS, sc: ScopeId) -> CResult<StmtFn> {
        let from = self.expr(&st.from, sc)?;
        let to = self.expr(&st.to, sc)?;
        let by = match &st.by {
            Some(x) => Some(self.expr(x, sc)?),
            None => None,
        };
        if from.k != VKind::Float || to.k != VKind::Float || by.as_ref().is_some_and(|b| b.k != VKind::Float) {
            return Err(err_at(&st.t, t("for 的起止要是数")));
        }
        let inner = self.new_scope(sc);
        let slot = self.new_local(false);
        self.declare(inner, st.v.clone(), Variable::new(VKind::Float, slot, st.t.clone()));
        self.local += 1;
        self.loops += 1;
        let body = self.block(&st.body, inner);
        self.local -= 1;
        self.loops -= 1;
        let body = body?;
        let (from, to, by) = (from.num(), to.num(), by.and_then(|b| b.f));
        Ok(Arc::new(move |m| {
            let (a, b) = (from(m), to(m));
            if a.is_nan() || b.is_nan() {
                return;
            }
            let mut step = 1.0;
            if let Some(by) = &by {
                step = by(m).abs();
            }
            if step == 0.0 || step.is_nan() {
                return;
            }
            if b < a {
                step = -step;
            }
            let mut n = 0;
            let mut v = a;
            while step > 0.0 && v <= b || step < 0.0 && v >= b {
                m.check_loop(n);
                n += 1;
                m.regs[slot] = v;
                run_block(m, &body);
                if m.jump == JUMP_BREAK {
                    m.jump = 0;
                    break;
                }
                m.jump = 0;
                v += step;
            }
        }))
    }

    // ---- expressions ----

    /// Compiles an expression that gives one value.
    pub fn expr(&mut self, x: &Expr, sc: ScopeId) -> CResult {
        let mut v = self.expr1(x, sc)?;
        if v.tok.end == 0 {
            v.tok = x.at().clone();
        }
        Ok(v)
    }

    fn expr1(&mut self, x: &Expr, sc: ScopeId) -> CResult {
        match x {
            Expr::Num(tk) => Ok(konst_x(tk.num)),
            Expr::Str(tk) => Ok(str_x(tk.text.clone())),
            Expr::Color(tk) => {
                let mut v = konst_x(parse_color(&tk.text));
                v.lit = "color";
                Ok(v)
            }
            Expr::Bool(_, b) => {
                let mut v = konst_x(bool_f(*b));
                v.lit = "bool";
                Ok(v)
            }
            Expr::Na(_) => Ok(na_x()),
            Expr::Name(tk) => self.name(tk, sc),
            Expr::Call(call) => self.call(call, sc),
            Expr::Index { t: tk, x, off } => self.index(tk, x, off, sc),
            Expr::Unary { t: tk, op, x } => {
                let v = self.expr(x, sc)?;
                if v.k != VKind::Float {
                    return Err(err_at(tk, tf!("%s 只能用在数值上", &**op)));
                }
                let f = v.num();
                let mut out = match &**op {
                    "-" => num_x(move |m| -f(m)),
                    "+" => v.clone(),
                    _ => num_x(move |m| {
                        let a = f(m);
                        if a.is_nan() { f64::NAN } else { bool_f(!truth(a)) }
                    }),
                };
                out.simple = v.simple;
                if v.konst {
                    return Ok(konst_x(self.fold(&out.num())));
                }
                Ok(out)
            }
            Expr::Binary { t: tk, op, l, r } => self.binary(tk, op, l, r, sc),
            Expr::Ternary { t: tk, c, a, b } => {
                let cond = self.expr(c, sc)?;
                let a = self.expr(a, sc)?;
                let b = self.expr(b, sc)?;
                let (a, b) = unify(a, b, tk)?;
                let simple = cond.simple && a.simple && b.simple;
                let cond = cond.num();
                if a.k == VKind::Str {
                    let (a, b) = (a.text(), b.text());
                    let mut out = text_x(move |m| if truth(cond(m)) { a(m) } else { b(m) });
                    out.simple = simple;
                    return Ok(out);
                }
                let r = a.r.or(&b.r);
                let (a, b) = (a.num(), b.num());
                let mut out = num_x(move |m| if truth(cond(m)) { a(m) } else { b(m) });
                out.simple = simple;
                out.r = r;
                Ok(out)
            }
            Expr::Tuple(tu) => Err(err_at(&tu.t, t("[a, b] 只能写在函数的最后一行，当返回值"))),
            Expr::If(ix) => self.if_expr(ix, sc),
            Expr::Switch(sw) => self.switch_expr(sw, sc),
            Expr::Field { t: tk, x, name } => {
                let recv = self.expr(x, sc)?;
                self.fields(recv, name, tk)
            }
        }
    }

    fn binary(&mut self, tk: &Token, op: &str, l: &Expr, r: &Expr, sc: ScopeId) -> CResult {
        let l = self.expr(l, sc)?;
        let r = self.expr(r, sc)?;
        let simple = l.simple && r.simple;
        if l.k == VKind::Str || r.k == VKind::Str {
            if l.k != r.k {
                return Err(err_at(tk, tf!("文字和数值不能直接 %s，数值请先用 str.tostring() 转成文字", op)));
            }
            let (a, b) = (l.text(), r.text());
            let mut out = match op {
                "+" => text_x(move |m| {
                    let x = a(m);
                    let y = b(m);
                    concat(&x, &y)
                }),
                "==" => num_x(move |m| bool_f(a(m) == b(m))),
                "!=" => num_x(move |m| bool_f(a(m) != b(m))),
                _ => return Err(err_at(tk, tf!("文字不能用 %s", op))),
            };
            out.simple = simple;
            if l.konst && r.konst {
                return Ok(if out.k == VKind::Str {
                    str_x(self.fold_text(&out.text()))
                } else {
                    konst_x(self.fold(&out.num()))
                });
            }
            return Ok(out);
        }
        if l.k != VKind::Float || r.k != VKind::Float {
            return Err(err_at(tk, tf!("%s 两边要是数值", op)));
        }
        let (a, b) = (l.num(), r.num());
        // One closure an operator: the hot path makes no second choice.
        macro_rules! num {
            (|$x:ident, $y:ident| $body:expr) => {
                num_x(move |m| {
                    let $x = a(m);
                    let $y = b(m);
                    $body
                })
            };
        }
        // na is equal to na only.
        macro_rules! compare {
            (|$x:ident, $y:ident| $body:expr, $na:expr) => {
                num!(|$x, $y| if $x.is_nan() || $y.is_nan() { bool_f($na($x, $y)) } else { bool_f($body) })
            };
        }
        let mut out = match op {
            "+" => num!(|x, y| x + y),
            "-" => num!(|x, y| x - y),
            "*" => num!(|x, y| x * y),
            "/" => num!(|x, y| div(x, y)),
            "%" => num!(|x, y| rem(x, y)),
            "==" => compare!(|x, y| x == y, |x: f64, y: f64| x.is_nan() && y.is_nan()),
            "!=" => compare!(|x, y| x != y, |x: f64, y: f64| x.is_nan() != y.is_nan()),
            "<" => compare!(|x, y| x < y, |_, _| false),
            ">" => compare!(|x, y| x > y, |_, _| false),
            "<=" => compare!(|x, y| x <= y, |_, _| false),
            ">=" => compare!(|x, y| x >= y, |_, _| false),
            "and" if self.lazy => num_x(move |m| bool_f(truth(a(m)) && truth(b(m)))),
            "or" if self.lazy => num_x(move |m| bool_f(truth(a(m)) || truth(b(m)))),
            "and" => num!(|x, y| bool_f(truth(x) && truth(y))),
            "or" => num!(|x, y| bool_f(truth(x) || truth(y))),
            _ => return Err(err_at(tk, tf!("不认识运算符 %s", op))),
        };
        out.simple = simple;
        if l.konst && r.konst {
            return Ok(konst_x(self.fold(&out.num())));
        }
        Ok(out)
    }

    fn if_expr(&mut self, x: &IfX, sc: ScopeId) -> CResult {
        let mut conds = Vec::with_capacity(x.conds.len());
        let mut blocks = Vec::with_capacity(x.conds.len());
        let mut vals = Vec::with_capacity(x.conds.len());
        self.local += 1;
        for (i, ce) in x.conds.iter().enumerate() {
            let cond = self.expr(ce, sc)?;
            if cond.k != VKind::Float {
                return Err(err_at(ce.at(), t("if 的条件要是真假值")));
            }
            conds.push(cond.num());
            let inner = self.new_scope(sc);
            let (b, v) = self.block_value(&x.blocks[i], inner)?;
            blocks.push(b);
            vals.push(v);
        }
        let (mut els, mut ev) = (Vec::new(), na_x());
        if let Some(body) = &x.els {
            let inner = self.new_scope(sc);
            (els, ev) = self.block_value(body, inner)?;
        }
        self.local -= 1;
        let test: Test = Arc::new(move |m: &mut Machine| {
            for (i, c) in conds.iter().enumerate() {
                if truth(c(m)) {
                    return Some(i);
                }
            }
            None
        });
        branches(&x.t, blocks, vals, els, ev, test)
    }

    fn switch_expr(&mut self, x: &SwitchX, sc: ScopeId) -> CResult {
        let subject = match &x.subject {
            Some(e) => Some(self.expr(e, sc)?),
            None => None,
        };
        self.local += 1;
        let mut conds = Vec::new();
        let mut blocks = Vec::new();
        let mut vals = Vec::new();
        let (mut els, mut ev) = (Vec::new(), na_x());
        for cs in &x.cases {
            let inner = self.new_scope(sc);
            let (ss, v) = self.block_value(&cs.body, inner)?;
            let Some(mx) = &cs.matches else {
                (els, ev) = (ss, v);
                continue;
            };
            let mt = self.expr(mx, sc)?;
            if subject.as_ref().is_some_and(|s| mt.k != s.k) {
                return Err(err_at(mx.at(), t("这个分支和 switch 的值不是一类")));
            }
            conds.push(mt);
            blocks.push(ss);
            vals.push(v);
        }
        self.local -= 1;
        // The subject is worked out again for each case it is compared with.
        let test: Test = match subject {
            None => {
                let conds: Vec<NumFn> = conds.iter().map(Cx::num).collect();
                Arc::new(move |m: &mut Machine| {
                    for (i, c) in conds.iter().enumerate() {
                        if truth(c(m)) {
                            return Some(i);
                        }
                    }
                    None
                })
            }
            Some(s) if s.k == VKind::Str => {
                let (s, conds) = (s.text(), conds.iter().map(Cx::text).collect::<Vec<_>>());
                Arc::new(move |m: &mut Machine| {
                    for (i, c) in conds.iter().enumerate() {
                        if s(m) == c(m) {
                            return Some(i);
                        }
                    }
                    None
                })
            }
            Some(s) => {
                let (s, conds) = (s.num(), conds.iter().map(Cx::num).collect::<Vec<_>>());
                Arc::new(move |m: &mut Machine| {
                    for (i, c) in conds.iter().enumerate() {
                        let v = s(m);
                        if v == c(m) {
                            return Some(i);
                        }
                    }
                    None
                })
            }
        };
        branches(&x.t, blocks, vals, els, ev, test)
    }

    /// x[k], x's value k bars back.
    fn index(&mut self, tk: &Token, x: &Expr, off: &Expr, sc: ScopeId) -> CResult {
        let base = self.expr(x, sc)?;
        let off = self.expr(off, sc)?;
        if off.k != VKind::Float {
            return Err(err_at(tk, t("[ ] 里要是数字")));
        }
        if base.k != VKind::Float {
            return Err(err_at(tk, t("只有数值能取历史值 [ ]")));
        }
        if off.konst && off.kv < 0.0 {
            return Err(err_at(tk, t("历史引用不能是负数")));
        }
        let mut hist = base.hist.clone();
        if base.hist_slot > 0 {
            self.require_history(base.hist_slot - 1, &off);
        }
        if base.konst {
            // a constant was the same on every bar before
            let kv = base.kv;
            hist = Some(Arc::new(move |m: &mut Machine, k: i64| if k > m.i as i64 { f64::NAN } else { kv }));
        }
        let hist = match hist {
            Some(h) => h,
            None => {
                // kept as it is worked out
                let buf = self.new_local(false);
                self.require_history(buf, &off);
                let eval = base.num();
                Arc::new(move |m: &mut Machine, k: i64| {
                    m.regs[buf] = eval(m);
                    if k > m.i as i64 { f64::NAN } else { m.history(buf, k) }
                }) as HistFn
            }
        };
        let k_of = off.num();
        let mut out = num_x(move |m| {
            let k = k_of(m);
            if k.is_nan() || k < 0.0 {
                return f64::NAN;
            }
            hist(m, k as i64)
        });
        out.r = base.r;
        out.past = off.konst && off.kv >= 1.0 && !off.kv.is_infinite();
        Ok(out)
    }

    pub fn name(&mut self, tk: &Token, sc: ScopeId) -> CResult {
        if let Some(id) = self.find(sc, &tk.text) {
            let v = &self.vars[id];
            if let Some(k) = &v.konst {
                let mut k = (**k).clone();
                k.tok = tk.clone();
                return Ok(k);
            }
            let slot = v.slot;
            return Ok(match v.k {
                VKind::Str => {
                    let mut out = text_x(move |m| m.strs[slot].clone());
                    out.simple = v.simple;
                    out
                }
                VKind::Plot | VKind::Hline => Cx { k: v.k, id: slot, ..Cx::default() },
                _ => {
                    let mut out = num_x(move |m| m.regs[slot]);
                    out.simple = v.simple;
                    out.r = v.r.clone();
                    out.hist_slot = slot + 1;
                    out.hist = Some(buf_hist(slot));
                    out
                }
            });
        }
        if let Some(v) = self.outer_name(tk)? {
            return Ok(v);
        }
        let reg = registry();
        if let Some(b) = reg.vars.get(&*tk.text) {
            match &*tk.text {
                "last_bar_index" | "last_bar_time" => self.s.global_tail = true,
                "barstate.islastconfirmedhistory" => self.s.last_history = true,
                _ => {}
            }
            return Ok(b(self));
        }
        if self.version < 5
            && let Some(b) = reg.vars.get(&format!("ta.{}", tk.text))
        {
            return Ok(b(self)); // version 4's names
        }
        if self.funcs.contains_key(&tk.text) {
            return Err(err_at(tk, tf!("%s 是函数，要加括号调用", &*tk.text)));
        }
        if let Some((head, path)) = tk.text.split_once('.') {
            if self.find(sc, head).is_some() {
                // p.price
                let recv = self.name(&head_token(head, tk), sc)?;
                return self.fields(recv, path, tk);
            }
            if let Some(e) = self.enums.get(head) {
                // tz.utc
                return e.value(path, tk);
            }
            if reg.skipped.contains(head) {
                return Ok(na_x()); // a constant of what OpenBar skips
            }
        }
        Err(err_at(tk, tf!("不认识 %s", &*tk.text)))
    }

    /// Whether the script assigns name again anywhere, with := or += and the
    /// like: read off its text, a match in a comment or of a field of the same
    /// name only keeping a global from being a constant.
    pub fn reassigned(&mut self, name: &str) -> bool {
        let src = &self.s.src;
        self.assigned
            .get_or_insert_with(|| ASSIGN_RE.captures_iter(src).map(|m| m[1].to_owned()).collect())
            .contains(name)
    }

    /// The method name of recv: a.push(x) is array.push(a, x), l.delete() is
    /// line.delete(l), p.update() one of the script's own, and p.ln.delete()
    /// line.delete(p.ln).
    pub fn method(&mut self, mut recv: Cx, name: &str, x: &CallX, sc: ScopeId) -> CResult {
        let mut name = name;
        if let Some(i) = name.rfind('.') {
            recv = self.fields(recv, &name[..i], &x.t)?;
            name = &name[i + 1..];
        }
        if let Some(f) = self.user_method(name, &recv, x) {
            return self.inline(&f, x, sc, Some(recv));
        }
        if !recv.r.arr
            && let Some(kind) = obj_methods().get(&*recv.r.obj)
            && !kind.contains_key(name)
            && self.methods.get(name).is_some_and(|m| !m.is_empty())
        {
            return Err(err_at(&x.t, tf!("方法 %s 的参数和它的定义对不上", name)));
        }
        if recv.k != VKind::Float {
            return Ok(na_x());
        }
        if let Some(u) = self.types.get(&recv.r.obj).cloned() {
            return self.udt_call(&u, name, Some(recv), x, sc);
        }
        if recv.r.arr {
            return match recv.r.coll {
                COLL_MAP => self.map_call(name, Some(recv), x, sc),
                COLL_MATRIX => self.matrix_call(name, Some(recv), x, sc),
                _ => self.array_call(name, Some(recv), x, sc),
            };
        }
        let raw = self.raw_args(x, sc)?;
        // recv is worked out once, before the method: it is read twice when
        // its kind shows only as it runs, and keep.shift() must shift once.
        let slot = self.new_local(false);
        let eval = recv.num();
        let mut once = recv.clone();
        once.f = Some(Arc::new(move |m| m.regs[slot]));
        once.hist = None;
        once.konst = false;
        let mut out = if &*recv.r.obj == OBJ_POINT {
            let mut args = vec![obj::Argv { name: Text::default(), v: once }];
            args.extend(raw);
            self.point_call(name, args, &x.t)?
        } else {
            self.obj_call(&recv.r.obj, name, Some(once), raw, &x.t)?
        };
        if out.konst {
            return Ok(out);
        }
        if let Some(s) = out.s.take() {
            let eval = eval.clone();
            out.s = Some(Arc::new(move |m| {
                m.regs[slot] = eval(m);
                s(m)
            }));
        }
        if let Some(f) = out.f.take() {
            out.f = Some(Arc::new(move |m| {
                m.regs[slot] = eval(m);
                f(m)
            }));
        }
        Ok(out)
    }

    /// A call of one of the script's functions, or a built-in one.
    pub fn call(&mut self, x: &CallX, sc: ScopeId) -> CResult {
        if let Some(recv) = &x.recv {
            // lines.shift().delete()
            let recv = self.expr(recv, sc)?;
            return self.method(recv, &x.func, x, sc);
        }
        let func: &str = &x.func;
        if let Some(f) = self.funcs.get(func).cloned() {
            return self.inline(&f, x, sc, None);
        }
        if func == "request.security" || func == "security" && self.version < 5 {
            return self.security(x, sc);
        }
        let (ns, name, dotted) = match func.split_once('.') {
            Some((ns, name)) => (ns, name, true),
            None => (func, "", false),
        };
        // a.push(x), l.delete()
        if dotted
            && (self.find(sc, ns).is_some() || self.outer.is_some_and(|o| self.find(o, ns).is_some()))
            && !shadowed_call(ns, name, x)
        {
            let recv = self.name(&head_token(ns, &x.t), sc)?;
            return self.method(recv, name, x, sc);
        }
        let reg = registry();
        if dotted {
            let mut i = func.rfind('.').unwrap_or(0);
            while i > ns.len() {
                if let Some(b) = reg.vars.get(&func[..i]) {
                    let recv = b(self);
                    return self.method(recv, &func[i + 1..], x, sc);
                }
                i = func[..i].rfind('.').unwrap_or(0);
            }
        }
        if dotted && let Some(u) = self.types.get(ns).cloned() {
            return self.udt_call(&u, name, None, x, sc); // pivot.new(…)
        }
        if DRAWING_KINDS.contains(&func) || func == OBJ_POINT {
            // line(na), chart.point(na): a cast
            let raw = self.raw_args(x, sc)?;
            if raw.len() != 1 || raw[0].v.k != VKind::Float {
                return Err(err_at(&x.t, tf!("%s(…) 要一个参数，如 %s(na)", func, func)));
            }
            let mut v = raw.into_iter().next().map(|a| a.v).unwrap_or_default();
            v.r.obj = func.into();
            return Ok(v);
        }
        match ns {
            "label" | "line" | "box" | "linefill" | "polyline" | "table" => {
                let raw = self.raw_args(x, sc)?;
                return self.obj_call(ns, name, None, raw, &x.t);
            }
            "chart" => {
                if let Some(pn) = name.strip_prefix("point.") {
                    let raw = self.raw_args(x, sc)?;
                    return self.point_call(pn, raw, &x.t);
                }
                self.warn(&x.t, tf!("OpenBar 还不画 %s，会被跳过", func));
                return Ok(na_x());
            }
            "fill" if !dotted => {
                if self.local > 0 || self.depth > 0 {
                    return Err(err_at(&x.t, tf!("%s 只能写在最外层，不能放在 if、for 或函数里", func)));
                }
                return self.compile_fill(x, sc);
            }
            "request" => return Err(err_at(&x.t, tf!("OpenBar 还不支持 %s", func))),
            "array" => return self.array_call(name, None, x, sc),
            "map" => return self.map_call(name, None, x, sc),
            "matrix" => return self.matrix_call(name, None, x, sc),
            _ => {}
        }
        let mut b = reg.funcs.get(func);
        if b.is_none() && self.version < 5 {
            b = ["ta.", "math.", "input.", "str."].iter().find_map(|pre| reg.funcs.get(&format!("{pre}{func}")));
            if b.is_none() {
                b = V4_INPUTS.iter().find(|(old, _)| *old == func).and_then(|(_, new)| reg.funcs.get(*new));
            }
        }
        let Some(b) = b else {
            return match func {
                "library" => Err(err_at(&x.t, tf!("这是%s脚本，OpenBar 只跑指标和策略", t("库")))),
                "max_bars_back" => Ok(nothing()),
                _ => Err(err_at(&x.t, tf!("OpenBar 不认识函数 %s", func))),
            };
        };
        let mut args = self.args(x, &b.params, sc)?;
        for (i, p) in b.params.iter().enumerate() {
            // plotshape(style = shape.circle): the shape's number
            if ENUM_PARAMS.contains(p) {
                args[i] = enum_num(&args[i]);
            }
        }
        if b.global && (self.local > 0 || self.depth > 0) {
            return Err(err_at(&x.t, tf!("%s 只能写在最外层，不能放在 if、for 或函数里", func)));
        }
        let mut v = (b.compile)(self, &args, x)?;
        if b.pure {
            v.simple = true;
            let mut konst = true;
            for a in args.iter().filter(|a| a.k != VKind::Missing) {
                v.simple = v.simple && a.simple;
                konst = konst && a.konst;
            }
            if konst && v.k == VKind::Float && v.f.is_some() {
                let mut k = konst_x(self.fold(&v.num()));
                k.lit = v.lit; // input(color.new(#ff5b00, 80)) is a color input
                return Ok(k);
            }
        }
        Ok(v)
    }

    /// Lines up a call's arguments with params, by place, then by name.
    pub fn args(&mut self, x: &CallX, params: &[&str], sc: ScopeId) -> CResult<Vec<Cx>> {
        let mut params: Vec<&str> = params.to_vec();
        let mut out: Vec<Cx> = params.iter().map(|_| missing()).collect();
        let mut named = false;
        let mut transp = missing();
        for (i, a) in x.args.iter().enumerate() {
            let mut at = i;
            if !a.name.is_empty() {
                named = true;
                let found = params.iter().rposition(|p| *p == &*a.name);
                if found.is_none() && &*a.name == "transp" {
                    transp = self.expr(&a.x, sc)?;
                    continue;
                }
                let Some(j) = found else {
                    if ignored_arg(&a.name) {
                        continue;
                    }
                    return Err(err_at(&a.t, tf!("%s 没有叫 %s 的参数", &*x.func, &*a.name)));
                };
                at = j;
            } else if named {
                return Err(err_at(&a.t, t("带名字的参数后面不能再跟不带名字的")));
            }
            if at >= params.len() {
                if variadic(&params) {
                    params.push(params[params.len() - 1]);
                    out.push(missing());
                } else {
                    return Err(err_at(&a.t, tf!("%s 最多 %d 个参数", &*x.func, params.len())));
                }
            }
            if matches!(a.x, Expr::Tuple(_)) && params[at] == "options" {
                // read as it is written, by the input
                out[at] = Cx { k: VKind::Void, tok: a.x.at().clone(), ..Cx::default() };
                continue;
            }
            let h = self.hint.clone();
            if at > 0 {
                self.hint = Text::default();
            }
            let v = self.expr(&a.x, sc);
            self.hint = h;
            let mut v = v?;
            v.tok = a.x.at().clone();
            out[at] = v;
        }
        crate::decl::fold_transp(self, &params, &mut out, &transp);
        Ok(out)
    }

    /// Compiles a call of the script's own function f where it is called: what
    /// it keeps, as a moving average in it, is this call's own. A method's is
    /// called on recv, its first parameter.
    pub fn inline(&mut self, f: &FuncS, x: &CallX, sc: ScopeId, recv: Option<Cx>) -> CResult {
        if self.depth > 24 {
            return Err(err_at(&x.t, tf!("函数 %s 调用自己，OpenBar 不支持递归", &*f.name)));
        }
        let params: Vec<&str> = f.params.iter().map(|p| &*p.t.text).collect();
        let args = match recv {
            Some(recv) => {
                let mut args = self.args(x, &params[1..], sc)?;
                args.insert(0, recv);
                args
            }
            None => self.args(x, &params, sc)?,
        };
        let global = self.global;
        let inner = self.new_scope(global);
        let mut binds: Vec<Bind> = Vec::with_capacity(args.len());
        for (i, mut a) in args.into_iter().enumerate() {
            if a.k == VKind::Missing {
                let Some(def) = &f.params[i].def else {
                    return Err(err_at(&x.t, tf!("调用 %s 少了参数 %s", &*f.name, params[i])));
                };
                a = self.expr(def, global)?;
            }
            if !f.params[i].typ.is_empty() {
                // pivot p = na: p is a pivot
                let (r, str) = self.type_ref(&f.params[i].typ, &f.params[i].t)?;
                if str && is_na_x(&a) {
                    a = str_x("");
                } else if a.k == VKind::Float {
                    a.r = r.or(&a.r);
                }
            }
            // A constant given, as tf in levels('D'), is that constant in the
            // body but where the body assigns it again.
            let konst = (a.konst && !self.reassigned(params[i])).then(|| Box::new(a.clone()));
            let (k, slot) = match a.k {
                VKind::Str => {
                    let slot = self.new_str();
                    binds.push(Bind::Str(slot, a.text()));
                    (VKind::Str, slot)
                }
                VKind::Float => {
                    let slot = self.new_local(false);
                    binds.push(Bind::Num(slot, a.num()));
                    (VKind::Float, slot)
                }
                _ => return Err(err_at(&a.tok, t("这个参数要是数值或文字"))),
            };
            let mut var = Variable::new(k, slot, Token::default());
            var.simple = a.simple;
            var.konst = konst;
            if k == VKind::Float {
                var.r = a.r.clone();
            }
            self.declare(inner, params[i].into(), var);
        }
        self.depth += 1;
        self.local += 1;
        let body = self.block_value(&f.body, inner);
        self.depth -= 1;
        self.local -= 1;
        let (ss, v) = body?;
        let setup = move |m: &mut Machine| {
            for b in &binds {
                match b {
                    Bind::Str(slot, s) => m.strs[*slot] = s(m),
                    Bind::Num(slot, f) => m.regs[*slot] = f(m),
                }
            }
            run_block(m, &ss);
        };
        Ok(match v.k {
            VKind::Str => {
                let s = v.text();
                text_x(move |m| {
                    setup(m);
                    s(m)
                })
            }
            VKind::Tuple => {
                let tu = v.tup();
                let mut out = tuple_x(v.n, move |m| {
                    setup(m);
                    tu(m)
                });
                out.refs = v.refs;
                out
            }
            VKind::Float => {
                let f = v.num();
                let mut out = num_x(move |m| {
                    setup(m);
                    f(m)
                });
                out.r = v.r;
                out
            }
            _ => void_x(setup),
        })
    }

    /// Notes what OpenBar skips, once each.
    pub fn warn(&mut self, tk: &Token, msg: String) {
        let e = err_at(tk, msg);
        if !self.s.warnings.iter().any(|w| w.msg == e.msg) {
            self.s.warnings.push(e);
        }
    }
}

enum Bind {
    Num(usize, NumFn),
    Str(usize, StrFn),
}

pub(crate) const JUMP_BREAK: u8 = 1;
pub(crate) const JUMP_CONTINUE: u8 = 2;

pub(crate) fn run_block(m: &mut Machine, ss: &[StmtFn]) {
    for s in ss {
        s(m);
        if m.jump != 0 {
            return;
        }
    }
}

/// Whether a value counts as true: neither 0 nor na.
pub(crate) fn truth(v: f64) -> bool {
    v != 0.0 && !v.is_nan()
}

pub(crate) fn bool_f(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

pub(crate) fn concat(a: &str, b: &str) -> Text {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a);
    s.push_str(b);
    s.into()
}

fn div(a: f64, b: f64) -> f64 {
    if b == 0.0 { f64::NAN } else { a / b }
}

fn rem(a: f64, b: f64) -> f64 {
    // Rust's % on floats is fmod, as Go's math.Mod.
    if b == 0.0 { f64::NAN } else { a % b }
}

pub(crate) fn arith(op: &str) -> Option<fn(f64, f64) -> f64> {
    Some(match op {
        "+" => |a, b| a + b,
        "-" => |a, b| a - b,
        "*" => |a, b| a * b,
        "/" => div,
        "%" => rem,
        _ => return None,
    })
}

/// Makes a and b the same kind, na taking the other's.
fn unify(mut a: Cx, mut b: Cx, tk: &Token) -> CResult<(Cx, Cx)> {
    if a.k == b.k {
    } else if a.k == VKind::Str && is_na_x(&b) {
        b = str_x("");
    } else if b.k == VKind::Str && is_na_x(&a) {
        a = str_x("");
    } else {
        return Err(err_at(tk, t("两边的值不是一类（一边是文字，一边是数值）")));
    }
    if a.k != VKind::Float && a.k != VKind::Str {
        return Err(err_at(tk, t("这里只能是数值或文字")));
    }
    Ok((a, b))
}

/// Which branch is taken.
type Test = Arc<dyn Fn(&mut Machine) -> Option<usize> + Send + Sync>;

/// The value of the block test picks, else els's.
fn branches(tk: &Token, blocks: Vec<Vec<StmtFn>>, vals: Vec<Cx>, els: Vec<StmtFn>, ev: Cx, test: Test) -> CResult {
    let mut k = ev.k;
    for v in &vals {
        if v.k == VKind::Str {
            k = VKind::Str;
        } else if v.k == VKind::Tuple {
            k = VKind::Tuple;
        }
    }
    // The values of the branches, the else one's last.
    let mut all = vals;
    all.push(ev);
    for v in &mut all {
        if v.k == k {
        } else if k == VKind::Str && is_na_x(v) {
            *v = str_x("");
        } else if k == VKind::Tuple || v.k != VKind::Float || k != VKind::Float {
            if k == VKind::Tuple && is_na_x(v) {
                continue;
            }
            if !matches!(v.k, VKind::Void | VKind::Plot | VKind::Hline) {
                return Err(err_at(tk, t("各个分支的值不是一类")));
            }
            *v = na_x();
        }
    }
    let pick = move |m: &mut Machine| {
        let i = test(m);
        run_block(m, match i {
            Some(i) => &blocks[i],
            None => &els,
        });
        i
    };
    let last = all.len() - 1;
    Ok(match k {
        VKind::Str => {
            let at: Vec<StrFn> = all.iter().map(Cx::text).collect();
            text_x(move |m| {
                let i = pick(m).unwrap_or(last);
                at[i](m)
            })
        }
        VKind::Tuple => {
            let n = all.iter().filter(|v| v.k == VKind::Tuple).map(|v| v.n).last().unwrap_or(0);
            let at: Vec<Option<TupleFn>> = all.into_iter().map(|v| if v.k == VKind::Tuple { v.tu } else { None }).collect();
            tuple_x(n, move |m| {
                let i = pick(m).unwrap_or(last);
                match &at[i] {
                    Some(tu) => tu(m),
                    None => vec![f64::NAN; n],
                }
            })
        }
        _ => {
            let r = all.iter().fold(Ref::default(), |r, v| r.or(&v.r));
            let at: Vec<Option<NumFn>> = all.into_iter().map(|v| v.f).collect();
            let mut out = num_x(move |m| {
                let i = pick(m).unwrap_or(last);
                match &at[i] {
                    Some(f) => f(m),
                    None => f64::NAN,
                }
            });
            out.r = r;
            out
        }
    })
}

/// The history of a buffer.
pub(crate) fn buf_hist(buf: usize) -> HistFn {
    Arc::new(move |m: &mut Machine, k: i64| if k > m.i as i64 { f64::NAN } else { m.history(buf, k) })
}

/// The token of the name before the dot of t's.
fn head_token(head: &str, t: &Token) -> Token {
    Token { kind: TokKind::Ident, text: head.into(), start: t.start, end: t.start + head.len(), num: 0.0 }
}

/// Whether ns.name(…), ns a variable of the script's named as a kind of
/// drawing (for line in line.all), is that kind's function: one that is no
/// method, as line.new, or given more arguments than its method takes, as
/// line.delete(line).
fn shadowed_call(ns: &str, name: &str, x: &CallX) -> bool {
    obj_methods()
        .get(ns)
        .and_then(|k| k.get(name))
        .is_some_and(|meth| meth.params.first() != Some(&"id") || x.args.len() > meth.params.len() - 1)
}

pub(crate) fn is_builtin_name(n: &str) -> bool {
    registry().vars.contains_key(n)
}

pub(crate) fn variadic(params: &[&str]) -> bool {
    params.last().is_some_and(|p| p.ends_with('…'))
}

/// Arguments OpenBar has no use for, which any call may be given.
pub(crate) fn ignored_arg(name: &str) -> bool {
    matches!(
        name,
        "editable"
            | "tooltip"
            | "inline"
            | "group"
            | "confirm"
            | "display"
            | "show_last"
            | "trackprice"
            | "join"
            | "fillgaps"
            | "force_overlay"
            | "max_bars_back"
            | "explicit_plot_zorder"
            | "max_lines_count"
            | "max_labels_count"
            | "max_boxes_count"
            | "max_polylines_count"
            | "calc_bars_count"
            | "dynamic_requests"
            | "behind_chart"
            | "timeframe"
            | "timeframe_gaps"
            | "scale"
            | "active"
            | "histbase"
            | "textcolor"
            | "size"
            | "text"
            | "offset"
    )
}

/// #RRGGBB or #RRGGBBAA as a packed color.
pub(crate) fn parse_color(s: &str) -> f64 {
    let mut v = u64::from_str_radix(&s[1..], 16).unwrap_or(u64::from(u32::MAX));
    if s.len() == 7 {
        v = v << 8 | 0xff;
    }
    f64::from(v as u32)
}
