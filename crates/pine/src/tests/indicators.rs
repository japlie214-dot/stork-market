//! Every shipped indicator over 3,000 bars, at once and bar by bar, and the
//! averages TradingView's indicators are built of against values worked out
//! here, by their definitions.

use std::sync::Arc;

use super::*;

const BARS: usize = 3000;

fn env() -> Env {
    Env { interval_ms: 3_600_000, period: "60".into(), ..test_env() }
}

/// The script run as the chart runs it, each bar arriving after the ones
/// before it.
fn bar_by_bar(s: &Arc<Script>, bars: &[Bar], mut at: impl FnMut(usize, &Machine)) -> Machine {
    let mut m = None;
    for n in 1..=bars.len() {
        let got = s.run(m.take(), &bars[..n], &[], n.saturating_sub(2), env());
        assert!(got.err.is_none(), "bar {n}: {:?}", got.err);
        at(n, &got);
        m = Some(got);
    }
    m.expect("bars")
}

#[test]
fn shipped_indicators_agree_whole_and_bar_by_bar() {
    let bars = test_bars(BARS);
    let files = shipped_indicators();
    // A script to a thread: each runs thousands of times.
    std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .iter()
            .map(|(name, src)| {
                let bars = &bars;
                let run = move || {
                    let s = compiled(src);
                    let last = bar_by_bar(&s, bars, |n, m| {
                        if n % 1000 == 500 {
                            compare_machines(m, &s.run(None, &bars[..n], &[], 0, env()));
                        }
                    });
                    compare_machines(&last, &s.run(None, bars, &[], 0, env()));
                };
                (name, scope.spawn(run))
            })
            .collect();
        let failed: Vec<&String> = runs.into_iter().filter_map(|(name, t)| t.join().is_err().then_some(name)).collect();
        assert!(failed.is_empty(), "differ: {failed:?}");
    });
}

fn sma(src: &[f64], n: usize) -> Vec<f64> {
    (0..src.len())
        .map(|i| if i + 1 < n { NA } else { src[i + 1 - n..=i].iter().sum::<f64>() / n as f64 })
        .collect()
}

/// An exponential average, begun as the plain one of its first n values.
fn smoothed(src: &[f64], n: usize, alpha: f64) -> Vec<f64> {
    let seed = sma(src, n);
    let mut prev = NA;
    (0..src.len())
        .map(|i| {
            prev = if prev.is_nan() { seed[i] } else { alpha * src[i] + (1.0 - alpha) * prev };
            prev
        })
        .collect()
}

fn ema(src: &[f64], n: usize) -> Vec<f64> {
    smoothed(src, n, 2.0 / (n as f64 + 1.0))
}

fn rma(src: &[f64], n: usize) -> Vec<f64> {
    smoothed(src, n, 1.0 / n as f64)
}

fn rsi(c: &[f64], n: usize) -> Vec<f64> {
    let change = |i: usize| if i == 0 { NA } else { c[i] - c[i - 1] };
    let side = |sign: f64| -> Vec<f64> {
        (0..c.len()).map(|i| if i == 0 { NA } else { (sign * change(i)).max(0.0) }).collect()
    };
    let (up, down) = (rma(&side(1.0), n), rma(&side(-1.0), n));
    up.iter()
        .zip(down)
        .map(|(&u, d)| {
            if u.is_nan() || d.is_nan() {
                NA
            } else if d == 0.0 {
                100.0
            } else {
                100.0 - 100.0 / (1.0 + u / d)
            }
        })
        .collect()
}

fn atr(bars: &[Bar], n: usize) -> Vec<f64> {
    let tr: Vec<f64> = (0..bars.len())
        .map(|i| {
            let b = bars[i];
            if i == 0 {
                return b.h - b.l;
            }
            let prev = bars[i - 1].c;
            (b.h - b.l).max((b.h - prev).abs()).max((b.l - prev).abs())
        })
        .collect();
    rma(&tr, n)
}

/// The line and the trend: -1 up, 1 down.
fn supertrend(bars: &[Bar], factor: f64, n: usize) -> (Vec<f64>, Vec<f64>) {
    let atr = atr(bars, n);
    let nz = |v: f64| if v.is_nan() { 0.0 } else { v };
    let (mut upper, mut lower, mut line) = (NA, NA, NA);
    let (mut lines, mut trends) = (Vec::new(), Vec::new());
    for (i, b) in bars.iter().enumerate() {
        let mid = (b.h + b.l) / 2.0;
        let (up, low) = (mid + factor * atr[i], mid - factor * atr[i]);
        let (prev_up, prev_low) = (nz(upper), nz(lower));
        let prev_close = if i == 0 { NA } else { bars[i - 1].c };
        let new_low = if low > prev_low || prev_close < prev_low { low } else { prev_low };
        let new_up = if up < prev_up || prev_close > prev_up { up } else { prev_up };
        let trend = if i == 0 || atr[i - 1].is_nan() {
            1.0
        } else if line == upper {
            if b.c > new_up { -1.0 } else { 1.0 }
        } else if b.c < new_low {
            1.0
        } else {
            -1.0
        };
        (upper, lower) = (new_up, new_low);
        line = if trend == -1.0 { lower } else { upper };
        lines.push(line);
        trends.push(trend);
    }
    (lines, trends)
}

/// Plot j of the script, at once and bar by bar, is want[j].
#[track_caller]
fn check(src: &str, bars: &[Bar], want: &[Vec<f64>]) {
    let s = compiled(src);
    let whole = s.run(None, bars, &[], 0, env());
    assert!(whole.err.is_none(), "{:?}", whole.err);
    let stepped = bar_by_bar(&s, bars, |_, _| {});
    compare_machines(&stepped, &whole);
    for (j, want) in want.iter().enumerate() {
        for (i, &w) in want.iter().enumerate() {
            let got = whole.plots[j][i];
            assert!(near(got, w), "plot {j} bar {i}: {got}, want {w}\n{src}");
        }
    }
}

#[test]
fn averages_match_their_definitions() {
    let bars = test_bars(BARS);
    let c: Vec<f64> = bars.iter().map(|b| b.c).collect();
    let dif: Vec<f64> = ema(&c, 12).iter().zip(ema(&c, 26)).map(|(f, s)| f - s).collect();
    // The signal line begins with the first whole window of the difference.
    let signal = ema(&dif, 9);
    let hist: Vec<f64> = dif.iter().zip(&signal).map(|(d, s)| d - s).collect();
    let (line, trend) = supertrend(&bars, 3.0, 10);
    check(
        "//@version=6
indicator(\"averages\")
plot(ta.sma(close, 20))
plot(ta.ema(close, 20))
plot(ta.rma(close, 14))
plot(ta.rsi(close, 14))
plot(ta.atr(14))
[m, s, h] = ta.macd(close, 12, 26, 9)
plot(m)
plot(s)
plot(h)
[st, dir] = ta.supertrend(3, 10)
plot(st)
plot(dir)
",
        &bars,
        &[sma(&c, 20), ema(&c, 20), rma(&c, 14), rsi(&c, 14), atr(&bars, 14), dif, signal, hist, line, trend],
    );
}

#[test]
fn shipped_atr_and_supertrend_match_their_definitions() {
    let bars = test_bars(BARS);
    check(&shipped("atr"), &bars, &[atr(&bars, 14)]);
    let (line, trend) = supertrend(&bars, 3.0, 10);
    // Nothing is drawn on the first bar.
    let side = |up: bool| -> Vec<f64> {
        (0..BARS).map(|i| if i > 0 && (trend[i] < 0.0) == up { line[i] } else { NA }).collect()
    };
    check(&shipped("supertrend"), &bars, &[side(true), side(false)]);
}
