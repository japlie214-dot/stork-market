//! drawing_toolbar_test.go, favbar_test.go.

use egui::{Key, Modifiers, Rect, vec2};
use rb_core::{
    Model,
    drawing::{Drawing, Magnet, MagnetStrength},
    drawing_style::*,
    settings::{load_settings, parse_settings},
};

use super::{click_plot, draw_app, drawn, quiet};
use crate::testing::Harness;

const GRIP: &str = "按住拖动工具栏";
const BAR_GRIP: &str = "拖动常用工具栏";

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 2.0
}

/// A drawing of `kind`, selected, with its bar; kept in a file of its own.
fn toolbar_app(kind: &str) -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut h = draw_app();
    h.app_mut().m.file = dir.path().join("settings.json");
    let m = h.app_mut().m.draw_mapper().unwrap();
    let off = Magnet { strength: MagnetStrength::Off, more: None };
    let mut pts: Vec<_> = [(300.0, 300.0), (600.0, 200.0), (450.0, 400.0), (650.0, 250.0)].iter().map(|&(x, y)| m.snap(x, y, &off)).collect();
    pts.truncate(match kind {
        "trend" => 2,
        "hline" | "text" => 1,
        _ => 4,
    });
    h.app_mut().m.set_drawings(vec![Drawing { id: 1, kind: kind.into(), width: 2.0, pts, ..Default::default() }]);
    h.app_mut().m.draw.next_id = 1;
    h.app_mut().m.c_mut().unwrap().draw.sel = 1;
    h.run();
    h.run();
    (h, dir)
}

fn drag_named(h: &mut Harness, name: &str, dx: f32, dy: f32) -> Rect {
    h.kit.run_steps(30);
    let from = h.rect(name).center();
    h.drag(from, from + vec2(dx, dy));
    h.run();
    h.rect(name)
}

fn sel(h: &Harness) -> Drawing {
    h.app().m.selected_drawing().expect("selected").clone()
}

#[test]
fn the_bar_is_dragged_by_its_grip_and_edits_nothing() {
    let (mut h, _dir) = toolbar_app("trend");
    let before = h.rect("画线线型");
    let want = drawn(&h);
    let offset = h.app().m.active_cell().view.offset;
    drag_named(&mut h, GRIP, -100.0, 140.0);
    let after = h.rect("画线线型");
    assert!(near(after.min.x - before.min.x, -100.0) && near(after.min.y - before.min.y, 140.0), "{before:?} {after:?}");
    assert!(drawn(&h) == want && h.app().m.active_cell().view.offset == offset && h.app().m.active_cell().draw.undo.is_empty());
}

#[test]
fn the_bars_place_is_read_from_the_settings() {
    let old = parse_settings(b"{}");
    assert_eq!((old.draw_bar_x, old.draw_bar_y), (0.5, 0.0));
    for (data, x, y) in [(r#""DrawBarX":-1,"DrawBarY":2"#, 0.0, 1.0), (r#""DrawBarX":2,"DrawBarY":-1"#, 1.0, 0.0), (r#""DrawBarX":0,"DrawBarY":0"#, 0.0, 0.0)] {
        let s = parse_settings(format!("{{{data}}}").as_bytes());
        assert_eq!((s.draw_bar_x, s.draw_bar_y), (x, y), "{data}");
    }
}

#[test]
fn the_bars_of_two_charts_share_a_place() {
    let (mut h, dir) = toolbar_app("trend");
    h.app_mut().m.set_layout("2v");
    h.run();
    let other = h.app().m.cell_ids()[1];
    let bars = h.app().m.active_cell().bars.clone();
    let c = h.app_mut().m.cell_mut(other).unwrap();
    (c.bars, c.loading, c.draw.sel) = (bars, false, 1);
    c.symbol = "BTCUSDT".into();
    h.run();
    h.run();
    let grips = |h: &Harness| {
        use egui_kittest::kittest::Queryable;
        let g: Vec<Rect> = h.kit.query_all_by_label(GRIP).map(|n| n.rect()).collect();
        assert_eq!(g.len(), 2, "two grips");
        g
    };
    let before = grips(&h);
    h.drag(before[0].center(), before[0].center() + vec2(-50.0, 60.0));
    h.run();
    let first = h.app().m.set.draw_bar_y;
    let after = grips(&h);
    assert!(near(after[1].min.x - before[1].min.x, -50.0) && near(after[1].min.y - before[1].min.y, 60.0), "{before:?} {after:?}");
    h.kit.run_steps(30);
    let at = after[1].center();
    h.drag(at, at + vec2(0.0, 8.0));
    h.run();
    let y = h.app().m.set.draw_bar_y;
    assert!(y > first && load_settings(&dir.path().join("settings.json"), None).draw_bar_y == y);
    for (l, a) in grips(&h).iter().zip(&after) {
        assert!(near(l.min.y - a.min.y, 8.0), "{after:?}");
    }
}

#[test]
fn the_bars_place_is_remembered() {
    let (mut h, dir) = toolbar_app("trend");
    let moved = drag_named(&mut h, GRIP, -90.0, 160.0);
    let check = |h: &Harness| {
        let got = h.rect(GRIP);
        assert!(near(got.min.x, moved.min.x) && near(got.min.y, moved.min.y), "{got:?} {moved:?}");
    };
    h.key(Key::Escape);
    assert!(!h.has(GRIP));
    let m = h.app_mut().m.draw_mapper().unwrap();
    let (x, y) = m.xy(drawn(&h)[0].pts[0]);
    click_plot(&mut h, x, y);
    assert_eq!(h.app().m.active_cell().draw.sel, 1);
    h.run();
    check(&h);
    h.click("锁定画线");
    check(&h);
    h.click("解锁画线");
    check(&h);
    let loaded = load_settings(&dir.path().join("settings.json"), None);
    let set = &h.app().m.set;
    assert!((loaded.draw_bar_x, loaded.draw_bar_y) == (set.draw_bar_x, set.draw_bar_y) && loaded.draw_bar_y > 0.0);
    let mut again = Harness::with(Model::test_from(loaded));
    again.app_mut().m.c_mut().unwrap().draw.sel = 1;
    again.run();
    again.run();
    check(&again);
}

#[test]
fn the_bars_controls_work_after_a_drag() {
    let (mut h, _dir) = toolbar_app("path");
    let grip = drag_named(&mut h, GRIP, -70.0, 180.0);
    h.click("画线线型");
    h.click("虚线");
    assert_eq!(sel(&h).style, LINE_DASHED);
    h.click("画线设置");
    assert!(h.app().m.draw.draw_dialog);
    h.click("取消");
    let got = h.rect(GRIP);
    assert!(near(got.min.x, grip.min.x) && near(got.min.y, grip.min.y), "{grip:?} {got:?}");
    h.click("复制画线");
    assert!(drawn(&h).len() == 2 && h.app().m.active_cell().draw.sel != 1);
    h.run();
    h.click("删除画线");
    assert!(drawn(&h).len() == 1 && drawn(&h)[0].id == 1);
}

#[test]
fn the_bar_stays_within_reach_after_a_resize() {
    for kind in ["path", "hline", "long", "text"] {
        let (mut h, _dir) = toolbar_app(kind);
        drag_named(&mut h, GRIP, 3000.0, 3000.0);
        for (i, size) in [vec2(860.0, 560.0), vec2(700.0, 460.0), vec2(1320.0, 820.0)].into_iter().enumerate() {
            h.kit.set_size(size);
            h.run();
            h.run();
            let plot = h.plot();
            let mut names = vec![GRIP, "画线设置", "复制画线", "锁定画线", "删除画线"];
            if kind != "long" {
                names.push("画线颜色");
            }
            if matches!(kind, "path" | "hline") {
                names.push("画线线型");
            }
            for name in names {
                let r = h.rect(name);
                assert!(plot.expand(1.0).contains_rect(r), "{kind}: {name} at {size:?}: {r:?} outside {plot:?}");
            }
            if matches!(kind, "path" | "hline") {
                let (label, value) = [("虚线", LINE_DASHED), ("点线", LINE_DOTTED), ("实线", LINE_SOLID)][i];
                h.click("画线线型");
                h.click(label);
                assert_eq!(sel(&h).style, value, "{kind} at {size:?}");
            }
            h.click("画线设置");
            assert!(h.app().m.draw.draw_dialog, "{kind} at {size:?}");
            h.click("取消");
        }
    }
}

fn favs(h: &Harness) -> Vec<&str> {
    h.app().m.set.fav_tools.iter().map(String::as_str).collect()
}

#[test]
fn a_tools_star_puts_it_on_the_bar_in_the_columns_order() {
    let mut h = Harness::new();
    h.app_mut().m.set.fav_tools = vec!["trend".into(), "fib".into()];
    h.run();
    assert!(!h.has("加入常用工具栏 平行通道"), "a star before the pointer is on the tool");
    h.hover("平行通道");
    h.click("加入常用工具栏 平行通道");
    assert_eq!(favs(&h), ["trend", "channel", "fib"]);
    assert!(h.has("常用 平行通道"));
    h.hover("平行通道");
    h.click("从常用工具栏移除 平行通道");
    assert_eq!(favs(&h), ["trend", "fib"]);
}

#[test]
fn a_tool_on_the_bar_draws() {
    let mut h = Harness::new();
    h.app_mut().m.set.magnet = false;
    h.run();
    h.click("常用 水平线");
    assert_eq!(h.app().m.draw.tool, "hline");
    click_plot(&mut h, 300.0, 300.0);
    assert!(drawn(&h).len() == 1 && drawn(&h)[0].kind == "hline");
    assert!(h.has("常用工具栏"));
}

#[test]
fn the_favorites_bar_is_dragged_no_further_than_the_charts_edges() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut h = Harness::new();
    h.app_mut().m.file = file.clone();
    let before = h.app().m.set.fav_x;
    let g = h.rect(BAR_GRIP);
    let g2 = drag_named(&mut h, BAR_GRIP, -300.0, 250.0);
    assert!(near(g2.min.x - g.min.x, -300.0) && near(g2.min.y - g.min.y, 250.0), "{g:?} {g2:?}");
    let (x, y) = (h.app().m.set.fav_x, h.app().m.set.fav_y);
    assert!(x < before && y > 0.01);
    let kept = load_settings(&file, None);
    assert_eq!((kept.fav_x, kept.fav_y), (x, y));
    drag_named(&mut h, BAR_GRIP, 3000.0, 3000.0);
    assert_eq!((h.app().m.set.fav_x, h.app().m.set.fav_y), (1.0, 1.0));
    let (bar, plot) = (h.rect("常用工具栏"), h.plot());
    assert!(bar.max.x <= plot.max.x + 1.0 && bar.max.y <= plot.max.y + 1.0, "{bar:?} {plot:?}");
    h.click("常用工具栏");
    assert!(!h.app().m.set.fav_bar);
    h.run();
    assert!(!h.has(BAR_GRIP));
}

#[test]
fn the_settings_keep_the_favorites() {
    let s = parse_settings(br#"{"Symbol":"ETHUSDT"}"#);
    assert!(s.fav_bar && s.fav_tools.len() == 6 && s.fav_x == 1.0);
    let s = parse_settings(br#"{"FavTools":[],"FavBar":false}"#);
    assert!(!s.fav_bar && s.fav_tools.is_empty());
    let s = parse_settings(br#"{"FavTools":["trend","nope","trend","fib"],"FavX":7,"FavY":-1}"#);
    assert_eq!((s.fav_tools.join(","), s.fav_x, s.fav_y), ("trend,fib".to_string(), 1.0, 0.0));
}

#[test]
fn a_narrowed_chart_puts_the_bar_below_the_legend() {
    let mut h = Harness::new();
    h.app_mut().m.set.draw_tools = false;
    for key in ["ma", "ema"] {
        h.app_mut().m.add_indicator(key);
    }
    h.run();
    let (wide, y) = (h.rect("常用工具栏"), h.app().m.set.fav_y);
    h.app_mut().m.set.order_book ^= true;
    h.run();
    h.run();
    let narrow = h.rect("常用工具栏");
    let id = h.app().m.active_id();
    let (lb, at) = (h.app().m.cell(id).unwrap().legend_box, h.app().charts.cells[&id].rect.min);
    let legend = Rect::from_min_size(at + vec2(lb.x, lb.y), vec2(lb.w, lb.h));
    assert!(!narrow.intersects(legend), "{narrow:?} over the legend {legend:?}");
    assert_eq!(h.app().m.set.fav_y, y);
    h.app_mut().m.set.order_book ^= true;
    h.run();
    h.run();
    assert!(near(h.rect("常用工具栏").min.y, wide.min.y));
}

#[test]
fn a_hidden_charts_legend_does_not_move_the_bar() {
    let mut h = Harness::new();
    h.app_mut().m.set_layout("2v");
    h.run();
    h.app_mut().m.set_layout("1");
    let ids = h.app().m.cell_ids();
    let s = &mut h.app_mut().m.set;
    (s.fav_x, s.fav_y, s.order_book) = (1.0, 0.0, true);
    if let Some(c) = ids.get(1).and_then(|&id| h.app_mut().m.cell_mut(id)) {
        c.legend_box = rb_core::geom::Rect::new(12.0, 8.0, 2000.0, 90.0);
    }
    let (at, _) = crate::drawings::fav_at(h.app(), vec2(200.0, 40.0));
    assert!(at.y <= 1.0, "a hidden chart's legend moved the bar to {at:?}");
}

#[test]
fn the_ruler_is_starred_and_measures_from_the_bar() {
    let mut h = quiet();
    h.app_mut().m.set.magnet = false;
    h.app_mut().m.set.fav_bar = true;
    h.run();
    h.hover("测量");
    h.click("加入常用工具栏 测量");
    h.click("常用 测量");
    assert_eq!(h.app().m.draw.tool, "measure");
    click_plot(&mut h, 300.0, 300.0);
    click_plot(&mut h, 500.0, 200.0);
    assert!(drawn(&h).is_empty(), "the ruler drew {:?}", drawn(&h));
    h.key_with(Modifiers::NONE, Key::Escape);
    let s = parse_settings(br#"{"FavTools":["trend","measure"]}"#);
    assert_eq!(s.fav_tools, ["trend", "measure"]);
}

// TestPinTheBarToTheTopBar
#[test]
fn the_favorites_bar_is_pinned_to_the_top_bar_and_floated_back() {
    let mut h = crate::testing::Harness::new();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    h.app_mut().m.file = file.clone();
    h.app_mut().m.set.magnet = false;
    h.run();
    h.right_click("拖动常用工具栏");
    h.click("固定到顶栏");
    h.run();
    assert!(!h.has("拖动常用工具栏"), "the bar still floats over the chart");
    let tool = h.rect("常用 水平线");
    assert!(tool.max.y <= h.plot().min.y, "not in the top bar: {tool:?}");
    assert!(rb_core::settings::load_settings(&file, None).fav_top);
    h.click("常用 水平线");
    let at = h.xy(300.0, 300.0);
    h.click_at(at);
    let ds = h.app().m.drawings();
    assert!(ds.len() == 1 && ds[0].kind == "hline", "{ds:?}");
    h.right_click("常用 矩形");
    h.click("改为浮在图表上");
    h.run();
    assert!(h.has("拖动常用工具栏") && !h.app().m.set.fav_top, "the bar did not float back");
}
