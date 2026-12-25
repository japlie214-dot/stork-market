//! drawing_test.go, drawing_edit_test.go: drawing, moving, undoing, copying.

use egui::{Key, Modifiers, Pos2, vec2};
use crate::testing::Harness;

fn drawn(h: &Harness) -> Vec<rb_core::drawing::Drawing> {
    h.app().m.drawings().to_vec()
}

fn at(h: &Harness, fx: f32, fy: f32) -> Pos2 {
    let p = h.plot();
    p.min + vec2(p.width() * fx, p.height() * fy)
}

fn quiet() -> Harness {
    let mut h = Harness::new();
    h.app_mut().m.set.fav_bar = false;
    h.run();
    h
}

/// view_test.go's clickTool: a tool not on its group's button is in its menu.
fn pick_line(h: &mut Harness, name: &str) {
    if !h.has(name) {
        h.click("更多线条工具");
    }
    h.click(name);
}

#[test]
fn a_trend_line_by_two_clicks_then_the_cursor_returns() {
    let mut h = quiet();
    pick_line(&mut h, "趋势线");
    assert_eq!(h.app().m.draw.tool, "trend");
    let (a, b) = (at(&h, 0.3, 0.6), at(&h, 0.6, 0.3));
    h.click_at(a);
    h.click_at(b);
    let ds = drawn(&h);
    assert_eq!(ds.len(), 1);
    assert_eq!(ds[0].kind, "trend");
    assert!(ds[0].pts[0].t < ds[0].pts[1].t && ds[0].pts[0].p < ds[0].pts[1].p);
    assert_eq!(h.app().m.draw.tool, "");
}

#[test]
fn drag_draws_undo_redo_delete_and_paste() {
    let mut h = quiet();
    h.click("矩形");
    let (a, b) = (at(&h, 0.3, 0.3), at(&h, 0.5, 0.5));
    h.drag(a, b);
    assert_eq!(drawn(&h).len(), 1);
    h.key_with(Modifiers::COMMAND, Key::Z);
    assert!(drawn(&h).is_empty());
    h.key_with(Modifiers::COMMAND, Key::Y);
    assert_eq!(drawn(&h).len(), 1);
    // select it, copy, paste
    h.click_at(a.lerp(b, 0.5));
    h.key_with(Modifiers::COMMAND, Key::C);
    h.key_with(Modifiers::COMMAND, Key::V);
    let ds = drawn(&h);
    assert_eq!(ds.len(), 2);
    assert_ne!(ds[0].id, ds[1].id);
    assert!(ds[1].pts[0].t > ds[0].pts[0].t);
    h.key(Key::Delete);
    assert_eq!(drawn(&h).len(), 1);
}

#[test]
fn a_drag_moves_it_unless_locked_and_escape_puts_the_tool_down() {
    let mut h = quiet();
    pick_line(&mut h, "水平线");
    let a = at(&h, 0.5, 0.4);
    h.click_at(a);
    let before = drawn(&h)[0].pts[0].p;
    h.drag(a, a + vec2(0.0, 60.0));
    let moved = drawn(&h)[0].pts[0].p;
    assert!(moved < before);
    h.click("锁定全部画线");
    let a = a + vec2(0.0, 60.0);
    h.drag(a, a + vec2(0.0, 60.0));
    assert_eq!(drawn(&h)[0].pts[0].p, moved);
    pick_line(&mut h, "趋势线");
    h.key(Key::Escape);
    assert_eq!(h.app().m.draw.tool, "");
}

#[test]
fn a_position_takes_one_click_and_stay_drawing_keeps_the_tool() {
    let mut h = quiet();
    h.click("保持绘图模式");
    h.click("多头盈亏比");
    h.click_at(at(&h, 0.4, 0.5));
    let ds = drawn(&h);
    assert_eq!(ds[0].pts.len(), 4);
    assert!(ds[0].pts[1].p > ds[0].pts[0].p && ds[0].pts[2].p < ds[0].pts[0].p);
    assert_eq!(h.app().m.draw.tool, "long");
}

#[test]
fn the_magnet_takes_a_bars_price_and_the_measure_leaves_nothing() {
    let mut h = quiet();
    h.app_mut().m.set.magnet = true;
    h.app_mut().m.set.strong_magnet = true;
    pick_line(&mut h, "水平线");
    h.click_at(at(&h, 0.5, 0.2));
    let d = drawn(&h)[0].clone();
    let bars = h.app().m.active_cell().bars.clone();
    assert!(bars.iter().any(|b| [b.o, b.h, b.l, b.c].contains(&d.pts[0].p)));
    h.click("测量");
    h.drag(at(&h, 0.3, 0.3), at(&h, 0.6, 0.6));
    assert_eq!(drawn(&h).len(), 1);
    assert!(h.app().m.active_cell().ruler.state == rb_core::measure::RulerState::Pinned);
    h.key(Key::Escape);
    assert!(h.app().m.active_cell().ruler.state == rb_core::measure::RulerState::Off);
}

// drawing_test.go and magnet_test.go in the window.

use rb_core::drawing::{Magnet, MagnetStrength, Point};

/// `quiet` with the magnet off, as the Go drawApp.
fn draw_app() -> Harness {
    let mut h = quiet();
    h.app_mut().m.set.magnet = false;
    h.run();
    h
}

/// A click in the pane, apart enough from the last not to make a double one.
fn click_plot(h: &mut Harness, x: f32, y: f32) {
    h.kit.run_steps(30);
    let at = h.xy(x, y);
    h.click_at(at);
}

fn tool(h: &mut Harness, kind: &str) {
    h.app_mut().m.pick_tool(kind);
    h.run();
}

fn snapped(h: &mut Harness, x: f32, y: f32, strength: MagnetStrength) -> Point {
    let m = h.app_mut().m.draw_mapper().expect("a mapper");
    m.snap(x, y, &Magnet { strength, more: None })
}

fn free(h: &mut Harness, x: f32, y: f32) -> Point {
    snapped(h, x, y, MagnetStrength::Off)
}

#[test]
fn a_trend_line_takes_both_anchors_and_has_a_bar() {
    let mut h = draw_app();
    let want = [free(&mut h, 300.0, 200.0), free(&mut h, 500.0, 120.0)];
    tool(&mut h, "trend");
    click_plot(&mut h, 300.0, 200.0);
    assert!(h.app().m.active_cell().draw.creating.is_some() && drawn(&h).is_empty(), "one click finished it");
    click_plot(&mut h, 500.0, 120.0);
    let d = drawn(&h)[0].clone();
    assert_eq!(d.pts, want);
    assert_eq!(h.app().m.active_cell().draw.sel, d.id);
    assert!(h.has("删除画线"), "no bar for the selected drawing");
    click_plot(&mut h, 20.0, 20.0);
    assert_eq!(h.app().m.active_cell().draw.sel, 0, "a click left of the bar did not reach the chart");
    click_plot(&mut h, 400.0, 160.0);
    assert_eq!(h.app().m.active_cell().draw.sel, d.id);
    h.click("删除画线");
    assert!(drawn(&h).is_empty());
}

#[test]
fn shift_holds_the_angle() {
    let mut h = draw_app();
    let draw = |h: &mut Harness, kind: &str, shift: bool, pts: &[(f32, f32)]| {
        tool(h, kind);
        for (i, &(x, y)) in pts.iter().enumerate() {
            let mods = if shift && i > 0 { Modifiers::SHIFT } else { Modifiers::NONE };
            h.holding(mods, |h| click_plot(h, x, y));
        }
        let d = drawn(h).pop().expect("drawn");
        assert_eq!(d.kind, kind);
        d
    };
    let d = draw(&mut h, "trend", false, &[(300.0, 300.0), (460.0, 330.0)]);
    assert_ne!(d.pts[1].p, d.pts[0].p, "held across without Shift");
    h.app_mut().m.clear_drawings();
    let d = draw(&mut h, "trend", true, &[(300.0, 300.0), (460.0, 330.0)]);
    assert_eq!(d.pts[1], Point { t: free(&mut h, 460.0, 330.0).t, p: d.pts[0].p }, "near across");
    h.app_mut().m.clear_drawings();
    let d = draw(&mut h, "ray", true, &[(300.0, 300.0), (320.0, 140.0)]);
    assert_eq!(d.pts[1].t, d.pts[0].t, "near down");
    assert!((h.app_mut().m.draw_mapper().unwrap().y(d.pts[1].p) - 140.0).abs() < 0.01);
    h.app_mut().m.clear_drawings();
    let d = draw(&mut h, "trend", true, &[(300.0, 300.0), (420.0, 196.0)]);
    let m = h.app_mut().m.draw_mapper().unwrap();
    let ((x0, y0), (x1, y1)) = (m.xy(d.pts[0]), m.xy(d.pts[1]));
    assert!(x1 - x0 > 50.0 && ((x1 - x0) - (y0 - y1)).abs() < 0.01, "near 45 degrees up");
    assert_eq!(d.pts[1].t, free(&mut h, 420.0, 196.0).t);
    h.app_mut().m.clear_drawings();
    let c = draw(&mut h, "fib_channel", true, &[(300.0, 300.0), (440.0, 288.0), (400.0, 380.0)]);
    assert_eq!(c.pts[1].p, c.pts[0].p, "a Fibonacci channel's first line, near across");
    h.app_mut().m.clear_drawings();
    // an end dragged with Shift is held level with the other, and measures nothing
    let d = draw(&mut h, "trend", true, &[(300.0, 300.0), (420.0, 196.0)]);
    let (x1, y1) = h.app_mut().m.draw_mapper().unwrap().xy(d.pts[1]);
    h.kit.run_steps(30);
    let (from, to) = (h.xy(x1, y1), h.xy(x1 + 60.0, y1 + 98.0));
    h.holding(Modifiers::SHIFT, |h| h.drag(from, to));
    let got = drawn(&h)[0].clone();
    assert!(h.app().m.active_cell().ruler.state == rb_core::measure::RulerState::Off);
    assert_eq!((got.pts[0], got.pts[1].p, got.pts[1].t), (d.pts[0], d.pts[0].p, free(&mut h, x1 + 60.0, 0.0).t));
    // off the drawings, Shift and a press measure
    let at = h.xy(650.0, 420.0);
    h.holding(Modifiers::SHIFT, |h| h.click_at(at));
    assert!(h.app().m.active_cell().ruler.state == rb_core::measure::RulerState::Follows);
}

#[test]
fn the_command_key_flips_the_magnet() {
    let mut h = draw_app();
    let m = h.app_mut().m.draw_mapper().unwrap();
    let i = m.bars.len() - 25;
    let x = m.v.x(i as i64, m.w, m.bars.len());
    let y = (m.y(m.bars[i].h) - 4.0).max(100.0);
    let snap = snapped(&mut h, x, y, MagnetStrength::Weak);
    let loose = free(&mut h, x, y);
    assert_ne!(snap, loose, "the point must tell snapping from free placing");
    tool(&mut h, "hline");
    h.holding(Modifiers::COMMAND, |h| click_plot(h, x, y));
    assert_eq!(drawn(&h)[0].pts[0], snap);
    assert!(!h.app().m.set.magnet);
    h.click("磁吸");
    tool(&mut h, "hline");
    h.holding(Modifiers::COMMAND, |h| click_plot(h, x, y));
    assert_eq!(drawn(&h)[1].pts[0], loose);
    assert!(h.app().m.set.magnet);
    tool(&mut h, "hline");
    click_plot(&mut h, x, y);
    assert_eq!(drawn(&h)[2].pts[0], snap);
    tool(&mut h, "trend");
    click_plot(&mut h, 250.0, 140.0);
    click_plot(&mut h, 380.0, 170.0);
    let (x0, y0) = h.app_mut().m.draw_mapper().unwrap().xy(drawn(&h)[3].pts[0]);
    h.kit.run_steps(30);
    let (from, to) = (h.xy(x0, y0), h.xy(x, y));
    h.holding(Modifiers::COMMAND, |h| h.drag(from, to));
    assert_eq!(drawn(&h)[3].pts[0], loose, "dragging the handle with the key");
}

#[test]
fn a_dragged_rectangle_takes_both_corners_and_does_not_pan() {
    let mut h = draw_app();
    let want = [free(&mut h, 200.0, 150.0), free(&mut h, 420.0, 300.0)];
    h.click("矩形");
    let (a, b) = (h.xy(200.0, 150.0), h.xy(420.0, 300.0));
    h.drag(a, b);
    assert_eq!(drawn(&h)[0].pts, want);
    assert_eq!(h.app().m.active_cell().view.offset, h.app().m.home());
}

#[test]
fn a_line_is_selected_moved_and_deleted() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    let d = drawn(&h)[0].clone();
    assert_eq!(d.kind, "hline");
    click_plot(&mut h, 300.0, 320.0);
    assert_eq!(h.app().m.active_cell().draw.sel, 0);
    click_plot(&mut h, 600.0, 202.0);
    assert_eq!(h.app().m.active_cell().draw.sel, d.id);
    h.kit.run_steps(30);
    let (a, b) = (h.xy(600.0, 201.0), h.xy(620.0, 261.0));
    h.drag(a, b);
    let m = h.app_mut().m.draw_mapper().unwrap();
    let want = m.sc.at(m.y(d.pts[0].p) + 60.0, m.ax);
    assert!((drawn(&h)[0].pts[0].p - want).abs() <= want.abs() * 1e-9);
    assert_eq!(h.app().m.active_cell().view.offset, h.app().m.home(), "dragging the line panned");
    h.key(Key::Delete);
    assert!(drawn(&h).is_empty() && h.app().m.active_cell().draw.sel == 0);
}

#[test]
fn an_end_is_dragged_on_its_own() {
    let mut h = draw_app();
    tool(&mut h, "trend");
    click_plot(&mut h, 300.0, 200.0);
    click_plot(&mut h, 500.0, 120.0);
    let first = drawn(&h)[0].pts[0];
    h.kit.run_steps(30);
    let (a, b) = (h.xy(500.0, 120.0), h.xy(580.0, 200.0));
    h.drag(a, b);
    let d = drawn(&h)[0].clone();
    assert_eq!(d.pts, [first, free(&mut h, 580.0, 200.0)]);
}

#[test]
fn a_channel_takes_three_points() {
    let mut h = draw_app();
    h.click("平行通道");
    click_plot(&mut h, 200.0, 250.0);
    click_plot(&mut h, 500.0, 150.0);
    assert!(h.app().m.active_cell().draw.creating.is_some(), "two clicks finished it");
    click_plot(&mut h, 350.0, 300.0);
    let d = drawn(&h)[0].clone();
    assert_eq!(d.pts.len(), 3);
    let off = rb_core::drawing::channel_offset(&h.app_mut().m.draw_mapper().unwrap(), &d);
    assert!((off - 100.0).abs() <= 3.0, "the second line runs {off} below the first");
}

#[test]
fn every_shape_tool_draws_and_is_hit_on_its_outline() {
    let cases: [(&str, &[(f32, f32)], (f32, f32)); 6] = [
        ("rotrect", &[(250.0, 300.0), (450.0, 200.0), (500.0, 300.0)], (350.0, 250.0)),
        ("circle", &[(350.0, 250.0), (450.0, 250.0)], (350.0, 150.0)),
        ("ellipse", &[(250.0, 150.0), (450.0, 350.0)], (350.0, 150.0)),
        ("triangle", &[(250.0, 350.0), (450.0, 350.0), (350.0, 150.0)], (350.0, 350.0)),
        ("curve", &[(250.0, 350.0), (450.0, 350.0), (350.0, 150.0)], (250.0, 350.0)),
        ("double_curve", &[(200.0, 300.0), (500.0, 300.0), (300.0, 150.0), (400.0, 400.0)], (200.0, 300.0)),
    ];
    for (kind, clicks, on) in cases {
        let mut h = draw_app();
        tool(&mut h, kind);
        for &(x, y) in clicks {
            click_plot(&mut h, x, y);
        }
        let ds = drawn(&h);
        assert_eq!((ds.len(), ds[0].kind.as_str(), ds[0].pts.len()), (1, kind, clicks.len()));
        assert_eq!(h.app().m.set.shape_tool, kind);
        let m = h.app_mut().m.draw_mapper().unwrap();
        assert!(h.app().m.hit_drawing(&m, on.0, on.1 + 3.0).is_some(), "{kind}: no hit 3 off its outline");
        assert!(h.app().m.hit_drawing(&m, 100.0, 450.0).is_none(), "{kind}: a hit far off it");
    }
}

#[test]
fn text_is_edited_in_place() {
    let mut h = draw_app();
    h.click("文字");
    click_plot(&mut h, 300.0, 200.0);
    h.run();
    h.type_text("止损");
    let d = drawn(&h);
    assert!(d.len() == 1 && d[0].text.contains("止损"), "{d:?}");
    let n = d[0].text.chars().count();
    h.key(Key::Backspace);
    h.key(Key::Delete);
    let d = drawn(&h);
    assert_eq!((d.len(), d[0].text.chars().count()), (1, n - 1), "{d:?}");
}

#[test]
fn escape_drops_half_a_drawing() {
    let mut h = draw_app();
    h.click("斐波那契回撤");
    click_plot(&mut h, 300.0, 200.0);
    h.key(Key::Escape);
    let m = &h.app().m;
    assert!(m.active_cell().draw.creating.is_none() && m.draw.tool.is_empty() && m.drawings().is_empty());
}

#[test]
fn drawings_are_kept_by_market() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut h = draw_app();
    h.app_mut().m.file = file.clone();
    tool(&mut h, "vline");
    click_plot(&mut h, 300.0, 200.0);
    let s = rb_core::settings::load_settings(&file, None);
    assert_eq!(s.drawings["BTCUSDT"].len(), 1);
    assert_eq!(s.drawings["BTCUSDT"][0].kind, "vline");
    h.app_mut().m.open("ETHUSDT", "1h");
    h.run();
    assert!(h.app().m.drawings().is_empty() && h.app().m.active_cell().draw.sel == 0);
}

#[test]
fn the_bin_deletes_every_drawing() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    h.click("删除全部画线");
    assert_eq!(drawn(&h).len(), 1, "one click on the bin deleted the drawings");
    h.click("删除全部画线");
    assert!(drawn(&h).is_empty());
}

/// An MA over the candles, one hidden, and an RSI in its own pane.
fn with_indicators(h: &mut Harness, keys: &[&str]) {
    for key in keys {
        h.app_mut().m.add_indicator(key);
    }
    h.run();
}

#[test]
fn the_magnet_takes_the_shown_overlays_only() {
    let mut h = draw_app();
    with_indicators(&mut h, &["ma", "ma", "rsi"]);
    let id = h.app().m.active_id();
    let c = h.app_mut().m.cell_mut(id).unwrap();
    (c.indicators[1].params, c.indicators[1].hidden) = (vec![50.0], true);
    h.run();
    let i = h.app().m.active_cell().bars.len() - 30;
    let cell = h.app().m.active_cell();
    let want = cell.series[&cell.indicators[0].id].out[0][i];
    let values = h.app().m.overlay_values();
    assert_eq!(values(i), [want]);
    assert!(values(0).is_empty(), "before the MA has its bars");
}

#[test]
fn the_magnet_menu_chooses_its_strength_and_snaps_to_indicators() {
    let mut h = draw_app();
    with_indicators(&mut h, &["ma"]);
    let m = h.app_mut().m.draw_mapper().unwrap();
    let cell = h.app().m.active_cell();
    let ma = cell.series[&cell.indicators[0].id].out[0].clone();
    let n = m.bars.len();
    // a bar whose MA is clear of its open, high, low and close, in sight
    let i = (n - 60..n - 5)
        .find(|&j| {
            let (b, y) = (m.bars[j], m.y(ma[j]));
            y > 60.0 && y < m.h - 60.0 && [b.o, b.h, b.l, b.c].iter().all(|&p| (m.y(p) - y).abs() > 12.0)
        })
        .expect("no bar in sight with its MA clear of its prices");
    let (b, x) = (m.bars[i], m.v.x(i as i64, m.w, n));
    let nearest = |y: f32| [b.o, b.h, b.l, b.c].into_iter().min_by(|a, c| (m.y(*a) - y).abs().total_cmp(&(m.y(*c) - y).abs())).unwrap();
    let hline = |h: &mut Harness, y: f32| {
        tool(h, "hline");
        click_plot(h, x, y);
        drawn(h).pop().unwrap().pts[0].p
    };
    let far = m.y(b.h).min(m.y(b.l)).min(m.y(ma[i])) - 40.0;
    let pick = |h: &mut Harness, item: &str| {
        h.right_click("磁吸");
        h.click(item);
    };
    pick(&mut h, "强磁铁");
    assert!(h.app().m.set.magnet && h.app().m.set.strong_magnet);
    assert_eq!(hline(&mut h, far), nearest(far));
    let near = m.y(ma[i]) + 3.0;
    assert_ne!(hline(&mut h, near), ma[i], "snapped to the MA with it off");
    pick(&mut h, "吸附到指标");
    assert!(h.app().m.set.snap_indicators);
    h.key(Key::Escape);
    assert_eq!(hline(&mut h, near), ma[i]);
    h.click("磁吸");
    h.click("磁吸");
    let s = &h.app().m.set;
    assert!(s.magnet && s.strong_magnet && s.snap_indicators, "turned off and on again");
    pick(&mut h, "弱磁铁");
    assert!(!h.app().m.set.strong_magnet);
    let got = hline(&mut h, far);
    let loose = m.sc.at(far, m.ax);
    assert!((got - loose).abs() <= 1e-6 * loose, "the weak magnet took a far pointer to {got}, want {loose}");
    assert_eq!(hline(&mut h, near), ma[i]);
}

#[test]
fn the_magnet_menu_speaks_english() {
    let _lang = rb_lang::scoped("en");
    let mut h = draw_app();
    h.right_click("Magnet");
    for s in ["Weak magnet", "Strong magnet", "Snap to indicators"] {
        assert!(h.has(s), "no {s} in the menu");
    }
}

#[test]
fn the_magnets_choices_are_kept() {
    let old = rb_core::settings::parse_settings(br#"{"Magnet": true}"#);
    assert!(old.magnet && !old.strong_magnet && !old.snap_indicators);
    let mut set = rb_core::settings::default_settings();
    (set.magnet, set.strong_magnet, set.snap_indicators) = (false, true, true);
    let got = rb_core::settings::parse_settings(&serde_json::to_vec(&set).unwrap());
    assert!(!got.magnet && got.strong_magnet && got.snap_indicators);
}

// drawing_edit_test.go, drawing_style_test.go, drawing_width_test.go and
// drawing_memory_test.go.

use rb_core::drawing::hits;
use rb_core::drawing_style::{builtin_drawing, fib_levels, fib_price, labels_on, mid_on};

fn drag_plot(h: &mut Harness, x: f32, y: f32, dx: f32, dy: f32) {
    h.kit.run_steps(30);
    let (a, b) = (h.xy(x, y), h.xy(x + dx, y + dy));
    h.drag(a, b);
}

fn trend(h: &mut Harness) {
    tool(h, "trend");
    click_plot(h, 300.0, 300.0);
    click_plot(h, 500.0, 200.0);
}

#[test]
fn undo_steps_back_through_drawing_moving_and_deleting() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    let first = drawn(&h)[0].pts[0].p;
    drag_plot(&mut h, 600.0, 201.0, 0.0, 60.0);
    let moved = drawn(&h)[0].pts[0].p;
    assert_ne!(moved, first);
    h.key(Key::Delete);
    assert!(drawn(&h).is_empty());
    let z = Modifiers::COMMAND;
    let steps = [(z, Key::Z, 1, moved), (z, Key::Z, 1, first), (z, Key::Z, 0, 0.0), (z, Key::Y, 1, first), (z | Modifiers::SHIFT, Key::Z, 1, moved), (z, Key::Y, 0, 0.0)];
    for (i, (mods, key, n, price)) in steps.into_iter().enumerate() {
        h.key_with(mods, key);
        let ds = drawn(&h);
        assert!(ds.len() == n && (n == 0 || ds[0].pts[0].p == price), "step {i}: {ds:?}");
    }
    h.app_mut().m.open("ETHUSDT", "1h");
    h.run();
    let c = h.app().m.active_cell();
    assert!(c.draw.undo.is_empty() && c.draw.redo.is_empty(), "another market kept the steps");
}

#[test]
fn a_locked_drawing_is_selected_but_the_drag_pans() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 200.0);
    h.click("锁定画线");
    let d = drawn(&h)[0].clone();
    assert!(d.locked);
    let offset = h.app().m.active_cell().view.offset;
    drag_plot(&mut h, 600.0, 201.0, -80.0, 60.0);
    assert_eq!((drawn(&h)[0].pts[0], h.app().m.active_cell().draw.sel), (d.pts[0], d.id));
    assert_ne!(h.app().m.active_cell().view.offset, offset, "the chart did not pan");
    h.click("解锁画线");
    assert!(!drawn(&h)[0].locked);
    h.key_with(Modifiers::COMMAND, Key::Z);
    assert!(drawn(&h)[0].locked);
}

#[test]
fn a_press_where_the_last_click_drew_drags_that_end() {
    let mut h = draw_app();
    trend(&mut h);
    let before = drawn(&h)[0].pts.clone();
    drag_plot(&mut h, 500.0, 200.0, 0.0, 60.0);
    let after = drawn(&h)[0].pts.clone();
    assert!(!h.app().m.draw.draw_dialog && after[0] == before[0] && after[1].p != before[1].p, "{after:?}");
}

#[test]
fn an_end_of_a_line_not_selected_moves_on_its_own() {
    let mut h = draw_app();
    trend(&mut h);
    click_plot(&mut h, 650.0, 400.0);
    assert_eq!(h.app().m.active_cell().draw.sel, 0);
    let before = drawn(&h)[0].pts.clone();
    drag_plot(&mut h, 500.0, 200.0, 0.0, 60.0);
    let after = drawn(&h)[0].pts.clone();
    assert!(after[0] == before[0] && after[1].t == before[1].t && after[1].p < before[1].p, "{after:?}");
}

#[test]
fn a_rectangle_is_dragged_by_its_corners_and_edges() {
    let mut h = draw_app();
    tool(&mut h, "rect");
    click_plot(&mut h, 300.0, 150.0);
    click_plot(&mut h, 500.0, 300.0);
    let b = drawn(&h)[0].pts.clone();
    drag_plot(&mut h, 500.0, 150.0, 40.0, -30.0);
    let c = drawn(&h)[0].pts.clone();
    assert!(c[0].t == b[0].t && c[1].p == b[1].p && c[1].t > b[1].t && c[0].p > b[0].p, "the corner: {c:?} from {b:?}");
    let m = h.app_mut().m.draw_mapper().unwrap();
    let mid = (m.x(c[0].t) + m.x(c[1].t)) / 2.0;
    drag_plot(&mut h, mid, m.y(c[1].p), 0.0, 40.0);
    let d = drawn(&h)[0].pts.clone();
    assert!(d[0] == c[0] && d[1].t == c[1].t && d[1].p < c[1].p, "the bottom edge: {d:?} from {c:?}");
}

#[test]
fn inside_a_shape_the_chart_pans_unless_it_has_a_background() {
    let mut h = draw_app();
    tool(&mut h, "rect");
    click_plot(&mut h, 100.0, 60.0);
    click_plot(&mut h, 700.0, 400.0);
    h.key(Key::Escape);
    let before = drawn(&h)[0].pts.clone();
    drag_plot(&mut h, 400.0, 230.0, -120.0, 0.0);
    assert_ne!(drawn(&h)[0].pts[0], before[0], "a filled box moves from inside");
    let mut d = drawn(&h)[0].clone();
    d.back = rb_core::drawing_style::Tri::of(false);
    h.app_mut().m.set_drawings(vec![d.clone()]);
    let offset = h.app().m.active_cell().view.offset;
    drag_plot(&mut h, 400.0, 230.0, -120.0, 0.0);
    assert_eq!(drawn(&h)[0].pts[0], d.pts[0]);
    assert_ne!(h.app().m.active_cell().view.offset, offset);
}

#[test]
fn drawings_of_before_their_settings_keep_their_look() {
    let old = r#"[{"ID":1,"Kind":"fib","Pts":[{"T":0,"P":100},{"T":1,"P":200}],"Color":"","Width":1,"Text":"","Size":0,"Locked":false},
        {"ID":2,"Kind":"channel","Pts":[{"T":0,"P":1},{"T":1,"P":2},{"T":0,"P":0}],"Color":"","Width":2,"Text":"","Size":0,"Locked":false},
        {"ID":3,"Kind":"hline","Pts":[{"T":0,"P":1}],"Color":"","Width":2,"Text":"","Size":0,"Locked":false}]"#;
    let d: Vec<rb_core::drawing::Drawing> = serde_json::from_str(old).unwrap();
    let on: Vec<f64> = fib_levels(&d[0]).into_iter().filter(|l| !l.off).map(|l| l.v).collect();
    assert!(on.len() == 7 && on[0] == 0.0 && on[6] == 1.0, "{on:?}");
    assert!(mid_on(&d[1]) && labels_on(&d[2]) && !mid_on(&builtin_drawing("rect")));
    let kept = serde_json::to_string(&d[2]).unwrap();
    for field in ["Style", "ExtL", "Back", "Fill", "Levels", "HideOn", "TextColor"] {
        assert!(!kept.contains(&format!("\"{field}\"")), "{field} in {kept}");
    }
}

#[test]
fn levels_off_are_not_there_to_click_and_reverse_swaps_the_ends() {
    let mut h = draw_app();
    let m = h.app_mut().m.draw_mapper().unwrap();
    let n = m.bars.len();
    let (lo, hi) = (m.sc.lo + (m.sc.hi - m.sc.lo) * 0.3, m.sc.lo + (m.sc.hi - m.sc.lo) * 0.7);
    let mut d = builtin_drawing("fib");
    d.pts = vec![Point { t: m.bars[n - 40].t, p: lo }, Point { t: m.bars[n - 20].t, p: hi }];
    let x = m.x(m.bars[n - 30].t);
    let boxes = Default::default();
    assert!(hits(&m, &d, &boxes, x, m.y(fib_price(&d, 0.618))));
    assert!(!hits(&m, &d, &boxes, x, m.y(fib_price(&d, 1.272))), "1.272 is off by default");
    assert_eq!((fib_price(&d, 0.0), fib_price(&d, 1.0)), (hi, lo));
    d.reverse = true;
    assert_eq!((fib_price(&d, 0.0), fib_price(&d, 1.0)), (lo, hi));
}

#[test]
fn an_extended_line_is_there_to_click_past_its_points() {
    let mut h = draw_app();
    let m = h.app_mut().m.draw_mapper().unwrap();
    let n = m.bars.len();
    let p = m.sc.lo + (m.sc.hi - m.sc.lo) / 2.0;
    let mut d = builtin_drawing("trend");
    d.pts = vec![Point { t: m.bars[n - 60].t, p }, Point { t: m.bars[n - 50].t, p }];
    let boxes = Default::default();
    let past = m.x(m.bars[n - 20].t);
    assert!(!hits(&m, &d, &boxes, past, m.y(p)));
    d.ext_r = true;
    assert!(hits(&m, &d, &boxes, past, m.y(p)));
    assert!(!hits(&m, &d, &boxes, m.x(m.bars[n - 80].t), m.y(p)));
}

#[test]
fn a_drawing_hidden_on_a_bar_size_takes_no_clicks_there() {
    let mut h = draw_app();
    tool(&mut h, "hline");
    click_plot(&mut h, 300.0, 250.0);
    let mut d = drawn(&h)[0].clone();
    d.hide_on = vec!["1h".into()];
    h.app_mut().m.set_drawings(vec![d.clone()]);
    h.app_mut().m.pick_tool("");
    h.run();
    click_plot(&mut h, 500.0, 250.0);
    assert_ne!(h.app().m.active_cell().draw.sel, d.id);
    assert!(!h.app().m.drawing_visible(&d));
    h.app_mut().m.open("BTCUSDT", "4h");
    assert!(h.app().m.drawing_visible(&d));
}

#[test]
fn the_bars_width_is_one_step_to_undo_and_the_tool_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = draw_app();
    h.app_mut().m.file = dir.path().join("settings.json");
    trend(&mut h);
    let was = drawn(&h)[0].width;
    h.click("线宽");
    h.click("4px");
    assert_eq!(drawn(&h)[0].width, 4.0);
    assert!(!h.has("4px") || h.has("线宽"), "the menu stays open");
    h.key_with(Modifiers::COMMAND, Key::Z);
    assert_eq!(drawn(&h)[0].width, was);
    h.key_with(Modifiers::COMMAND, Key::Y);
    assert_eq!(drawn(&h)[0].width, 4.0);
    h.click("画线线型");
    h.click("虚线");
    assert_eq!(drawn(&h)[0].style, 1);
    trend(&mut h);
    let next = drawn(&h)[1].clone();
    assert_eq!((next.width, next.style), (4.0, 1), "the tool did not keep the look");
    assert_eq!(h.app_mut().m.new_drawing("path", 0).width, 2.0, "another tool took it");
    let mut again = rb_core::Model::test_from(rb_core::settings::load_settings(&dir.path().join("settings.json"), None));
    let next = again.new_drawing("trend", 2);
    assert_eq!((next.width, next.style), (4.0, 1), "not kept for the next run");
}

#[test]
fn a_remembered_look_leaves_the_objects_state_behind() {
    let mut m = rb_core::Model::test();
    let mut d = builtin_drawing("fib");
    (d.id, d.locked, d.hidden, d.behind, d.text, d.width) = (7, true, true, true, "annotation".into(), 4.0);
    d.pts = vec![Point { t: 100, p: 10.0 }, Point { t: 200, p: 20.0 }];
    m.save_drawing_style(&d);
    d.levels[0].v = 99.0;
    let next = m.new_drawing("fib", 2);
    assert!(!next.locked && !next.hidden && !next.behind && next.text.is_empty());
    assert_eq!((next.pts[0], next.width, next.levels[0].v), (Point::default(), 4.0, 0.0));
}

#[test]
fn the_dialogs_look_is_the_tools_only_once_confirmed() {
    let mut h = draw_app();
    trend(&mut h);
    let id = drawn(&h)[0].id;
    for (end, width) in [("取消", 2.0), ("确认", 4.0)] {
        h.app_mut().m.open_drawing(id);
        h.run();
        h.click_last("线宽 4");
        assert_eq!(drawn(&h)[0].width, 4.0, "not shown at once");
        h.click(end);
        assert_eq!(drawn(&h)[0].width, width, "after {end}");
        assert_eq!(h.app_mut().m.new_drawing("trend", 2).width, width, "the tool after {end}");
    }
}

#[test]
fn a_path_takes_a_point_a_click_and_ends_with_enter() {
    let mut h = draw_app();
    tool(&mut h, "path");
    for (x, y) in [(200.0, 300.0), (300.0, 200.0), (400.0, 320.0)] {
        click_plot(&mut h, x, y);
    }
    assert!(h.app().m.active_cell().draw.creating.is_some());
    h.key(Key::Enter);
    let d = drawn(&h);
    assert_eq!((d.len(), d[0].kind.as_str(), d[0].pts.len()), (1, "path", 3), "{d:?}");
}

#[path = "drawings_more_tests.rs"]
mod more;

#[path = "drawings_width_tests.rs"]
mod widths;
#[path = "drawings_color_tests.rs"]
mod colors;
#[path = "drawings_bar_tests.rs"]
mod bars;
