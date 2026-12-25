//! The list and the settings of indicators: indicator_view_test.go and the
//! settings cases of custom_test.go.

use egui::{Key, Modifiers, pos2, vec2};
use egui_kittest::kittest::Queryable;
use rb_core::{Model, indicator::Indicator, indicator::kind_of};
use rb_lang::{t, tf};

use super::{
    dialogs::{open_settings, search_kinds},
    editor_tests::{Folder, find, model},
};
use crate::testing::Harness;

/// The chart with these kinds on it.
fn with(kinds: &[&str]) -> Harness {
    let mut m = Model::test();
    m.c_mut().unwrap().indicators.clear();
    for k in kinds {
        m.add_indicator(k).unwrap();
    }
    Harness::with(m)
}

fn inds(h: &Harness) -> Vec<Indicator> {
    h.app().m.active_cell().indicators.clone()
}

fn settings(h: &mut Harness, n: usize) {
    let id = inds(h)[n].id;
    open_settings(h.app_mut(), id);
    h.run();
}

/// The chart with `src` as the script `name` on it, and its settings open.
fn scripted(name: &str, src: &str) -> (Harness, Folder) {
    let (mut m, f) = model(&[(&format!("{name}.pine"), src)]);
    m.add_indicator(&format!("pine:{name}")).unwrap();
    (Harness::with(m), f)
}

fn type_into(h: &mut Harness, name: &str, text: &str) {
    let r = h.rect(name);
    h.click_at(pos2(r.min.x + 30.0, r.center().y));
    h.key_with(Modifiers::COMMAND, Key::A);
    h.type_text(text);
    h.key(Key::Tab);
}

fn open_mine(h: &mut Harness) {
    h.click(&t("指标"));
    h.click(&t("我的脚本"));
}

#[test]
fn kinds_are_added_from_the_list() {
    let mut h = with(&[]);
    let main = h.plot().height();
    h.click(&t("指标"));
    assert!(h.app().m.ind.list, "指标 opened nothing");
    h.click(&tf!("添加 %s", "MA"));
    h.click(&tf!("添加 %s", "MA"));
    let got = inds(&h);
    assert!(got.len() == 2 && h.app().m.ind.list, "after two clicks: {got:?}");
    assert!(got[0].params[0] == 5.0 && got[1].params[0] == 10.0, "{:?} {:?}", got[0].params, got[1].params);
    assert!(h.has(&tf!("已添加 %d", 2)), "the list does not count what was added");
    h.click(&t("搜索指标"));
    h.type_text("macd");
    h.key(Key::Enter);
    assert!(inds(&h).len() == 3 && inds(&h)[2].kind == "macd", "typing macd and Enter: {:?}", inds(&h));
    h.key(Key::Escape);
    assert!(!h.app().m.ind.list, "Escape left the list open");
    assert!(h.plot().height() < main - 60.0, "with MACD the candles take {} of {main}", h.plot().height());
}

#[test]
fn the_arrows_move_the_selection() {
    let mut h = with(&[]);
    h.click(&t("指标"));
    h.type_text("rsi");
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    let got = inds(&h);
    assert!(got.len() == 1 && got[0].kind == "stochrsi", "Down and Enter: {got:?}");
    h.key(Key::ArrowUp);
    h.key(Key::Enter);
    let got = inds(&h);
    assert!(got.len() == 2 && got[1].kind == "rsi", "Up and Enter: {got:?}");
}

#[test]
fn the_search_finds_kinds_by_their_chinese_names_too() {
    let all = "MA EMA BOLL MACD RSI KDJ VOL AMO VPVR OI LIQ LIQMAP CVD VolZ SVWAP BigTrades OBI Absorb SpotPerp Heatmap WMA HMA VWMA VWAP KC DC Ichimoku SAR SuperTrend VStop DMI Aroon Pivots HL StochRSI CCI WR ROC TRIX BIAS ATR OBV MFI CMF EMA Cross ST Strategy Trend Follow SMC Patterns Chan LinReg RSI Div";
    for (q, want) in [("", all), ("布林", "BOLL"), ("枢轴", "Pivots HL"), ("均线", "MA EMA MACD WMA HMA VWMA EMA Cross"), ("rsi", "RSI StochRSI RSI Div"),
        ("抛物线", "SAR"), ("超级", "SuperTrend ST Strategy"), ("策略", "EMA Cross ST Strategy Trend Follow"), ("ichimoku", "Ichimoku"), ("成交量", "VOL AMO VPVR CVD VolZ SVWAP VWMA VWAP OBV MFI CMF"),
        ("形态", "SMC Patterns Chan"), ("聪明钱", "SMC"), ("缠论", "Chan"), ("成交额", "AMO"), ("中枢", "Chan"), ("吞没", "Patterns"), ("线性回归", "LinReg"), ("背离", "CVD RSI Div"), ("zz", "")]
    {
        let got: Vec<String> = search_kinds(&[], q).iter().filter(|k| !k.key.starts_with("fund")).map(|k| k.short.clone()).collect();
        assert_eq!(got.join(" "), want, "{q:?}");
    }
}

#[test]
fn the_list_takes_off_the_one_added_last() {
    let mut h = with(&[]);
    h.click(&t("指标"));
    h.type_text("rsi");
    h.click(&tf!("添加 %s", "RSI"));
    h.click(&tf!("添加 %s", "RSI"));
    assert_eq!(inds(&h).len(), 2);
    let first = inds(&h)[0].id;
    h.click(&tf!("删除 %s", "RSI"));
    assert!(inds(&h).len() == 1 && inds(&h)[0].id == first && h.app().m.ind.list);
    h.click(&tf!("删除 %s", "RSI"));
    assert!(inds(&h).is_empty() && !h.has(&tf!("删除 %s", "RSI")), "✕ stays with no RSI on the chart");
}

#[test]
fn my_scripts_show_file_name_and_title() {
    let long = "BigBeluga - Smart Money Concepts";
    let (m, _f) = model(&[(&format!("{long}.pine"), "//@version=6\nindicator(\"Custom Script Title\", \"CST\", overlay = true)\nplot(close, \"Close\")\n")]);
    let mut h = Harness::with(m);
    open_mine(&mut h);
    let row = h.rect(&tf!("添加 %s", long));
    let sub = h.rect("Custom Script Title");
    assert!(sub.min.y >= row.max.y - 1.0, "title {sub:?} is not the line under the file name {row:?}");
    assert!(!h.has(&tf!("添加 %s", "CST")), "我的脚本 used the shorttitle");
    h.click(&tf!("收藏 %s", long));
    h.click(&t("收藏"));
    assert!(h.has(&tf!("添加 %s", long)), "收藏 lost the file name");
    h.click(&t("搜索指标"));
    h.type_text("CST");
    h.click(&tf!("添加 %s", long));
    h.key(Key::Escape);
    assert!(h.has_text("CST"), "the legend did not keep the shorttitle");
}

#[test]
fn my_scripts_long_chinese_and_broken_names() {
    let long = "Smart Money Concepts with Order Blocks, Fair Value Gaps and Liquidity Sweeps v3";
    let (mut m, _f) = model(&[
        (&format!("{long}.pine"), "//@version=6\nindicator(\"SMC\", overlay = true)\nplot(close)\n"),
        ("双均线金叉.pine", "//@version=6\nindicator(\"双均线交叉\")\nplot(ta.ema(close, 9))\n"),
        ("坏的脚本.pine", "//@version=6\nindicator(\"坏\")\nplot(ta.nosuch(close))\n"),
    ]);
    m.add_indicator(&format!("pine:{long}")).unwrap();
    let mut h = Harness::with(m);
    open_mine(&mut h);
    let row = h.rect(&tf!("添加 %s", long));
    let pen = h.rect(&tf!("编辑 %s", long));
    let gone = h.rect(&tf!("删除 %s", long));
    assert!(row.max.x <= gone.min.x && gone.max.x <= pen.min.x, "the long name {row:?} runs into the buttons {gone:?} {pen:?}");
    assert!(h.has("双均线金叉") || h.has(&tf!("添加 %s", "双均线金叉")));
    assert!(h.has("双均线交叉"));
    let why = kind_of("pine:坏的脚本").unwrap().broken.clone();
    assert!(why.contains("ta.nosuch") && h.has(&why), "no error under the broken script: {why}");
    assert!(h.rect(&why).min.y >= h.rect(&tf!("添加 %s", "坏的脚本")).max.y - 1.0);
}

#[test]
fn the_settings_preview_cancel_and_keep() {
    let mut h = with(&["ma"]);
    let edit = |h: &mut Harness| {
        settings(h, 0);
        type_into(h, "MA 周期", "30");
        h.click(&t("样式"));
        h.click("3");
    };
    edit(&mut h);
    assert!(inds(&h)[0].params[0] == 30.0 && inds(&h)[0].widths[0] == 3.0, "while editing: {:?}", inds(&h)[0]);
    h.click(&t("取消"));
    assert!(inds(&h)[0].params[0] == 5.0 && !h.app().m.ind.dialog, "after 取消: {:?}", inds(&h)[0]);
    edit(&mut h);
    h.key(Key::Escape);
    assert!(inds(&h)[0].params[0] == 5.0 && !h.app().m.ind.dialog, "after Escape: {:?}", inds(&h)[0]);
    edit(&mut h);
    h.click(&t("确认"));
    assert!(inds(&h)[0].params[0] == 30.0 && inds(&h)[0].widths[0] == 3.0 && !h.app().m.ind.dialog);
    assert!(h.has_text("MA 30"), "the legend does not read MA 30");
}

#[test]
fn rsi_levels_are_set_in_the_dialog() {
    let mut h = with(&["rsi"]);
    settings(&mut h, 0);
    type_into(&mut h, "RSI 超买", "80");
    type_into(&mut h, "RSI 超卖", "20");
    h.click(&t("确认"));
    let rsi = inds(&h)[0].clone();
    assert!(rsi.params[1] == 80.0 && rsi.params[2] == 20.0, "after 确认: {rsi:?}");
    let levels = rsi.levels(&kind_of("rsi").unwrap());
    assert_eq!((levels[0], levels[1]), (80.0, 20.0));
    assert!(h.has_text("RSI 14"));
}

#[test]
fn the_tabs_keep_what_was_set_and_cancel_puts_it_back() {
    let mut h = with(&["ma"]);
    settings(&mut h, 0);
    assert!(h.app().m.ind.tab == 0 && h.has("MA 周期") && h.has("MA 源") && !h.has("1"));
    h.click(&t("样式"));
    assert!(h.has("1") && !h.has("MA 周期"));
    h.click("3");
    assert_eq!(inds(&h)[0].widths[0], 3.0);
    let title = t(&kind_of("ma").unwrap().plots[0].name);
    h.click(&tf!("显示 %s", title));
    assert!(inds(&h)[0].plot_hidden(&kind_of("ma").unwrap(), 0), "unchecking on 样式 did not hide the plot");
    h.click(&t("可见范围"));
    h.click(&tf!("%s %s 显示", "MA", t("1小时")));
    assert!(inds(&h)[0].hide_on.contains(&"1h".to_string()), "{:?}", inds(&h)[0].hide_on);
    h.click(&t("输入"));
    assert!(h.has("MA 周期"));
    h.click(&t("取消"));
    let ma = inds(&h)[0].clone();
    assert!(ma.widths.first().is_none_or(|&w| w == 1.0 || w == 0.0) && ma.hide_on.is_empty() && !ma.plot_hidden(&kind_of("ma").unwrap(), 0), "after 取消: {ma:?}");
}

#[test]
fn style_switches_are_live_and_cancel() {
    let mut h = with(&["ma"]);
    let tags = |h: &mut Harness| {
        let app = h.app_mut();
        let f = app.charts.frame(app.m.active_id()).unwrap().clone();
        let ind = app.m.active_cell().indicators[0].clone();
        let s = app.m.active_cell().series.get(&ind.id).unwrap();
        super::newest(app, &f, &ind, &kind_of("ma").unwrap(), s, true).len()
    };
    assert!(tags(&mut h) > 0, "MA has no last value label");
    settings(&mut h, 0);
    h.click(&t("样式"));
    h.click(&t("价格坐标上的标签"));
    assert!(inds(&h)[0].no_labels && tags(&mut h) == 0);
    h.click(&t("取消"));
    assert!(!inds(&h)[0].no_labels && tags(&mut h) > 0);
}

#[test]
fn an_interval_unticked_hides_the_indicator_and_its_pane() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut h = with(&["ma", "macd"]);
    h.app_mut().m.file = file.clone();
    assert_eq!(h.app().charts.frame(h.app().m.active_id()).unwrap().panes.len(), 1);
    settings(&mut h, 1);
    h.click(&t("可见范围"));
    h.click(&tf!("%s %s 显示", "MACD", t("1小时")));
    assert_eq!(inds(&h)[1].hide_on, ["1h"]);
    assert!(h.app().charts.frame(h.app().m.active_id()).unwrap().panes.is_empty(), "its pane stays");
    h.click(&t("取消"));
    assert!(inds(&h)[1].hide_on.is_empty());
    assert_eq!(h.app().charts.frame(h.app().m.active_id()).unwrap().panes.len(), 1);
    settings(&mut h, 1);
    h.click(&t("可见范围"));
    h.click(&tf!("%s %s 显示", "MACD", t("1小时")));
    h.click(&t("确认"));
    assert_eq!(rb_core::settings::load_settings(&file, None).charts[0].indicators[1].hide_on, ["1h"]);
    settings(&mut h, 1);
    h.click(&t("恢复默认"));
    assert!(inds(&h)[1].hide_on.is_empty(), "恢复默认 left {:?}", inds(&h)[1].hide_on);
    h.click(&t("确认"));
    let mut ind = Indicator { kind: "ma".into(), hide_on: ["1h", "", "1h", "4h"].map(String::from).to_vec(), ..Default::default() };
    ind.fix();
    assert_eq!(ind.hide_on, ["1h", "4h"]);
}

#[test]
fn inputs_a_file_from_before_hid_stay_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, r#"{"Charts":[{"Symbol":"BTCUSDT","Interval":"1h","Indicators":[{"ID":1,"Kind":"ma","Params":[5],"NoStatusInputs":true}]}]}"#).unwrap();
    assert_eq!(rb_core::settings::load_settings(&file, None).charts[0].indicators[0].legend_inputs, "hide");
}

#[test]
fn many_inputs_scroll_above_the_foot() {
    let mut src = String::from("//@version=6\nindicator(\"Many Inputs\", overlay = true)\n");
    for i in 1..=25 {
        src += &format!("p{i} = input.int(5, \"周期 {i}\")\n");
    }
    src += "plot(close, \"Last Plot\")\n";
    let (mut m, _f) = model(&[("Many Inputs.pine", &src)]);
    m.add_indicator("pine:Many Inputs").unwrap();
    let mut h = Harness::sized(m, vec2(1320.0, 420.0));
    settings(&mut h, 0);
    let ok = h.rect(&t("确认"));
    assert!(ok.max.y <= 420.0, "the foot {ok:?} is outside the window");
    let last = "Many Inputs 周期 25";
    assert!(!h.has(last) || h.rect(last).min.y > ok.min.y - 1.0, "the last input shows before scrolling: {:?}", h.rect(last));
    h.wheel_at(pos2(660.0, 200.0), -200.0);
    h.kit.run_steps(60);
    let r = h.rect(last);
    assert!(r.max.y <= ok.min.y, "the wheel did not reveal the last input above the foot: {r:?}");
    assert_eq!(h.rect(&t("确认")), ok, "the foot moved");
}

#[test]
fn a_tip_shows_on_hover_only() {
    let src = "//@version=6\nindicator(\"Tip\", overlay = true)\nperiod = input.int(5, \"周期\", tooltip = \"均线根数\")\nshow = input.bool(true, \"显示均线\", tooltip = \"关掉就不画均线\")\nlo = input.int(1, \"下限\", inline = \"r\")\nhi = input.int(9, \"上限\", inline = \"r\", tooltip = \"区间的上限\")\nplot(close)\n";
    let (mut h, _f) = scripted("Tip", src);
    settings(&mut h, 0);
    for (name, tip) in [("周期", "均线根数"), ("显示均线", "关掉就不画均线"), ("上限", "区间的上限")] {
        assert!(!h.has(tip), "{name}: the tip shows before hover");
        h.hover(&tf!("%s 说明", name));
        h.kit.run_steps(120);
        assert!(h.has(tip), "{name}: hover did not show the tip");
        h.hover_at(pos2(1.0, 1.0));
        h.kit.run_steps(30);
    }
    assert!(!h.has(&tf!("%s 说明", "下限")), "an input without a tooltip has a tip");
}

/// TestCustomIndicatorInputGroups
#[test]
fn inputs_are_headed_by_group_and_share_inline_lines() {
    let src = "//@version=6\nindicator(\"Groups Test\", overlay = true)\nlen = input.int(14, \"Length\")\nshowSwing = input.bool(true, \"Show Swing\", group = \"Swing\", inline = \"s\")\nswingCol = input.color(color.teal, \"\", group = \"Swing\", inline = \"s\")\nswingLen = input.int(50, \"Swing Length\", group = \"Swing\")\nshowInt = input.bool(true, \"Show Internal\", group = \"Internal\", inline = \"i\")\nintCol = input.color(color.red, \"\", group = \"Internal\", inline = \"i\")\nplot(ta.sma(close, len))\n";
    let (mut h, _f) = scripted("Groups Test", src);
    settings(&mut h, 0);
    assert!(h.has(&t("参数")) && h.has("Swing") && h.has("Internal") && !h.has(&tf!("参数 %d", 3)));
    let y = |h: &Harness, s: &str| h.rect(s).min.y;
    assert!(y(&h, "Swing") < y(&h, "Groups Test Show Swing") && y(&h, "Groups Test Show Swing") < y(&h, "Internal") && y(&h, "Internal") < y(&h, "Groups Test Show Internal"));
    let (sw, col) = (h.rect("Groups Test Show Swing"), h.rect(&format!("Groups Test {}", tf!("参数 %d", 3))));
    assert!(sw.min.y <= col.max.y && col.min.y <= sw.max.y, "Show Swing {sw:?} and its color {col:?} are not on one line");
    assert!((y(&h, "Groups Test Swing Length") - y(&h, "Groups Test Show Swing")).abs() >= 20.0);
}

/// TestCustomIndicatorInlineInputsFit
#[test]
fn inline_inputs_that_do_not_fit_wrap_inside_the_dialog() {
    let src = "//@version=6\nindicator(\"Wide Test\", overlay = true)\nfast = input.int(12, \"Fast Length\", group = \"MACD\", inline = \"m\")\nslow = input.int(26, \"Slow Length\", group = \"MACD\", inline = \"m\")\nsig = input.int(9, \"Signal Smoothing\", group = \"MACD\", inline = \"m\")\ncol = input.color(color.teal, \"Line Color\", group = \"MACD\", inline = \"m\")\nplot(ta.ema(close, fast) - ta.ema(close, slow))\n";
    let (mut h, _f) = scripted("Wide Test", src);
    settings(&mut h, 0);
    let mut boxes: Vec<egui::Rect> = Vec::new();
    for s in ["Wide Test Fast Length", "Slow Length", "Wide Test Slow Length", "Signal Smoothing", "Wide Test Signal Smoothing", "Line Color", "Wide Test Line Color"] {
        let r = h.rect(s);
        let panel = egui::Rect::from_x_y_ranges(h.rect(&t("恢复默认")).min.x..=h.rect(&t("确认")).max.x, 0.0..=820.0);
        assert!(r.min.x >= panel.min.x - 8.0 && r.max.x <= panel.max.x + 8.0, "{s} at {r:?} is clipped by {panel:?}");
        assert!(boxes.iter().all(|o| !r.shrink(0.5).intersects(o.shrink(0.5))), "{s} at {r:?} overlaps");
        boxes.push(r);
    }
    for (name, control) in [("Slow Length", "Wide Test Slow Length"), ("Line Color", "Wide Test Line Color")] {
        let (n, c) = (h.rect(name), h.rect(control));
        assert!(n.min.y <= c.max.y && c.min.y <= n.max.y && n.min.x <= c.min.x, "{name} {n:?} is not beside {c:?}");
    }
}

/// TestCustomIndicatorShapeStyleRows
#[test]
fn a_script_of_shapes_has_style_rows() {
    let src = "//@version=6\nindicator(\"Shapes\", overlay = true)\nlen = input.int(14, \"Length\")\nplot(close, \"Line\", color = #00ff00)\nplotshape(bar_index % 7 == 0, \"Bull FVG\", shape.triangleup, location.belowbar, color.new(color.lime, 0), size = size.tiny)\nplotshape(bar_index % 9 == 0, \"Bear FVG\", shape.triangledown, location.abovebar, color.new(color.red, 0), size = size.tiny)\nif barstate.islast\n    box.new(bar_index - 20, close * 1.005, bar_index, close * 0.995, bgcolor = #0000ff, border_color = #0000ff)\n    label.new(bar_index, high, \"L\")\n    line.new(bar_index - 10, close, bar_index, close)\n    table.new(position.middle_right, 1, 1)\n";
    let (mut h, _f) = scripted("Shapes", src);
    settings(&mut h, 0);
    h.click(&t("样式"));
    for want in [tf!("显示 %s", "Bull FVG"), tf!("显示 %s", "Bear FVG"), tf!("显示 %s", t("框")), tf!("显示 %s", t("线")), tf!("显示 %s", t("表格")), tf!("%s位置", "Bull FVG")] {
        assert!(h.has(&want), "样式 lacks {want:?}");
    }
    h.click(&tf!("显示 %s", "Bull FVG"));
    assert!(inds(&h)[0].item_hidden("shape:0"));
    h.click(&t("取消"));
    assert!(!inds(&h)[0].item_hidden("shape:0"), "取消 kept changes");
}

/// TestSwitchesUnderLegend
#[test]
fn switches_open_under_the_legend_row() {
    let src = "//@version=6\nindicator(\"Layers\", overlay = true)\nlen = input.int(14, \"Length\")\nshowW = input.bool(true, \"1W\", group = \"Layers\")\nshowD = input.bool(true, \"1D\", group = \"Layers\")\nplot(showW ? ta.sma(close, len) : na, \"W\")\nplot(showD ? ta.sma(close, len * 2) : na, \"D\")\n";
    let (mut h, _f) = scripted("Layers", src);
    let sw = tf!("开关 %s %s", "Layers", "1W");
    assert!(!h.has(&sw), "the switches show before they are pinned");
    h.hover("Layers 14");
    h.click(&t("开关：在图例下展开"));
    assert!(h.rect(&sw).min.y >= h.rect("Layers 14").max.y - 1.0);
    let plotted = |h: &Harness| {
        let ind = find(&h.app().m, "pine:Layers").unwrap();
        h.app().m.active_cell().series[&ind.id].at(0, 599).is_finite()
    };
    assert!(plotted(&h));
    h.click(&sw);
    assert!(inds(&h)[0].params[1] == 0.0 && !plotted(&h) && !h.app().m.ind.dialog);
    h.hover("Layers 14");
    h.click(&t("开关：收起"));
    assert!(!h.has(&sw), "the switches stay after unpinning");
}

/// TestScriptInputsSurviveRestart
#[test]
fn script_inputs_survive_a_restart() {
    let (mut m, f) = model(&[]);
    let file = f.dir.join("settings.json");
    m.file = file.clone();
    let key = m.save_script("", "//@version=6\nindicator(\"t\", overlay=true)\nc = input(color.new(#ff5b00, 80), 'c')\nv = input(5e9, 'v')\nplot(close)\n").unwrap();
    m.add_indicator(&key).unwrap();
    let want = find(&m, &key).unwrap().params;
    m.save();
    let got = rb_core::settings::load_settings(&file, None).charts[0].indicators.iter().find(|i| i.kind == key).unwrap().clone();
    let mut got = got;
    got.fix();
    assert_eq!(got.params, want);
}

/// TestCustomKindEditButtonDoesNotOverlap
#[test]
fn a_custom_kind_on_the_chart_fits_its_buttons() {
    let (mut m, _f) = model(&[("overlap.pine", "//@version=6\nindicator(\"Overlap\", overlay = true)\nplot(close)\n")]);
    m.add_indicator("pine:overlap").unwrap();
    let mut h = Harness::with(m);
    open_mine(&mut h);
    let count = h.kit.query_all_by_label(&tf!("已添加 %d", 1)).next().map(|n| n.rect()).expect("no count");
    let (gone, pen, row) = (h.rect(&tf!("删除 %s", "overlap")), h.rect(&tf!("编辑 %s", "overlap")), h.rect(&tf!("添加 %s", "overlap")));
    assert!(row.max.x <= count.min.x && count.max.x <= gone.min.x && gone.max.x <= pen.min.x, "{row:?} {count:?} {gone:?} {pen:?}");
}

/// TestDialogBoxesInside: the script editor's code box sits inside its dialog.
#[test]
fn the_code_box_is_inside_its_dialog() {
    let (m, _f) = model(&[]);
    let mut h = Harness::with(m);
    h.app_mut().m.open_editor("", rb_core::script_editor::new_script());
    h.run();
    let r = h.rect(&t("Pine 代码"));
    let (left, right) = ((1320.0 - 980.0) / 2.0, (1320.0 + 980.0) / 2.0);
    assert!(r.min.x >= left + 15.0 && r.max.x <= right - 15.0, "{r:?}");
}

/// TestSingleIndicatorSettingsFit
#[test]
fn one_indicators_styles_fit_compactly() {
    let mut h = with(&["ma"]);
    settings(&mut h, 0);
    h.click(&t("样式"));
    let title = t(&kind_of("ma").unwrap().plots[0].name);
    let (style, ok) = (h.rect(&tf!("%s线色", title)), h.rect(&t("确认")));
    assert!(ok.max.y <= 820.0 && ok.min.y - style.min.y <= 380.0, "{style:?} {ok:?}");
}

/// TestCustomIndicatorAlertsConditionAndPlotCross, its way in: 添加警报 in the
/// settings opens the alerts on the script's condition.
#[test]
fn the_settings_add_an_alert_on_the_indicator() {
    let src = "//@version=6\nindicator(\"Signal\", overlay = true)\nalertcondition(close > 0, \"Breakout\", \"Broke above\")\nplot(close, \"SignalLine\")\n";
    let (mut h, _f) = scripted("Signal", src);
    let id = inds(&h)[0].id;
    settings(&mut h, 0);
    h.click(&t("添加警报"));
    let m = &h.app().m;
    assert!(!m.ind.dialog && m.alerts.open, "the alerts did not open");
    assert!(m.alerts.form.target.starts_with(&format!("cond:{id}:")), "{}", m.alerts.form.target);
}
