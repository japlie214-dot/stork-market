//! deep_test.go, missing_args_test.go, candle_test.go, and what the lexer,
//! the parser and the compiler do that no Go test names.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;

/// A line nested deeper than the stack holds is an error, not the end of the
/// app.
#[test]
fn deep_line_is_an_error() {
    for expr in ["-".repeat(250_000) + "close", "1".to_owned() + &"+1".repeat(125_000)] {
        assert!(crate::compile(&format!("//@version=6\nindicator(\"x\")\nplot({expr})\n")).is_err(), "compiled");
    }
}

/// A line as long as is allowed compiles, runs and is dropped on any thread.
#[test]
fn deep_line_runs() {
    for expr in ["-".repeat(19_000) + "close", "close".to_owned() + &"+1".repeat(9_000)] {
        let (_, m) = run(&format!("//@version=6\nindicator(\"x\")\nplot({expr})\n"), &closes(&[5.0]));
        assert!(m.plots[0][0] == 5.0 || m.plots[0][0] == 9005.0, "{}", m.plots[0][0]);
    }
}

/// The script editor compiles on every key: a call typed with its arguments
/// still to come, as math.abs(), is an error to show, never a panic.
#[test]
fn every_builtin_without_arguments_compiles() {
    let mut panicked = Vec::new();
    for name in names() {
        let Some(func) = name.strip_suffix('(') else { continue };
        for head in ["indicator(\"x\")", "strategy(\"x\")"] {
            let src = format!("//@version=6\n{head}\nx = {func}()\nplot(0)\n");
            if catch_unwind(AssertUnwindSafe(|| {
                let _ = crate::compile(&src);
            }))
            .is_err()
            {
                panicked.push(func.to_owned());
                break;
            }
        }
    }
    assert!(panicked.is_empty(), "{} builtins panic compiled without their arguments:\n{panicked:?}", panicked.len());
}

#[test]
fn logical_lines_join() {
    // Open brackets, a trailing operator and an indent that is no whole level
    // all carry a line on.
    let (_, m) = run(
        "indicator(\"x\")
a = math.max(1,
    2)
b = a +
    1
c = b
  + 1
d = c > 3 ?
    1 :
    0
plot(c)
plot(d)
",
        &closes(&[1.0]),
    );
    check_plot(&m, 0, &[4.0]);
    check_plot(&m, 1, &[1.0]);
}

#[test]
fn numbers_and_strings_lex() {
    let (_, m) = run(
        "indicator(\"x\")\nplot(1.5e2)\nplot(.5)\nplot(1.2.3)\nplot(\"a\\\"b\" == 'a\"b' ? 1 : 0)\n",
        &closes(&[1.0]),
    );
    check_plot(&m, 0, &[150.0]);
    check_plot(&m, 1, &[0.5]);
    check_plot(&m, 2, &[1.2]);
    check_plot(&m, 3, &[1.0]);
    for (src, want) in [("x = 1 @ 2", "看不懂的符号 '@'"), ("x = #12", "颜色要写成"), ("x = 1e999", "看不懂的数字 1e999")] {
        let e = crate::compile(&format!("indicator(\"x\")\n{src}\n")).err().unwrap();
        assert!(e.msg.contains(want), "{src}: {}", e.msg);
    }
}

/// na is equal to na only, and division by zero is na.
#[test]
fn na_arithmetic() {
    let (_, m) = run(
        "indicator(\"x\")
x = float(na)
plot(x == x ? 1 : 0)
plot(x != 1 ? 1 : 0)
plot(x != x ? 1 : 0)
plot(x > 1 ? 1 : 0)
plot(1 / (close - close))
plot(7 % 0)
plot(-7 % 3)
plot(not x)
",
        &closes(&[1.0]),
    );
    check_plot(&m, 0, &[1.0]);
    check_plot(&m, 1, &[1.0]);
    check_plot(&m, 2, &[0.0]);
    check_plot(&m, 3, &[0.0]);
    check_plot(&m, 4, &[NA]);
    check_plot(&m, 5, &[NA]);
    check_plot(&m, 6, &[-1.0]);
    check_plot(&m, 7, &[NA]);
}

/// A constant global is that constant where it is used; one reassigned is not.
#[test]
fn constant_globals() {
    let (s, _) = run(
        "indicator(\"x\")\nD = 3\nM = \"b\"\nlen = input(D)\nmode = input.string(M, options = [\"a\", M])\nplot(len)\n",
        &closes(&[1.0]),
    );
    assert!(s.inputs[0].kind == "int" && s.inputs[0].def == 3.0 && s.inputs[1].def == 1.0, "{:?}", s.inputs);
    assert!(crate::compile("indicator(\"x\")\nD = 3\nD := 4\nlen = input(D)\nplot(len)\n").is_err());
}

#[test]
fn errors_in_english() {
    let _lang = rb_lang::scoped("en");
    let e = crate::compile("indicator(\"x\")\nimport a/b/1\n").err().unwrap();
    assert_eq!(e.msg, "OpenBar does not support importing libraries");
    // The language goes to the thread a deep script compiles on.
    let e = crate::compile(&format!("indicator(\"x\")\nx = {}1\nx = 2\n", "1 + ".repeat(300))).err().unwrap();
    assert!(e.msg.contains("already"), "{}", e.msg);
}

#[test]
fn plot_candle_histogram() {
    let (s, m) = run(
        "//@version=6
indicator(\"Histogram\")
v = close - 10
col = v > 0 ? #26a69a : #ff5252
plotcandle(v, v, 0, 0, title=\"Histogram\", color=col, bordercolor=col, wickcolor=na)
",
        &closes(&[12.0, 8.0, 15.0]),
    );
    assert!(s.warnings.is_empty() && s.plots.len() == 1, "plotcandle skipped: {:?}", s.warnings);
    check_plot(&m, 0, &[0.0, 0.0, 0.0]);
    let cs = &m.plot_candles[0];
    for (i, want) in [2.0f64, -2.0, 5.0].into_iter().enumerate() {
        assert!(cs.open[i] == want && cs.high[i] == want.max(0.0) && cs.low[i] == want.min(0.0), "bar {i} OHLC");
        let col = f64::from(if want < 0.0 { 0xff5252ffu32 } else { 0x26a69aff });
        assert!(m.plot_colors[0][i] == col && cs.border[i] == col && cs.wick[i].is_nan(), "bar {i} colors");
    }
}

/// plotbar keeps a bar's open, high, low and close and draws in one color.
#[test]
fn plot_bar() {
    let (s, m) = run(
        "//@version=6
indicator(\"Bars\", overlay=true)
plotbar(open - 0.5, high, low, close, title=\"Bars\", color=close > close[1] ? #26a69a : #ff5252, show_last=2)
",
        &closes(&[12.0, 8.0, 15.0]),
    );
    assert!(
        s.warnings.is_empty() && s.plots.len() == 1 && s.plots[0].style == STYLE_BARS && s.plots[0].title == "Bars",
        "plotbar: plots {:?}",
        s.plots
    );
    assert_eq!(m.show_last.get("plot:0"), Some(&2));
    check_plot(&m, 0, &[12.0, 8.0, 15.0]);
    let cs = &m.plot_candles[0];
    for (i, c) in [12.0, 8.0, 15.0].into_iter().enumerate() {
        assert!(cs.open[i] == c - 0.5 && cs.high[i] == c + 1.0 && cs.low[i] == c - 1.0, "bar {i}");
        assert!(cs.wick[i].is_nan() && cs.border[i].is_nan(), "bar {i}");
    }
    assert!(m.plot_colors[0][1] == f64::from(0xff5252ffu32) && m.plot_colors[0][2] == f64::from(0x26a69affu32));
}

#[test]
fn candle_label() {
    let (_, m) = run(
        "//@version=6
indicator(\"Sample\")
plotcandle(open, high, low, close)
if barstate.islast
    label.new(bar_index, high, str.format(\"Close {0,number,0.00}\", close))
",
        &closes(&[2.0, 3.5]),
    );
    check_plot(&m, 0, &[2.0, 3.5]);
    let labels = m.labels();
    assert!(labels.len() == 1 && &*labels[0].text == "Close 3.50", "candle labels = {labels:?}");
}

#[test]
fn plot_candle_missing_value_and_display() {
    let (s, m) = run(
        "//@version=6
indicator(\"Candles\")
plotcandle(open, high, bar_index == 1 ? na : low, close, color=na, wickcolor=#00ff00, bordercolor=#ff00ff, show_last=2, display=display.pane, force_overlay=true)
",
        &closes(&[12.0, 8.0, 15.0]),
    );
    check_plot(&m, 0, &[12.0, NA, 15.0]);
    assert!(m.plot_candles[0].high[1].is_nan() && m.plot_candles[0].low[1].is_nan());
    assert!(s.force_overlay && s.plots[0].force_overlay);
    assert!(m.show_last.get("plot:0") == Some(&2) && !m.shows("plot:0", DISPLAY_PRICE_SCALE));
    let bars = closes(&[12.0, 8.0, 15.0, 11.0]);
    let full = s.run(None, &bars, &[], 0, Env::default());
    let incremental = s.run(Some(m), &bars, &[], 2, Env::default());
    compare_machines(&incremental, &full);
}
