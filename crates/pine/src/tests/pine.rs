//! pine_test.go, and builtin_test.go's tests of windows and bar history.

use super::*;

/// Errors name what is wrong, on the line it is on.
#[test]
fn errors() {
    for (src, want) in [
        ("plot(close)", "缺少 indicator"),
        ("indicator(\"x\")\nplot(ta.nosuch(close))", "2:OpenBar 不认识函数 ta.nosuch"),
        ("indicator(\"x\")\nx = request.security(1, \"D\", close)", "2:request.security 的品种要是文字"),
        ("library(\"x\")\nplot(close)", "1:库"),
        ("indicator(\"x\")\na = array.new_float()\na := 1", "3:数组"),
        ("indicator(\"x\")\n    plot(close)", "2:缩进"),
        ("indicator(\"x\")\ns = \"abc", "2:引号"),
        ("indicator(\"x\")\nx := 1", "2:还没声明"),
        ("indicator(\"x\")\nx = 1\nx = 2", "3:已经声明过"),
        ("indicator(\"x\")\nif close > open\n    plot(close)", "3:最外层"),
        ("indicator(\"x\")\nhline(close)", "2:hline 的价格"),
        ("indicator(\"x\")\n[a, b] = ta.macd(close, 12, 26, 9)", "2:3 个值"),
        ("indicator(\"x\")\nf(x) => f(x)\nplot(f(close))", "递归"),
        ("indicator(\"x\")\nplot(close + \"a\")", "2:文字和数值"),
        ("indicator(\"x\")\nplot(ta.sma(close))", "2:少了参数"),
        ("indicator(\"x\")\nplot(close", "2:少了 )"),
        ("indicator(\"x\")\nimport foo/bar/1", "2:import"),
        ("indicator(\"x\")\ntype p\n    float a\nx = p.new()\nplot(x.b)", "5:p 没有字段 b"),
        ("indicator(\"x\")\ntype p\n    foo a", "3:不认识类型 foo"),
        ("indicator(\"x\")\nbreak", "2:循环"),
    ] {
        let Err(e) = crate::compile(src) else { panic!("{src:?} compiled") };
        let mut want = want;
        if let Some((n, rest)) = want.split_once(':')
            && n.len() == 1
        {
            assert_eq!(line(src, e.start).to_string(), n, "{src:?}: {e}");
            want = rest;
        }
        assert!(e.msg.contains(want), "{src:?}: {:?}, want {want:?}", e.msg);
    }
}

/// What OpenBar does not draw is skipped, with a warning, not an error.
#[test]
fn skips_drawings() {
    let (s, m) = run(
        "//@version=5
indicator(\"x\", overlay = true)
var table tb = table.new(position.top_right, 2, 2)
lf = linefill.new(na, na, color.red)
lf.set_color(color.blue)
plot(close)
alertcondition(close > open, \"up\")
barcolor(close > open ? color.green : na)
",
        &closes(&[1.0, 2.0, 3.0]),
    );
    assert!(s.warnings.is_empty() && s.has_tables, "warnings {:?}, tables {}", s.warnings, s.has_tables);
    let tb = m.tables();
    assert!(tb.len() == 1 && tb[0].position == POS_TOP_RIGHT && tb[0].cols == 2 && tb[0].rows == 2, "tables {tb:?}");
    check_plot(&m, 0, &[1.0, 2.0, 3.0]);
}

/// Scripts of version 4 run: study, the functions without their namespaces,
/// input's type.
#[test]
fn version4() {
    let (s, m) = run(
        "//@version=4
study(\"v4\")
len = input(2, title = \"Length\", type = input.integer)
plot(sma(close, len))
plot(iff(close > 2, 1, 0))
plot(tr)
",
        &closes(&[1.0, 2.0, 3.0, 5.0]),
    );
    assert!(s.inputs[0].kind == "int" && s.inputs[0].title == "Length", "inputs {:?}", s.inputs);
    check_plot(&m, 0, &[NA, 1.5, 2.5, 4.0]);
    check_plot(&m, 1, &[0.0, 0.0, 1.0, 1.0]);
    check_plot(&m, 2, &[NA, 2.0, 2.0, 3.0]);
}

/// timestamp(dateString) reads ISO 8601's and RFC 2822's dates, their zone UTC
/// unless they name one, as an input.time's default too.
#[test]
fn timestamp_date_string() {
    let ms = |y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32, off: i64| {
        let utc = chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap();
        (utc.and_utc().timestamp_millis() - off * 3_600_000) as f64
    };
    for (date, want) in [
        ("2026-01-01 00:00 +0000", ms(2026, 1, 1, 0, 0, 0, 0)),
        ("2020-02-20T15:30:00+02:00", ms(2020, 2, 20, 15, 30, 0, 2)),
        ("2011-10-10T14:48:00+0300", ms(2011, 10, 10, 14, 48, 0, 3)),
        ("2011-10-10T14:48:00Z", ms(2011, 10, 10, 14, 48, 0, 0)),
        ("2011-10-10T14:48:00", ms(2011, 10, 10, 14, 48, 0, 0)),
        ("2020-02-20", ms(2020, 2, 20, 0, 0, 0, 0)),
        ("20 Feb 2020 15:30 +0200", ms(2020, 2, 20, 15, 30, 0, 2)),
        ("Feb 01 2020 22:10:05", ms(2020, 2, 1, 22, 10, 5, 0)),
        ("04 Dec 1995 00:12:00 GMT+5", ms(1995, 12, 4, 0, 12, 0, 5)),
        ("Thu, 01 Jan 1970 00:00:00 -0500", ms(1970, 1, 1, 0, 0, 0, -5)),
    ] {
        let (_, m) = run(&format!("//@version=6\nindicator(\"x\")\nplot(timestamp(\"{date}\"))\n"), &closes(&[1.0]));
        assert_eq!(m.plots[0][0], want, "{date}");
    }
    let (_, m) = run(
        "//@version=6
indicator(\"x\")
entryT = input.time(timestamp(\"2026-01-01 00:00 +0000\"), \"Entry candle\", confirm = true)
plot(entryT)
",
        &closes(&[1.0]),
    );
    check_plot(&m, 0, &[ms(2026, 1, 1, 0, 0, 0, 0)]);
    for src in ["timestamp(\"next tuesday\")", "timestamp(syminfo.tickerid)", "timestamp(\"UTC\", 2020, 1, 1)"] {
        assert!(crate::compile(&format!("//@version=6\nindicator(\"x\")\nplot({src})")).is_err(), "{src} compiled");
    }
}

/// options given in their place, not named.
#[test]
fn positional_options() {
    let (s, _) = run(
        "//@version=6
indicator(\"x\")
G = \"1 · Entry\"
mode = input.string(\"Auto\", \"Entry\", [\"Pick\", \"Auto\"], group = G,
     tooltip = \"how\")
dir = input.string(\"Long\", \"Direction\", [\"Long\", \"Short\"], group = G)
len = input.int(20, \"Length\", 1, 50, 1, [10, 20])
plot(mode == \"Auto\" and dir == \"Long\" ? len : 0)
",
        &closes(&[1.0, 2.0, 3.0]),
    );
    let i = &s.inputs[0];
    assert!(i.options.join("|") == "Pick|Auto" && i.def == 1.0 && i.group == "1 · Entry" && i.tooltip == "how", "mode {i:?}");
    let i = &s.inputs[1];
    assert!(i.options.join("|") == "Long|Short" && i.def == 0.0, "dir {i:?}");
    let i = &s.inputs[2];
    assert!(i.num_options == [10.0, 20.0] && i.def == 20.0, "len {i:?}");
}

/// The language: var, history, functions with their own state, if, switch,
/// for, while, tuples, strings, statements on one line.
#[test]
fn language() {
    let (_, m) = run(
        "//@version=6
indicator(\"x\")
mode = input.string(\"sum\", \"模式\", options = [\"sum\", \"max\"])
var float total = 0
total += close
var string s = \"\"
s := s + \"a\"
ago(x) => x[1]
f(src, n = 2) =>
    acc = 0.0
    for i = 0 to n - 1
        acc += src[i]
    acc
g = switch mode
    \"sum\" => f(close)
    \"max\" => math.max(close, close[1])
    => na
k = 0, odd = 0
while k < 10
    k += 1, odd -= 1
    if k == 3
        break
for i = 1 to 9 by 2
    if i == 5
        continue
    odd += i
[a, b] = if close > 2
    [close, 1]
else
    [na, 0]
plot(total)
plot(ago(close))
plot(g)
plot(k)
plot(odd)
plot(a)
plot(b)
plot(str.length(s))
plot((close * 2 + bar_index)[1])
plot(nz(ago(close), -1))
plot(fixnan(close > 2 ? close : na))
plot(5 / 2)
plot(math.round(2.345, 2))
",
        &closes(&[1.0, 2.0, 3.0, 4.0]),
    );
    check_plot(&m, 0, &[1.0, 3.0, 6.0, 10.0]);
    check_plot(&m, 1, &[NA, 1.0, 2.0, 3.0]);
    check_plot(&m, 2, &[NA, 3.0, 5.0, 7.0]);
    check_plot(&m, 3, &[3.0, 3.0, 3.0, 3.0]);
    check_plot(&m, 4, &[17.0, 17.0, 17.0, 17.0]);
    check_plot(&m, 5, &[NA, NA, 3.0, 4.0]);
    check_plot(&m, 6, &[0.0, 0.0, 1.0, 1.0]);
    check_plot(&m, 8, &[NA, 2.0, 5.0, 8.0]);
    check_plot(&m, 9, &[-1.0, 1.0, 2.0, 3.0]);
    check_plot(&m, 10, &[NA, NA, 3.0, 4.0]);
    check_plot(&m, 11, &[2.5]);
    check_plot(&m, 12, &[2.35]);
}

/// A switch arm on one line may reassign: "a" => x := 1.
#[test]
fn switch_arm_reassigns() {
    let (_, m) = run(
        "//@version=6
indicator(\"x\")
mode = input.string(\"pct\", \"Mode\", options = [\"pct\", \"abs\"])
dist = 0.0
switch mode
    \"pct\" => dist := close * 10
    \"abs\" => dist := 1
w = 1.0
switch
    close > 2 => w += close
    => w -= 1
plot(dist)
plot(w)
",
        &closes(&[1.0, 3.0, 5.0]),
    );
    check_plot(&m, 0, &[10.0, 30.0, 50.0]);
    check_plot(&m, 1, &[0.0, 4.0, 6.0]);
}

/// A one-line switch arm ends at its line's end.
#[test]
fn switch_arm_reassign_ends_line() {
    for arms in [
        "    close > 9 => a := 1, b := 2\n    => a := -1",
        "    close > 9 => a := 1\n    => a := -1, b := 2",
    ] {
        let src = format!("indicator(\"x\")\na = 0.0\nb = 0.0\nswitch\n{arms}\nplot(a)\nplot(b)\n");
        assert!(crate::compile(&src).is_err(), "compiled a comma after a reassigning arm:\n{arms}");
    }
}

/// Each call of a function keeps its own history.
#[test]
fn calls_keep_their_own_state() {
    let (_, m) = run(
        "indicator(\"x\")\nma(src) => ta.sma(src, 2)\nplot(ma(close))\nplot(ma(close * 10))\n",
        &closes(&[1.0, 3.0, 5.0]),
    );
    check_plot(&m, 0, &[NA, 2.0, 4.0]);
    check_plot(&m, 1, &[NA, 20.0, 40.0]);
}

/// The ta functions, against what their definitions work out by hand.
#[test]
fn ta() {
    let bars = closes(&[5.0, 3.0, 8.0, 6.0, 9.0, 9.0, 4.0]);
    let (_, m) = run(
        "indicator(\"x\")
plot(ta.wma(close, 3))
plot(ta.stdev(close, 3))
plot(ta.stdev(close, 3, false))
plot(ta.highestbars(close, 3))
plot(ta.lowestbars(close, 3))
plot(ta.pivothigh(close, 1, 1))
plot(ta.crossover(close, 6.5) ? 1 : 0)
plot(ta.barssince(close > 8))
plot(ta.valuewhen(close < 5, bar_index, 0))
plot(ta.cum(close))
plot(ta.change(close, 2))
plot(ta.vwma(close, 2))
plot(ta.atr(2))
plot(ta.roc(close, 1))
plot(ta.rising(close, 1) ? 1 : 0)
",
        &bars,
    );
    let wma = |a: f64, b: f64, c: f64| (a + 2.0 * b + 3.0 * c) / 6.0;
    check_plot(&m, 0, &[NA, NA, wma(5.0, 3.0, 8.0), wma(3.0, 8.0, 6.0), wma(8.0, 6.0, 9.0), wma(6.0, 9.0, 9.0), wma(9.0, 9.0, 4.0)]);
    let xs = [5.0, 3.0, 8.0];
    let mu = xs.iter().sum::<f64>() / 3.0;
    let sq: f64 = xs.iter().map(|x| (x - mu) * (x - mu)).sum();
    check_plot(&m, 1, &[NA, NA, (sq / 3.0).sqrt()]);
    check_plot(&m, 2, &[NA, NA, (sq / 2.0).sqrt()]);
    // The newest of equal highs: 9, 9 at bars 4 and 5.
    check_plot(&m, 3, &[NA, NA, 0.0, -1.0, 0.0, 0.0, -1.0]);
    check_plot(&m, 4, &[NA, NA, -1.0, -2.0, -1.0, -2.0, 0.0]);
    check_plot(&m, 5, &[NA, NA, NA, 8.0, NA, NA, 9.0]); // the newer of the equal 9s
    check_plot(&m, 6, &[0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
    check_plot(&m, 7, &[NA, NA, NA, NA, 0.0, 0.0, 1.0]);
    check_plot(&m, 8, &[NA, 1.0, 1.0, 1.0, 1.0, 1.0, 6.0]);
    check_plot(&m, 9, &[5.0, 8.0, 16.0, 22.0, 31.0, 40.0, 44.0]);
    check_plot(&m, 10, &[NA, NA, 3.0, 3.0, 1.0, 3.0, -5.0]);
    check_plot(&m, 11, &[NA, (5.0 * 10.0 + 3.0 * 20.0) / 30.0]);
    // TR: high - low (2) on the first bar, then the gap to the close before.
    let trs = [2.0, 3.0, 6.0, 3.0, 4.0, 1.0, 6.0];
    check_plot(&m, 12, &[NA, (trs[0] + trs[1]) / 2.0, ((trs[0] + trs[1]) / 2.0 + trs[2]) / 2.0]);
    check_plot(&m, 13, &[NA, -40.0, 100.0 * 5.0 / 3.0]);
    check_plot(&m, 14, &[0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
}

/// Of equal highs (or lows) in a pivot's window, TradingView takes the newest.
#[test]
fn pivot_ties() {
    let (_, m) = run(
        "indicator(\"x\")
plot(ta.pivothigh(close, 1, 1))
plot(ta.pivotlow(close, 1, 1))
plot(ta.pivothigh(close, 2, 2))
",
        &closes(&[1.0, 5.0, 5.0, 2.0, 2.0, 4.0, 3.0, 1.0]),
    );
    check_plot(&m, 0, &[NA, NA, NA, 5.0, NA, NA, 4.0, NA]);
    check_plot(&m, 1, &[NA, NA, NA, NA, NA, 2.0, NA, NA]);
    check_plot(&m, 2, &[NA, NA, NA, NA, 5.0, NA, NA, 4.0]);
}

/// VWAP starts again with each trading day.
#[test]
fn vwap() {
    let mut bars = closes(&[10.0, 20.0, 30.0, 40.0]);
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = i as i64 * 43_200_000; // two bars a day
        (b.h, b.l) = (b.c, b.c);
    }
    let (_, m) = run(
        "indicator(\"x\", overlay = true)
plot(ta.vwap)
[v, u, l] = ta.vwap(close, timeframe.change(\"D\"), 1)
plot(u)
",
        &bars,
    );
    let w: f64 = (10.0 * 10.0 + 20.0 * 20.0) / 30.0;
    let sd = ((10.0 * 10.0 * 10.0 + 20.0 * 20.0 * 20.0) / 30.0 - w * w).sqrt();
    check_plot(&m, 0, &[10.0, w, 30.0, (30.0 * 30.0 + 40.0 * 40.0) / 70.0]);
    check_plot(&m, 1, &[10.0, w + sd]);
}

/// SAR and SuperTrend turn with the trend.
#[test]
fn trend_followers() {
    let cs: Vec<f64> = (0..40).map(|i| 100.0 + f64::from(i)).chain((0..40).map(|i| 140.0 - f64::from(i) * 2.0)).collect();
    let bars = closes(&cs);
    let (_, m) = run(
        "indicator(\"x\", overlay = true)
plot(ta.sar(0.02, 0.02, 0.2))
[st, dir] = ta.supertrend(3, 10)
plot(st)
plot(dir)
",
        &bars,
    );
    let v = m.plots[0][30];
    assert!(v < bars[30].l, "SAR {v} above a rising market (low {})", bars[30].l);
    let v = m.plots[0][75];
    assert!(v > bars[75].h, "SAR {v} below a falling market (high {})", bars[75].h);
    assert!(m.plots[2][30] == -1.0 && m.plots[2][75] == 1.0, "SuperTrend's direction {} then {}", m.plots[2][30], m.plots[2][75]);
    assert!(m.plots[1][30] < bars[30].c && m.plots[1][75] > bars[75].c, "SuperTrend on the wrong side");
}

/// What a script draws: colors by bar, offsets, levels, fills, backgrounds,
/// shapes, plots worked out but not drawn.
#[test]
fn outputs() {
    let (s, m) = run(
        "indicator(\"x\", precision = 3)
lvl = input.int(50, \"线\")
p1 = plot(close, \"c\", color = close > 2 ? color.green : color.red, offset = 2, linewidth = 3)
p2 = plot(open, \"o\", display = display.none)
h = hline(lvl, \"h\", color = #112233, linestyle = hline.style_dotted)
fill(p1, p2, color = color.new(color.blue, 80))
bgcolor(close > 2 ? color.yellow : na)
plotshape(close > 2, \"s\", shape.triangleup, location.belowbar, color.lime, text = \"买\")
",
        &closes(&[1.0, 2.0, 3.0]),
    );
    assert!(s.precision == 3 && s.plots[0].width == 3.0 && s.plots[0].dynamic && s.plots[1].hidden && s.hlines[0].style == LINE_DOTTED);
    assert!(m.plot_offset[0] == 2 && m.hline_price[0] == 50.0 && s.hlines[0].color == 0x112233ff);
    let color = |name: &str| COLORS.iter().find(|c| c.0 == name).map(|c| c.1).unwrap();
    assert!(m.plot_colors[0][0] as u32 == color("red") && m.plot_colors[0][2] as u32 == color("green"));
    assert_eq!(unpack(m.fill_colors[0][1]).map(|c| c.3), Some(51), "fill alpha");
    assert!(m.bg_colors[0][0].is_nan() && m.bg_colors[0][2] as u32 == color("yellow"), "backgrounds {:?}", m.bg_colors[0]);
    assert!(m.shape_vals[0][1] == 0.0 && m.shape_vals[0][2] == 1.0 && s.shapes[0].text == "买" && s.shapes[0].location == LOC_BELOW_BAR);
    // The input set otherwise moves the level.
    let m = s.run(None, &closes(&[1.0, 2.0, 3.0]), &[70.0], 0, Env::default());
    assert_eq!(m.hline_price[0], 70.0);
}

const HIDDEN_KEYS: [&str; 12] = [
    "plot:0", "plot:1", "plot:2", "plot:3", "plot:4", "hline:0", "hline:1", "fill:0", "bg:0", "shape:0", "shape:1",
    "shape:2",
];

/// display leaves an item out of the pane: fixed, or as an input picks it.
#[test]
fn display() {
    let (s, m) = run(
        "indicator(\"x\")
show = input.bool(false, \"显示\")
len = input.int(14, \"长度\", display = display.none)
src = input.source(close, \"源\", display = display.data_window)
d = show ? display.all : display.none
p1 = plot(close, display = d)
p2 = plot(open, display = display.all - display.status_line)
hline(50, display = d)
hline(30, display = display.none)
fill(p1, p2, display = d)
bgcolor(color.red, display = d)
plotshape(close > 2, display = d)
plotchar(close > 2, display = display.none)
plotarrow(close - 2, display = d)
plot(ta.sma(src, len))
plot(high, display = display.pane)
plot(low, display = display.status_line)
",
        &closes(&[1.0, 2.0, 3.0]),
    );
    let hidden = |m: &Machine| HIDDEN_KEYS.iter().copied().filter(|k| !m.shows(k, DISPLAY_PANE)).collect::<Vec<_>>();
    assert_eq!(
        hidden(&m),
        ["plot:0", "plot:4", "hline:0", "hline:1", "fill:0", "bg:0", "shape:0", "shape:1", "shape:2"],
        "left out of the pane"
    );
    assert!(!s.plots[1].hidden && !m.shows("plot:1", DISPLAY_STATUS_LINE), "display.all - display.status_line");
    assert!(!m.shows("plot:3", DISPLAY_STATUS_LINE) && !m.shows("plot:3", DISPLAY_PRICE_SCALE) && m.shows("plot:4", DISPLAY_STATUS_LINE));
    assert!(!s.inputs[0].quiet && s.inputs[1].quiet && s.inputs[2].quiet, "legend inputs {:?}", s.inputs);
    let m = s.run(Some(m), &closes(&[1.0, 2.0, 3.0]), &[1.0, 14.0, 0.0], 0, Env::default());
    assert_eq!(hidden(&m), ["plot:4", "hline:1", "shape:1"], "show = true");
}

/// show_last keeps an item to the newest bars; bgcolor's offset moves the
/// background as plot's does.
#[test]
fn show_last_and_bg_offset() {
    let bars = closes(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    let (s, m) = run(
        "indicator(\"x\", overlay = true)
n = input.int(5)
p = plot(close, show_last = n)
plotshape(true, show_last = 2)
bgcolor(color.red, offset = 2, show_last = na)
fill(p, plot(open), show_last = 1)
",
        &bars,
    );
    let want = [("plot:0", 5), ("shape:0", 2), ("fill:0", 1)].map(|(k, v)| (k.to_owned(), v)).into();
    assert!(m.show_last == want && m.bg_off[0] == 2, "show_last {:?}, background offset {:?}", m.show_last, m.bg_off);
    let m = s.run(Some(m), &bars, &[0.0], 0, Env::default());
    assert_eq!(m.show_last.get("plot:0"), None, "show_last = 0 still cuts the plot: {:?}", m.show_last);
}

/// Version 4's transp makes colors see-through; a shape's text color may come
/// from an input; a gradient fill keeps to show_last too.
#[test]
fn transp_text_color_gradient_show_last() {
    let bars = closes(&[1.0, 2.0, 3.0]);
    let (_, m) = run(
        "//@version=4
study(\"v4\", overlay = true)
bgcolor(color.red, transp = 90)
p1 = plot(high, color = color.blue, transp = 50)
p2 = plot(low)
fill(p1, p2, color = color.green, transp = 80)
",
        &bars,
    );
    for (name, c) in [("bgcolor", m.bg_colors[0][1]), ("plot", m.plot_colors[0][1]), ("fill", m.fill_colors[0][1])] {
        assert_ne!(unpack(c).map(|c| c.3), Some(255), "{name} with transp is opaque");
    }
    let (_, m) = run(
        "//@version=6
indicator(\"x\", overlay = true)
tc = input.color(color.white)
plotshape(true, style = shape.labelup, text = \"UP\", textcolor = tc)
p1 = plot(high)
p2 = plot(low)
fill(p1, p2, top_value = high, bottom_value = low, top_color = color.blue, bottom_color = color.aqua, show_last = 2)
",
        &bars,
    );
    assert_eq!(m.shape_text_cols[0][1] as u32, 0xffffffff, "text color");
    assert_eq!(m.show_last.get("fill:0"), Some(&2), "gradient fill show_last {:?}", m.show_last);
}

/// A loop that does not end is stopped, with an error, not a hang.
#[test]
fn endless_loop() {
    let s = compiled("indicator(\"x\")\nk = 0\nwhile true\n    k += 1\nplot(k)");
    let m = s.run(None, &closes(&[1.0, 2.0]), &[], 0, Env::default());
    assert!(m.err.as_ref().is_some_and(|e| e.msg.contains("循环")), "error {:?}", m.err);
}

#[test]
fn security_dynamic_timeframe_and_outer_series() {
    let s = compiled(
        "//@version=6
indicator(\"MTF Test\", overlay = true)
htf = input.timeframe(\"4H\", \"Higher Timeframe\")
src = input.source(close, \"Source\")
fast = ta.sma(src, 2)
f_sec(sym, tf) =>
    request.security(sym, tf, [fast, fast[1], timeframe.main_period == \"60\" ? 1 : 0], lookahead = barmerge.lookahead_on)
[cur, prev, isMain60] = f_sec(ticker.standard(syminfo.tickerid), htf)
autoTF = timeframe.from_seconds(timeframe.in_seconds() * 4)
autoClose = request.security(\"\", autoTF, close, lookahead = barmerge.lookahead_on)
haClose = request.security(ticker.heikinashi(syminfo.tickerid), \"4H\", close, lookahead = barmerge.lookahead_on)
changed = timeframe.change(htf) ? 1 : 0
plot(cur)
plot(prev)
plot(isMain60)
plot(autoClose)
plot(haClose)
plot(changed)
",
    );
    assert!(s.inputs.len() == 2 && s.inputs[0].kind == "timeframe", "expected timeframe + source inputs, got {:?}", s.inputs);
    let t0 = 1_704_067_200_000i64; // 2024-01-01 00:00 UTC
    let bars: Vec<Bar> = (0..12)
        .map(|i| {
            let c = f64::from((i / 4 + 1) * 100);
            Bar { t: t0 + i64::from(i) * 3_600_000, o: c - 10.0, h: c + 20.0, l: c - 20.0, c, v: 1.0, ..Bar::default() }
        })
        .collect();
    let env = Env {
        ticker: "BTCUSDT".into(),
        interval_ms: 3_600_000,
        period: "60".into(),
        day_of: Some(Arc::new(|ts: i64| ts / 86_400_000 * 86_400_000)),
        ..Env::default()
    };
    let m = s.run(None, &bars, &[], 0, env);
    assert!(m.err.is_none(), "{:?}", m.err);
    // Three 4h buckets with closes 100, 200, 300 -> SMA(2) on bucket 1 is 150,
    // bucket 2 is 250 (prev 150).
    assert_eq!(m.plots[0][8], 250.0, "4H SMA(2) at bar 8");
    assert_eq!(m.plots[1][8], 150.0, "4H prev SMA(2) at bar 8");
    assert_eq!(m.plots[2][8], 1.0, "timeframe.main_period inside security");
    assert_eq!(m.plots[3][8], 300.0, "timeframe.from_seconds 4H close");
    assert!(!m.plots[4][8].is_nan() && m.plots[4][8] != 300.0, "heikinashi close = {}", m.plots[4][8]);
    assert!(m.plots[5][4] == 1.0 && m.plots[5][5] == 0.0, "timeframe.change(htf) at bars 4,5");
}

#[test]
fn alert_condition_and_alert_call() {
    let s = compiled(
        "//@version=6
indicator(\"Alerts Test\")
bull = close > open
alertcondition(bull, \"Bullish Bar\", \"Price closed higher\")
if not bull
    alert(\"Bearish close \" + str.tostring(close), alert.freq_once_per_bar_close)
plot(close)
",
    );
    assert!(s.alerts.len() == 1 && s.alerts[0].title == "Bullish Bar" && s.has_alert_call, "alerts metadata {:?}", s.alerts);
    let bars = [
        Bar { t: 1000, o: 10.0, h: 12.0, l: 9.0, c: 11.0, ..Bar::default() },
        Bar { t: 2000, o: 11.0, h: 11.0, l: 8.0, c: 9.0, ..Bar::default() },
    ];
    let m = s.run(None, &bars, &[], 0, Env::default());
    assert!(m.err.is_none(), "{:?}", m.err);
    assert!(m.alert_vals[0] == [1.0, 0.0], "AlertVals = {:?}", m.alert_vals[0]);
    let calls = &m.alert_calls;
    assert!(
        calls.len() == 1 && calls[0].bar == 1 && calls[0].close_only && calls[0].message.contains("Bearish close 9"),
        "AlertCalls = {calls:?}"
    );
}

#[test]
fn chart_color_label() {
    let (_, m) = run(
        "//@version=6
indicator(\"Chart colors\", overlay=true)
if barstate.isfirst
    label.new(bar_index, high, \"level\", color=chart.bg_color, textcolor=chart.fg_color)
plot(close, color=color.new(chart.fg_color, 0))",
        &closes(&[1.0, 2.0, 3.0]),
    );
    let labels = m.labels();
    assert!(
        labels.len() == 1
            && labels[0].color == f64::from(0x131722ffu32)
            && labels[0].text_color == f64::from(0xffffffffu32)
            && m.plot_colors[0][0] == labels[0].text_color,
        "default chart colors: {labels:?}, plot {:?}",
        &*m.plot_colors[0]
    );
}

/// ta.highest and the other windows, called only on some bars, see the bars
/// before as the source has them.
#[test]
fn window_called_sometimes() {
    let (_, m) = run(
        "//@version=6
indicator(\"x\")
float hi = na
float avg = na
if bar_index == 4
    hi := ta.highest(3)
    avg := ta.sma(close, 3)
plot(hi)
plot(avg)
",
        &closes(&[5.0, 1.0, 9.0, 2.0, 3.0]),
    );
    check_plot(&m, 0, &[NA, NA, NA, NA, 10.0]); // high: 6 2 10 3 4
    check_plot(&m, 1, &[NA, NA, NA, NA, 14.0 / 3.0]);
}

/// bar_index and time a few bars back, read in an if that did not run on those
/// bars, are those bars'.
#[test]
fn bar_history_in_an_if() {
    let (_, m) = run(
        "//@version=6
indicator(\"x\")
float b = na
float tm = na
if bar_index == 3
    b := bar_index[2]
    tm := time[1]
plot(b)
plot(tm)
",
        &closes(&[5.0, 1.0, 9.0, 2.0]),
    );
    check_plot(&m, 0, &[NA, NA, NA, 1.0]);
    check_plot(&m, 1, &[NA, NA, NA, 2.0 * 3_600_000.0]);
}
