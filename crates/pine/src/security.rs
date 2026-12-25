//! request.security on the chart's own market at a longer bar size: the chart's
//! bars merged into those of that size, the expression worked out on them by a
//! script of its own, and each of the chart's bars given the value of the
//! longer bar it is in, as TradingView gives it on bars past.
//!
//! Another market, or a shorter bar size, takes bars the chart does not have:
//! Env.security gives them, and each chart bar sees the newest of them closed
//! when it closes (external.rs).

use std::sync::Arc;

use chrono::{DateTime, Months};
use rb_lang::{t, tf};

use crate::Bar;
use crate::compile::{
    CResult, Compiler, Cx, ScopeId, StmtFn, VKind, ignored_arg, num_x, str_x, text_x, truth, tuple_x,
};
use crate::external::{ExtRun, heikin_ashi, heikin_of};
use crate::lex::{Text, Token, err_at};
use crate::parse::{CallX, DeclS, Expr};
use crate::run::{Env, Machine, SERIES_BUFFER, SOURCES, Script, source_of};

/// What Env.security answers instead of bars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecurityError {
    /// The bars asked for are on their way: the values are na till they come.
    Pending,
    Failed(String),
}

impl std::fmt::Display for SecurityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecurityError::Pending => f.write_str("request.security: loading"),
            SecurityError::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SecurityError {}

/// One request.security in the script.
pub(crate) struct SecCall {
    pub id: usize,
    /// the expression, run on the longer bars
    pub sub: Arc<Script>,
    pub sym: crate::compile::StrFn,
    pub tf: crate::compile::StrFn,
    /// the sub script's buffers of its values: 1, or a tuple's size
    pub slots: Vec<usize>,
    pub lookahead: Arc<dyn Fn(&mut Machine) -> bool + Send + Sync>,
    pub gaps: Arc<dyn Fn(&mut Machine) -> bool + Send + Sync>,
}

/// A SecCall worked out on the bars of a run.
#[derive(Default)]
pub(crate) struct SecRun {
    /// by chart bar, the longer bar it is in
    pub of: Vec<usize>,
    /// always there once the run is in Machine::secs (Go's parent pointer is
    /// lent for each run: Machine::run_sub)
    pub sub: Option<Machine>,
    pub long: Vec<Bar>,
    /// partial aggregate before the last chart bar joined it
    pub prior: Bar,
    pub joined: bool,
    pub generation: u64,
    pub n: usize,
    pub last_time: i64,
    pub tf: Text,
    pub sym: Text,
    /// the bars came from Env.security
    pub ext: Option<ExtRun>,
}

const SEC_PARAMS: [&str; 8] =
    ["symbol", "timeframe", "expression", "gaps", "lookahead", "ignore_invalid_symbol", "currency", "calc_bars_count"];

type Flag = Arc<dyn Fn(&mut Machine) -> bool + Send + Sync>;

impl Compiler {
    /// request.security(symbol, timeframe, expression, …).
    pub(crate) fn security(&mut self, x: &CallX, sc: ScopeId) -> CResult {
        let get = |name: &str, at: usize| {
            x.args
                .iter()
                .enumerate()
                .find(|(i, a)| &*a.name == name || a.name.is_empty() && *i == at)
                .map(|(_, a)| &a.x)
        };
        for a in &x.args {
            if !a.name.is_empty() && !ignored_arg(&a.name) && !SEC_PARAMS.contains(&&*a.name) {
                return Err(err_at(&a.t, tf!("%s 没有叫 %s 的参数", &*x.func, &*a.name)));
            }
        }
        let (Some(sym), Some(tf_x), Some(ex)) = (get("symbol", 0), get("timeframe", 1), get("expression", 2)) else {
            return Err(err_at(&x.t, t("request.security 要有品种、周期和表达式")));
        };
        let sym_v = self.expr(sym, sc)?;
        if sym_v.k != VKind::Str {
            return Err(err_at(sym.at(), t("request.security 的品种要是文字，如 \"BINANCE:ETHUSDT\"")));
        }
        let tf_v = self.expr(tf_x, sc)?;
        if tf_v.k != VKind::Str {
            return Err(err_at(tf_x.at(), t("request.security 的周期要是文字，如 \"D\"、\"240\"")));
        }
        let id = self.s.nsec;
        self.s.nsec += 1;
        let mut gaps: Flag = Arc::new(|_| false);
        let mut lookahead: Flag = Arc::new(|_| false);
        let mut looks_ahead = false;
        for (name, at, flag) in [("gaps", 3, &mut gaps), ("lookahead", 4, &mut lookahead)] {
            if let Some(a) = get(name, at) {
                let v = self.expr(a, sc)?;
                if v.k == VKind::Float {
                    let f = v.num();
                    *flag = Arc::new(move |m| truth(f(m)));
                    if name == "lookahead" && (!v.konst || truth(v.kv)) {
                        looks_ahead = true;
                    }
                }
            }
        }
        // The expression, compiled as a script of its own: its buffers are of
        // the longer bars. What it reads of this script's it reads in outer.
        let mut sub = Script::new(&self.s.src);
        sub.declared = true;
        sub.version = self.s.version;
        let ((v, slots, confirmed, store), mut sub, mut run) = self.sub_compiler(sub, sc, |cc| {
            let global = cc.global;
            let mut confirmed = true;
            let v = if let Expr::Tuple(tu) = ex {
                // [close[1], time[1]]
                let mut xs = Vec::with_capacity(tu.xs.len());
                for e in &tu.xs {
                    let v = cc.expr(e, global)?;
                    if v.k != VKind::Float {
                        return Err(err_at(e.at(), t("request.security 的表达式要是数或 [a, b] 这样的几个数")));
                    }
                    confirmed = confirmed && v.past;
                    xs.push(v.num());
                }
                tuple_x(xs.len(), move |m| xs.iter().map(|x| x(m)).collect())
            } else {
                let v = cc.expr(ex, global)?;
                confirmed = v.past;
                v
            };
            let (slots, store): (Vec<usize>, StmtFn) = match v.k {
                VKind::Float => {
                    let slot = cc.slot(SERIES_BUFFER, false);
                    let f = v.num();
                    let store: StmtFn = Arc::new(move |m| {
                        let x = f(m);
                        let i = m.i;
                        m.buf[slot][i] = x;
                    });
                    (vec![slot], store)
                }
                VKind::Tuple => {
                    let slots: Vec<usize> = (0..v.n).map(|_| cc.slot(SERIES_BUFFER, false)).collect();
                    let (to, tu) = (slots.clone(), v.tup());
                    let store: StmtFn = Arc::new(move |m| {
                        for (j, x) in tu(m).into_iter().enumerate() {
                            let i = m.i;
                            m.buf[to[j]][i] = x;
                        }
                    });
                    (slots, store)
                }
                _ => return Err(err_at(ex.at(), t("request.security 的表达式要是数或 [a, b] 这样的几个数"))),
            };
            Ok((v, slots, confirmed, store))
        })?;
        run.push(store);
        sub.run = run;
        self.s.warnings.extend(sub.warnings.iter().cloned());
        self.s.global_tail |= sub.global_tail;
        self.s.last_history |= sub.last_history;
        // Prior-bar expressions stay fixed within a developing bucket. Nested
        // lookahead can still repaint that history, so retain its invalidation.
        self.s.security_lookahead |= looks_ahead && !confirmed || sub.security_lookahead;
        let call = SecCall { id, sub: Arc::new(sub), sym: sym_v.text(), tf: tf_v.text(), slots, lookahead, gaps };
        if v.k == VKind::Float {
            let mut out = num_x(move |m| m.sec_value(&call, 0));
            out.r = v.r;
            return Ok(out);
        }
        let n = v.n;
        Ok(tuple_x(n, move |m| (0..n).map(|j| m.sec_value(&call, j)).collect()))
    }

    /// name, read by request.security's expression from the script around it:
    /// a constant, a simple input, an input.source evaluated on the
    /// higher-timeframe bars, or an immutable top-level series recomputed on
    /// them; None when there is no script around or it has no such name.
    pub(crate) fn outer_name(&mut self, tk: &Token) -> CResult<Option<Cx>> {
        let Some(id) = self.outer.and_then(|outer| self.find(outer, &tk.text)) else { return Ok(None) };
        let v = &self.vars[id];
        if let Some(k) = &v.konst {
            let mut k = (**k).clone();
            k.tok = tk.clone();
            return Ok(Some(k));
        }
        if v.has_input_src {
            let j = v.input_src;
            let key = move |m: &Machine| SOURCES[(m.root_inputs()[j] as i64).clamp(0, SOURCES.len() as i64 - 1) as usize];
            let mut out = num_x(move |m| m.source(key(m)));
            out.hist = Some(Arc::new(move |m: &mut Machine, k: i64| {
                if k > m.i as i64 {
                    return f64::NAN;
                }
                source_of(m.bars[(m.i as i64 - k) as usize], key(m))
            }));
            out.tok = tk.clone();
            return Ok(Some(out));
        }
        if v.simple && (v.k == VKind::Float || v.k == VKind::Str) {
            let slot = v.slot;
            let mut out = if v.k == VKind::Str {
                text_x(move |m| m.root_strs()[slot].clone())
            } else {
                let mut out = num_x(move |m| m.root_regs()[slot]);
                out.r = v.r.clone();
                out
            };
            out.simple = true;
            out.tok = tk.clone();
            return Ok(Some(out));
        }
        if let Some(init) = v.init.clone()
            && !self.in_outer.contains(&tk.text)
        {
            let st = DeclS { t: v.tok.clone(), mode: "", typ: str_x("").ks, name: tk.text.clone(), x: init };
            self.in_outer.insert(tk.text.clone());
            let global = self.global;
            let decl = self.decl(&st, global);
            self.in_outer.remove(&tk.text);
            if let Ok(f) = decl {
                self.pre_run.extend(f);
                return self.name(tk, global).map(Some);
            }
        }
        Err(err_at(tk, tf!("request.security 里的 %s 是按图表的 K 线算的，OpenBar 还不能把它搬到别的周期上算", &*tk.text)))
    }
}

/// A bar size as Pine writes it: a count and a unit: 0 minutes, 'S', 'D', 'W'
/// or 'M'.
pub(crate) fn parse_tf(tf: &str) -> Option<(i64, u8)> {
    let tf = tf.trim();
    let &last = tf.as_bytes().last()?;
    let (num, u) = if last.is_ascii_digit() { (tf, 0) } else { (tf.get(..tf.len() - 1)?, last) };
    let n = if num.is_empty() { 1 } else { num.parse::<i64>().ok().filter(|&v| v > 0)? };
    match u {
        0 if num.is_empty() => None,
        0 => Some((n, 0)),
        b'm' => Some((n, 0)),
        b'h' | b'H' => Some((n.saturating_mul(60), 0)),
        b's' | b'S' => Some((n, b'S')),
        b'd' | b'D' => Some((n, b'D')),
        b'w' | b'W' => Some((n, b'W')),
        b'M' => Some((n, b'M')),
        _ => None,
    }
}

pub(crate) fn tf_from_seconds(sec: i64) -> String {
    let many = |n: i64, unit: &str| if n > 1 { format!("{n}{unit}") } else { unit.to_owned() };
    if sec <= 0 {
        String::new()
    } else if sec < 60 {
        format!("{sec}S")
    } else if sec % (30 * 86_400) == 0 {
        many(sec / (30 * 86_400), "M")
    } else if sec % (7 * 86_400) == 0 {
        many(sec / (7 * 86_400), "W")
    } else if sec % 86_400 == 0 {
        many(sec / 86_400, "D")
    } else {
        (sec / 60).max(1).to_string()
    }
}

/// OpenBar's name for a bar size as Pine writes it: "60" is "1h", "5" "5m",
/// "D" "1d", "15S" "15s", "W" "1w", "3M" "3M".
pub fn interval_key(tf: &str) -> Option<String> {
    let (n, unit) = parse_tf(tf)?;
    Some(match unit {
        0 if n % 60 == 0 && n / 60 <= 24 => format!("{}h", n / 60),
        0 => format!("{n}m"),
        b'S' => format!("{n}s"),
        b'D' => format!("{n}d"),
        b'W' => format!("{n}w"),
        _ => format!("{n}M"),
    })
}

/// When the bar of tf opening at t closes: a month's at the same day of the
/// month after, the others tf_millis on.
pub(crate) fn bar_end(t: i64, tf: &str, env: &Env) -> i64 {
    if let Some((n, b'M')) = parse_tf(tf)
        && let Some(at) = DateTime::from_timestamp_millis(t)
    {
        // Go's AddDate carries a day past the month's end into the next.
        use chrono::Datelike;
        let first = at.with_day(1).and_then(|d| d.checked_add_months(Months::new(u32::try_from(n).unwrap_or(u32::MAX))));
        if let Some(first) = first {
            return first.timestamp_millis() + i64::from(at.day() - 1) * 86_400_000;
        }
    }
    t.saturating_add(tf_millis(tf, env))
}

/// How long a bar of tf is, as "5", "240", "4H", "D", "3D", "W", "M" or "30S";
/// the chart's for "".
pub(crate) fn tf_millis(tf: &str, env: &Env) -> i64 {
    let Some((n, unit)) = parse_tf(tf) else { return env.interval_ms };
    n.saturating_mul(match unit {
        0 => 60_000,
        b'S' => 1000,
        b'D' => 86_400_000,
        b'W' => 7 * 86_400_000,
        _ => 30 * 86_400_000,
    })
}

impl Machine {
    /// Value j of call on the bar the machine is on.
    pub(crate) fn sec_value(&mut self, call: &SecCall, j: usize) -> f64 {
        let (tf, sym) = ((call.tf)(self), (call.sym)(self));
        let old = self.secs.remove(&call.id);
        let r = match old {
            Some(r) if r.generation == self.generation && r.tf == tf && r.sym == sym => r,
            old => match self.external_of(&sym, &tf) {
                Some((ext_sym, ext_tf)) => self.sec_external(call, old, tf, sym, ext_sym, ext_tf),
                None => self.sec_run(call, old, tf, sym),
            },
        };
        self.secs.insert(call.id, r);
        let (lookahead, gaps) = ((call.lookahead)(self), (call.gaps)(self));
        let (i, len) = (self.i, self.bars.len());
        let Some(r) = self.secs.get_mut(&call.id) else { return f64::NAN };
        let slot = call.slots[j];
        if let Some(ext) = &mut r.ext {
            return ext.value(r.sub.as_ref(), slot, i, lookahead, gaps);
        }
        let at = |i: Option<usize>| -> i64 {
            let Some(i) = i else { return -1 };
            let mut k = r.of[i] as i64;
            if !lookahead && i + 1 < len && r.of[i + 1] == r.of[i] {
                k -= 1;
            }
            k
        };
        let k = at(Some(i));
        if k < 0 || gaps && at(i.checked_sub(1)) == k {
            return f64::NAN;
        }
        r.sub.as_ref().map_or(f64::NAN, |sub| sub.buf[slot][k as usize])
    }

    /// Merges the chart's bars into call's longer ones and runs its expression
    /// on them.
    fn sec_run(&mut self, call: &SecCall, r: Option<SecRun>, raw_tf: Text, raw_sym: Text) -> SecRun {
        let heikin = heikin_of(&raw_sym).0;
        let len = self.bars.len();
        let (mut from, mut dirty) = (0, 0);
        let mut r = match r {
            Some(r)
                if r.tf == raw_tf
                    && r.sym == raw_sym
                    && r.generation + 1 == self.generation
                    && self.sec_from > 0
                    && r.n == self.sec_from + 1
                    && self.bars[self.sec_from].t == r.last_time =>
            {
                from = self.sec_from;
                dirty = r.of[from];
                r
            }
            _ => SecRun { tf: raw_tf.clone(), sym: raw_sym, ..SecRun::default() },
        };
        r.of.truncate(from);
        r.of.resize(len, 0);
        r.generation = self.generation;
        r.n = len;
        r.last_time = self.bars[len - 1].t;
        let mut tf = raw_tf;
        if tf == self.env.period || tf_millis(&tf, &self.env) <= self.env.interval_ms {
            tf = Text::default(); // the chart's own bars
        }
        let mut long = std::mem::take(&mut r.long);
        long.truncate(dirty);
        let mut key = i64::MIN;
        if from > 0 && r.joined {
            long.push(r.prior);
            key = self.bars[from].t;
            if !tf.is_empty() {
                key = self.period_of(&tf, key);
            }
        }
        for i in from..len {
            let b = self.bars[i];
            let k = if tf.is_empty() { b.t } else { self.period_of(&tf, b.t) };
            if i == len - 1 {
                r.joined = !long.is_empty() && key == k;
                if r.joined {
                    r.prior = long[long.len() - 1];
                }
            }
            match long.last_mut() {
                Some(l) if k == key => {
                    l.h = rb_lang::go::max(l.h, b.h);
                    l.l = rb_lang::go::min(l.l, b.l);
                    l.c = b.c;
                    l.v += b.v;
                }
                _ => {
                    key = k;
                    long.push(b);
                }
            }
            r.of[i] = long.len() - 1;
        }
        if heikin {
            heikin_ashi(&mut long, None, dirty);
        }
        let mut env = self.env.clone();
        if !tf.is_empty() {
            env.interval_ms = tf_millis(&tf, &self.env);
            (env.period, env.last_closed) = (tf, false);
        }
        let sub = self.run_sub(&call.sub, r.sub.take(), &long, dirty, env);
        r.long = long;
        if let Some(err) = &sub.err {
            self.run_err(format!("request.security: {err}"));
        }
        r.sub = Some(sub);
        r
    }
}

#[cfg(test)]
#[path = "tests/security.rs"]
mod tests;
