//! Painting of what scripts and indicators draw, on the offline test chart:
//! script_draw_test.go, script_table_test.go and the drawing parts of
//! custom_test.go. There is no renderer, so the shapes painted are read back.

use std::path::PathBuf;

use egui::{Color32, Pos2, Rect, Shape, pos2};
use rb_core::{Model, indicator::Indicator};
use rb_lang::t;

use crate::testing::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const MAGENTA: Color32 = Color32::from_rgb(255, 0, 255);
const CYAN: Color32 = Color32::from_rgb(0, 255, 255);
const GREEN: Color32 = Color32::from_rgb(0, 255, 0);
const YELLOW: Color32 = Color32::from_rgb(255, 255, 0);
const BLUE: Color32 = Color32::from_rgb(0, 0, 255);

/// Every point painted in `color`: mesh vertices, and texts' middles.
fn painted(h: &Harness, color: Color32) -> Vec<Pos2> {
    fn walk(s: &Shape, color: Color32, out: &mut Vec<Pos2>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, color, out)),
            Shape::Mesh(m) => out.extend(m.vertices.iter().filter(|v| v.color == color).map(|v| v.pos)),
            Shape::Text(t) if t.fallback_color == color => out.push(t.visual_bounding_rect().center()),
            Shape::Rect(r) if r.fill == color => out.push(r.rect.center()),
            Shape::Circle(c) if c.fill == color => out.push(c.center),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.kit.output().shapes.iter().for_each(|s| walk(&s.shape, color, &mut out));
    out
}

fn painted_in(h: &Harness, color: Color32, area: Rect) -> usize {
    painted(h, color).into_iter().filter(|&p| area.expand(0.5).contains(p)).count()
}

/// The left and right of what is painted in `color` within the candles' pane.
fn span(h: &Harness, color: Color32) -> (f32, f32) {
    let plot = h.plot();
    painted(h, color)
        .into_iter()
        .filter(|&p| plot.expand(1.0).contains(p))
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.x), b.max(p.x)))
}

/// A folder of the test's own with `scripts` in it, each by a name no other
/// test uses.
fn folder(name: &str, scripts: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustbar-draw-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, src) in scripts {
        std::fs::write(dir.join(format!("{file}.pine")), src).unwrap();
    }
    dir
}

/// The chart with `scripts` on it.
fn chart_with(name: &str, scripts: &[(&str, &str)], set: impl FnOnce(&mut Model)) -> Harness {
    let mut model = Model::test();
    model.custom.dir = Some(folder(name, scripts));
    model.scan_scripts();
    model.c_mut().unwrap().indicators.clear();
    for (file, _) in scripts {
        model.add_indicator(&format!("pine:{file}")).unwrap();
    }
    set(&mut model);
    let mut h = Harness::with(model);
    for ind in &h.app().m.active_cell().indicators {
        let s = &h.app().m.active_cell().series[&ind.id];
        let err = s.vm.as_ref().and_then(|v| v.err.as_ref());
        assert!(err.is_none() || ind.kind.contains("Stops"), "{}: {err:?}", ind.kind);
    }
    h.run();
    h
}

fn ind(h: &Harness, n: usize) -> Indicator {
    h.app().m.active_cell().indicators[n].clone()
}

fn set_ind(h: &mut Harness, n: usize, f: impl FnOnce(&mut Indicator)) {
    f(&mut h.app_mut().m.c_mut().unwrap().indicators[n]);
    h.run();
}

/// The screen x of bar `i` and the y of `price`.
fn at(h: &Harness, i: i64, price: f64) -> Pos2 {
    let app = h.app();
    let f = app.charts.frame(app.m.active_id()).unwrap();
    pos2(f.x(i), f.y(price))
}

fn last_close(h: &Harness) -> f64 {
    h.app().m.active_cell().bars[599].c
}

/// TestScriptDrawingsPastLastBarAndBoxText
#[test]
fn drawings_past_the_last_bar_and_box_text() {
    let script = r#"//@version=5
indicator("Future Drawings", overlay = true, max_boxes_count = 500, max_lines_count = 500)
if barstate.islast
    box.new(bar_index + 10, close * 1.01, bar_index + 40, close * 0.99, border_color = color.rgb(0, 255, 0), bgcolor = color.rgb(0, 255, 0), border_style = line.style_dotted, text = "WIDE", text_color = chart.fg_color)
    box.new(bar_index + 25, close * 0.99, bar_index + 25, close * 0.97, border_color = color.new(color.black, 100), bgcolor = color.new(color.black, 100), text = "ZERO_WIDTH_VOL", text_color = color.rgb(255, 255, 0), text_size = size.normal)
    line.new(bar_index + 10, close * 1.002, bar_index + 40, close * 1.002, color = color.rgb(255, 0, 255), width = 3)
    label.new(bar_index + 55, close, "FAR", color = color.rgb(0, 0, 255), textcolor = color.white)
"#;
    let h = chart_with("future", &[("Future Drawings", script)], |m| m.c_mut().unwrap().view.offset = 65.0);
    let c = last_close(&h);
    for (color, i, price) in [(GREEN, 599 + 25, c), (MAGENTA, 599 + 25, c * 1.002), (YELLOW, 599 + 25, c * 0.98), (BLUE, 599 + 55, c)] {
        let p = at(&h, i, price);
        let points = painted(&h, color);
        let near = points.iter().any(|q| (q.x - p.x).abs() < 130.0 && (q.y - p.y).abs() < 40.0);
        assert!(h.plot().contains(p) && near, "{color:?} at {p:?}: {:?}", points.first());
    }
    // the box runs from bar_index + 10 to + 40
    let (a, b) = span(&h, GREEN);
    assert!((a - at(&h, 609, c).x).abs() < 3.0 && (b - at(&h, 639, c).x).abs() < 3.0, "{a} {b}");
}

/// TestScriptBoxPartiallyInDefaultRightMargin
#[test]
fn a_box_partly_in_the_right_margin() {
    let script = r#"//@version=5
indicator("Default Margin Box", overlay = true)
if barstate.islast
    box.new(bar_index + 3, close * 1.01, bar_index + 30, close * 0.99, border_color = color.rgb(0, 255, 255), bgcolor = color.rgb(0, 255, 255))
"#;
    let h = chart_with("margin", &[("Default Margin Box", script)], |_| {});
    let (a, _) = span(&h, CYAN);
    assert!((a - at(&h, 602, last_close(&h)).x).abs() < 3.0, "{a}");
}

/// TestScriptZeroWidthBoxTextPixels and TestScriptBoxTextReachesIntoChart
#[test]
fn box_text_wider_than_its_box() {
    let script = r#"//@version=5
indicator("Zero Box", overlay = true)
if barstate.islast
    box.new(bar_index + 20, close * 1.005, bar_index + 20, close * 0.995, border_color = color.new(color.black, 100), bgcolor = color.new(color.black, 100), text = "888.88K", text_color = color.rgb(255, 255, 0), text_size = size.normal)
"#;
    let h = chart_with("zero", &[("Zero Box", script)], |m| m.c_mut().unwrap().view.offset = 40.0);
    // one text, its middle on the box, which has no width
    let p = at(&h, 619, last_close(&h));
    let texts = painted(&h, YELLOW);
    assert!(texts.iter().any(|q| (q.x - p.x).abs() < 2.0), "{texts:?} {p:?}");
}

/// TestScriptReversedLineExtendsIntoChart and TestScriptArrowHeadReachesIntoChart
#[test]
fn reversed_and_extended_lines_and_arrows() {
    let script = r#"//@version=5
indicator("Reversed Line", overlay=true)
if barstate.islast
    line.new(bar_index + 20, close, bar_index + 10, close, extend=extend.left, color=color.rgb(255, 0, 255), width=3)
    line.new(bar_index - 10, close * 1.002, bar_index, close * 1.002, style=line.style_arrow_right, color=color.rgb(0, 255, 255), width=5)
"#;
    let h = chart_with("reversed", &[("Reversed Line", script)], |_| {});
    // its two ends lie past the plot's sides
    let ends = painted(&h, MAGENTA);
    let plot = h.plot();
    assert!(ends.iter().any(|q| q.x < plot.min.x) && ends.iter().any(|q| q.x > at(&h, 609, 0.0).x - 3.0), "the line runs on to the left edge: {ends:?}");
    let tip = at(&h, 599, last_close(&h) * 1.002);
    let head = painted(&h, CYAN);
    assert!(head.iter().any(|q| (q.y - tip.y).abs() > 6.0 && (q.x - tip.x).abs() < 20.0), "no arrow head at {tip:?}");
}

/// TestScriptWideLabelReachesIntoChart
#[test]
fn a_wide_label_reaches_into_the_chart() {
    let script = format!(
        "//@version=5\nindicator(\"Wide Label\", overlay=true)\nif barstate.islast\n    label.new(bar_index + 42, close, \"{}\", style=label.style_label_right, color=color.rgb(0, 0, 255), textcolor=color.white)\n",
        "W".repeat(200)
    );
    let h = chart_with("wide", &[("Wide Label", &script)], |_| {});
    assert!(painted_in(&h, BLUE, h.plot()) > 0 || span(&h, BLUE).0 < h.plot().max.x);
}

/// Labels and lines set by time (xloc.bar_time) beyond the loaded bars.
#[test]
fn positions_by_time_beyond_the_bars() {
    let script = r#"//@version=6
indicator("By Time", overlay = true)
if barstate.islast
    line.new(time + 3600000 * 5, close, time + 3600000 * 15, close, xloc = xloc.bar_time, color = color.rgb(255, 0, 255), width = 3)
    label.new(time + 3600000 * 20, close, "T", xloc = xloc.bar_time, style = label.style_circle, color = color.rgb(0, 0, 255))
    box.new(time - 3600000 * 700, close * 1.001, time - 3600000 * 650, close * 0.999, xloc = xloc.bar_time, bgcolor = color.rgb(0, 255, 0), border_color = color.rgb(0, 255, 0))
"#;
    let h = chart_with("bytime", &[("By Time", script)], |m| m.c_mut().unwrap().view.offset = 30.0);
    let c = last_close(&h);
    let (a, b) = span(&h, MAGENTA);
    assert!((a - at(&h, 604, c).x).abs() < 3.0 && (b - at(&h, 614, c).x).abs() < 3.0, "{a} {b}");
    let dot = painted(&h, BLUE);
    assert!(dot.iter().any(|q| (q.x - at(&h, 619, c).x).abs() < 12.0), "{dot:?}");
}

/// TestScriptTableAndRunError
#[test]
fn a_table_and_a_run_error() {
    let table = r#"//@version=6
indicator("Table Test", overlay = true)
var table tb = table.new(position.middle_right, 2, 1, border_color = color.white, border_width = 2)
if barstate.islast
    tb.cell(0, 0, "Close", bgcolor = color.rgb(255, 0, 255), text_color = color.white, width = 6, height = 5)
    tb.cell(1, 0, str.tostring(close), bgcolor = color.rgb(0, 255, 255), text_color = color.black, width = 6, height = 5)
"#;
    let stops = r#"//@version=6
indicator("Stops", overlay = true)
if barstate.islast
    runtime.error("boom on the last bar")
plot(close, color = color.rgb(255, 255, 0), linewidth = 4)
"#;
    let mut h = chart_with("table", &[("Table Test", table), ("Stops", stops)], |_| {});
    let plot = h.plot();
    let (m, c) = (span(&h, MAGENTA), span(&h, CYAN));
    assert!(m.0 < c.0 && plot.max.x - c.1 < 20.0, "{m:?} {c:?} {plot:?}");
    let mid = plot.center().y;
    assert!(painted(&h, MAGENTA).iter().all(|p| (p.y - mid).abs() < 60.0));
    assert_eq!(painted_in(&h, YELLOW, plot), 0, "the stopped script's plot is drawn");
    assert!(h.has_text("boom on the last bar"));

    // unticking 表格 in its settings hides it
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("样式"));
    h.click(&rb_lang::tf!("显示 %s", t("表格")));
    h.click(&t("确认"));
    assert!(ind(&h, 0).item_hidden("tables"));
    assert_eq!(painted_in(&h, MAGENTA, plot), 0, "the hidden table is drawn");
}

/// TestScriptTableFollowsInput and TestScriptTableNaNWidths
#[test]
fn a_table_follows_its_input_and_takes_na_widths() {
    let script = r#"//@version=6
indicator("Toggle Table", overlay = true)
show = input.bool(true, "Show the table")
var table tb = table.new(position.middle_right, 1, 1, frame_color = color.white, frame_width = na, border_color = color.white, border_width = na)
if barstate.islast and show
    tb.cell(0, 0, "on", bgcolor = color.rgb(255, 0, 255), text_color = color.white, width = 6, height = 5)
"#;
    let mut h = chart_with("toggle", &[("Toggle Table", script)], |_| {});
    let shown = |h: &Harness| painted_in(h, MAGENTA, h.plot()) > 0;
    assert!(shown(&h));
    for want in [false, true] {
        let id = ind(&h, 0).id;
        super::dialogs::open_settings(h.app_mut(), id);
        h.run();
        h.click("Toggle Table Show the table");
        h.click(&t("确认"));
        h.run();
        assert_eq!(shown(&h), want);
    }
}

/// plotcandle, plotbar, area, polylines, gradient fills, line fills, shapes,
/// backgrounds and bar colors each paint in their own color.
#[test]
fn every_output_type_paints() {
    let cases: [(&str, &str); 12] = [
        ("candles", "plotcandle(open * 1.002, high * 1.002, low * 1.002, close * 1.002, color = color.rgb(255, 0, 255), wickcolor = color.rgb(255, 0, 255), bordercolor = color.rgb(255, 0, 255))"),
        ("bars", "plotbar(open, high, low, close, color = color.rgb(255, 0, 255))"),
        ("area", "plot(close, style = plot.style_area, linewidth = 3, color = color.rgb(255, 0, 255))"),
        ("columns", "plot(close, style = plot.style_columns, color = color.rgb(255, 0, 255))"),
        ("polyline", "if barstate.islast\n    polyline.new(array.from(chart.point.from_index(bar_index - 40, high), chart.point.from_index(bar_index - 20, low), chart.point.from_index(bar_index, high)), curved = true, line_color = color.rgb(255, 0, 255), line_width = 3)"),
        ("gradient", "a = plot(high * 1.01, color = color.rgb(0, 0, 0, 100))\nb = plot(low * 0.99, color = color.rgb(0, 0, 0, 100))\nfill(a, b, high * 1.01, low * 0.99, color.rgb(255, 0, 255), color.rgb(255, 0, 255))"),
        ("fill", "a = plot(high * 1.01)\nb = plot(low * 0.99)\nfill(a, b, color = color.rgb(255, 0, 255))"),
        ("linefill", "if barstate.islast\n    u = line.new(bar_index - 30, high * 1.01, bar_index, high * 1.01)\n    d = line.new(bar_index - 30, low * 0.99, bar_index, low * 0.99)\n    linefill.new(u, d, color.rgb(255, 0, 255))"),
        ("shape", "plotshape(close > open, style = shape.triangleup, location = location.belowbar, color = color.rgb(255, 0, 255))"),
        ("hline", "hline(close[0] > 0 ? 80000 : 80000, color = color.rgb(255, 0, 255))\nplot(close)"),
        ("bg", "bgcolor(close > open ? color.rgb(255, 0, 255) : na)"),
        ("barcolor", "barcolor(color.rgb(255, 0, 255))"),
    ];
    for (name, body) in cases {
        let body = if name == "hline" { "hline(80000, color = color.rgb(255, 0, 255))\nplot(close)" } else { body };
        let src = format!("//@version=6\nindicator(\"{name}\", overlay = true)\n{body}\n");
        let h = chart_with(&format!("out-{name}"), &[(&format!("out-{name}"), &src)], |_| {});
        // an area's and a fill's colors are faded
        let faded = Color32::from_rgba_unmultiplied(255, 0, 255, 255).gamma_multiply(0.25);
        let n = painted_in(&h, MAGENTA, h.plot()) + painted_in(&h, faded, h.plot());
        assert!(n > 0, "{name} paints nothing");
    }
}

const STRATEGY: &str = r#"//@version=6
strategy("Marks", overlay = true, default_qty_type = strategy.fixed, default_qty_value = 3)
if bar_index == 560
    strategy.entry("L", strategy.long)
if bar_index == 575
    strategy.close("L")
if bar_index == 590
    strategy.entry("S", strategy.short)
"#;

/// drawStrategyTrades: entries, the exit and the open position, with their
/// quantities.
#[test]
fn a_strategy_marks_its_trades() {
    let h = chart_with("marks", &[("Marks", STRATEGY)], |_| {});
    let texts = |h: &Harness| {
        fn walk(s: &Shape, out: &mut Vec<String>) {
            match s {
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                Shape::Text(t) => out.push(t.galley.text().to_string()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.kit.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    };
    let words = texts(&h);
    for want in ["+3".to_string(), "-3".to_string()] {
        assert!(words.contains(&want), "{want}: {words:?}");
    }
    assert!(words.iter().any(|w| w.starts_with(&t("空")) && w.ends_with(" 3")), "{words:?}");
}

/// TestCustomIndicatorItemVisibilityToggles, DrawingObjectColors and
/// ShapeOverrides: what the settings hide or recolor.
#[test]
fn settings_hide_and_recolor_what_a_script_draws() {
    let script = r#"//@version=6
indicator("Layers", overlay = true)
plotshape(close > open, "S", style = shape.circle, location = location.abovebar, color = color.rgb(255, 0, 255))
if barstate.islast
    box.new(bar_index - 20, close * 1.01, bar_index - 10, close * 0.99, bgcolor = color.rgb(0, 255, 0), border_color = color.rgb(0, 255, 0))
"#;
    let mut h = chart_with("layers", &[("Layers", script)], |_| {});
    let plot = h.plot();
    assert!(painted_in(&h, MAGENTA, plot) > 0 && painted_in(&h, GREEN, plot) > 0);
    set_ind(&mut h, 0, |i| {
        i.set_item_hidden("shape:0", true);
        i.set_draw_color("boxes", rb_core::style::HexColor { r: 0, g: 0, b: 255, a: 255, set: true });
    });
    assert_eq!((painted_in(&h, MAGENTA, plot), painted_in(&h, GREEN, plot)), (0, 0));
    assert!(painted_in(&h, BLUE, plot) > 0);
    set_ind(&mut h, 0, |i| {
        i.set_item_hidden("shape:0", false);
        i.set_item_hidden("boxes", true);
        i.set_shape_color(0, rb_core::style::HexColor { r: 0, g: 255, b: 255, a: 255, set: true });
    });
    assert_eq!(painted_in(&h, BLUE, plot), 0);
    assert!(painted_in(&h, CYAN, plot) > 0);
}

/// TestIndicatorSettingsTabs and TestIndicatorTimeframeVisibility: the tabs,
/// visibility by interval, precision, and the inputs by type.
#[test]
fn the_settings_tabs() {
    let script = r#"//@version=6
indicator("Inputs", overlay = true)
on = input.bool(true, "Switch")
kind = input.string("EMA", "Kind", options = ["EMA", "SMA"])
col = input.color(color.rgb(255, 0, 255), "Line color")
src = input.source(close, "Source")
plot(on ? src : na, "p", color = col)
"#;
    let mut h = chart_with("inputs", &[("Inputs", script)], |_| {});
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    for name in ["Inputs Switch", "Inputs Kind", "Inputs Line color", "Inputs Source"] {
        assert!(h.has(name), "no {name}");
    }
    h.click("Inputs Kind");
    h.click("SMA");
    assert_eq!(ind(&h, 0).params[1], 1.0);
    h.click(&t("可见范围"));
    let hour = rb_core::chart::intervals_with(&[]).into_iter().find(|i| i.key == "1h").unwrap();
    h.click(&rb_lang::tf!("%s %s 显示", "Inputs", hour.name()));
    assert_eq!(ind(&h, 0).hide_on, ["1h"]);
    assert_eq!(painted_in(&h, MAGENTA, h.plot()), 0, "drawn on a hidden interval");
    h.click(&t("样式"));
    assert!(h.has(&t("精确度")));
    h.click(&t("取消"));
    assert!(ind(&h, 0).hide_on.is_empty() && ind(&h, 0).params[1] == 0.0);
}

/// TestIndicatorsDialogPages: starring a kind lists it under 收藏.
#[test]
fn favourites_in_the_list() {
    let mut h = Harness::new();
    h.click(&t("指标"));
    let rsi = rb_core::indicator::kind_of("rsi").unwrap();
    h.app_mut().m.ind.query = "rsi".into();
    h.run();
    h.click(&rb_lang::tf!("收藏 %s", rsi.short));
    assert_eq!(h.app().m.set.fav_kinds, ["rsi"]);
    h.click(&t("关闭"));
    h.click(&t("指标"));
    h.run();
    assert_eq!(h.app().m.ind.page, "收藏");
    assert!(h.has(&rb_lang::tf!("取消收藏 %s", rsi.short)));
    h.click(&rb_lang::tf!("取消收藏 %s", rsi.short));
    assert!(h.app().m.set.fav_kinds.is_empty());
}

/// Every script in assets/indicators on the chart, one after another: none
/// panics and each paints something.
#[test]
fn every_shipped_script_paints() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/indicators");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| Some(e.unwrap().file_name().to_str()?.strip_suffix(".pine")?.to_string()))
        .collect();
    names.sort();
    assert!(names.len() >= 31);
    let mut h = Harness::new();
    let mut blank = Vec::new();
    for name in &names {
        let m = &mut h.app_mut().m;
        for id in m.c().unwrap().indicators.iter().map(|i| i.id).collect::<Vec<_>>() {
            m.remove_indicator(id);
        }
        h.run();
        h.app_mut().m.add_indicator(name).unwrap_or_else(|| panic!("no kind {name}"));
        h.run();
        let ind = ind(&h, 0);
        let series = &h.app().m.active_cell().series[&ind.id];
        let err = series.vm.as_ref().and_then(|v| v.err.as_ref());
        assert!(err.is_none(), "{name}: {err:?}");
        if script_shapes(&h) == 0 {
            blank.push(name.clone());
        }
    }
    assert!(blank.is_empty(), "these paint nothing: {blank:?}");
}

/// How many vertices and texts the script of the chart's indicator paints on
/// its own, in the candles' pane and in its own.
fn script_shapes(h: &Harness) -> usize {
    let app = h.app();
    let f = app.charts.frame(app.m.active_id()).unwrap();
    let cell = app.m.active_cell();
    let ind = &cell.indicators[0];
    let k = rb_core::indicator::kind_of(&ind.kind).unwrap();
    let s = &cell.series[&ind.id];
    let pane = f.panes.first().map(|p| Rect::from_min_size(pos2(f.plot.min.x, f.rect.min.y + p.y), egui::vec2(f.plot.width(), p.h)));
    let ctx = egui::Context::default();
    rb_ui::kit::theme::apply(&ctx, &rb_ui::kit::palette_for(true));
    let mut count = 0;
    // the fonts come with the first frame
    for _ in 0..2 {
        let input = egui::RawInput { screen_rect: Some(f.rect), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let mut cv = rb_ui::canvas::Canvas::new(ui.painter().clone());
            super::script::under(&mut cv, f, ind, &k, s, &|v| f.y(v), f.plot, true);
            super::script::over(&mut cv, f, ind, &k, s, &|v| f.y(v), f.plot, true);
            if let Some(rect) = pane {
                let (lo, hi) = rb_core::script_draw::script_range(ind, &k, s, f.from, f.to, f64::INFINITY, f64::NEG_INFINITY, false);
                let (lo, hi) = if lo < hi { (lo, hi) } else { (lo.min(0.0) - 1.0, hi.max(0.0) + 1.0) };
                let y = |v: f64| rect.max.y - ((v - lo) / (hi - lo)) as f32 * rect.height();
                super::script::under(&mut cv, f, ind, &k, s, &y, rect, false);
                super::script::over(&mut cv, f, ind, &k, s, &y, rect, false);
            }
            cv.flush();
        });
        fn size(s: &Shape) -> usize {
            match s {
                Shape::Vec(v) => v.iter().map(size).sum(),
                Shape::Mesh(m) => m.vertices.iter().filter(|v| v.color != Color32::TRANSPARENT).count(),
                Shape::Noop => 0,
                _ => 1,
            }
        }
        out.textures_delta.clear();
        count = out.shapes.iter().map(|s| size(&s.shape)).sum();
    }
    count
}

/// The anchored VWAP's curve and bands and the fixed range profile's rows.
#[test]
fn anchored_vwap_and_fixed_range_profile_paint() {
    use rb_core::drawing::{Drawing, Point};
    let mut h = Harness::new();
    let bars = h.app().m.active_cell().bars.clone();
    let magenta = rb_core::style::HexColor { r: 255, g: 0, b: 255, a: 255, set: true };
    let cyan = rb_core::style::HexColor { r: 0, g: 255, b: 255, a: 255, set: true };
    let pt = |i: usize| Point { t: bars[i].t, p: bars[i].c };
    let avwap = Drawing { id: 1, kind: "avwap".into(), pts: vec![pt(540)], color: magenta, band_mult: 1.0, ..Default::default() };
    let frvp = Drawing { id: 2, kind: "vprange".into(), pts: vec![pt(520), pt(580)], color: cyan, ..Default::default() };
    let m = &mut h.app_mut().m;
    m.set.drawings.insert("BTCUSDT".into(), vec![avwap, frvp]);
    h.run();
    let (a, b) = span(&h, MAGENTA);
    assert!((a - at(&h, 540, bars[540].c).x).abs() < 6.0 && b > at(&h, 598, bars[598].c).x, "{a} {b}");
    // the POC line runs across the range
    let (a, b) = span(&h, CYAN);
    let half = h.app().m.active_cell().view.spacing / 2.0;
    assert!((a - at(&h, 520, 0.0).x + half).abs() < 3.0 && (b - at(&h, 580, 0.0).x - half).abs() < 3.0, "{a} {b}");
    let up = Color32::from_rgb(0x26, 0xa6, 0x9a).gamma_multiply(0.55);
    assert!(painted_in(&h, up, h.plot()) > 0 || painted_in(&h, Color32::from_rgba_unmultiplied(0x26, 0xa6, 0x9a, 140), h.plot()) > 0, "no rows");
}

/// Trade sizes are hidden where marks are closer than their text is wide.
#[test]
fn trade_sizes_give_way_when_marks_crowd() {
    let script = STRATEGY.replace("575", "562").replace("Marks", "Crowd");
    let mut h = chart_with("crowd", &[("Crowd", &script)], |_| {});
    let sizes = |h: &Harness| h.painted().iter().filter(|w| *w == "+3" || *w == "-3").count();
    // the entry at 560 and its exit at 563 are three bars apart
    let mut at = |h: &mut Harness, spacing: f32| {
        h.app_mut().m.c_mut().unwrap().view.spacing = spacing;
        h.run();
        sizes(h)
    };
    assert_eq!(at(&mut h, 2.0), 1, "only the lone entry at 590 has room");
    assert_eq!(at(&mut h, 12.0), 3, "all three with room");
}

fn palette_app(kind: &str) -> (Harness, i64) {
    let mut model = Model::test();
    model.c_mut().unwrap().indicators.clear();
    let id = model.add_indicator(kind).unwrap();
    let mut h = Harness::with(model);
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    (h, id)
}

/// The well `label`: a 28x28 square, opened.
fn open_well(h: &mut Harness, label: &str) {
    let r = h.rect(label);
    assert_eq!((r.width(), r.height()), (28.0, 28.0), "color entry {label:?}");
    h.click(label);
    assert!(h.has("#F23645"), "{label} did not open the palette");
}

fn hx(s: &str) -> rb_core::style::HexColor {
    rb_core::style::HexColor::parse(s).unwrap()
}

/// TestSettingsColorIndicatorEntries
#[test]
fn every_indicator_color_entry_previews_and_cancels() {
    let script = "//@version=6\nindicator(\"Colors\")\ntint = input.color(#2962ff, \"Tint\")\nplot(close, \"Line\", color = #2962ff)\nplot(close, \"T\", color = tint)\n";
    let mut h = chart_with("tint", &[("Colors", script)], |_| {});
    let id = ind(&h, 0).id;
    let red = rb_pine::pack(242, 54, 69, 255);
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    let before = ind(&h, 0);
    open_well(&mut h, "Colors Tint");
    h.click("#F23645");
    h.key(egui::Key::Escape);
    assert_eq!(ind(&h, 0).params[0], red);
    h.click(&t("样式"));
    open_well(&mut h, &rb_lang::tf!("%s线色", "Line"));
    h.click("#F23645");
    h.key(egui::Key::Escape);
    assert_eq!(ind(&h, 0).colors[0], hx("#f23645"));
    h.click(&t("取消"));
    assert_eq!(ind(&h, 0), before, "indicator cancel kept preview");

    let (mut h, _) = palette_app("macd");
    h.click(&t("样式"));
    let k = rb_core::indicator::kind_of("macd").unwrap();
    let j = k.plots.iter().position(|p| !p.down.is_empty()).unwrap();
    let name = t(&k.plots[j].name);
    for side in ["零轴上方", "零轴下方"] {
        open_well(&mut h, &format!("{name}{}{}", t(side), t("颜色")));
        h.click("#F23645");
        h.key(egui::Key::Escape);
    }
    assert_eq!((ind(&h, 0).colors[j], ind(&h, 0).downs[j]), (hx("#f23645"), hx("#f23645")));
}

/// TestSettingsColorIndicatorCustomKeepsPreviewUnsaved
#[test]
fn adding_a_custom_color_does_not_save_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let (mut h, _) = palette_app("ma");
    h.app_mut().m.file = file.clone();
    h.app_mut().m.save();
    let saved = || rb_core::settings::load_settings(&file, None);
    let before = ind(&h, 0);
    let label = rb_lang::tf!("%s线色", t(&rb_core::indicator::kind_of("ma").unwrap().plots[0].name));
    h.click(&t("样式"));
    open_well(&mut h, &label);
    h.click("自定义颜色");
    h.click("Hex");
    h.key_with(egui::Modifiers::COMMAND, egui::Key::A);
    h.type_text("#123456");
    h.click("添加颜色");
    let s = saved();
    assert_eq!(s.charts[0].indicators[0], before, "adding a shared color saved the unconfirmed preview");
    assert_eq!((s.draw_colors, ind(&h, 0).colors[0]), (vec![hx("#123456")], hx("#123456")));
    h.key(egui::Key::Escape);
    h.click(&t("取消"));
    assert_eq!((ind(&h, 0), saved().charts[0].indicators[0].clone()), (before.clone(), before));
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("样式"));
    open_well(&mut h, &label);
    h.click("#123456");
    h.key(egui::Key::Escape);
    h.click(&t("确认"));
    assert_eq!(saved().charts[0].indicators[0].colors[0], hx("#123456"), "confirm lost the preview");
}

/// TestSettingsColorIndicatorResetRefreshesPalette
#[test]
fn reset_leaves_no_color_chosen_in_the_palette() {
    let (mut h, _) = palette_app("ma");
    let label = rb_lang::tf!("%s线色", t(&rb_core::indicator::kind_of("ma").unwrap().plots[0].name));
    h.click(&t("样式"));
    open_well(&mut h, &label);
    h.click("#F23645");
    h.key(egui::Key::Escape);
    h.click(&t("恢复默认"));
    open_well(&mut h, &label);
    let checked = h.kit.query_all_by_label("#F23645").any(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True));
    assert!(!checked, "reset left the previous indicator color selected");
    h.click("#2962FF");
    h.click(&t("不透明度百分比"));
    h.key_with(egui::Modifiers::COMMAND, egui::Key::A);
    h.type_text("37");
    assert_eq!(ind(&h, 0).colors[0], hx("#2962ff5e"), "indicator palette stopped applying after reset");
}

fn tag_count(h: &mut Harness, main: bool) -> usize {
    let app = h.app_mut();
    let f = app.charts.frame(app.m.active_id()).unwrap().clone();
    let ind = app.m.active_cell().indicators[0].clone();
    let k = rb_core::indicator::kind_of(&ind.kind).unwrap();
    let s = app.m.active_cell().series.get(&ind.id).unwrap();
    super::newest(app, &f, &ind, &k, s, main).len()
}

/// TestCustomIndicatorDisplayByInput
#[test]
fn a_display_input_shows_and_hides_a_plot_and_its_background() {
    let script = "//@version=6\nindicator(\"By Input\", overlay = true)\nshow = input.bool(false, \"显示上轨\")\nlen = input.int(20, \"长度\", display = display.none)\nd = show ? display.all : display.none\nplot(close * 1.001, \"Upper\", color = #00ff00, display = d)\nplot(ta.sma(close, len), \"Mid\", color = #ff0000)\nbgcolor(#0000ff, display = d)\n";
    let mut h = chart_with("byinput", &[("By Input", script)], |_| {});
    assert_eq!(ind(&h, 0).param_text(), "", "display.none inputs listed");
    let plot = h.plot();
    assert_eq!((tag_count(&mut h, true), painted_in(&h, BLUE, plot), painted_in(&h, GREEN, plot)), (1, 0, 0));
    set_ind(&mut h, 0, |i| i.params[0] = 1.0);
    h.run();
    assert_eq!(tag_count(&mut h, true), 2);
    assert!(painted_in(&h, BLUE, plot) > 0 && painted_in(&h, GREEN, plot) > 0);
}

/// TestCustomIndicatorForceOverlay
#[test]
fn force_overlay_draws_over_the_candles() {
    let script = "//@version=6\nindicator(\"Forced\", overlay = false)\nplot(ta.rsi(close, 14), \"RSI\")\nplot(close * 1.002, \"Forced\", color = #ff00ff, linewidth = 4, force_overlay = true)\nif barstate.islast\n    line.new(bar_index - 20, close * 0.998, bar_index, close * 0.998, color = #00ffff, width = 4, force_overlay = true)\n";
    let mut h = chart_with("forced", &[("Forced", script)], |_| {});
    let plot = h.plot();
    assert!(painted_in(&h, MAGENTA, plot) > 0 && painted_in(&h, CYAN, plot) > 0, "not over the candles");
    assert_eq!((tag_count(&mut h, true), tag_count(&mut h, false)), (1, 1));
    let app = h.app();
    let pane = &app.m.active_cell().pane_views[&app.m.active_cell().indicators[0].id];
    assert!(pane.shown.hi <= 1000.0, "the forced prices stretch the pane to {}", pane.shown.hi);
}

/// TestCustomIndicatorDisplayParts
#[test]
fn display_pane_has_no_tag_and_status_line_is_off_the_chart() {
    let script = "//@version=6\nindicator(\"Parts\", overlay = true)\nplot(close * 1.002, \"OnPane\", color = #00ff00, linewidth = 4, display = display.pane)\nplot(close * 0.998, \"InLegend\", color = #ff00ff, linewidth = 4, display = display.status_line)\nplot(close, \"Both\", color = #ff0000)\n";
    let mut h = chart_with("parts", &[("Parts", script)], |_| {});
    let plot = h.plot();
    assert_eq!(tag_count(&mut h, true), 1);
    assert!(painted_in(&h, GREEN, plot) > 0, "display.pane not drawn");
    assert_eq!(painted_in(&h, MAGENTA, plot), 0, "display.status_line drawn");
}

/// TestCustomIndicatorShowLastAndBgOffset
#[test]
fn show_last_and_a_background_offset() {
    let script = "//@version=6\nindicator(\"Last\", overlay = true)\nplot(close * 1.002, \"Recent\", color = #ff00ff, linewidth = 4, show_last = 5)\nbgcolor(bar_index == last_bar_index - 10 ? #0000ff : na, offset = 3)\n";
    let h = chart_with("lastbg", &[("Last", script)], |_| {});
    let c = last_close(&h);
    let (from, to) = span(&h, MAGENTA);
    assert!(from >= at(&h, 594, c).x - 6.0 && to >= at(&h, 597, c).x, "show_last = 5: {from} to {to}");
    let blue = painted(&h, BLUE);
    let near = |i: i64| blue.iter().any(|p| (p.x - at(&h, i, c).x).abs() < 6.0);
    assert!(near(592) && !near(589), "offset = 3");
}

/// TestCustomIndicatorBarcolor
#[test]
fn barcolor_colors_candles_until_hidden() {
    let script = "//@version=6\nindicator(\"Bars\", overlay = true)\nbarcolor(bar_index > last_bar_index - 5 ? #ff00ff : na)\n";
    let mut h = chart_with("barcolor", &[("Bars", script)], |_| {});
    let c = last_close(&h);
    let (from, _) = span(&h, MAGENTA);
    assert!(from >= at(&h, 595, c).x - 8.0, "a plain bar is colored: {from}");
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    let words = rb_lang::tf!("显示 %s", rb_lang::tf!("K 线颜色 %d", 1));
    h.click(&t("可见范围"));
    assert!(!h.has(&words), "可见范围 lists a script's barcolor layer");
    h.click(&t("样式"));
    h.click(&words);
    h.click(&t("确认"));
    let plot = h.plot();
    assert_eq!(painted_in(&h, MAGENTA, plot), 0, "hidden barcolor still colors");
}

/// TestImportedLineFillRenders
#[test]
fn a_line_fill_extends_right_over_the_candles_and_in_a_pane() {
    for overlay in [true, false] {
        let name = if overlay { "Fill" } else { "Fill Pane" };
        let script = format!("//@version=6\nindicator(\"{name}\", overlay = {overlay})\nif barstate.islast\n    a = line.new(bar_index - 24, close * 1.001, bar_index - 12, close * 1.001, extend = extend.right, color = na)\n    b = line.new(bar_index - 24, close * 0.999, bar_index - 12, close * 0.999, extend = extend.right, color = na)\n    linefill.new(a, b, #ff00ff)\n");
        let h = chart_with("linefill", &[(name, &script)], |_| {});
        let c = last_close(&h);
        let points = painted(&h, MAGENTA);
        let left = points.iter().map(|p| p.x).fold(f32::MAX, f32::min);
        let right = points.iter().map(|p| p.x).fold(f32::MIN, f32::max);
        assert!((left - at(&h, 575, c).x).abs() < 3.0, "{name}: starts at {left}");
        assert!(right >= at(&h, 599, c).x, "{name}: not extended, ends at {right}");
    }
}

/// TestCustomIndicatorDrawingObjectColors: every object's color is replaced.
#[test]
fn drawing_object_colors_replace_the_scripts() {
    let script = "//@version=6\nindicator(\"Objects\", overlay = true)\nif barstate.islast\n    box.new(bar_index - 20, close * 1.005, bar_index, close * 0.995, bgcolor = color.rgb(0, 0, 255), border_color = color.rgb(0, 0, 255))\n    line.new(bar_index - 20, close, bar_index, close, color = color.rgb(0, 255, 0), width = 3)\n    var table tb = table.new(position.top_left, 1, 1)\n    tb.cell(0, 0, \"T\", bgcolor = color.rgb(255, 0, 255), text_color = color.white, width = 10, height = 10)\n";
    let mut h = chart_with("objects", &[("Objects", script)], |_| {});
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("样式"));
    for want in ["框颜色", "线颜色", "表格颜色"] {
        assert!(h.has(&t(want)) || h.has(&format!("{}{}", t(&want[..want.len() - "颜色".len()]), t("颜色"))), "图形对象 lacks {want}");
    }
    h.click(&t("取消"));
    let plot = h.plot();
    assert!(painted_in(&h, BLUE, plot) > 0 && painted_in(&h, GREEN, plot) > 0 && painted_in(&h, MAGENTA, plot) > 0);
    set_ind(&mut h, 0, |i| {
        let c = |r, g, b| rb_core::style::HexColor { r, g, b, a: 255, set: true };
        i.set_draw_color("boxes", c(0, 255, 255));
        i.set_draw_color("lines", c(255, 255, 0));
        i.set_draw_color("tables", c(0, 255, 255));
    });
    h.run();
    assert_eq!((painted_in(&h, BLUE, plot), painted_in(&h, GREEN, plot), painted_in(&h, MAGENTA, plot)), (0, 0, 0));
    assert!(painted_in(&h, CYAN, plot) > 0 && painted_in(&h, YELLOW, plot) > 0);
}

/// TestCustomIndicatorShapeOverrides: a color and location set in 样式 move and
/// recolor a shape; a bar the script gives na stays empty.
#[test]
fn a_shapes_color_and_location_are_overridden() {
    let script = "//@version=6\nindicator(\"Dots\", overlay = true)\nplotshape(bar_index == last_bar_index - 70 or bar_index == last_bar_index - 50, \"Dot\", shape.square, location.top, bar_index == last_bar_index - 50 ? na : color.rgb(255, 0, 255), size = size.large)\n";
    let mut h = chart_with("dots", &[("Dots", script)], |_| {});
    let c = last_close(&h);
    let there = |h: &Harness, color, i: i64, top: bool| {
        let (x, plot) = (at(h, i, c).x, h.plot());
        painted(h, color).iter().any(|p| (p.x - x).abs() < 6.0 && if top { p.y < plot.min.y + 60.0 } else { p.y > plot.max.y - 60.0 })
    };
    assert!(there(&h, MAGENTA, 529, true) && !there(&h, MAGENTA, 549, true));
    set_ind(&mut h, 0, |i| {
        i.set_shape_color(0, rb_core::style::HexColor { r: 0, g: 0, b: 255, a: 255, set: true });
        i.set_shape_loc(0, rb_pine::LOC_BOTTOM);
    });
    h.run();
    assert!(!there(&h, MAGENTA, 529, true) && there(&h, BLUE, 529, false), "the shape did not move");
    assert!(!there(&h, BLUE, 549, false), "the color set drew the bar the script gives na");
}

/// TestIndicatorLineStyle
#[test]
fn a_line_style_is_set_kept_and_drawn() {
    let script = "//@version=6\nindicator(\"Flat\")\nplot(1, \"Flat\", color=#00ff00, linewidth=2)\nplot(close, \"Dots\", color=#ff0000, style=plot.style_circles)\n";
    let mut h = chart_with("flat", &[("Flat", script)], |_| {});
    let green = |h: &Harness| painted(h, GREEN).len();
    let solid = green(&h);
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("样式"));
    assert!(!h.has(&rb_lang::tf!("%s线型", "Dots")), "a plot of circles has a line style");
    h.click(&rb_lang::tf!("%s线型", "Flat"));
    h.click(&t("虚线"));
    h.click(&t("确认"));
    assert_eq!(ind(&h, 0).styles, [1, 0]);
    let dashed = green(&h);
    assert!(dashed > solid + 100, "dashes {dashed}, solid {solid}");
    set_ind(&mut h, 0, |i| i.styles[0] = 2);
    h.run();
    assert!(green(&h) > dashed, "dotted {} dashed {dashed}", green(&h));
    let mut i = ind(&h, 0);
    i.styles = vec![0, 7];
    i.fix();
    assert!(i.styles.is_empty(), "solid or unknown styles kept: {:?}", i.styles);
}

/// TestAutoScaleLeavesOverlaysOut
#[test]
fn the_price_axis_fits_overlays_unless_left_out() {
    let far = "//@version=6\nindicator(\"Far\", overlay=true)\nplot(close * 1.5, \"Far\")\n";
    let near = "//@version=6\nindicator(\"Near\", overlay=true)\nplot(close * 1.1, \"Near\")\n";
    let mut h = chart_with("scale", &[("Far", far), ("Near", near)], |_| {});
    let top = |h: &mut Harness| {
        h.run();
        let f = h.app().charts.frame(h.app().m.active_id()).unwrap();
        let high = f.bars[f.from..=f.to].iter().map(|b| b.h).fold(f64::MIN, f64::max);
        f.scale.hi / high
    };
    assert!(top(&mut h) >= 1.45, "the axis does not take in Far");
    let at = h.xy(320.0, 260.0);
    h.right_click_at(at);
    h.click(&t("仅缩放 K 线"));
    assert!(h.app().m.set.chart.price_only);
    assert!(top(&mut h) <= 1.05, "candles alone: {}", top(&mut h));
    h.app_mut().m.set.chart.price_only = false;
    let id = ind(&h, 0).id;
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("样式"));
    h.click(&t("参与价格轴自动缩放"));
    h.click(&t("确认"));
    assert!(ind(&h, 0).no_scale && !ind(&h, 1).no_scale);
    let r = top(&mut h);
    assert!((1.08..=1.2).contains(&r), "Far out, Near in: {r}");
}

fn built_in(kinds: &[&str]) -> Harness {
    let mut m = Model::test();
    m.c_mut().unwrap().indicators.clear();
    for k in kinds {
        m.add_indicator(k).unwrap();
    }
    Harness::with(m)
}

fn frame(h: &Harness) -> crate::chart::Frame {
    h.app().charts.frame(h.app().m.active_id()).unwrap().clone()
}

/// TestPaneSeparatorDrags
#[test]
fn the_line_above_a_pane_drags() {
    let mut h = built_in(&["macd", "rsi"]);
    let before = frame(&h);
    let view = h.app().m.active_cell().view;
    let from = pos2(before.rect.min.x + 300.0, before.rect.min.y + before.panes[1].y);
    h.drag(from, from - egui::vec2(0.0, 59.0));
    let after = frame(&h);
    let (d0, d1) = (after.panes[0].h - before.panes[0].h, after.panes[1].h - before.panes[1].h);
    assert!((d1 - 59.0).abs() <= 1.5 && (d0 + 59.0).abs() <= 1.5, "dragged 59 up: {d0} {d1}");
    assert_eq!(h.app().m.active_cell().view, view, "dragging the line moved the chart");
    let from = pos2(from.x, after.rect.min.y + after.panes[0].y);
    h.drag(from, pos2(from.x, after.rect.min.y + 10.0));
    assert!(frame(&h).plot.height() >= rb_core::pane::MIN_MAIN_H - 0.5, "the candles were squeezed");
    assert_eq!(h.app().m.active_cell().indicators.len(), 2);
}

/// TestPaneInput: in a pane the chart drags, zooms and resets as over the candles.
#[test]
fn a_pane_drags_zooms_and_resets() {
    let mut h = built_in(&["macd"]);
    let f = frame(&h);
    let at = pos2(f.rect.min.x + 400.0, f.rect.min.y + f.panes[0].y + f.panes[0].h / 2.0);
    let was = h.app().m.active_cell().view;
    h.drag(at, at + egui::vec2(80.0, 30.0));
    let now = h.app().m.active_cell().view;
    assert!((now.offset - (was.offset - 80.0 / was.spacing)).abs() < 0.01, "offset {} from {}", now.offset, was.offset);
    h.wheel_at(at, 1.0);
    let zoomed = h.app().m.active_cell().view;
    assert!(zoomed.spacing != now.spacing, "the wheel over the pane did not zoom");
    h.double_click_at(at);
    let v = h.app().m.active_cell().view;
    assert!(v.spacing == was.spacing && v.offset == was.offset, "a double click left {v:?}");
}

/// TestTimeAxisUnderThePanes
#[test]
fn the_time_axis_stays_under_the_panes() {
    let mut m = Model::test();
    m.c_mut().unwrap().indicators.clear();
    m.add_indicator("macd").unwrap();
    m.add_indicator("rsi").unwrap();
    // The label looked for exists only half an hour off UTC, so the zone is
    // the chart's own and not that of the computer running the test.
    m.set.chart.zone = "Asia/Kolkata".into();
    let h = Harness::with(m);
    let f = frame(&h);
    let last = &f.panes[1];
    let under = f.rect.min.y + last.y + last.h;
    fn walk(s: &Shape, under: f32, found: &mut bool) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, under, found)),
            Shape::Text(t) if t.galley.text() == "12:30" => *found |= t.pos.y >= under - 1.0,
            _ => {}
        }
    }
    let mut found = false;
    h.kit.output().shapes.iter().for_each(|s| walk(&s.shape, under, &mut found));
    assert!(found, "no time label under the panes");
}

/// TestOverlaysWidenThePrices
#[test]
fn overlays_widen_the_prices() {
    let mut h = built_in(&["boll"]);
    let f = frame(&h);
    let candles = |f: &crate::chart::Frame| {
        f.bars[f.from..=f.to].iter().fold((f64::MAX, f64::MIN), |(l, h), b| (l.min(b.l), h.max(b.h)))
    };
    let (mut lo, mut hi) = candles(&f);
    let id = ind(&h, 0).id;
    let s = &h.app().m.active_cell().series[&id];
    for i in f.from..=f.to {
        lo = lo.min(s.at(2, i as i64));
        hi = hi.max(s.at(1, i as i64));
    }
    assert!(f.scale.lo <= lo && f.scale.hi >= hi && (f.scale.lo, f.scale.hi) != candles(&f));
    set_ind(&mut h, 0, |i| i.hidden = true);
    h.run();
    let f = frame(&h);
    assert_eq!((f.scale.lo, f.scale.hi), candles(&f), "a hidden BOLL still widens the prices");
}

/// TestLiveBarsUpdateTheTail
#[test]
fn a_tick_works_out_the_newest_bar_only() {
    let mut h = built_in(&["ema", "macd"]);
    let mut bars = h.app().m.active_cell().bars.to_vec();
    let n = bars.len();
    bars[n - 1].c *= 1.002;
    let tick = std::sync::Arc::new(bars.clone());
    h.app_mut().m.c_mut().unwrap().bars = tick;
    h.run();
    for i in h.app().m.active_cell().indicators.clone() {
        assert_eq!(h.app().m.active_cell().series[&i.id].from, n - 1, "{}", i.kind);
    }
    let mut older = rb_core::model::fake_bars(n + 300, 3_600_000)[..300].to_vec();
    older.extend(bars);
    h.app_mut().m.c_mut().unwrap().bars = std::sync::Arc::new(older);
    h.run();
    for i in h.app().m.active_cell().indicators.clone() {
        let s = &h.app().m.active_cell().series[&i.id];
        assert_eq!((s.from, s.n), (0, n + 300), "{}", i.kind);
    }
}

/// TestDialogsKeepDrawingKeys
#[test]
fn the_indicator_list_keeps_the_drawing_keys() {
    let mut h = built_in(&["ma"]);
    let t0 = h.app().m.active_cell().bars[580].t;
    let m = &mut h.app_mut().m;
    let drawing = rb_core::drawing::Drawing { id: 1, kind: "hline".into(), width: 2.0, pts: vec![rb_core::drawing::Point { t: t0, p: 80000.0 }], ..Default::default() };
    m.set_drawings(vec![drawing]);
    m.c_mut().unwrap().draw.sel = 1;
    h.run();
    h.click(&t("指标"));
    h.key(egui::Key::Delete);
    assert_eq!(h.app().m.drawings().len(), 1, "Delete in the indicator list deleted the drawing");
}

/// TestFrameWith3000Bars
#[test]
fn a_frame_of_3000_bars_with_many_kinds() {
    let mut h = built_in(&["ma", "ma", "ema", "boll", "macd", "rsi", "kdj", "vol"]);
    let c = h.app_mut().m.c_mut().unwrap();
    c.bars = std::sync::Arc::new(rb_core::model::fake_bars(3000, 3_600_000));
    c.view.spacing = 1.0;
    h.run();
    let start = std::time::Instant::now();
    for i in 0..20 {
        h.kit.hover_at(pos2(100.0 + 20.0 * i as f32, 300.0));
        h.kit.step();
    }
    let each = start.elapsed() / 20;
    assert!(each.as_millis() < 250, "a frame takes {each:?}");
}
