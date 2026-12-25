//! drawing_width_test.go, drawing_endpoint_ui_test.go and
//! drawing_endpoints_test.go (the arrowheads' geometry is tested beside the
//! painting, the glyph by its names).

use egui::{Key, Modifiers};
use rb_core::{
    Model,
    drawing::{Drawing, Point},
    drawing_style::*,
    settings::load_settings,
    style::HexColor,
};
use rb_lang::{t, tf};

use super::{click_plot, draw_app, drawn, tool, trend};
use crate::testing::Harness;

const Z: Modifiers = Modifiers::COMMAND;

fn width_app() -> Harness {
    let mut h = draw_app();
    trend(&mut h);
    let d = drawn(&h);
    assert!(d.len() == 1 && d[0].width == 2.0 && sel(&h) == d[0].id, "{d:?}");
    h
}

fn sel(h: &Harness) -> i64 {
    h.app().m.selected_drawing().map_or(0, |d| d.id)
}

/// The trigger reads the width in use, and no menu is open.
fn closed(h: &Harness, width: i32) {
    let painted = h.painted();
    for w in 1..=4 {
        let n = painted.iter().filter(|s| **s == format!("{w}px")).count();
        assert_eq!(n, usize::from(w == width), "{w}px while closed at {width}px: {painted:?}");
    }
}

fn choose(h: &mut Harness, width: i32) {
    h.click(&t("线宽"));
    h.click_last(&format!("{width}px"));
    h.run();
    assert_eq!(h.app().m.selected_drawing().map(|d| d.width), Some(f64::from(width)));
    closed(h, width);
}

fn steps(h: &mut Harness) -> (usize, usize) {
    let c = h.app().m.c().unwrap();
    (c.draw.undo.len(), c.draw.redo.len())
}

#[test]
fn the_width_is_picked_from_a_dropdown_one_step_each() {
    let mut h = width_app();
    closed(&h, 2);
    for width in 1..=4 {
        let before = steps(&mut h).0;
        choose(&mut h, width);
        assert_eq!(steps(&mut h).0, before + 1, "{width}px");
    }
}

#[test]
fn the_width_trigger_follows_the_settings_dialog() {
    let mut h = width_app();
    h.click("画线设置");
    h.click(&tf!("线宽 %g", 4.0));
    h.click("确认");
    assert!(!h.app().m.draw.draw_dialog && h.app().m.selected_drawing().unwrap().width == 4.0);
    closed(&h, 4);
    choose(&mut h, 1);
}

#[test]
fn the_width_undoes_and_redoes() {
    let mut h = width_app();
    let id = sel(&h);
    choose(&mut h, 4);
    let check = |h: &Harness, width: i32| {
        let d = drawn(h);
        assert!(d.len() == 1 && d[0].id == id && d[0].width == f64::from(width) && sel(h) == id, "want {width}px: {d:?}");
        closed(h, width);
    };
    h.key_with(Z, Key::Z);
    check(&h, 2);
    let before = steps(&mut h);
    choose(&mut h, 2);
    assert_eq!(steps(&mut h), before, "reselecting changed the history");
    h.key_with(Z, Key::Y);
    check(&h, 4);
    choose(&mut h, 3);
    h.key_with(Z, Key::Z);
    check(&h, 4);
    h.key_with(Z | Modifiers::SHIFT, Key::Z);
    check(&h, 3);
    h.key_with(Z, Key::Z);
    check(&h, 4);
    choose(&mut h, 1);
    check(&h, 1);
    h.key_with(Z, Key::Y);
    check(&h, 1);
    h.key_with(Z, Key::Z);
    check(&h, 4);
}

#[test]
fn the_width_follows_the_selection() {
    let mut h = width_app();
    let first = sel(&h);
    tool(&mut h, "hline");
    click_plot(&mut h, 400.0, 400.0);
    let second = sel(&h);
    assert!(second != first && drawn(&h).len() == 2);
    choose(&mut h, 4);
    click_plot(&mut h, 400.0, 250.0);
    assert_eq!(sel(&h), first);
    closed(&h, 2);
    choose(&mut h, 1);
    let d = drawn(&h);
    assert!(d[0].id == first && d[0].width == 1.0 && d[1].id == second && d[1].width == 4.0, "{d:?}");
}

#[test]
fn dismissing_the_width_menu_changes_nothing() {
    for escape in [true, false] {
        let mut h = width_app();
        let (before, history) = (drawn(&h), steps(&mut h));
        h.click(&t("线宽"));
        if escape {
            h.key(Key::Escape);
        } else {
            click_plot(&mut h, 300.0, 450.0);
        }
        closed(&h, if h.has("线宽") { 2 } else { 0 });
        assert_eq!((drawn(&h), steps(&mut h)), (before, history), "escape {escape}");
        click_plot(&mut h, 400.0, 250.0);
        closed(&h, 2);
        choose(&mut h, 3);
    }
}

// TestPathEndpointControls

fn path_app() -> (Harness, tempfile::TempDir, std::path::PathBuf) {
    let mut h = draw_app();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let m = &mut h.app_mut().m;
    m.file = file.clone();
    let map = m.draw_mapper().unwrap();
    let pts = [(200.0, 300.0), (400.0, 200.0), (620.0, 320.0)].map(|(x, y)| map.snap(x, y, &Default::default()));
    m.set_drawings(vec![Drawing { id: 1, kind: "path".into(), width: 2.0, color: HexColor::parse("#F23645").unwrap(), pts: pts.to_vec(), ..Default::default() }]);
    m.draw.next_id = 1;
    m.c_mut().unwrap().draw.sel = 1;
    h.run();
    h.run();
    (h, dir, file)
}

fn choose_end(h: &mut Harness, name: &str, arrow: bool) {
    h.click(&t(name));
    h.click(&t(if arrow { "箭头" } else { "普通|端点" }));
    h.run();
}

fn ends(d: &Drawing) -> (bool, bool) {
    (d.start_head.on(false), d.end_head.on(true))
}

fn now(h: &Harness) -> (bool, bool) {
    ends(&drawn(h)[0])
}

#[test]
fn a_paths_ends_are_picked_in_its_bar_and_dialog() {
    let (mut h, _dir, file) = path_app();
    for (start, end) in [(true, true), (true, false), (false, false), (false, true)] {
        choose_end(&mut h, "起点", start);
        choose_end(&mut h, "终点", end);
        assert_eq!(now(&h), (start, end));
        let symbol = h.app().m.active_cell().symbol.clone();
        assert_eq!(ends(&load_settings(&file, None).drawings[&symbol][0]), (start, end), "saved");
    }
    choose_end(&mut h, "起点", true);
    h.click("撤销画线");
    assert!(!now(&h).0, "undo did not restore the plain start");
    h.click("重做画线");
    choose_end(&mut h, "终点", false);
    assert_eq!(now(&h), (true, false), "an edit after redo");

    h.click("画线设置");
    choose_end_in_dialog(&mut h, "起点", false);
    choose_end_in_dialog(&mut h, "终点", true);
    h.click("取消");
    assert_eq!(now(&h), (true, false), "取消 kept the preview");
    let fresh = |h: &mut Harness, n| ends(&h.app_mut().m.new_drawing("path", n));
    assert_eq!(fresh(&mut h, 3), (true, false), "the bar's choices were not remembered");

    h.click("画线设置");
    choose_end_in_dialog(&mut h, "起点", true);
    choose_end_in_dialog(&mut h, "终点", false);
    h.click("确认");
    assert_eq!(now(&h), (true, false));
    assert_eq!(fresh(&mut h, 3), (true, false), "the saved default");
    choose_end(&mut h, "起点", false);
    choose_end(&mut h, "终点", true);
    assert_eq!(now(&h), (false, true));
    assert_eq!(fresh(&mut h, 3), (false, true));
    h.click("画线设置");
    h.click("恢复默认");
    assert_eq!(now(&h), (false, true), "恢复默认");
    h.click("确认");
}

/// The dialog's well, over the bar's of the same name.
fn choose_end_in_dialog(h: &mut Harness, name: &str, arrow: bool) {
    h.click_last(&t(name));
    h.click(&t(if arrow { "箭头" } else { "普通|端点" }));
    h.run();
}

#[test]
fn the_ends_are_kept_in_the_file_only_when_set() {
    let legacy: Drawing = serde_json::from_str(r#"{"ID":1,"Kind":"path","Width":2,"Pts":[{"T":60,"P":80},{"T":260,"P":80}]}"#).unwrap();
    assert!(legacy.start_head == TRI_DEFAULT && legacy.end_head == TRI_DEFAULT && ends(&legacy) == (false, true));
    for start in [TRI_DEFAULT, TRI_OFF, TRI_ON] {
        for end in [TRI_DEFAULT, TRI_OFF, TRI_ON] {
            let d = Drawing { start_head: start, end_head: end, ..legacy.clone() };
            let v = serde_json::to_value(&d).unwrap();
            for (name, value) in [("StartHead", start), ("EndHead", end)] {
                assert_eq!(v.get(name).is_some(), value != TRI_DEFAULT, "{name} {v}");
            }
            assert_eq!(serde_json::from_value::<Drawing>(v).unwrap(), d);
        }
    }
}

// TestPathEndpointSaveCloneDefaults
#[test]
fn the_ends_are_saved_copied_undone_and_kept_as_default() {
    for start in [false, true] {
        for end in [false, true] {
            let (mut h, _dir, file) = path_app();
            let d = Drawing { start_head: Tri::of(start), end_head: Tri::of(end), ..drawn(&h)[0].clone() };
            let m = &mut h.app_mut().m;
            m.set_drawings(vec![d.clone()]);
            m.set.draw_defaults.insert("path".into(), style_of(d.clone()));
            m.save();
            let symbol = m.active_cell().symbol.clone();
            let kept = load_settings(&file, None);
            assert_eq!(kept.drawings[&symbol], vec![d.clone()]);
            assert_eq!(kept.draw_defaults["path"], style_of(d.clone()));
            let back = Model::test_from(kept);
            assert_eq!(back.set.draw_defaults["path"].start_head, d.start_head);
            let fresh = m.new_drawing("path", 2);
            assert!(fresh.start_head == d.start_head && fresh.end_head == d.end_head && fresh.pts == vec![Point::default(); 2]);
            let other = m.new_drawing("trend", 2);
            assert!(other.start_head == TRI_DEFAULT && other.end_head == TRI_DEFAULT);
            h.run();
            h.key_with(Z, Key::C);
            h.key_with(Z, Key::V);
            let ds = drawn(&h);
            assert!(ds.len() == 2 && ds[1].start_head == d.start_head && ds[1].end_head == d.end_head && ds[1].pts != d.pts, "{ds:?}");
            h.key_with(Z, Key::Z);
            assert_eq!(drawn(&h), vec![d.clone()]);
            h.key_with(Z, Key::Y);
            assert_eq!((drawn(&h).len(), ends(&drawn(&h)[1])), (2, (start, end)));
            let m = &mut h.app_mut().m;
            m.set.draw_defaults.remove("path");
            let fresh = m.new_drawing("path", 2);
            assert_eq!((fresh.start_head, fresh.end_head), (TRI_DEFAULT, TRI_DEFAULT));
        }
    }
}

// The pen held down draws a stroke where it goes; a tap leaves none.
#[test]
fn the_brush_draws_freehand_and_a_tap_leaves_nothing() {
    let mut h = draw_app();
    tool(&mut h, "brush");
    click_plot(&mut h, 300.0, 300.0);
    assert!(drawn(&h).is_empty(), "a tap drew {:?}", drawn(&h));
    assert_eq!(h.app().m.draw.tool, "brush", "a tap put the tool down");
    h.kit.run_steps(30);
    let (from, to) = (h.xy(300.0, 300.0), h.xy(500.0, 220.0));
    h.drag(from, to);
    let d = drawn(&h);
    assert!(d.len() == 1 && d[0].kind == "brush" && d[0].pts.len() >= 3, "{d:?}");
}
