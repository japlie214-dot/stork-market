//! drawing_style_test.go, drawing_edit_test.go, drawing_memory_test.go.

use egui::{Key, Modifiers};
use rb_core::{
    Model,
    drawing::{Drawing, Point, hits},
    drawing_dialog::TIME_LAYOUT,
    drawing_style::*,
    position::position_size,
    style::HexColor,
};

use super::{click_plot, draw_app, drawn, tool, trend};
use crate::testing::Harness;

const Z: Modifiers = Modifiers::COMMAND;

fn drag_by(h: &mut Harness, x: f32, y: f32, dx: f32, dy: f32) {
    h.kit.run_steps(30);
    let at = h.xy(x, y);
    h.drag(at, at + egui::vec2(dx, dy));
}

fn open(h: &mut Harness, id: i64) {
    h.app_mut().m.open_drawing(id);
    h.run();
}

/// Types over what the field named `name` holds.
fn set_field(h: &mut Harness, name: &str, text: &str) {
    h.click_last(name); // a row's words may be the same as its field's name
    h.key_with(Modifiers::COMMAND, Key::A);
    for ch in text.chars() {
        h.type_text(&ch.to_string());
    }
}

#[test]
fn old_drawings_keep_their_look_and_stay_small_in_the_file() {
    let old = r#"[{"ID":1,"Kind":"fib","Pts":[{"T":0,"P":100},{"T":1,"P":200}],"Color":"","Width":1,"Text":"","Size":0,"Locked":false},
        {"ID":2,"Kind":"channel","Pts":[{"T":0,"P":1},{"T":1,"P":2},{"T":0,"P":0}],"Color":"","Width":2,"Text":"","Size":0,"Locked":false},
        {"ID":3,"Kind":"hline","Pts":[{"T":0,"P":1}],"Color":"","Width":2,"Text":"","Size":0,"Locked":false}]"#;
    let d: Vec<Drawing> = serde_json::from_str(old).unwrap();
    let on: Vec<f64> = fib_levels(&d[0]).iter().filter(|l| !l.off).map(|l| l.v).collect();
    assert!(on.len() == 7 && on[0] == 0.0 && on[6] == 1.0, "{on:?}");
    assert!(mid_on(&d[1]) && labels_on(&d[2]) && !mid_on(&Drawing { kind: "rect".into(), ..Default::default() }));
    let b = serde_json::to_string(&d[2]).unwrap();
    for f in ["Style", "ExtL", "Back", "Fill", "Levels", "HideOn", "TextColor"] {
        assert!(!b.contains(&format!("\"{f}\"")), "{f} written: {b}");
    }
}

#[test]
fn a_retracement_takes_its_levels_as_set() {
    let mut h = draw_app();
    let m = h.app_mut().m.draw_mapper().unwrap();
    let n = m.bars.len();
    let (lo, hi) = (m.sc.lo + (m.sc.hi - m.sc.lo) * 0.3, m.sc.lo + (m.sc.hi - m.sc.lo) * 0.7);
    let mut d = Drawing { id: 1, kind: "fib".into(), width: 1.0, pts: vec![Point { t: m.bars[n - 40].t, p: lo }, Point { t: m.bars[n - 20].t, p: hi }], levels: default_fib_levels(), ..Default::default() };
    let x = m.x(m.bars[n - 30].t);
    let boxes = Default::default();
    assert!(hits(&m, &d, &boxes, x, m.y(fib_price(&d, 0.618))), "0.618 is not there to click");
    assert!(!hits(&m, &d, &boxes, x, m.y(fib_price(&d, 1.272))), "1.272, off by default, is there to click");
    assert_eq!((fib_price(&d, 0.0), fib_price(&d, 1.0)), (hi, lo));
    d.reverse = true;
    assert_eq!((fib_price(&d, 0.0), fib_price(&d, 1.0)), (lo, hi));
}

#[test]
fn double_click_opens_settings_that_show_at_once_and_cancel_or_confirm() {
    let mut h = draw_app();
    tool(&mut h, "trend");
    click_plot(&mut h, 300.0, 300.0);
    click_plot(&mut h, 600.0, 200.0);
    let before = drawn(&h)[0].clone();
    let open = |h: &mut Harness| {
        h.kit.run_steps(30);
        let at = h.xy(450.0, 250.0);
        h.double_click_at(at);
        h.run();
        assert!(h.app().m.draw.draw_dialog, "a double click did not open the settings");
    };
    open(&mut h);
    h.click("向右延伸");
    assert!(drawn(&h)[0].ext_r, "not at once");
    h.click("取消");
    assert!(!h.app().m.draw.draw_dialog && !drawn(&h)[0].ext_r, "取消 kept it");
    open(&mut h);
    h.click("向右延伸");
    h.click("显示统计（涨跌、K线数、时长、角度）");
    h.click("确认");
    let d = drawn(&h)[0].clone();
    assert!(d.ext_r && stats_on(&d), "{d:?}");
    click_plot(&mut h, 300.0, 450.0);
    h.key_with(Z, Key::Z);
    let d = drawn(&h)[0].clone();
    assert!(!d.ext_r && !stats_on(&d) && d.pts == before.pts, "one Ctrl+Z after 确认: {d:?}");
}

#[test]
fn a_confirmed_style_is_the_tools_and_reset_brings_back_its_own() {
    let mut h = draw_app();
    tool(&mut h, "rect");
    click_plot(&mut h, 300.0, 300.0);
    click_plot(&mut h, 400.0, 200.0);
    let id = drawn(&h)[0].id;
    open(&mut h, id);
    h.click("中线");
    h.click("向左延伸");
    h.click("确认");
    tool(&mut h, "rect");
    click_plot(&mut h, 500.0, 300.0);
    click_plot(&mut h, 600.0, 250.0);
    let ds = drawn(&h);
    assert!(ds.len() == 2 && mid_on(&ds[1]) && ds[1].ext_l && ds[1].id != ds[0].id, "{ds:?}");
    assert_ne!(ds[0].pts, ds[1].pts, "the default kept the points");
    open(&mut h, ds[1].id);
    h.click("恢复默认");
    h.click("确认");
    let d = drawn(&h)[1].clone();
    assert!(!mid_on(&d) && !d.ext_l && d.pts == ds[1].pts, "恢复默认 left {d:?}");
    let next = h.app_mut().m.new_drawing("rect", 2);
    assert!(!mid_on(&next) && !next.ext_l, "{next:?}");
}

#[test]
fn the_visibility_tab_hides_a_drawing_on_a_bar_size() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 250.0);
    let id = drawn(&h)[0].id;
    open(&mut h, id);
    h.click("可见性");
    h.click("1小时 显示");
    h.click("确认");
    let d = drawn(&h)[0].clone();
    assert!(hidden_on(&d, "1h") && !hidden_on(&d, "4h"), "{:?}", d.hide_on);
    h.app_mut().m.c_mut().unwrap().draw.sel = 0;
    click_plot(&mut h, 500.0, 250.0);
    assert_ne!(h.app().m.active_cell().draw.sel, id);
    h.app_mut().m.open("BTCUSDT", "4h");
    assert!(h.app().m.drawing_visible(&d));
}

#[test]
fn coordinates_are_typed_and_a_time_takes_the_nearest_bar() {
    let mut h = draw_app();
    tool(&mut h, "trend");
    click_plot(&mut h, 300.0, 300.0);
    click_plot(&mut h, 600.0, 200.0);
    let id = drawn(&h)[0].id;
    open(&mut h, id);
    h.click("坐标");
    set_field(&mut h, "点 1 价格", "77777");
    let bars = h.app_mut().m.draw_mapper().unwrap().bars;
    let bar = bars[bars.len() - 100].t;
    let text = h.app().m.set.chart.loc().at(bar + 20 * 60_000).format(TIME_LAYOUT).to_string();
    set_field(&mut h, "点 2 时间", &text);
    h.click("确认");
    let d = drawn(&h)[0].clone();
    assert_eq!((d.pts[0].p, d.pts[1].t), (77777.0, bar), "{:?}", d.pts);
}

#[test]
fn a_risk_in_money_sizes_as_the_same_part_of_the_account() {
    let p = |t, p| Point { t, p };
    let mut d = Drawing { kind: "long".into(), pts: vec![p(0, 100.0), p(0, 110.0), p(0, 95.0), p(0, 100.0)], account: 2000.0, risk: 1.0, ..Default::default() };
    let q1 = position_size(&d);
    (d.risk_amt, d.risk) = (true, 20.0);
    assert_eq!((q1, position_size(&d)), (Some(4.0), Some(4.0)));
}

#[test]
fn the_dialog_sets_a_positions_account_and_risk() {
    let mut h = draw_app();
    tool(&mut h, "long");
    click_plot(&mut h, 300.0, 300.0);
    let id = drawn(&h)[0].id;
    open(&mut h, id);
    set_field(&mut h, "账户金额", "5000");
    set_field(&mut h, "风险", "2");
    h.click("确认");
    let d = drawn(&h)[0].clone();
    assert_eq!((d.account, d.risk, d.risk_amt), (5000.0, 2.0, false));
}

#[test]
fn opening_the_settings_and_confirming_changes_nothing() {
    let mut h = draw_app();
    let bars = h.app_mut().m.draw_mapper().unwrap().bars;
    let (p0, p1) = (Point { t: bars[500].t + 7, p: 77777.123456 }, Point { t: bars[550].t, p: 78888.987654 });
    let one = |id, kind: &str, width, pts| Drawing { id, kind: kind.into(), width, pts, ..Default::default() };
    h.app_mut().m.set_drawings(vec![
        one(1, "trend", 2.0, vec![p0, p1]),
        one(2, "fib", 1.0, vec![p0, p1]),
        one(3, "long", 1.0, vec![p0, Point { t: p0.t, p: p1.p }, Point { t: p0.t, p: 77000.0 }, Point { t: p1.t, p: p0.p }]),
    ]);
    let before = drawn(&h);
    for id in 1..=3 {
        open(&mut h, id);
        for tab in 0..4 {
            h.app_mut().m.draw.draw_tab = tab;
            h.run();
        }
        h.click("确认");
        assert_eq!(drawn(&h), before, "opened drawing {id} and kept it");
        assert!(h.app().m.active_cell().draw.undo.is_empty());
    }
}

#[test]
fn undo_and_redo_step_through_drawing_moving_and_deleting() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    let made = drawn(&h)[0].pts[0].p;
    drag_by(&mut h, 600.0, 201.0, 0.0, 60.0);
    let moved = drawn(&h)[0].pts[0].p;
    assert_ne!(moved, made);
    h.key(Key::Delete);
    assert!(drawn(&h).is_empty());
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    for (mods, key, want) in [(Z, Key::Z, Some(moved)), (Z, Key::Z, Some(made)), (Z, Key::Z, None), (Z, Key::Y, Some(made)), (shift, Key::Z, Some(moved)), (Z, Key::Y, None)] {
        h.key_with(mods, key);
        assert_eq!(drawn(&h).first().map(|d| d.pts[0].p), want, "{key:?}");
    }
    h.click("切换品种");
    h.type_text("b");
    h.key_with(Z, Key::Z);
    assert_eq!(h.app().m.active_cell().draw.undo.len(), 3, "Ctrl+Z in the search box undid a drawing");
    h.app_mut().m.open("ETHUSDT", "1h");
    let c = &h.app().m.active_cell().draw;
    assert!(c.undo.is_empty() && c.redo.is_empty(), "ETH can undo BTC's drawings");
}

#[test]
fn copy_and_paste_each_land_apart() {
    let mut h = draw_app();
    tool(&mut h, "trend");
    click_plot(&mut h, 300.0, 200.0);
    click_plot(&mut h, 500.0, 120.0);
    let orig = drawn(&h)[0].clone();
    let want = h.app_mut().m.draw_mapper().unwrap().moved(&orig.pts, 3, 16.0);
    h.click("复制画线");
    let ds = drawn(&h);
    assert!(ds.len() == 2 && h.app().m.active_cell().draw.sel == ds[1].id && ds[1].id != orig.id);
    assert_eq!(ds[1].pts, want);
    h.key_with(Z, Key::C);
    h.key_with(Z, Key::V);
    h.key_with(Z, Key::V);
    let ds = drawn(&h);
    assert!(ds.len() == 4 && ds[3].pts[0] != ds[2].pts[0] && ds[2].pts[0] != ds[1].pts[0], "{ds:?}");
    assert_eq!(ds[0].pts, orig.pts);
    h.key_with(Z, Key::Z);
    assert_eq!(drawn(&h).len(), 3);
}

#[test]
fn a_locked_drawing_is_selected_but_stays_put() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    h.click("锁定画线");
    let d = drawn(&h)[0].clone();
    assert!(d.locked);
    let offset = h.app().m.active_cell().view.offset;
    drag_by(&mut h, 600.0, 201.0, -80.0, 60.0);
    assert_eq!(drawn(&h)[0].pts[0], d.pts[0]);
    assert_eq!(h.app().m.active_cell().draw.sel, d.id);
    assert_ne!(h.app().m.active_cell().view.offset, offset, "the drag did not pan");
    let m = h.app_mut().m.draw_mapper().unwrap();
    assert!(h.app().m.hit_drawing(&m, 300.0, m.y(d.pts[0].p)).is_none_or(|(_, grip)| grip < 0));
    h.click("解锁画线");
    assert!(!drawn(&h)[0].locked);
    h.key_with(Z, Key::Z);
    assert!(drawn(&h)[0].locked);
}

#[test]
fn a_texts_size_is_picked_in_its_bar() {
    let mut h = draw_app();
    tool(&mut h, "text");
    click_plot(&mut h, 300.0, 200.0);
    let id = drawn(&h)[0].id;
    h.run();
    let height = |h: &Harness| h.app().m.active_cell().draw.text_box[&id].h;
    let was = height(&h);
    h.click("文字大小");
    h.click("24");
    assert_eq!(drawn(&h)[0].size, 24.0);
    assert!(height(&h) >= was + 5.0, "{} from {was}", height(&h));
}

#[test]
fn a_horizontal_line_takes_a_price_typed_into_its_bar() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    let made = drawn(&h)[0].pts[0].p;
    set_field(&mut h, "价格", "80000.5");
    assert_eq!(drawn(&h)[0].pts[0].p, 80000.5);
    click_plot(&mut h, 300.0, 420.0);
    h.key_with(Z, Key::Z);
    assert_eq!(drawn(&h)[0].pts[0].p, made, "one Ctrl+Z after typing a price");
}

fn kept(h: &mut Harness) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    h.app_mut().m.file = file.clone();
    (dir, file)
}

fn reloaded(file: &std::path::Path) -> Model {
    Model::test_from(rb_core::settings::load_settings(file, None))
}

#[test]
fn a_confirmed_dialog_style_is_remembered_and_a_cancelled_one_is_not() {
    let mut h = draw_app();
    let (_dir, file) = kept(&mut h);
    trend(&mut h);
    h.click("画线设置");
    h.click("向左延伸");
    h.click("确认");
    assert!(h.app_mut().m.new_drawing("trend", 2).ext_l);
    h.click("画线设置");
    h.click("向左延伸");
    h.click_last("线条颜色");
    h.click("#000000");
    h.click("取消");
    for m in [&mut h.app_mut().m, &mut reloaded(&file)] {
        let next = m.new_drawing("trend", 2);
        assert!(next.ext_l && !next.color.is_set(), "{next:?}");
    }
}

#[test]
fn a_typed_coordinate_does_not_replace_the_remembered_style() {
    let mut h = draw_app();
    trend(&mut h);
    let id = drawn(&h)[0].id;
    h.app_mut().m.set.draw_defaults.insert("trend".into(), Drawing { kind: "trend".into(), width: 4.0, ..Default::default() });
    open(&mut h, id);
    let mut ds = drawn(&h);
    ds[0].pts[0].p += 100.0;
    h.app_mut().m.set_drawings(ds);
    h.app_mut().m.close_drawing(true);
    assert_eq!(h.app_mut().m.new_drawing("trend", 2).width, 4.0);
}

#[test]
fn the_bars_color_and_style_are_the_next_lines() {
    let mut h = draw_app();
    let (_dir, file) = kept(&mut h);
    trend(&mut h);
    h.click("线宽");
    h.click("4px");
    h.click("画线颜色");
    h.click("#F23645");
    h.click("画线线型");
    h.click("虚线");
    let want = style_of(drawn(&h)[0].clone());
    trend(&mut h);
    assert_eq!(style_of(drawn(&h)[1].clone()), want);
    assert_eq!(want.color, HexColor::parse("#F23645").unwrap());
    let next = h.app_mut().m.new_drawing("path", 0);
    assert!(next.width == 2.0 && !next.color.is_set() && next.style == LINE_SOLID, "{next:?}");
    assert_eq!(style_of(reloaded(&file).new_drawing("trend", 2)), Drawing { kind: "trend".into(), ..want });
}
