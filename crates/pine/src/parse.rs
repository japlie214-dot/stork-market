//! The syntax tree and the parser.

use std::sync::Arc;

use rb_lang::{t, tf};

use crate::lex::{Error, Line, Text, TokKind, Token, err_at, lines};

#[derive(Debug)]
pub(crate) enum Expr {
    Num(Token),
    Str(Token),
    Color(Token),
    Bool(Token, bool),
    Na(Token),
    /// a variable or a built-in one, as close or ta.tr
    Name(Token),
    Call(CallX),
    Index { t: Token, x: Box<Expr>, off: Box<Expr> },
    Unary { t: Token, op: Text, x: Box<Expr> },
    Binary { t: Token, op: Text, l: Box<Expr>, r: Box<Expr> },
    Ternary { t: Token, c: Box<Expr>, a: Box<Expr>, b: Box<Expr> },
    Tuple(TupleX),
    If(IfX),
    Switch(SwitchX),
    /// x.name, a field of what x gives; name runs on, as b.c, for a field's field
    Field { t: Token, x: Box<Expr>, name: Text },
}

#[derive(Debug)]
pub(crate) struct CallX {
    /// the function's name
    pub t: Token,
    pub func: Text,
    pub args: Vec<ArgX>,
    /// what a method is called on, as lines.shift() in lines.shift().delete(); None for a function
    pub recv: Option<Box<Expr>>,
}

#[derive(Debug)]
pub(crate) struct ArgX {
    /// "" by place
    pub name: Text,
    pub x: Expr,
    pub t: Token,
}

#[derive(Debug)]
pub(crate) struct TupleX {
    pub t: Token,
    pub xs: Vec<Expr>,
}

#[derive(Debug)]
pub(crate) struct IfX {
    pub t: Token,
    pub conds: Vec<Expr>,
    pub blocks: Vec<Vec<Stmt>>,
    /// None without else
    pub els: Option<Vec<Stmt>>,
}

#[derive(Debug)]
pub(crate) struct SwitchX {
    pub t: Token,
    /// None when each case is a condition
    pub subject: Option<Box<Expr>>,
    pub cases: Vec<SwitchCase>,
}

#[derive(Debug)]
pub(crate) struct SwitchCase {
    /// None for the default
    pub matches: Option<Expr>,
    pub body: Vec<Stmt>,
}

impl Expr {
    pub fn at(&self) -> &Token {
        match self {
            Expr::Num(t) | Expr::Str(t) | Expr::Color(t) | Expr::Bool(t, _) | Expr::Na(t) | Expr::Name(t) => t,
            Expr::Call(x) => &x.t,
            Expr::Index { t, .. }
            | Expr::Unary { t, .. }
            | Expr::Binary { t, .. }
            | Expr::Ternary { t, .. }
            | Expr::Field { t, .. } => t,
            Expr::Tuple(x) => &x.t,
            Expr::If(x) => &x.t,
            Expr::Switch(x) => &x.t,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Stmt {
    Decl(DeclS),
    TupleDecl { t: Token, names: Vec<Token>, x: Expr },
    Assign(AssignS),
    Expr(Expr),
    For(ForS),
    /// for x in a, for [i, x] in a
    ForIn(ForInS),
    While { t: Token, cond: Expr, body: Vec<Stmt> },
    Break(Token),
    Continue(Token),
    Func(Arc<FuncS>),
    /// type name and its fields
    Type(TypeS),
    /// enum name and its fields, each perhaps = "its title"
    Enum(EnumS),
}

#[derive(Debug)]
pub(crate) struct DeclS {
    pub t: Token,
    /// "", "var" or "varip"
    pub mode: &'static str,
    pub typ: Text,
    pub name: Text,
    pub x: Arc<Expr>,
}

#[derive(Debug)]
pub(crate) struct AssignS {
    pub t: Token,
    pub name: Text,
    /// := += -= *= /= %=
    pub op: Text,
    pub x: Expr,
}

#[derive(Debug)]
pub(crate) struct ForS {
    pub t: Token,
    pub v: Text,
    pub from: Expr,
    pub to: Expr,
    pub by: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub(crate) struct ForInS {
    pub t: Token,
    pub idx: Text,
    pub v: Text,
    pub arr: Expr,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub(crate) struct FuncS {
    pub t: Token,
    pub name: Text,
    /// called on its first parameter, as x.name(…)
    pub method: bool,
    pub params: Vec<ParamX>,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub(crate) struct ParamX {
    pub t: Token,
    /// as written, "" when not
    pub typ: Text,
    pub def: Option<Expr>,
}

#[derive(Debug)]
pub(crate) struct TypeS {
    pub t: Token,
    pub name: Text,
    pub fields: Vec<TypeField>,
}

/// A field of a type: its name, its type and its default.
#[derive(Debug)]
pub(crate) struct TypeField {
    pub t: Token,
    pub typ: Text,
    /// None for na
    pub def: Option<Expr>,
}

#[derive(Debug)]
pub(crate) struct EnumS {
    pub t: Token,
    pub name: Text,
    pub fields: Vec<Token>,
    /// None for none
    pub titles: Vec<Option<Expr>>,
}

/// The words that are not names.
fn keyword(s: &str) -> bool {
    matches!(s, "and" | "or" | "not" | "if" | "else" | "for" | "to" | "by" | "in" | "while" | "switch" | "var" | "varip")
}

/// The types written with the types they hold: array<float>, matrix<int>,
/// map<string, float>.
fn container(s: &str) -> bool {
    matches!(s, "array" | "matrix" | "map")
}

/// Bounds how deep one line's expression nests: the parser and the compiler
/// recurse into it, and a stack overflow ends the whole app.
const MAX_LINE_TOKENS: usize = 20_000;

/// The precedence of the binary operators, loosest first.
const LEVELS: [&[&str]; 6] = [&["or"], &["and"], &["==", "!="], &["<", ">", "<=", ">="], &["+", "-"], &["*", "/", "%"]];

struct Parser {
    lines: Vec<Line>,
    /// the next line to start
    li: usize,
    /// the line being parsed
    cur: usize,
    ti: usize,
    /// the end of the line being parsed, for errors
    end: (usize, usize),
    /// the line goes on, past a comma, with another statement: a = 0, b = 0
    more: bool,
}

type PResult<T> = Result<T, Error>;

pub(crate) fn parse(src: &str) -> PResult<Vec<Stmt>> {
    parse_lines(lines(src)?)
}

pub(crate) fn parse_lines(ls: Vec<Line>) -> PResult<Vec<Stmt>> {
    for l in &ls {
        if l.toks.len() > MAX_LINE_TOKENS {
            return Err(err_at(&l.toks[0], tf!("这一行太长了，最多 %d 个词", MAX_LINE_TOKENS)));
        }
    }
    if let Some(first) = ls.first()
        && first.level != 0
    {
        return Err(err_at(&first.toks[0], t("第一行不能缩进")));
    }
    let mut p = Parser { lines: ls, li: 0, cur: 0, ti: 0, end: (0, 0), more: false };
    let body = p.block(0)?;
    if p.li < p.lines.len() {
        return Err(err_at(&p.lines[p.li].toks[0], t("缩进不对")));
    }
    Ok(body)
}

fn describe(t: &Token) -> String {
    match t.kind {
        TokKind::Str => rb_lang::go::quote(&t.text),
        TokKind::Num | TokKind::Color => t.text.to_string(),
        _ => format!("「{}」", t.text),
    }
}

impl Parser {
    fn toks(&self) -> &[Token] {
        self.lines.get(self.cur).map_or(&[], |l| &l.toks)
    }

    fn len(&self) -> usize {
        self.toks().len()
    }

    /// Parses the lines at level, up to one less indented.
    fn block(&mut self, level: usize) -> PResult<Vec<Stmt>> {
        let mut out = Vec::new();
        while self.more || self.li < self.lines.len() {
            if !self.more {
                let l = &self.lines[self.li];
                if l.level < level {
                    break;
                }
                if l.level > level {
                    return Err(err_at(&l.toks[0], t("缩进不对：这一行比上一行多缩进了，但上一行不是 if、for、函数这类开头")));
                }
                self.start_line();
            }
            self.more = false;
            out.push(self.stmt(level)?);
        }
        Ok(out)
    }

    /// Parses the block below the line just parsed, which must have one.
    fn indented(&mut self, level: usize, after: &Token) -> PResult<Vec<Stmt>> {
        if self.li >= self.lines.len() || self.lines[self.li].level <= level {
            return Err(err_at(after, t("下面缺少缩进的代码块")));
        }
        self.block(level + 1)
    }

    /// Whether the next line is indented past level.
    fn below(&self, level: usize) -> bool {
        self.li < self.lines.len() && self.lines[self.li].level > level
    }

    fn start_line(&mut self) {
        self.cur = self.li;
        self.li += 1;
        self.ti = 0;
        let last = self.toks().last().map_or(0, |t| t.end);
        self.end = (last, last + 1);
    }

    fn peek(&self) -> Token {
        self.peek_at(0)
    }

    fn peek_at(&self, k: usize) -> Token {
        self.toks().get(self.ti + k).cloned().unwrap_or_else(|| Token {
            kind: TokKind::Op,
            start: self.end.0,
            end: self.end.1,
            ..Token::default()
        })
    }

    fn at_end(&self) -> bool {
        self.ti >= self.len()
    }

    fn next(&mut self) -> Token {
        let t = self.peek();
        if self.ti < self.len() {
            self.ti += 1;
        }
        t
    }

    /// Whether the token k on is the operator s.
    fn op_at(&self, k: usize, s: &str) -> bool {
        self.toks().get(self.ti + k).is_some_and(|t| t.kind == TokKind::Op && &*t.text == s)
    }

    fn kind_at(&self, k: usize, kind: TokKind) -> bool {
        self.toks().get(self.ti + k).map_or(kind == TokKind::Op, |t| t.kind == kind)
    }

    fn is_op(&self, s: &str) -> bool {
        self.op_at(0, s)
    }

    fn is_word(&self, s: &str) -> bool {
        self.toks().get(self.ti).is_some_and(|t| t.kind == TokKind::Ident && &*t.text == s)
    }

    /// Whether the parser is at a word of a type before a name, as series,
    /// float or a type of the script's own: a name followed by a name.
    fn is_type_word(&self) -> bool {
        match (self.toks().get(self.ti), self.toks().get(self.ti + 1)) {
            (Some(t), Some(n)) => {
                t.kind == TokKind::Ident && n.kind == TokKind::Ident && !keyword(&t.text) && !keyword(&n.text)
            }
            _ => false,
        }
    }

    fn expect(&mut self, s: &str) -> PResult<Token> {
        if !self.is_op(s) {
            let t = self.peek();
            if self.at_end() {
                return Err(err_at(&t, tf!("这里少了 %s", s)));
            }
            return Err(err_at(&t, tf!("这里应该是 %s，不是 %s", s, &*t.text)));
        }
        Ok(self.next())
    }

    fn line_done(&self) -> PResult<()> {
        if !self.at_end() {
            let t = self.peek();
            return Err(err_at(&t, tf!("这一行多出了 %s", describe(&t))));
        }
        Ok(())
    }

    /// A statement, from the parser's place in its line.
    fn stmt(&mut self, level: usize) -> PResult<Stmt> {
        let tk = self.peek();
        if tk.kind == TokKind::Ident {
            let unsupported = match &*tk.text {
                "import" => Some("OpenBar 不支持 import 别的库"),
                "export" => Some("OpenBar 不支持 export（库）"),
                _ => None,
            };
            if let Some(msg) = unsupported {
                return Err(err_at(&tk, t(msg)));
            }
            match &*tk.text {
                "if" | "switch" => return Ok(Stmt::Expr(self.block_expr(level)?)),
                "for" => return self.for_stmt(level),
                "while" => {
                    self.next();
                    let cond = self.expr()?;
                    self.line_done()?;
                    let body = self.indented(level, &tk)?;
                    return Ok(Stmt::While { t: tk, cond, body });
                }
                "break" | "continue" => {
                    self.next();
                    self.line_done()?;
                    return Ok(if &*tk.text == "break" { Stmt::Break(tk) } else { Stmt::Continue(tk) });
                }
                "type" => {
                    if self.kind_at(1, TokKind::Ident) && self.len() == 2 {
                        return self.type_def(level);
                    }
                }
                "enum" => {
                    if self.kind_at(1, TokKind::Ident) && self.len() == 2 {
                        return self.enum_def(level);
                    }
                }
                "method" => {
                    if self.kind_at(1, TokKind::Ident) {
                        self.next();
                        if !self.is_func_def() {
                            return Err(err_at(&tk, t("method 要写成 method 名字(类型 参数, …) =>")));
                        }
                        return self.func_def(level, true);
                    }
                }
                _ => {}
            }
            if self.op_at(1, "(") && self.is_func_def() {
                return self.func_def(level, false);
            }
        }
        if self.is_op("[") && self.is_tuple_decl() {
            return self.tuple_decl(level);
        }
        // A declaration: [var|varip] [type words] name = …
        let save = self.ti;
        let mut mode = "";
        let mut typ: Text = Text::default();
        if self.is_word("var") {
            self.next();
            mode = "var";
        } else if self.is_word("varip") {
            self.next();
            mode = "varip";
        }
        while self.is_type_word() {
            typ = self.next().text;
        }
        let ct = self.container_type()?;
        if !ct.is_empty() {
            typ = ct;
        }
        if self.peek().kind == TokKind::Ident && self.op_at(1, "=") {
            let name = self.next();
            self.next();
            let x = self.stmt_value(level)?;
            return Ok(Stmt::Decl(DeclS { name: name.text.clone(), t: name, mode, typ, x: Arc::new(x) }));
        }
        if !mode.is_empty() || !typ.is_empty() {
            return Err(err_at(&self.peek(), t("声明变量要写成 名字 = 值")));
        }
        self.ti = save;
        if self.at_reassign() {
            let name = self.next();
            let op = self.next();
            let x = self.stmt_value(level)?;
            return Ok(Stmt::Assign(AssignS { name: name.text.clone(), t: name, op: op.text, x }));
        }
        let x = self.expr()?;
        if self.is_op("=") {
            return Err(err_at(&self.peek(), t("= 的左边只能是变量名")));
        }
        self.stmt_done()?;
        Ok(Stmt::Expr(x))
    }

    /// What follows a declaration's = or an assignment's :=: as value_expr's,
    /// but a comma may end it, another statement following.
    fn stmt_value(&mut self, level: usize) -> PResult<Expr> {
        if self.is_word("if") || self.is_word("switch") {
            return self.block_expr(level);
        }
        let x = self.expr()?;
        self.stmt_done()?;
        Ok(x)
    }

    /// Ends a statement: at the end of its line, or at a comma that another
    /// statement follows.
    fn stmt_done(&mut self) -> PResult<()> {
        if self.is_op(",") && self.ti + 1 < self.len() {
            self.next();
            self.more = true;
            return Ok(());
        }
        self.line_done()
    }

    /// Whether the parser is at a name and := or one of += -= *= /= %=.
    fn at_reassign(&self) -> bool {
        let op = self.peek_at(1);
        self.peek().kind == TokKind::Ident
            && op.kind == TokKind::Op
            && matches!(&*op.text, ":=" | "+=" | "-=" | "*=" | "/=" | "%=")
    }

    /// What follows = or :=: an expression, or an if or a switch whose blocks
    /// follow.
    fn value_expr(&mut self, level: usize) -> PResult<Expr> {
        if self.is_word("if") || self.is_word("switch") {
            return self.block_expr(level);
        }
        let x = self.expr()?;
        self.line_done()?;
        Ok(x)
    }

    /// An if or a switch at the parser's place in its line, which it must end,
    /// and the blocks below it.
    fn block_expr(&mut self, level: usize) -> PResult<Expr> {
        let mut tk = self.next();
        if &*tk.text == "switch" {
            let mut subject = None;
            if !self.at_end() {
                subject = Some(Box::new(self.expr()?));
            }
            self.line_done()?;
            if !self.below(level) {
                return Err(err_at(&tk, t("switch 下面缺少分支")));
            }
            let mut cases = Vec::new();
            while self.li < self.lines.len() && self.lines[self.li].level == level + 1 {
                self.start_line();
                let matches = if self.is_op("=>") { None } else { Some(self.expr()?) };
                let arrow = self.expect("=>")?;
                let body = if self.at_end() {
                    self.indented(level + 1, &arrow)?
                } else if self.at_reassign() {
                    // "a" => x := 1, as TradingView takes it: the arm's one
                    // line a reassignment.
                    let (name, op) = (self.next(), self.next());
                    let x = self.value_expr(level + 1)?;
                    vec![Stmt::Assign(AssignS { name: name.text.clone(), t: name, op: op.text, x })]
                } else {
                    vec![Stmt::Expr(self.value_expr(level + 1)?)]
                };
                cases.push(SwitchCase { matches, body });
            }
            return Ok(Expr::Switch(SwitchX { t: tk, subject, cases }));
        }
        let first = tk.clone();
        let (mut conds, mut blocks) = (Vec::new(), Vec::new());
        loop {
            let cond = self.expr()?;
            self.line_done()?;
            let body = self.indented(level, &tk)?;
            conds.push(cond);
            blocks.push(body);
            let else_next = self.li < self.lines.len() && self.lines[self.li].level == level && {
                let head = &self.lines[self.li].toks[0];
                head.kind == TokKind::Ident && &*head.text == "else"
            };
            if !else_next {
                return Ok(Expr::If(IfX { t: first, conds, blocks, els: None }));
            }
            self.start_line();
            let et = self.next();
            if self.is_word("if") {
                tk = self.next();
                continue;
            }
            self.line_done()?;
            let els = self.indented(level, &et)?;
            return Ok(Expr::If(IfX { t: first, conds, blocks, els: Some(els) }));
        }
    }

    fn for_stmt(&mut self, level: usize) -> PResult<Stmt> {
        let tk = self.next();
        let mut idx = Text::default();
        if self.is_op("[") {
            // for [i, x] in a
            self.next();
            let it = self.next();
            if it.kind != TokKind::Ident {
                return Err(err_at(&it, t("for 后面应该是循环变量的名字")));
            }
            idx = it.text;
            self.expect(",")?;
        }
        let v = self.next();
        if v.kind != TokKind::Ident {
            return Err(err_at(&v, t("for 后面应该是循环变量的名字")));
        }
        if !idx.is_empty() {
            self.expect("]")?;
        }
        if !idx.is_empty() || self.is_word("in") {
            if !self.is_word("in") {
                return Err(err_at(&self.peek(), tf!("这里少了 %s", "in")));
            }
            self.next();
            let arr = self.expr()?;
            self.line_done()?;
            let body = self.indented(level, &tk)?;
            return Ok(Stmt::ForIn(ForInS { t: tk, idx, v: v.text, arr, body }));
        }
        self.expect("=")?;
        let from = self.expr()?;
        if !self.is_word("to") {
            return Err(err_at(&self.peek(), t("for 循环要写成 for i = 0 to 10")));
        }
        self.next();
        let to = self.expr()?;
        let mut by = None;
        if self.is_word("by") {
            self.next();
            by = Some(self.expr()?);
        }
        self.line_done()?;
        let body = self.indented(level, &tk)?;
        Ok(Stmt::For(ForS { t: tk, v: v.text, from, to, by, body }))
    }

    /// type name and the fields below it, one a line: a type, a name, and =
    /// its default.
    fn type_def(&mut self, level: usize) -> PResult<Stmt> {
        self.next();
        let name = self.next();
        if !self.below(level) {
            return Err(err_at(&name, t("type 下面要列出字段")));
        }
        let mut fields = Vec::new();
        while self.below(level) {
            let l = &self.lines[self.li];
            if l.level != level + 1 {
                return Err(err_at(&l.toks[0], t("缩进不对")));
            }
            self.start_line();
            if self.is_word("varip") {
                self.next();
            }
            let ct = self.container_type()?;
            let typ = if !ct.is_empty() {
                ct
            } else {
                let tk = self.next();
                if tk.kind != TokKind::Ident {
                    return Err(err_at(&tk, t("字段要写成 类型 名字，如 float price")));
                }
                tk.text
            };
            let ft = self.next();
            if ft.kind != TokKind::Ident {
                return Err(err_at(&ft, t("字段要写成 类型 名字，如 float price")));
            }
            let mut def = None;
            if self.is_op("=") {
                self.next();
                def = Some(self.expr()?);
            }
            self.line_done()?;
            fields.push(TypeField { t: ft, typ, def });
        }
        Ok(Stmt::Type(TypeS { name: name.text.clone(), t: name, fields }))
    }

    /// enum name and the fields below it, one a line: a name, and = its title.
    fn enum_def(&mut self, level: usize) -> PResult<Stmt> {
        self.next();
        let name = self.next();
        if !self.below(level) {
            return Err(err_at(&name, t("enum 下面要列出字段")));
        }
        let (mut fields, mut titles) = (Vec::new(), Vec::new());
        while self.below(level) {
            let l = &self.lines[self.li];
            if l.level != level + 1 {
                return Err(err_at(&l.toks[0], t("缩进不对")));
            }
            self.start_line();
            let f = self.next();
            if f.kind != TokKind::Ident {
                return Err(err_at(&f, t("enum 的字段要写成 名字 或 名字 = \"标题\"")));
            }
            let mut title = None;
            if self.is_op("=") {
                self.next();
                title = Some(self.expr()?);
            }
            self.line_done()?;
            fields.push(f);
            titles.push(title);
        }
        Ok(Stmt::Enum(EnumS { name: name.text.clone(), t: name, fields, titles }))
    }

    /// Whether the line, at a name and (, defines a function: the brackets
    /// close and => follows.
    fn is_func_def(&self) -> bool {
        let mut depth = 0i64;
        let toks = self.toks();
        for k in self.ti + 1..toks.len() {
            let t = &toks[k];
            if t.kind != TokKind::Op {
                continue;
            }
            match &*t.text {
                "(" | "[" => depth += 1,
                ")" | "]" => {
                    depth -= 1;
                    if depth == 0 {
                        return toks.get(k + 1).is_some_and(|n| n.kind == TokKind::Op && &*n.text == "=>");
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn func_def(&mut self, level: usize, method: bool) -> PResult<Stmt> {
        let name = self.next();
        self.next(); // (
        let mut params = Vec::new();
        while !self.is_op(")") {
            let mut typ = Text::default();
            while self.is_type_word() {
                typ = self.next().text;
            }
            let ct = self.container_type()?;
            if !ct.is_empty() {
                typ = ct;
            }
            let pt = self.next();
            if pt.kind != TokKind::Ident {
                return Err(err_at(&pt, t("函数的参数应该是名字")));
            }
            let mut def = None;
            if self.is_op("=") {
                self.next();
                def = Some(self.expr()?);
            }
            params.push(ParamX { t: pt, typ, def });
            if self.is_op(",") {
                self.next();
            } else if !self.is_op(")") {
                return Err(err_at(&self.peek(), t("参数之间要用逗号隔开")));
            }
        }
        self.next(); // )
        if method && params.first().is_none_or(|p: &ParamX| p.typ.is_empty()) {
            return Err(err_at(&name, tf!("method 的第一个参数要写明类型，如 method %s(pivot this)", &*name.text)));
        }
        let arrow = self.next();
        let body = if self.at_end() {
            self.indented(level, &arrow)?
        } else {
            vec![Stmt::Expr(self.value_expr(level)?)]
        };
        Ok(Stmt::Func(Arc::new(FuncS { name: name.text.clone(), t: name, method, params, body })))
    }

    /// A container's type before a name, array<int>, int[], matrix<float> or
    /// map<string, float>, as array<int>; "" for none.
    fn container_type(&mut self) -> PResult<Text> {
        let tk = self.peek();
        if tk.kind != TokKind::Ident {
            return Ok(Text::default());
        }
        if container(&tk.text) && self.op_at(1, "<") {
            self.next();
            let args = self.type_args()?;
            return Ok(format!("{}{}", tk.text, args).into());
        }
        if self.op_at(1, "[") && self.op_at(2, "]") && self.toks().get(self.ti + 3).is_some_and(|t| t.kind == TokKind::Ident) {
            self.next();
            self.next();
            self.next();
            return Ok(format!("array<{}>", tk.text).into());
        }
        Ok(Text::default())
    }

    /// <float> or <string, float>, as written without spaces.
    fn type_args(&mut self) -> PResult<String> {
        self.next(); // <
        let mut args: Vec<Text> = Vec::new();
        loop {
            let tk = self.next();
            if tk.kind != TokKind::Ident {
                return Err(err_at(&tk, t("< > 里应该是类型")));
            }
            args.push(tk.text);
            if !self.is_op(",") {
                break;
            }
            self.next();
        }
        self.expect(">")?;
        Ok(format!("<{}>", args.join(",")))
    }

    /// Whether the line is [a, b] = …
    fn is_tuple_decl(&self) -> bool {
        let toks = self.toks();
        for k in self.ti..toks.len() {
            if toks[k].kind == TokKind::Op && &*toks[k].text == "]" {
                return toks.get(k + 1).is_some_and(|n| n.kind == TokKind::Op && matches!(&*n.text, "=" | ":="));
            }
        }
        false
    }

    fn tuple_decl(&mut self, level: usize) -> PResult<Stmt> {
        let tk = self.next();
        let mut names = Vec::new();
        while !self.is_op("]") {
            let n = self.next();
            if n.kind != TokKind::Ident {
                return Err(err_at(&n, t("[ ] 里应该是变量名")));
            }
            names.push(n);
            if self.is_op(",") {
                self.next();
            }
        }
        self.next();
        if self.is_op(":=") {
            return Err(err_at(&self.peek(), t("OpenBar 不支持用 := 给 [a, b] 赋值，请用 =")));
        }
        self.next();
        let x = self.value_expr(level)?;
        Ok(Stmt::TupleDecl { t: tk, names, x })
    }

    // The expressions, by Pine's precedence: ?: below or, and, == !=, < > <=
    // >=, + -, * / %, then the unary operators and not, then [] and calls.

    fn expr(&mut self) -> PResult<Expr> {
        if self.is_word("if") || self.is_word("switch") {
            return Err(err_at(&self.peek(), t("if、switch 当值用时要放在 = 后面，单独占一行")));
        }
        let c = self.binary(0)?;
        if !self.is_op("?") {
            return Ok(c);
        }
        let tk = self.next();
        let a = self.expr()?;
        self.expect(":")?;
        let b = self.expr()?;
        Ok(Expr::Ternary { t: tk, c: Box::new(c), a: Box::new(a), b: Box::new(b) })
    }

    fn binary(&mut self, lv: usize) -> PResult<Expr> {
        if lv == LEVELS.len() {
            return self.unary();
        }
        let mut l = self.binary(lv + 1)?;
        loop {
            let Some(tk) = self.toks().get(self.ti) else { return Ok(l) };
            if !matches!(tk.kind, TokKind::Op | TokKind::Ident) || !LEVELS[lv].contains(&&*tk.text) {
                return Ok(l);
            }
            let tk = self.next();
            let r = self.binary(lv + 1)?;
            l = Expr::Binary { op: tk.text.clone(), t: tk, l: Box::new(l), r: Box::new(r) };
        }
    }

    fn unary(&mut self) -> PResult<Expr> {
        if self.is_op("-") || self.is_op("+") || self.is_word("not") || self.is_op("!") {
            let tk = self.next();
            let x = self.unary()?;
            let op: Text = if &*tk.text == "!" { "not".into() } else { tk.text.clone() };
            return Ok(Expr::Unary { t: tk, op, x: Box::new(x) });
        }
        let mut x = self.primary()?;
        loop {
            if self.is_op("[") {
                let tk = self.next();
                let off = self.expr()?;
                self.expect("]")?;
                x = Expr::Index { t: tk, x: Box::new(x), off: Box::new(off) };
            } else if self.is_op(".") && self.kind_at(1, TokKind::Ident) && self.op_at(2, "(") {
                self.next();
                let tk = self.next();
                self.next();
                let mut c = CallX { func: tk.text.clone(), t: tk, args: Vec::new(), recv: Some(Box::new(x)) };
                self.call_args(&mut c)?;
                x = Expr::Call(c);
            } else if self.is_op(".") && self.kind_at(1, TokKind::Ident) {
                // pivots.get(0).price
                self.next();
                let tk = self.next();
                x = Expr::Field { name: tk.text.clone(), t: tk, x: Box::new(x) };
            } else {
                return Ok(x);
            }
        }
    }

    /// A call's arguments, after its (, and its ).
    fn call_args(&mut self, c: &mut CallX) -> PResult<()> {
        while !self.is_op(")") {
            if self.at_end() {
                return Err(err_at(&self.peek(), t("少了 )")));
            }
            let mut name = Text::default();
            let mut nt = None;
            if self.peek().kind == TokKind::Ident && self.op_at(1, "=") {
                let tk = self.next();
                name = tk.text.clone();
                nt = Some(tk);
                self.next();
            }
            let x = self.expr()?;
            let at = nt.unwrap_or_else(|| x.at().clone());
            c.args.push(ArgX { name, x, t: at });
            if self.is_op(",") {
                self.next();
            } else if self.at_end() {
                return Err(err_at(&self.peek(), t("少了 )")));
            } else if !self.is_op(")") {
                return Err(err_at(&self.peek(), t("参数之间要用逗号隔开")));
            }
        }
        self.next();
        Ok(())
    }

    fn primary(&mut self) -> PResult<Expr> {
        let mut tk = self.next();
        match tk.kind {
            TokKind::Num => return Ok(Expr::Num(tk)),
            TokKind::Str => return Ok(Expr::Str(tk)),
            TokKind::Color => return Ok(Expr::Color(tk)),
            TokKind::Ident => {
                match &*tk.text {
                    "true" | "false" => {
                        let v = &*tk.text == "true";
                        return Ok(Expr::Bool(tk, v));
                    }
                    "na" if !self.is_op("(") => return Ok(Expr::Na(tk)),
                    _ => {}
                }
                if keyword(&tk.text) {
                    return Err(err_at(&tk, tf!("这里不该出现 %s", &*tk.text)));
                }
                if matches!(&*tk.text, "matrix.new" | "map.new") && self.is_op("<") {
                    // map.new<string,float>(…)
                    let args = self.type_args()?;
                    tk.text = format!("{}{}", tk.text, args).into();
                }
                if &*tk.text == "array.new" && self.is_op("<") {
                    // array.new<int>(…) is array.new_int(…)
                    self.next();
                    tk.text = format!("array.new_{}", self.next().text).into();
                    self.expect(">")?;
                }
                if !self.is_op("(") {
                    return Ok(Expr::Name(tk));
                }
                self.next();
                let mut c = CallX { func: tk.text.clone(), t: tk, args: Vec::new(), recv: None };
                self.call_args(&mut c)?;
                return Ok(Expr::Call(c));
            }
            TokKind::Op => match &*tk.text {
                "(" => {
                    let x = self.expr()?;
                    self.expect(")")?;
                    return Ok(x);
                }
                "[" => {
                    let mut xs = Vec::new();
                    while !self.is_op("]") {
                        if self.at_end() {
                            return Err(err_at(&self.peek(), t("少了 ]")));
                        }
                        xs.push(self.expr()?);
                        if self.is_op(",") {
                            self.next();
                        }
                    }
                    self.next();
                    return Ok(Expr::Tuple(TupleX { t: tk, xs }));
                }
                _ => {}
            },
        }
        if tk.text.is_empty() {
            return Err(err_at(&tk, t("这一行还没写完")));
        }
        Err(err_at(&tk, tf!("这里不该出现 %s", describe(&tk))))
    }
}
