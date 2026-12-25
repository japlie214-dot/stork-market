//! plotcandle and plotbar.

use std::sync::Arc;

use rb_lang::t;

use crate::builtins::need;
use crate::compile::{CResult, Compiler, Cx, na_x, void_x};
use crate::decl::{DEFAULT_PLOT_COLOR, color_arg, draw_args, konst_str};
use crate::lex::err_at;
use crate::parse::CallX;
use crate::run::{Plot, STYLE_BARS, STYLE_CANDLES};

/// Where plotcandle's and plotbar's arguments sit.
struct OhlcArgs {
    style: i64,
    title: &'static str,
    color: usize,
    wick_border: Option<(usize, usize)>,
    show_last: usize,
    display: usize,
    overlay: usize,
}

const CANDLE_ARGS: OhlcArgs = OhlcArgs {
    style: STYLE_CANDLES,
    title: "PlotCandle",
    color: 5,
    wick_border: Some((6, 9)),
    show_last: 8,
    display: 10,
    overlay: 13,
};
const BAR_ARGS: OhlcArgs = OhlcArgs {
    style: STYLE_BARS,
    title: "PlotBar",
    color: 5,
    wick_border: None,
    show_last: 7,
    display: 8,
    overlay: 11,
};

pub(crate) fn compile_candle(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    compile_ohlc(c, a, x, &CANDLE_ARGS)
}

pub(crate) fn compile_bar(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    compile_ohlc(c, a, x, &BAR_ARGS)
}

/// A plot of a bar's open, high, low and close: the close as its value, the
/// rest in m.plot_candles.
fn compile_ohlc(c: &mut Compiler, a: &[Cx], x: &CallX, at: &OhlcArgs) -> CResult {
    let ohlc = ["open", "high", "low", "close"];
    need(x, a, &ohlc, &ohlc)?;
    let (title, ok) = konst_str(&a[4], at.title);
    if !ok {
        return Err(err_at(&a[4].tok, t("plot 的 title 要是固定的文字")));
    }
    let (col, first, dynamic) = color_arg(&a[at.color], DEFAULT_PLOT_COLOR);
    let (mut wick, mut border) = (na_x(), na_x());
    if let Some((w, b)) = at.wick_border {
        wick = color_arg(&a[w], DEFAULT_PLOT_COLOR).0;
        border = color_arg(&a[b], DEFAULT_PLOT_COLOR).0;
    }
    let j = c.s.plots.len();
    let (hidden, shown) = draw_args(format!("plot:{j}"), &a[at.display], &a[at.show_last]);
    let force_overlay = c.forced(&a[at.overlay]);
    c.s.plots.push(Plot {
        title,
        color: first,
        dynamic,
        style: at.style,
        width: 1.0,
        hidden,
        force_overlay,
        ..Plot::default()
    });
    c.s.uniform_plots.push(false);
    c.s.plot_colors.push(col.kv);
    let [open, high, low, close] = [a[0].num(), a[1].num(), a[2].num(), a[3].num()];
    let (col, wick, border) = (col.num(), wick.num(), border.num());
    let shown = Arc::new(shown);
    Ok(void_x(move |m| {
        let (mut o, mut h, mut l, mut cl) = (open(m), high(m), low(m), close(m));
        if o.is_nan() || h.is_nan() || l.is_nan() || cl.is_nan() {
            (o, h, l, cl) = (f64::NAN, f64::NAN, f64::NAN, f64::NAN);
        } else {
            (h, l) = (o.max(cl).max(h.max(l)), o.min(cl).min(h.min(l)));
        }
        let i = m.i;
        m.plots[j][i] = cl;
        m.plot_colors[j][i] = col(m);
        let (w, b) = (wick(m), border(m));
        let cs = &mut m.plot_candles[j];
        (cs.open[i], cs.high[i], cs.low[i]) = (o, h, l);
        (cs.wick[i], cs.border[i]) = (w, b);
        if i == 0 {
            shown(m);
        }
    }))
}
