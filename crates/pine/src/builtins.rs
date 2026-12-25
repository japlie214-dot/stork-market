//! Go's builtins.go: the ta, math, str, color, timestamp, timeframe and ticker
//! functions.

use std::sync::Arc;

use rb_lang::{go, tf};

use crate::compile::{
    Bfn, CResult, Compiler, Cx, HistFn, NumFn, Ref, Registry, VKind, bool_f, konst_x, num_x, text_x, truth, tuple_x,
};
use crate::lex::{Text, err_at};
use crate::numformat::{format_number, num_text};
use crate::parse::CallX;
use crate::run::{Machine, pack, source_of, unpack};
use crate::runtime::format_text;
use crate::security::{parse_tf, tf_from_seconds, tf_millis};
use crate::timeformat::{Civil, Zone, days_from_civil, format_time_location, offset_zone, time_part};

/// Version 4's names that are not a namespace's away from today's.
pub(crate) const V4_INPUTS: [(&str, &str); 3] = [("study", "indicator"), ("iff", "iff"), ("security", "request.security")];

pub(crate) fn given(a: &Cx) -> bool {
    a.k != VKind::Missing
}

/// Checks that the arguments named are given, and are numbers.
pub(crate) fn need(x: &CallX, a: &[Cx], params: &[&str], names: &[&str]) -> CResult<()> {
    for n in names {
        let i = params.iter().position(|p| p == n);
        let Some(a) = i.and_then(|i| a.get(i)).filter(|a| given(a)) else {
            return Err(err_at(&x.t, tf!("%s 少了参数 %s", &*x.func, *n)));
        };
        if a.k != VKind::Float {
            return Err(err_at(&a.tok, tf!("%s 的参数 %s 要是数值", &*x.func, *n)));
        }
    }
    Ok(())
}

/// a, or def when not given.
pub(crate) fn or(a: &Cx, def: f64) -> Cx {
    if given(a) { a.clone() } else { konst_x(def) }
}

/// A length argument: na as 0.
pub(crate) fn length(v: f64) -> i64 {
    if v.is_nan() { 0 } else { v.round() as i64 }
}

/// The values of buffer b up to the bar, the last n of them; None while fewer.
pub(crate) fn win(m: &Machine, b: usize, n: i64) -> Option<&[f64]> {
    if n < 1 || (m.i as i64) < n - 1 {
        return None;
    }
    Some(&m.buf[b][m.i + 1 - n as usize..=m.i])
}

/// Buffer b, k bars back.
pub(crate) fn past(m: &Machine, b: usize, k: i64) -> f64 {
    if k < 0 || k > m.i as i64 {
        return f64::NAN;
    }
    m.buf[b][m.i - k as usize]
}

/// A bar value series: close, hl2, …
pub(crate) fn bar_x(key: &'static str) -> Cx {
    let mut v = num_x(move |m| m.source(key));
    v.hist = Some(Arc::new(move |m: &mut Machine, k: i64| {
        if k > m.i as i64 {
            return f64::NAN;
        }
        source_of(m.bars[(m.i as i64 - k) as usize], key)
    }));
    v.source = key;
    v
}

/// The true range; na on the first bar unless handle_na, then high - low.
pub(crate) fn true_range(m: &Machine, handle_na: bool) -> f64 {
    let b = m.bars[m.i];
    if m.i == 0 {
        return if handle_na { b.h - b.l } else { f64::NAN };
    }
    let pc = m.bars[m.i - 1].c;
    rb_lang::go::max(b.h - b.l, rb_lang::go::max((b.h - pc).abs(), (b.l - pc).abs()))
}

pub(crate) fn round_half_up(v: f64) -> f64 {
    (v + 0.5).floor()
}

pub(crate) fn channel(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// The alpha of transparency t, 0 opaque to 100 clear.
pub(crate) fn alpha_of(t: f64) -> u8 {
    (255.0 * (1.0 - t.clamp(0.0, 100.0) / 100.0)).round() as u8
}

impl Compiler {
    /// Keeps v's values by bar in a buffer of its own: what gives and records
    /// the bar's, and the buffer.
    pub(crate) fn record(&mut self, v: &Cx) -> (NumFn, usize) {
        let b = self.slot(crate::run::SERIES_BUFFER, false);
        let f = v.num();
        let rec = Arc::new(move |m: &mut Machine| {
            let x = f(m);
            let i = m.i;
            m.buf[b][i] = x;
            x
        });
        (rec, b)
    }

    /// Gives src's last ln values up to the bar.
    fn window(&mut self, src: &Cx, ln: &Cx) -> Window {
        // depth counts the functions among local
        if self.local > self.depth
            && let Some(hist) = src.hist.clone()
        {
            // In an if, a switch or a loop, the call may not run on every bar,
            // and a window it kept would have holes: one of high, of a
            // variable, is read from the source's own past instead.
            if src.hist_slot > 0 {
                self.require_history(src.hist_slot - 1, ln);
            }
            return Window::Past(hist, ln.num());
        }
        let (rec, b) = self.record(src);
        Window::Kept(rec, b, ln.num())
    }

    /// ta.ema (alpha 2/(n+1)) or ta.rma (1/n): seeded with the SMA of the
    /// first n values, then each value weighed in by alpha.
    fn smooth(&mut self, src: &Cx, ln: &Cx, alpha: fn(i64) -> f64) -> Cx {
        let (rec, b) = self.record(src);
        let o = self.previous_slot();
        let ln = ln.num();
        num_x(move |m| {
            let v = rec(m);
            let n = length(ln(m));
            let value = if m.i > 0 && !m.history(o, 1).is_nan() && n >= 1 {
                let al = alpha(n);
                al * v + (1.0 - al) * m.history(o, 1)
            } else {
                match win(m, b, n) {
                    Some(w) if !any_nan(w) => mean(w),
                    _ => f64::NAN,
                }
            };
            m.regs[o] = value;
            value
        })
    }

    /// f of the last ln values of src, na while there are fewer or one is na.
    fn full_window(&mut self, src: &Cx, ln: &Cx, f: fn(&[f64]) -> f64) -> Cx {
        let (rec, b) = self.record(src);
        let ln = ln.num();
        num_x(move |m| {
            rec(m);
            let n = length(ln(m));
            match win(m, b, n) {
                Some(w) if !any_nan(w) => f(w),
                _ => f64::NAN,
            }
        })
    }

    fn wma(&mut self, src: &Cx, ln: &Cx) -> Cx {
        self.full_window(src, ln, wma_of)
    }

    fn sma(&mut self, src: &Cx, ln: &Cx) -> Cx {
        self.full_window(src, ln, mean)
    }

    fn deviation(&mut self, a: &[Cx], x: &CallX, root: bool) -> CResult {
        need(x, a, &["source", "length"], &["source", "length"])?;
        let (rec, b) = self.record(&a[0]);
        let (ln, biased) = (a[1].num(), or(&a[2], 1.0).num());
        Ok(num_x(move |m| {
            rec(m);
            let n = length(ln(m));
            let (mut s, len) = match win(m, b, n) {
                Some(w) if !any_nan(w) => {
                    let mu = mean(w);
                    (w.iter().fold(0.0, |s, v| s + (v - mu) * (v - mu)), w.len())
                }
                _ => return f64::NAN,
            };
            let mut d = len as f64;
            if !truth(biased(m)) {
                d -= 1.0;
            }
            s /= d;
            if root { s.sqrt() } else { s }
        }))
    }

    fn change(&mut self, a: &[Cx], x: &CallX, f: fn(f64, f64) -> f64) -> CResult {
        if !given(&a[0]) || a[0].k != VKind::Float {
            return Err(err_at(&x.t, tf!("%s 少了参数 source", &*x.func)));
        }
        let (rec, b) = self.record(&a[0]);
        let ln = or(&a[1], 1.0).num();
        Ok(num_x(move |m| {
            let v = rec(m);
            let k = length(ln(m));
            f(v, past(m, b, k))
        }))
    }

    /// The running sum of src, na as nothing added.
    pub(crate) fn cum(&mut self, src: Cx) -> Cx {
        let o = self.previous_slot();
        let src = src.num();
        num_x(move |m| {
            let v = src(m);
            let mut sum = 0.0;
            if m.i > 0 && !m.history(o, 1).is_nan() {
                sum = m.history(o, 1);
            }
            if !v.is_nan() {
                sum += v;
            }
            m.regs[o] = sum;
            sum
        })
    }

    fn all_time(&mut self, src: &Cx, f: fn(f64, f64) -> f64) -> Cx {
        let o = self.previous_slot();
        let src = src.num();
        num_x(move |m| {
            let mut v = src(m);
            if m.i > 0 && !m.history(o, 1).is_nan() {
                let before = m.history(o, 1);
                v = if v.is_nan() { before } else { f(v, before) };
            }
            m.regs[o] = v;
            v
        })
    }

    fn cross(&mut self, a: &[Cx], x: &CallX, f: fn(f64, f64) -> bool) -> CResult {
        need(x, a, &["source1", "source2"], &["source1", "source2"])?;
        let (ra, ba) = self.record(&a[0]);
        let (rb, bb) = self.record(&a[1]);
        Ok(num_x(move |m| {
            let p = ra(m) - rb(m);
            let q = past(m, ba, 1) - past(m, bb, 1);
            if p.is_nan() || q.is_nan() {
                return 0.0;
            }
            bool_f(f(p, q))
        }))
    }

    fn trend(&mut self, a: &[Cx], x: &CallX, sign: f64) -> CResult {
        need(x, a, &["source", "length"], &["source", "length"])?;
        let (rec, b) = self.record(&a[0]);
        let ln = a[1].num();
        Ok(num_x(move |m| {
            let v = rec(m);
            let n = length(ln(m));
            if (m.i as i64) < n || v.is_nan() {
                return 0.0;
            }
            for k in 1..=n {
                if (v - past(m, b, k)) * sign <= 0.0 {
                    return 0.0;
                }
            }
            1.0
        }))
    }

    /// The value of the bar rightbars back when it is above (sign 1) or below
    /// all leftbars bars before it and rightbars after it, else na.
    fn pivot(&mut self, a: &[Cx], x: &CallX, def: &'static str, sign: f64) -> CResult {
        let (mut src, mut left, mut right) = (a[0].clone(), a[1].clone(), a[2].clone());
        if !given(&right) {
            (src, left, right) = (bar_x(def), a[0].clone(), a[1].clone());
        }
        if !given(&src) || !given(&left) || !given(&right) {
            return Err(err_at(&x.t, tf!("%s 少了参数", &*x.func)));
        }
        let (rec, b) = self.record(&src);
        let (left, right) = (left.num(), right.num());
        Ok(num_x(move |m| {
            rec(m);
            let (l, r) = (length(left(m)), length(right(m)));
            let Some(w) = win(m, b, l.saturating_add(r).saturating_add(1)) else { return f64::NAN };
            let l = l as usize;
            let p = w[l];
            if p.is_nan() {
                return f64::NAN;
            }
            // As TradingView: a value equal to one on its left is still a
            // pivot, one equal to a value on its right is not, so of equal
            // highs (or lows) the newest is the pivot.
            for (j, &v) in w.iter().enumerate() {
                if j == l {
                    continue;
                }
                let d = (p - v) * sign;
                if v.is_nan() || d < 0.0 || d == 0.0 && j > l {
                    return f64::NAN;
                }
            }
            p
        }))
    }

    /// The volume weighted average of src from the start of each trading day,
    /// or the bars anchor holds on, on; with a multiplier (mult given), a tuple
    /// of that and the bands that many standard deviations above and below it.
    pub(crate) fn vwap(&mut self, src: Cx, anchor: Cx, mult: Cx) -> Cx {
        let (pv, vv, p2) = (self.previous_slot(), self.previous_slot(), self.previous_slot());
        let src = src.num();
        let anchor = given(&anchor).then(|| anchor.num());
        let calc = move |m: &mut Machine| -> (f64, f64) {
            let p = src(m);
            let bar = m.bars[m.i];
            let v = bar.v;
            let mut start = m.i == 0;
            if let Some(anchor) = &anchor {
                start = start || truth(anchor(m));
            } else if !start {
                let before = m.bars[m.i - 1].t;
                start = m.day_of(bar.t) != m.day_of(before);
            }
            let (mut a, mut b, mut s) = (p * v, v, p * p * v);
            if !start {
                (a, b, s) = (a + m.history(pv, 1), b + m.history(vv, 1), s + m.history(p2, 1));
            }
            (m.regs[pv], m.regs[vv], m.regs[p2]) = (a, b, s);
            if b == 0.0 {
                return (f64::NAN, f64::NAN);
            }
            let w = a / b;
            (w, go::max(s / b - w * w, 0.0).sqrt())
        };
        if !given(&mult) {
            return num_x(move |m| calc(m).0);
        }
        let mult = mult.num();
        tuple_x(3, move |m| {
            let (w, sd) = calc(m);
            let k = mult(m);
            vec![w, w + sd * k, w - sd * k]
        })
    }
}

impl Machine {
    /// When the period tf ("D", "W", "M", or minutes) the bar opening at t is
    /// in starts.
    pub(crate) fn period_of(&mut self, tf: &str, t: i64) -> i64 {
        let Some((n, unit)) = parse_tf(tf) else { return t };
        let spans = |t: i64, unit_ms: i64| {
            let span = n.saturating_mul(unit_ms);
            t / span * span
        };
        match unit {
            b'S' => spans(t, 1000),
            0 => spans(t, 60_000),
            b'D' => {
                let d = self.day_of(t);
                if n == 1 { d } else { spans(d, 86_400_000) }
            }
            b'W' => {
                let at = self.env.loc.civil(t);
                let back = (i64::from(at.weekday) + 6) % 7;
                let monday = self.env.loc.date(at.year, i64::from(at.month), i64::from(at.day) - back, 0, 0, 0);
                if n == 1 { monday } else { spans(monday, 7 * 86_400_000) }
            }
            b'M' => {
                let at = self.env.loc.civil(t);
                let first = (i64::from(at.month) - 1) / n * n + 1;
                self.env.loc.date(at.year, first, 1, 0, 0, 0)
            }
            _ => t,
        }
    }
}

/// The last values of a source: kept by bar, or read from its own past.
enum Window {
    Kept(NumFn, usize, NumFn),
    Past(HistFn, NumFn),
}

impl Window {
    /// f of them, oldest first; None while there are fewer than asked for.
    fn with<R>(&self, m: &mut Machine, f: impl FnOnce(&[f64]) -> R) -> Option<R> {
        match self {
            Window::Kept(rec, b, ln) => {
                rec(m);
                let n = length(ln(m));
                win(m, *b, n).map(f)
            }
            Window::Past(hist, ln) => {
                let n = length(ln(m));
                if n < 1 || (m.i as i64) < n - 1 {
                    return None;
                }
                let w: Vec<f64> = (0..n).rev().map(|k| hist(m, k)).collect();
                Some(f(&w))
            }
        }
    }
}

fn any_nan(w: &[f64]) -> bool {
    w.iter().any(|v| v.is_nan())
}

fn mean(w: &[f64]) -> f64 {
    w.iter().fold(0.0, |s, v| s + v) / w.len() as f64
}

fn wma_of(w: &[f64]) -> f64 {
    let (mut s, mut norm) = (0.0, 0.0);
    for (j, v) in w.iter().enumerate() {
        let weight = (j + 1) as f64;
        s += v * weight;
        norm += weight;
    }
    s / norm
}

fn ema_alpha(n: i64) -> f64 {
    2.0 / (n as f64 + 1.0)
}

fn rma_alpha(n: i64) -> f64 {
    1.0 / n as f64
}

/// The highest (sign 1) or lowest value of w that is not na.
fn extreme(w: &[f64], sign: f64) -> f64 {
    let mut r = f64::NAN;
    for &v in w {
        if !v.is_nan() && (r.is_nan() || (v - r) * sign > 0.0) {
            r = v;
        }
    }
    r
}

/// How many bars back from the newest the highest (sign 1) or lowest value of
/// w is, negative: the newest of those alike.
fn extreme_at(w: &[f64], sign: f64) -> f64 {
    let (mut best, mut at) = (f64::NAN, f64::NAN);
    for (j, &v) in w.iter().enumerate().rev() {
        if !v.is_nan() && (best.is_nan() || (v - best) * sign > 0.0) {
            best = v;
            at = j as f64 - (w.len() - 1) as f64;
        }
    }
    at
}

/// The values of w that are not na, in order.
fn sorted(w: &[f64]) -> Vec<f64> {
    let mut s: Vec<f64> = w.iter().copied().filter(|v| !v.is_nan()).collect();
    s.sort_by(f64::total_cmp);
    s
}

/// A function of a source's last length values: f is given them, oldest
/// first. One argument is the length, the source then def ("high" for
/// ta.highest).
fn rolling(def: &'static str, f: fn(&[f64]) -> f64) -> Bfn {
    Bfn::new(&["source", "length"], move |c, a, x| {
        let (mut src, mut ln) = (a[0].clone(), a[1].clone());
        if !def.is_empty() && !given(&ln) {
            (src, ln) = (bar_x(def), a[0].clone());
        }
        if !given(&src) || !given(&ln) {
            return Err(err_at(&x.t, tf!("%s 少了参数", &*x.func)));
        }
        let window = c.window(&src, &ln);
        Ok(num_x(move |m| window.with(m, f).unwrap_or(f64::NAN)))
    })
}

fn smoothing(alpha: fn(i64) -> f64) -> Bfn {
    Bfn::new(&["source", "length"], move |c, a, x| {
        need(x, a, &["source", "length"], &["source", "length"])?;
        Ok(c.smooth(&a[0], &a[1], alpha))
    })
}

/// A builtin of numbers alone, folded to a constant when they are. Its first
/// required params must be given: math.abs(), typed with its argument still to
/// come, is an error, not a fold of nothing.
fn pure(params: &'static [&'static str], required: usize, f: impl Fn(&[Cx]) -> Cx + Send + Sync + 'static) -> Bfn {
    Bfn::new(params, move |_, a, x| {
        need(x, a, params, &params[..required])?;
        for (i, v) in a.iter().enumerate() {
            if given(v) && v.k != VKind::Float {
                return Err(err_at(&v.tok, tf!("%s 的参数 %s 要是数值", &*x.func, params[i.min(params.len() - 1)])));
            }
        }
        Ok(f(a))
    })
    .pure()
}

/// pure for a function whose number is a packed color.
fn color_fn(params: &'static [&'static str], required: usize, f: impl Fn(&[Cx]) -> Cx + Send + Sync + 'static) -> Bfn {
    pure(params, required, move |a| {
        let mut v = f(a);
        v.lit = "color";
        v
    })
}

fn math1(f: fn(f64) -> f64) -> Bfn {
    pure(&["number"], 1, move |a| {
        let v = a[0].num();
        num_x(move |m| f(v(m)))
    })
}

/// Folds the numbers given, as math.max does: na when one is.
fn fold(f: fn(f64, f64) -> f64, avg: bool) -> Bfn {
    Bfn::new(&["number0", "number1", "number…"], move |_, a, x| {
        let mut xs = Vec::new();
        for v in a.iter().filter(|v| given(v)) {
            if v.k != VKind::Float {
                return Err(err_at(&v.tok, tf!("%s 的参数要是数值", &*x.func)));
            }
            xs.push(v.num());
        }
        if xs.len() < 2 {
            return Err(err_at(&x.t, tf!("%s 至少要两个数", &*x.func)));
        }
        Ok(num_x(move |m| {
            let mut r = xs[0](m);
            for v in &xs[1..] {
                let y = v(m);
                if r.is_nan() || y.is_nan() {
                    return f64::NAN;
                }
                r = f(r, y);
            }
            if avg { r / xs.len() as f64 } else { r }
        }))
    })
    .pure()
}

fn channel_fn(k: usize) -> Bfn {
    pure(&["color"], 1, move |a| {
        let color = a[0].num();
        num_x(move |m| {
            let Some((r, g, b, al)) = unpack(color(m)) else { return f64::NAN };
            match k {
                0 => f64::from(r),
                1 => f64::from(g),
                2 => f64::from(b),
                _ => ((1.0 - f64::from(al) / 255.0) * 100.0).round(),
            }
        })
    })
}

fn str_fn(f: fn(char) -> char) -> Bfn {
    Bfn::new(&["source"], move |_, a, x| {
        if !given(&a[0]) || a[0].k != VKind::Str {
            return Err(err_at(&x.t, tf!("%s 要一段文字", &*x.func)));
        }
        let s = a[0].text();
        Ok(text_x(move |m| s(m).chars().map(f).collect::<String>().into()))
    })
    .pure()
}

// Go maps case rune for rune: a letter whose other case is several stays.
fn upper(c: char) -> char {
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The ticker a symbol argument names, the chart's when it is not text.
fn chart_ticker() -> Cx {
    text_x(|m| m.env.ticker.clone())
}

fn without_heikin(s: &str) -> &str {
    s.strip_prefix("__ha__:").unwrap_or(s)
}

fn time_fn(close: bool) -> Bfn {
    Bfn::new(&["timeframe", "session", "timezone"], move |_, a, _| {
        let tf = if given(&a[0]) {
            if a[0].k != VKind::Str {
                return Err(err_at(&a[0].tok, rb_lang::t("time() 的周期要是文字，如 \"D\"")));
            }
            Some(a[0].text())
        } else {
            None
        };
        let session = (given(&a[1]) && a[1].k == VKind::Str).then(|| a[1].text());
        let zone = (given(&a[2]) && a[2].k == VKind::Str).then(|| a[2].text());
        Ok(num_x(move |m| {
            let bt = m.bars[m.i].t;
            if let Some(session) = &session {
                let spec = session(m);
                let spec = spec.trim();
                if !spec.is_empty() {
                    let mut loc = m.env.loc.clone();
                    if let Some(zone) = &zone
                        && let Some(z) = Zone::load(&zone(m))
                    {
                        loc = z;
                    }
                    if !in_session(&loc.civil(bt), spec) {
                        return f64::NAN;
                    }
                }
            }
            let tf = tf.as_ref().map(|f| f(m)).unwrap_or_default();
            let (mut start, mut span) = (bt, m.env.interval_ms);
            if !tf.is_empty() && tf != m.env.period {
                start = m.period_of(&tf, bt);
                span = tf_millis(&tf, &m.env);
            }
            if close { start.saturating_add(span) as f64 } else { start as f64 }
        }))
    })
}

/// Whether at is in the session spec, "0930-1600,1700-2000:23456"; one that
/// cannot be read holds every time.
fn in_session(at: &Civil, spec: &str) -> bool {
    let (hours, days) = spec.split_once(':').unwrap_or((spec, ""));
    if !days.is_empty() && !days.contains(char::from(b'0' + at.weekday as u8 + 1)) {
        return false;
    }
    let cur = i64::from(at.hour) * 100 + i64::from(at.minute);
    for part in hours.split(',') {
        let Some((a, b)) = part.trim().split_once('-') else { return true };
        if a.len() != 4 || b.len() != 4 {
            return true;
        }
        let (Ok(s), Ok(e)) = (a.parse::<i64>(), b.parse::<i64>()) else { return true };
        if s <= e && cur >= s && cur < e || s > e && (cur >= s || cur < e) {
            return true;
        }
    }
    false
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// The dates timestamp(dateString) reads, its zone cut off: ISO 8601's, with a
/// T or a space, and RFC 2822's, with or without the time, as Go's layouts
/// name them.
const DATE_LAYOUTS: [&str; 14] = [
    "Y-m-dTH:M:S",
    "Y-m-dTH:M",
    "Y-m-d H:M:S",
    "Y-m-d H:M",
    "Y-m-d",
    "j b Y H:M:S",
    "j b Y H:M",
    "j b Y",
    "a, j b Y H:M:S",
    "a, j b Y H:M",
    "a, j b Y",
    "b j Y H:M:S",
    "b j Y H:M",
    "b j Y",
];

/// The number of at least min and at most max digits s starts with.
fn digits(s: &mut &str, min: usize, max: usize) -> Option<i64> {
    let n = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
    if n < min {
        return None;
    }
    let v = s[..n].parse().ok()?;
    *s = &s[n..];
    Some(v)
}

/// Which of names s starts with, in any case.
fn word(s: &mut &str, names: &[&str]) -> Option<usize> {
    let head = s.get(..3)?;
    let at = names.iter().position(|n| head.eq_ignore_ascii_case(n))?;
    *s = &s[3..];
    Some(at)
}

/// s read by one layout, as Go's time.Parse reads it: year, month, day, hour,
/// minute, second and milliseconds.
fn read_layout(layout: &str, mut s: &str) -> Option<[i64; 7]> {
    let mut out = [0, 1, 1, 0, 0, 0, 0];
    for c in layout.chars() {
        match c {
            'Y' => out[0] = digits(&mut s, 4, 4)?,
            'm' => out[1] = digits(&mut s, 2, 2)?,
            'd' => out[2] = digits(&mut s, 2, 2)?,
            'j' => out[2] = digits(&mut s, 1, 2)?,
            'H' => out[3] = digits(&mut s, 1, 2)?,
            'M' => out[4] = digits(&mut s, 2, 2)?,
            'S' => {
                out[5] = digits(&mut s, 2, 2)?;
                // a fraction of a second is read though the layout has none
                if let Some(rest) = s.strip_prefix(['.', ','])
                    && rest.starts_with(|c: char| c.is_ascii_digit())
                {
                    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                    out[6] = format!("{:0<3}", &rest[..n.min(3)]).parse().ok()?;
                    s = &rest[n..];
                }
            }
            'b' => out[1] = word(&mut s, &MONTHS)? as i64 + 1,
            'a' => {
                word(&mut s, &["sun", "mon", "tue", "wed", "thu", "fri", "sat"])?;
            }
            ' ' => {
                let rest = s.trim_start_matches(' ');
                if rest.len() == s.len() && !s.is_empty() {
                    return None;
                }
                s = rest;
            }
            c => s = s.strip_prefix(c)?,
        }
    }
    let [year, month, day, hour, minute, second, _] = out;
    let next = if month == 12 { days_from_civil(year + 1, 1, 1) } else { days_from_civil(year, month as u32 % 12 + 1, 1) };
    let days_in_month = if (1..=12).contains(&month) { next - days_from_civil(year, month as u32, 1) } else { 0 };
    (s.is_empty() && day >= 1 && day <= days_in_month && hour < 24 && minute < 60 && second < 60).then_some(out)
}

/// timestamp's dateString in Unix milliseconds. Its zone is Z, an offset on
/// the time (15:30:00+02:00) or a word of its own (+0200, GMT+5, UTC); with
/// none it is UTC, as TradingView has it.
fn parse_date(s: &str) -> Option<i64> {
    let mut s = s.trim();
    let mut loc = Zone::default();
    let last_word = s.rfind(' ').filter(|&sp| sp > 0).and_then(|sp| Some((sp, date_zone(&s[sp + 1..])?)));
    if let Some(rest) = s.strip_suffix('Z') {
        s = rest;
    } else if let Some((sp, z)) = last_word {
        (s, loc) = (&s[..sp], z);
    } else if let Some(i) = s.rfind(['+', '-']).filter(|&i| i > 0 && s[..i].contains(':'))
        && let Some(z) = offset_zone(&s[i..])
    {
        (s, loc) = (&s[..i], z);
    }
    let [y, mo, d, h, mi, sec, ms] = DATE_LAYOUTS.iter().find_map(|l| read_layout(l, s))?;
    Some(loc.date(y, mo, d, h, mi, sec) + ms)
}

/// The zone a date string's last word names, None for none.
fn date_zone(w: &str) -> Option<Zone> {
    if w.starts_with(['+', '-']) {
        offset_zone(w)
    } else if w.starts_with("GMT") || w.starts_with("UTC") {
        format_time_location(w)
    } else {
        None
    }
}

/// Go's int() of a float on amd64: what does not fit is the smallest int.
fn go_int(v: f64) -> i64 {
    if v.is_nan() || !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&v) { i64::MIN } else { v as i64 }
}

fn compile_timestamp(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    if given(&a[0]) && a[0].k == VKind::Str {
        if given(&a[1]) {
            // timestamp(timezone, year, month, …)
            return Err(err_at(&x.t, rb_lang::t("OpenBar 的 timestamp 不支持时区参数")));
        }
        if !a[0].konst {
            return Err(err_at(&x.t, rb_lang::t("timestamp 的日期要是固定的文字")));
        }
        let Some(t) = parse_date(&a[0].ks) else {
            return Err(err_at(&x.t, tf!("timestamp 读不懂日期 %q", &*a[0].ks)));
        };
        return Ok(konst_x(t as f64));
    }
    need(x, a, &["year", "month", "day"], &["year", "month", "day"])?;
    let parts =
        [a[0].num(), a[1].num(), a[2].num(), or(&a[3], 0.0).num(), or(&a[4], 0.0).num(), or(&a[5], 0.0).num()];
    Ok(num_x(move |m| {
        let [y, mo, d, h, mi, s] = std::array::from_fn(|i| go_int(parts[i](m)));
        m.env.loc.date(y, mo, d, h, mi, s) as f64
    }))
}

/// The ta, math, str, color, time and ticker functions of builtinFuncs.
pub(crate) fn register(r: &mut Registry) {
    r.func(
        "na",
        pure(&["x"], 1, |a| {
            let v = a[0].num();
            num_x(move |m| bool_f(v(m).is_nan()))
        }),
    );
    r.func(
        "nz",
        pure(&["source", "replacement"], 1, |a| {
            let (v, def) = (a[0].num(), or(&a[1], 0.0).num());
            num_x(move |m| {
                let x = v(m);
                if x.is_nan() { def(m) } else { x }
            })
        }),
    );
    r.func(
        "iff",
        pure(&["condition", "then", "_else"], 3, |a| {
            let (cond, then, els) = (a[0].num(), a[1].num(), a[2].num());
            num_x(move |m| if truth(cond(m)) { then(m) } else { els(m) })
        }),
    );
    r.func("int", math1(f64::trunc));
    for name in ["float", "color"] {
        r.func(name, pure(&["x"], 1, |a| Cx { f: Some(a[0].num()), ..Cx::default() }));
    }
    r.func(
        "bool",
        pure(&["x"], 1, |a| {
            let v = a[0].num();
            num_x(move |m| bool_f(truth(v(m))))
        }),
    );
    r.func(
        "fixnan",
        Bfn::new(&["source"], |c, a, x| {
            need(x, a, &["source"], &["source"])?;
            let o = c.previous_slot();
            let src = a[0].num();
            Ok(num_x(move |m| {
                let mut v = src(m);
                if v.is_nan() && m.i > 0 {
                    v = m.history(o, 1);
                }
                m.regs[o] = v;
                v
            }))
        }),
    );
    register_math(r);
    register_ta(r);
    register_str(r);
    register_color(r);
    register_time(r);
}

fn register_math(r: &mut Registry) {
    let one: [(&str, fn(f64) -> f64); 16] = [
        ("math.abs", f64::abs),
        ("math.acos", f64::acos),
        ("math.asin", f64::asin),
        ("math.atan", f64::atan),
        ("math.ceil", f64::ceil),
        ("math.cos", f64::cos),
        ("math.exp", f64::exp),
        ("math.floor", f64::floor),
        ("math.log", f64::ln),
        ("math.log10", f64::log10),
        ("math.sin", f64::sin),
        ("math.sqrt", f64::sqrt),
        ("math.tan", f64::tan),
        ("math.todegrees", |v| v * 180.0 / std::f64::consts::PI),
        ("math.toradians", |v| v * std::f64::consts::PI / 180.0),
        ("math.sign", |v| {
            if v > 0.0 {
                1.0
            } else if v < 0.0 {
                -1.0
            } else {
                v
            }
        }),
    ];
    for (name, f) in one {
        r.func(name, math1(f));
    }
    r.func(
        "math.pow",
        pure(&["base", "exponent"], 2, |a| {
            let (b, e) = (a[0].num(), a[1].num());
            num_x(move |m| b(m).powf(e(m)))
        }),
    );
    r.func(
        "math.round",
        pure(&["number", "precision"], 1, |a| {
            let v = a[0].num();
            if !given(&a[1]) {
                return num_x(move |m| round_half_up(v(m)));
            }
            let precision = a[1].num();
            num_x(move |m| {
                let p = 10f64.powf(precision(m).round());
                round_half_up(v(m) * p) / p
            })
        }),
    );
    r.func(
        "math.round_to_mintick",
        Bfn::new(&["number"], |_, a, _| {
            let v = a[0].num();
            Ok(num_x(move |m| {
                let tick = m.tick();
                round_half_up(v(m) / tick) * tick
            }))
        }),
    );
    r.func("math.max", fold(go::max, false));
    r.func("math.min", fold(go::min, false));
    r.func("math.avg", fold(|a, b| a + b, true));
    r.func(
        "math.sum",
        rolling("", |w| if any_nan(w) { f64::NAN } else { w.iter().fold(0.0, |s, v| s + v) }),
    );
}

fn register_ta(r: &mut Registry) {
    r.func("ta.sma", rolling("", |w| if any_nan(w) { f64::NAN } else { mean(w) }));
    r.func("ta.ema", smoothing(ema_alpha));
    r.func("ta.rma", smoothing(rma_alpha));
    r.func("ta.wma", rolling("", |w| if any_nan(w) { f64::NAN } else { wma_of(w) }));
    r.func("ta.stdev", Bfn::new(&["source", "length", "biased"], |c, a, x| c.deviation(a, x, true)));
    r.func("ta.variance", Bfn::new(&["source", "length", "biased"], |c, a, x| c.deviation(a, x, false)));
    r.func(
        "ta.dev",
        rolling("", |w| {
            if any_nan(w) {
                return f64::NAN;
            }
            let mu = mean(w);
            w.iter().fold(0.0, |s, v| s + (v - mu).abs()) / w.len() as f64
        }),
    );
    r.func(
        "ta.median",
        rolling("", |w| {
            let s = sorted(w);
            let n = s.len();
            if n == 0 {
                f64::NAN
            } else if n % 2 == 1 {
                s[n / 2]
            } else {
                (s[n / 2 - 1] + s[n / 2]) / 2.0
            }
        }),
    );
    r.func("ta.highest", rolling("high", |w| extreme(w, 1.0)));
    r.func("ta.lowest", rolling("low", |w| extreme(w, -1.0)));
    r.func("ta.highestbars", rolling("high", |w| extreme_at(w, 1.0)));
    r.func("ta.lowestbars", rolling("low", |w| extreme_at(w, -1.0)));
    r.func("ta.range", rolling("", |w| extreme(w, 1.0) - extreme(w, -1.0)));
    r.func(
        "ta.percentile_nearest_rank",
        Bfn::new(&["source", "length", "percentage"], |c, a, x| {
            need(x, a, &["source", "length", "percentage"], &["source", "length", "percentage"])?;
            let window = c.window(&a[0], &a[1]);
            let percentage = a[2].num();
            Ok(num_x(move |m| {
                let s = window.with(m, sorted);
                let p = percentage(m);
                match s {
                    Some(s) if !s.is_empty() && (0.0..=100.0).contains(&p) => {
                        let rank = ((p * s.len() as f64 / 100.0).ceil() as usize).max(1);
                        s[rank - 1]
                    }
                    _ => f64::NAN,
                }
            }))
        }),
    );
    r.func(
        "ta.percentrank",
        rolling("", |w| {
            let cur = w[w.len() - 1];
            if cur.is_nan() {
                return f64::NAN;
            }
            let k = w[..w.len() - 1].iter().filter(|&&v| v <= cur).count();
            100.0 * k as f64 / (w.len() - 1) as f64
        }),
    );
    r.func(
        "ta.vwma",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            let src = a[0].num();
            let pv = c.sma(&num_x(move |m| src(m) * m.bars[m.i].v), &a[1]).num();
            let v = c.sma(&num_x(|m| m.bars[m.i].v), &a[1]).num();
            Ok(num_x(move |m| {
                let (p, q) = (pv(m), v(m));
                if q == 0.0 { f64::NAN } else { p / q }
            }))
        }),
    );
    r.func(
        "ta.hma",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            let ln = a[1].num();
            let l = ln.clone();
            let half = c.wma(&a[0], &num_x(move |m| (l(m) / 2.0).floor())).num();
            let full = c.wma(&a[0], &a[1]).num();
            let diff = num_x(move |m| 2.0 * half(m) - full(m));
            Ok(c.wma(&diff, &num_x(move |m| ln(m).sqrt().round())))
        }),
    );
    r.func(
        "ta.alma",
        Bfn::new(&["series", "length", "offset", "sigma", "floor"], |c, a, x| {
            need(x, a, &["series", "length", "offset", "sigma"], &["series", "length", "offset", "sigma"])?;
            let (rec, b) = c.record(&a[0]);
            let (ln, offset, sigma, floor) = (a[1].num(), a[2].num(), a[3].num(), or(&a[4], 0.0).num());
            Ok(num_x(move |m| {
                rec(m);
                let n = length(ln(m));
                if win(m, b, n).is_none_or(any_nan) {
                    return f64::NAN;
                }
                let (off, sig) = (offset(m), sigma(m));
                let mut mm = off * (n - 1) as f64;
                if truth(floor(m)) {
                    mm = mm.floor();
                }
                let s = n as f64 / sig;
                let (mut norm, mut sum) = (0.0, 0.0);
                for (i, v) in win(m, b, n).unwrap_or_default().iter().enumerate() {
                    let d = i as f64 - mm;
                    let weight = (-(d * d) / (2.0 * s * s)).exp();
                    norm += weight;
                    sum += v * weight;
                }
                sum / norm
            }))
        }),
    );
    r.func(
        "ta.swma",
        Bfn::new(&["source"], |c, a, x| {
            need(x, a, &["source"], &["source"])?;
            let (rec, b) = c.record(&a[0]);
            Ok(num_x(move |m| {
                rec(m);
                match win(m, b, 4) {
                    Some(w) => w[0] / 6.0 + w[1] * 2.0 / 6.0 + w[2] * 2.0 / 6.0 + w[3] / 6.0,
                    None => f64::NAN,
                }
            }))
        }),
    );
    r.func(
        "ta.linreg",
        Bfn::new(&["source", "length", "offset"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            let (rec, b) = c.record(&a[0]);
            let (ln, offset) = (a[1].num(), or(&a[2], 0.0).num());
            Ok(num_x(move |m| {
                rec(m);
                let n = length(ln(m));
                let (sx, sy, sxx, sxy) = match win(m, b, n) {
                    Some(w) if !any_nan(w) => w.iter().enumerate().fold((0.0, 0.0, 0.0, 0.0), |(sx, sy, sxx, sxy), (j, v)| {
                        let fx = j as f64;
                        (sx + fx, sy + v, sxx + fx * fx, sxy + fx * v)
                    }),
                    _ => return f64::NAN,
                };
                let count = n as f64;
                let d = count * sxx - sx * sx;
                let slope = if d != 0.0 { (count * sxy - sx * sy) / d } else { 0.0 };
                let intercept = (sy - slope * sx) / count;
                intercept + slope * (count - 1.0 - offset(m))
            }))
        }),
    );
    r.func(
        "ta.correlation",
        Bfn::new(&["source1", "source2", "length"], |c, a, x| {
            need(x, a, &["source1", "source2", "length"], &["source1", "source2", "length"])?;
            let (ra, ba) = c.record(&a[0]);
            let (rb, bb) = c.record(&a[1]);
            let ln = a[2].num();
            Ok(num_x(move |m| {
                ra(m);
                rb(m);
                let n = length(ln(m));
                let (Some(wa), Some(wb)) = (win(m, ba, n), win(m, bb, n)) else { return f64::NAN };
                if any_nan(wa) || any_nan(wb) {
                    return f64::NAN;
                }
                let (ma, mb) = (mean(wa), mean(wb));
                let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
                for (&va, &vb) in wa.iter().zip(wb) {
                    let (da, db) = (va - ma, vb - mb);
                    (sab, saa, sbb) = (sab + da * db, saa + da * da, sbb + db * db);
                }
                if saa == 0.0 || sbb == 0.0 {
                    return f64::NAN;
                }
                sab / (saa * sbb).sqrt()
            }))
        }),
    );
    r.func("ta.change", Bfn::new(&["source", "length"], |c, a, x| c.change(a, x, |v, old| v - old)));
    r.func(
        "ta.mom",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            c.change(a, x, |v, old| v - old)
        }),
    );
    r.func(
        "ta.roc",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            c.change(a, x, |v, old| if old == 0.0 { f64::NAN } else { 100.0 * (v - old) / old })
        }),
    );
    r.func(
        "ta.rsi",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            let (rec, b) = c.record(&a[0]);
            let gain = num_x(move |m| {
                let v = rec(m);
                go::max(v - past(m, b, 1), 0.0)
            });
            let up = c.smooth(&gain, &a[1], rma_alpha).num();
            let loss = num_x(move |m| -go::min(m.buf[b][m.i] - past(m, b, 1), 0.0));
            let down = c.smooth(&loss, &a[1], rma_alpha).num();
            Ok(num_x(move |m| {
                let u = up(m);
                let d = down(m);
                if u.is_nan() || d.is_nan() {
                    f64::NAN
                } else if d == 0.0 {
                    100.0
                } else if u == 0.0 {
                    0.0
                } else {
                    100.0 - 100.0 / (1.0 + u / d)
                }
            }))
        }),
    );
    r.func(
        "ta.tr",
        Bfn::new(&["handle_na"], |_, a, _| {
            let handle = or(&a[0], 0.0).num();
            Ok(num_x(move |m| {
                let handle = truth(handle(m));
                true_range(m, handle)
            }))
        }),
    );
    r.func(
        "ta.atr",
        Bfn::new(&["length"], |c, a, x| {
            need(x, a, &["length"], &["length"])?;
            Ok(c.smooth(&num_x(|m| true_range(m, true)), &a[0], rma_alpha))
        }),
    );
    r.func(
        "ta.cum",
        Bfn::new(&["source"], |c, a, x| {
            need(x, a, &["source"], &["source"])?;
            Ok(c.cum(a[0].clone()))
        }),
    );
    r.func("ta.max", Bfn::new(&["source"], |c, a, _| Ok(c.all_time(&a[0], go::max))));
    r.func("ta.min", Bfn::new(&["source"], |c, a, _| Ok(c.all_time(&a[0], go::min))));
    r.func(
        "ta.cross",
        Bfn::new(&["source1", "source2"], |c, a, x| c.cross(a, x, |p, q| p > 0.0 && q <= 0.0 || p < 0.0 && q >= 0.0)),
    );
    r.func("ta.crossover", Bfn::new(&["source1", "source2"], |c, a, x| c.cross(a, x, |p, q| p > 0.0 && q <= 0.0)));
    r.func("ta.crossunder", Bfn::new(&["source1", "source2"], |c, a, x| c.cross(a, x, |p, q| p < 0.0 && q >= 0.0)));
    r.func("ta.rising", Bfn::new(&["source", "length"], |c, a, x| c.trend(a, x, 1.0)));
    r.func("ta.falling", Bfn::new(&["source", "length"], |c, a, x| c.trend(a, x, -1.0)));
    r.func(
        "ta.barssince",
        Bfn::new(&["condition"], |c, a, x| {
            need(x, a, &["condition"], &["condition"])?;
            let last = c.previous_slot();
            let cond = a[0].num();
            Ok(num_x(move |m| {
                let mut at = f64::NAN;
                if m.i > 0 {
                    at = m.history(last, 1);
                }
                if truth(cond(m)) {
                    at = m.i as f64;
                }
                m.regs[last] = at;
                m.i as f64 - at
            }))
        }),
    );
    r.func(
        "ta.valuewhen",
        Bfn::new(&["condition", "source", "occurrence"], |c, a, x| {
            need(x, a, &["condition", "source"], &["condition", "source"])?;
            let (rc, bc) = c.record(&a[0]);
            let (rs, bs) = c.record(&a[1]);
            let occurrence = or(&a[2], 0.0).num();
            Ok(num_x(move |m| {
                rc(m);
                rs(m);
                let mut k = length(occurrence(m));
                for j in (0..=m.i).rev() {
                    if truth(m.buf[bc][j]) {
                        if k == 0 {
                            return m.buf[bs][j];
                        }
                        k -= 1;
                    }
                }
                f64::NAN
            }))
        }),
    );
    r.func("ta.pivothigh", Bfn::new(&["source", "leftbars", "rightbars"], |c, a, x| c.pivot(a, x, "high", 1.0)));
    r.func("ta.pivotlow", Bfn::new(&["source", "leftbars", "rightbars"], |c, a, x| c.pivot(a, x, "low", -1.0)));
    r.func(
        "ta.macd",
        Bfn::new(&["source", "fastlen", "slowlen", "siglen"], |c, a, x| {
            let params = ["source", "fastlen", "slowlen", "siglen"];
            need(x, a, &params, &params)?;
            let fast = c.smooth(&a[0], &a[1], ema_alpha).num();
            let slow = c.smooth(&a[0], &a[2], ema_alpha).num();
            let db = c.new_local(false);
            let signal = c.smooth(&num_x(move |m| m.regs[db]), &a[3], ema_alpha).num();
            Ok(tuple_x(3, move |m| {
                let d = fast(m) - slow(m);
                m.regs[db] = d;
                let s = signal(m);
                vec![d, s, d - s]
            }))
        }),
    );
    r.func(
        "ta.stoch",
        Bfn::new(&["source", "high", "low", "length"], |c, a, x| {
            let params = ["source", "high", "low", "length"];
            need(x, a, &params, &params)?;
            let (rh, bh) = c.record(&a[1]);
            let (rl, bl) = c.record(&a[2]);
            let (src, ln) = (a[0].num(), a[3].num());
            Ok(num_x(move |m| {
                rh(m);
                rl(m);
                let v = src(m);
                let n = length(ln(m));
                let (Some(wh), Some(wl)) = (win(m, bh, n), win(m, bl, n)) else { return f64::NAN };
                let (hi, lo) = (extreme(wh, 1.0), extreme(wl, -1.0));
                if hi == lo || hi.is_nan() || lo.is_nan() {
                    return f64::NAN;
                }
                100.0 * (v - lo) / (hi - lo)
            }))
        }),
    );
    r.func(
        "ta.cci",
        Bfn::new(&["source", "length"], |c, a, x| {
            need(x, a, &["source", "length"], &["source", "length"])?;
            let (rec, b) = c.record(&a[0]);
            let ln = a[1].num();
            Ok(num_x(move |m| {
                let v = rec(m);
                let n = length(ln(m));
                let Some(w) = win(m, b, n).filter(|w| !any_nan(w)) else { return f64::NAN };
                let mu = mean(w);
                let dev = w.iter().fold(0.0, |s, u| s + (u - mu).abs()) / w.len() as f64;
                if dev == 0.0 { 0.0 } else { (v - mu) / (0.015 * dev) }
            }))
        }),
    );
    r.func(
        "ta.vwap",
        Bfn::new(&["source", "anchor", "stdev_mult"], |c, a, x| {
            need(x, a, &["source"], &["source"])?;
            Ok(c.vwap(a[0].clone(), a[1].clone(), a[2].clone()))
        }),
    );
}

fn register_str(r: &mut Registry) {
    r.func(
        "str.tostring",
        Bfn::new(&["value", "format"], |c, a, _| {
            let v = a[0].clone();
            if v.k == VKind::Str {
                return Ok(v);
            }
            let value = v.num();
            if let Some(e) = c.enums.get(&v.r.obj).cloned() {
                // its field's title
                return Ok(text_x(move |m| e.title(value(m))));
            }
            if !given(&a[1]) || a[1].k != VKind::Str {
                return Ok(text_x(move |m| num_text(value(m)).into()));
            }
            let format = a[1].text();
            Ok(text_x(move |m| {
                let v = value(m);
                let format = format(m);
                format_number(v, &format, m.tick()).into()
            }))
        })
        .pure(),
    );
    r.func(
        "str.format",
        Bfn::new(&["formatString", "arg…"], |_, a, x| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Err(err_at(&x.t, rb_lang::t("str.format 的第一个参数要是文字")));
            }
            let format = a[0].text();
            let args = a[1..].to_vec();
            Ok(text_x(move |m| {
                let format = format(m);
                format_text(m, &format, &args).into()
            }))
        }),
    );
    r.func(
        "str.split",
        Bfn::new(&["string", "separator"], |c, a, x| {
            if !given(&a[0]) || !given(&a[1]) || a[0].k != VKind::Str || a[1].k != VKind::Str {
                return Err(err_at(&x.t, rb_lang::t("str.split 要两段文字")));
            }
            c.s.arrays = true;
            let (s, sep) = (a[0].text(), a[1].text());
            let mut out = num_x(move |m| {
                let (s, sep) = (s(m), sep(m));
                // an empty separator splits into the characters, as Go's Split
                let ids: Vec<f64> = if sep.is_empty() {
                    s.chars().map(|c| m.intern(c.encode_utf8(&mut [0; 4]))).collect()
                } else {
                    s.split(&*sep).map(|p| m.intern(p)).collect()
                };
                m.new_array(ids, false)
            });
            out.r = Ref::array("string");
            Ok(out)
        }),
    );
    r.func(
        "str.length",
        Bfn::new(&["string"], |_, a, x| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Err(err_at(&x.t, rb_lang::t("str.length 要一段文字")));
            }
            let s = a[0].text();
            Ok(num_x(move |m| s(m).chars().count() as f64))
        })
        .pure(),
    );
    r.func(
        "str.contains",
        Bfn::new(&["source", "str"], |_, a, x| {
            if !given(&a[0]) || !given(&a[1]) || a[0].k != VKind::Str || a[1].k != VKind::Str {
                return Err(err_at(&x.t, rb_lang::t("str.contains 要两段文字")));
            }
            let (s, part) = (a[0].text(), a[1].text());
            Ok(num_x(move |m| {
                let s = s(m);
                bool_f(s.contains(&*part(m)))
            }))
        })
        .pure(),
    );
    r.func("str.upper", str_fn(upper));
    r.func("str.lower", str_fn(lower));
}

fn register_color(r: &mut Registry) {
    r.func(
        "color.new",
        color_fn(&["color", "transp"], 1, |a| {
            let (color, transp) = (a[0].num(), or(&a[1], 0.0).num());
            num_x(move |m| {
                let c = unpack(color(m));
                let t = transp(m);
                match c {
                    Some((r, g, b, _)) if !t.is_nan() => pack(r, g, b, alpha_of(t)),
                    _ => f64::NAN,
                }
            })
        }),
    );
    r.func(
        "color.rgb",
        color_fn(&["red", "green", "blue", "transp"], 3, |a| {
            let (cr, cg, cb, ct) = (a[0].num(), a[1].num(), a[2].num(), or(&a[3], 0.0).num());
            num_x(move |m| {
                let (r, g, b, t) = (cr(m), cg(m), cb(m), ct(m));
                if (r + g + b + t).is_nan() {
                    return f64::NAN;
                }
                pack(channel(r), channel(g), channel(b), alpha_of(t))
            })
        }),
    );
    for (k, name) in ["color.r", "color.g", "color.b", "color.t"].into_iter().enumerate() {
        r.func(name, channel_fn(k));
    }
    r.func(
        "color.from_gradient",
        color_fn(&["value", "bottom_value", "top_value", "bottom_color", "top_color"], 5, |a| {
            let [value, bottom, top, from, to] = std::array::from_fn(|i| a[i].num());
            num_x(move |m| {
                let (v, lo, hi) = (value(m), bottom(m), top(m));
                let c1 = unpack(from(m));
                let c2 = unpack(to(m));
                let (Some((r1, g1, b1, a1)), Some((r2, g2, b2, a2))) = (c1, c2) else { return f64::NAN };
                if v.is_nan() {
                    return f64::NAN;
                }
                let t = if hi != lo { go::min(go::max((v - lo) / (hi - lo), 0.0), 1.0) } else { 0.0 };
                let mix = |p: u8, q: u8| (f64::from(p) + (f64::from(q) - f64::from(p)) * t).round() as u8;
                pack(mix(r1, r2), mix(g1, g2), mix(b1, b2), mix(a1, a2))
            })
        }),
    );
}

fn register_time(r: &mut Registry) {
    r.func("timestamp", Bfn::new(&["year", "month", "day", "hour", "minute", "second"], compile_timestamp));
    r.func(
        "timeframe.change",
        Bfn::new(&["timeframe"], |_, a, x| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Err(err_at(&x.t, rb_lang::t("timeframe.change 的周期要是文字，如 \"D\"")));
            }
            let tf = a[0].text();
            Ok(num_x(move |m| {
                let tf = tf(m);
                if m.i == 0 || tf.is_empty() || tf == m.env.period {
                    return 1.0;
                }
                let (now, before) = (m.bars[m.i].t, m.bars[m.i - 1].t);
                bool_f(m.period_of(&tf, now) != m.period_of(&tf, before))
            }))
        }),
    );
    r.func(
        "timeframe.in_seconds",
        Bfn::new(&["timeframe"], |_, a, _| {
            if !given(&a[0]) {
                return Ok(num_x(|m| (m.env.interval_ms / 1000) as f64));
            }
            if a[0].k != VKind::Str {
                return Err(err_at(&a[0].tok, rb_lang::t("timeframe.in_seconds 的周期要是文字，如 \"D\"")));
            }
            let tf = a[0].text();
            Ok(num_x(move |m| {
                let tf = tf(m);
                (tf_millis(&tf, &m.env) / 1000) as f64
            }))
        }),
    );
    r.func(
        "timeframe.from_seconds",
        Bfn::new(&["seconds"], |_, a, x| {
            need(x, a, &["seconds"], &["seconds"])?;
            let sec = a[0].num();
            let mut out = text_x(move |m| {
                let v = sec(m);
                if v.is_nan() || v <= 0.0 {
                    return Text::default();
                }
                tf_from_seconds(v.round() as i64).into()
            });
            out.simple = a[0].simple;
            Ok(out)
        }),
    );
    r.func("time", time_fn(false));
    r.func("time_close", time_fn(true));
    for part in ["year", "month", "dayofmonth", "dayofweek", "hour", "minute", "second", "weekofyear"] {
        r.func(
            part,
            Bfn::new(&["time", "timezone"], move |_, a, x| {
                need(x, a, &["time"], &["time"])?;
                let time = a[0].num();
                Ok(num_x(move |m| {
                    let t = time(m);
                    if t.is_nan() {
                        return f64::NAN;
                    }
                    time_part(&m.env.loc.civil(t as i64), part)
                }))
            }),
        );
    }
    r.func(
        "ticker.standard",
        Bfn::new(&["symbol"], |_, a, _| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Ok(chart_ticker());
            }
            let sym = a[0].text();
            let mut out = text_x(move |m| without_heikin(&sym(m)).into());
            out.simple = a[0].simple;
            Ok(out)
        }),
    );
    r.func(
        "ticker.modify",
        Bfn::new(&["tickerid", "session", "adjustment", "backadjustment", "settlement_as_close"], |_, a, _| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Ok(chart_ticker());
            }
            Ok(a[0].clone())
        }),
    );
    r.func(
        "ticker.heikinashi",
        Bfn::new(&["symbol"], |_, a, _| {
            if !given(&a[0]) || a[0].k != VKind::Str {
                return Ok(text_x(|m| format!("__ha__:{}", m.env.ticker).into()));
            }
            let sym = a[0].text();
            let mut out = text_x(move |m| format!("__ha__:{}", without_heikin(&sym(m))).into());
            out.simple = a[0].simple;
            Ok(out)
        }),
    );
    r.func(
        "ticker.new",
        Bfn::new(&["prefix", "ticker", "session", "adjustment"], |_, a, _| {
            if !given(&a[1]) || a[1].k != VKind::Str {
                return Ok(chart_ticker());
            }
            let prefix = (given(&a[0]) && a[0].k == VKind::Str).then(|| a[0].text());
            let ticker = a[1].text();
            let mut out = text_x(move |m| {
                if let Some(prefix) = &prefix {
                    let p = prefix(m);
                    if !p.is_empty() {
                        return format!("{p}:{}", ticker(m)).into();
                    }
                }
                ticker(m)
            });
            out.simple = (!given(&a[0]) || a[0].simple) && a[1].simple;
            Ok(out)
        }),
    );
}

#[cfg(test)]
#[path = "tests/builtins.rs"]
mod tests;
