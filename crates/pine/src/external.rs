//! request.security on bars the chart has not: another market's at any bar
//! size, or the chart's own market at a shorter one. Env.security gives the
//! bars; the expression is worked out on them by a script of its own, and each
//! chart bar is given the value of the bar closed by the time it closes, never
//! one still forming (lookahead off). With lookahead on, a chart bar takes the
//! bar holding its open, as TradingView does; with gaps on, a value shows on
//! the chart bar where a new bar of the request comes in only, na on the
//! others.

use rb_lang::{t, tf};
use rb_market::exchange::from_trading_view;

use crate::Bar;
use crate::lex::Text;
use crate::run::{Env, Machine};
use crate::security::{SecCall, SecRun, SecurityError, bar_end, tf_millis};

/// What a request.security took from Env.security on a run.
#[derive(Default)]
pub(crate) struct ExtRun {
    /// as asked of Env.security
    pub sym: Text,
    pub tf: Text,
    pub pending: bool,
    /// the bars as given: their count, first open, last two
    pub n: usize,
    pub first: i64,
    pub prev: Bar,
    pub last: Bar,
    /// by chart bar: the newest bar closed as it closes; the one holding its
    /// open
    pub off: Vec<i64>,
    pub on: Vec<i64>,
    /// a value was read with lookahead: the newest bar's changes matter
    pub lookahead: bool,
}

/// The request's market and Heikin-Ashi mark.
pub(crate) fn heikin_of(sym: &str) -> (bool, &str) {
    match sym.strip_prefix("__ha__:") {
        Some(rest) => (true, rest),
        None => (false, sym),
    }
}

/// Makes long's bars from from on the Heikin-Ashi candles of raw, or, raw
/// None, of its own.
pub(crate) fn heikin_ashi(long: &mut [Bar], raw: Option<&[Bar]>, from: usize) {
    for i in from..long.len() {
        let b = raw.map_or(long[i], |raw| raw[i]);
        let close = (b.o + b.h + b.l + b.c) / 4.0;
        let open = if i > 0 { (long[i - 1].o + long[i - 1].c) / 2.0 } else { (b.o + b.c) / 2.0 };
        (long[i].o, long[i].c) = (open, close);
        long[i].h = rb_lang::go::max(b.h, rb_lang::go::max(open, close));
        long[i].l = rb_lang::go::min(b.l, rb_lang::go::min(open, close));
    }
}

impl Machine {
    /// The market and the bar size request.security asks for when the chart's
    /// bars cannot give them; None for the chart's own market at its bar size
    /// or a longer one.
    pub(crate) fn external_of(&self, raw_sym: &str, raw_tf: &str) -> Option<(Text, Text)> {
        let mut sym: Text = from_trading_view(heikin_of(raw_sym).1).into();
        let tf: Text = if raw_tf.is_empty() { self.env.period.clone() } else { raw_tf.into() };
        if sym.is_empty() || sym == self.env.ticker || *sym == *from_trading_view(&self.env.ticker) {
            if tf == self.env.period || tf_millis(&tf, &self.env) >= self.env.interval_ms {
                return None;
            }
            sym = self.env.ticker.clone();
        }
        Some((sym, tf))
    }

    /// Works call out on the bars Env.security gives for sym and tf.
    pub(crate) fn sec_external(
        &mut self,
        call: &SecCall,
        r: Option<SecRun>,
        raw_tf: Text,
        raw_sym: Text,
        sym: Text,
        tf: Text,
    ) -> SecRun {
        let Some(security) = self.env.security.clone() else {
            self.run_err(tf!(
                "request.security 要 %s 的 %s K 线，这里没有能取数据的行情源（如 pinecheck 离线检查），OpenBar 不会拿别的 K 线顶替",
                &*sym,
                &*tf
            ));
        };
        let got = security(&sym, &tf);
        let mut r = match r {
            Some(r) if r.ext.is_some() && r.tf == raw_tf && r.sym == raw_sym => r,
            _ => SecRun {
                tf: raw_tf,
                sym: raw_sym,
                ext: Some(ExtRun { sym: sym.clone(), tf: tf.clone(), ..ExtRun::default() }),
                ..SecRun::default()
            },
        };
        r.generation = self.generation;
        let got = match got {
            Ok(got) if !got.is_empty() => got,
            Err(SecurityError::Pending) => {
                r.ext = Some(ExtRun { sym, tf, pending: true, ..ExtRun::default() });
                return r;
            }
            failed => {
                let why = match failed {
                    Err(e) => e.to_string(),
                    Ok(_) => t("没有 K 线"),
                };
                self.run_err(tf!("request.security 取不到 %s 的 %s K 线：%s", &*sym, &*tf, why));
            }
        };
        let mut e = r.ext.take().unwrap_or_default();
        let n = got.len();
        let mut from = 0;
        if !e.pending
            && e.n != 0
            && n == e.n
            && got[0].t == e.first
            && (e.n < 2 || got[e.n - 2] == e.prev)
            && got[e.n - 1].t == e.last.t
        {
            from = e.n - 1;
            if got[e.n - 1] == e.last {
                from = e.n; // nothing new
            }
        }
        if from < n {
            let mut long = std::mem::take(&mut r.long);
            long.truncate(from);
            long.extend_from_slice(&got[from..]);
            if heikin_of(&r.sym).0 {
                heikin_ashi(&mut long, Some(&got), from);
            }
            let mut env = self.env.clone();
            env.interval_ms = tf_millis(&tf, &self.env);
            (env.ticker, env.period, env.last_closed) = (sym, tf, false);
            let sub = self.run_sub(&call.sub, r.sub.take(), &long, from, env);
            if let Some(err) = &sub.err {
                self.run_err(format!("request.security: {err}"));
            }
            (r.sub, r.long) = (Some(sub), long);
        }
        (e.pending, e.n, e.first, e.last) = (false, n, got[0].t, got[n - 1]);
        if n > 1 {
            e.prev = got[n - 2];
        }
        e.align(self, &r.long);
        r.ext = Some(e);
        r
    }

    /// Whether the bars Env.security gives a request of the last run have
    /// changed in a way the chart's earlier bars would see: then the script
    /// runs again from the first bar.
    pub(crate) fn secs_changed(&mut self, env: &Env) -> bool {
        self.secs.values().filter_map(|r| r.ext.as_ref()).any(|e| {
            if e.pending {
                return true;
            }
            let Some(Ok(got)) = env.security.as_ref().map(|security| security(&e.sym, &e.tf)) else { return true };
            got.len() != e.n
                || e.n > 0 && got[0].t != e.first
                || e.n > 1 && got[e.n - 2] != e.prev
                || e.lookahead && e.n > 0 && got[e.n - 1] != e.last
        })
    }
}

impl ExtRun {
    /// Finds, for each chart bar, the newest of ext closed by the time it
    /// closes, and the one holding its open. A bar closes as the next opens or
    /// its length after its open, whichever is first; the chart's newest bar,
    /// while it forms, sees only bars known closed: those a newer one
    /// followed, or closed by its open.
    fn align(&mut self, m: &Machine, ext: &[Bar]) {
        let (bars, n) = (&m.bars, m.bars.len());
        self.off.resize(n, 0);
        self.on.resize(n, 0);
        let tf = &self.tf;
        let end = |k: usize| {
            let t = bar_end(ext[k].t, tf, &m.env);
            match ext.get(k + 1) {
                Some(next) => t.min(next.t),
                None => t,
            }
        };
        // how many of ext are closed, and have opened, by the chart bar
        let (mut closed, mut open) = (0, 0);
        for (i, b) in bars.iter().enumerate() {
            let mut closes = bar_end(b.t, &m.env.period, &m.env);
            if i + 1 < n {
                closes = closes.min(bars[i + 1].t);
            }
            while closed < ext.len() && end(closed) <= closes {
                closed += 1;
            }
            while open < ext.len() && ext[open].t <= b.t {
                open += 1;
            }
            let mut off = closed as i64 - 1;
            if i == n - 1 && !m.env.last_closed && closed == ext.len() && closed > 0 && end(closed - 1) > b.t {
                off -= 1;
            }
            (self.off[i], self.on[i]) = (off, open as i64 - 1);
        }
    }

    /// The request's value in slot on chart bar i.
    pub(crate) fn value(&mut self, sub: Option<&Machine>, slot: usize, i: usize, lookahead: bool, gaps: bool) -> f64 {
        if self.pending {
            return f64::NAN;
        }
        let at = if lookahead {
            self.lookahead = true;
            &self.on
        } else {
            &self.off
        };
        let k = at[i];
        match sub {
            Some(sub) if k >= 0 && !(gaps && i > 0 && at[i - 1] == k) => sub.buf[slot][k as usize],
            _ => f64::NAN,
        }
    }
}
