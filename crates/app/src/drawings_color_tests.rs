//! drawing_color_test.go: the drawings' colors, their opacity, the custom
//! ones and the pen. Go's pixel checks of the pen are here by behaviour: its
//! name, and the color it opens the palette on.

use egui::{Key, Modifiers, Role, accesskit::Toggled};
use egui_kittest::kittest::{NodeT, Queryable};
use rb_core::{Model, drawing::Drawing, drawing::Point, settings::load_settings, style::HexColor};
use rb_lang::{t, tf};

use super::draw_app;
use crate::testing::Harness;

fn hx(s: &str) -> HexColor {
    HexColor::parse(s).unwrap()
}

/// A selected horizontal line of `color`, kept in a file of its own.
fn color_app(color: &str) -> (Harness, tempfile::TempDir, std::path::PathBuf) {
    let mut h = draw_app();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let m = &mut h.app_mut().m;
    m.file = file.clone();
    let bars = &m.active_cell().bars;
    let at = bars[bars.len() - 20].t;
    m.set_drawings(vec![Drawing { id: 1, kind: "hline".into(), width: 2.0, color: hx(color), pts: vec![Point { t: at, p: 80000.0 }], ..Default::default() }]);
    m.draw.next_id = 1;
    m.c_mut().unwrap().draw.sel = 1;
    h.run();
    h.run();
    (h, dir, file)
}

fn color(h: &Harness) -> HexColor {
    h.app().m.drawings()[0].color
}

fn saved(h: &Harness, file: &std::path::Path) -> HexColor {
    load_settings(file, None).drawings[&h.app().m.active_cell().symbol][0].color
}

fn open_colors(h: &mut Harness, name: &str) {
    h.click(name);
    assert!(h.has("#F23645"), "{name} did not open the palette");
}

fn checked(h: &Harness, name: &str) -> bool {
    h.kit.query_all_by_label(name).any(|n| n.accesskit_node().toggled() == Some(Toggled::True))
}

fn type_field(h: &mut Harness, name: &str, text: &str) {
    h.click(name);
    h.key_with(Modifiers::COMMAND, Key::A);
    h.type_text(text);
}

fn pen() -> String {
    t("画线颜色")
}

fn line_color() -> String {
    tf!("%s颜色", t("线条"))
}

fn percent() -> String {
    t("不透明度百分比")
}

#[test]
fn the_palette_is_eighty_swatches_and_keeps_the_opacity() {
    let (mut h, _dir, _) = color_app("#2962ff80");
    open_colors(&mut h, &pen());
    let (mut rows, mut cols, mut names) = (std::collections::BTreeMap::new(), std::collections::BTreeMap::new(), std::collections::BTreeSet::new());
    for row in rb_core::drawing_color::DRAWING_SWATCHES {
        for hex in row {
            let r = h.rect(hex);
            assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 1320.0 && r.max.y <= 820.0, "{hex} at {r:?}");
            assert!(names.insert(hex));
            *rows.entry(r.center().y.round() as i32).or_insert(0) += 1;
            *cols.entry(r.center().x.round() as i32).or_insert(0) += 1;
        }
    }
    assert_eq!((names.len(), rows.len(), cols.len()), (80, 8, 10));
    assert!(rows.values().all(|&n| n == 10) && cols.values().all(|&n| n == 8));
    for label in [t("不透明度"), percent(), t("自定义颜色")] {
        assert!(h.has(&label), "no {label}");
    }
    assert!(checked(&h, "#2962FF"), "no ring on the current blue");
    let mut previous = "#2962FF";
    for label in ["#F23645", "#2962FF", "#000000", "#FFFFFF"] {
        h.click(label);
        assert_eq!(color(&h), hx(&format!("{label}80")), "{label}");
        assert!(checked(&h, label) && !checked(&h, previous), "the ring did not move to {label}");
        assert!(h.has(&percent()), "a swatch closed the palette");
        previous = label;
    }
    h.key(Key::Escape);
    assert!(!h.has("#F23645"), "Escape left the palette open");
    open_colors(&mut h, &pen());
    let at = h.xy(700.0, 650.0);
    h.click_at(at);
    assert!(!h.has("#F23645"), "a click outside left the palette open");
    assert_eq!(color(&h), hx("#ffffff80"));
}

#[test]
fn the_opacity_is_typed_or_slid() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    open_colors(&mut h, &pen());
    for (text, a) in [("0", 0), ("100", 255), ("37.6", 97), ("37", 94), ("-1", 94), ("101", 94)] {
        type_field(&mut h, &percent(), text);
        let c = color(&h);
        assert_eq!((c.r, c.g, c.b, c.a), (0x29, 0x62, 0xff, a), "typed {text}");
        assert!(h.has("#F23645"));
    }
    h.kit.query_by_role_and_label(Role::Slider, &t("不透明度")).expect("the slider").focus();
    h.run();
    for (key, a) in [(Key::Home, 0), (Key::End, 255)] {
        h.key(key);
        assert_eq!(color(&h).a, a, "{key:?}");
        assert!(h.has("#F23645"));
    }
    type_field(&mut h, &percent(), "37");
    h.click("#F23645");
    assert_eq!(color(&h), hx("#f236455e"));
    h.key(Key::Escape);
    assert_eq!(saved(&h, &file), hx("#f236455e"));
}

#[test]
fn transparent_black_is_not_unset() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    open_colors(&mut h, &pen());
    h.click("#000000");
    type_field(&mut h, &percent(), "0");
    assert_eq!(color(&h), hx("#00000000"));
    assert!(color(&h).is_set());
    h.click(&pen());
    let got = saved(&h, &file);
    assert!(got == hx("#00000000") && got.is_set(), "{got:?}");
    open_colors(&mut h, &pen());
    assert!(checked(&h, "#000000"));
    type_field(&mut h, &percent(), "100");
    assert_eq!(color(&h), hx("#000000"));
}

#[test]
fn colors_undo_redo_and_edit_again() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    let pick = |h: &mut Harness, c: &str| {
        open_colors(h, &pen());
        h.click(c);
        h.click(&pen());
    };
    pick(&mut h, "#F23645");
    h.click("撤销画线");
    assert_eq!(color(&h), hx("#2962ff80"));
    h.click("重做画线");
    assert_eq!(color(&h), hx("#f2364580"));
    pick(&mut h, "#000000");
    assert_eq!(color(&h), hx("#00000080"));
    assert_eq!(saved(&h, &file), hx("#00000080"));
    h.click("撤销画线");
    assert_eq!(color(&h), hx("#f2364580"));
    pick(&mut h, "#FFFFFF");
    h.click("重做画线");
    assert_eq!(color(&h), hx("#ffffff80"));
}

#[test]
fn an_added_color_is_kept_and_offered_again() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    open_colors(&mut h, &pen());
    assert!(!h.has("Hex"), "the custom mix is open before +");
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    h.click("添加颜色");
    assert!(!h.has("Hex") && !h.has("添加颜色"));
    assert!(checked(&h, "#123456") && h.has("#F23645"));
    let c = color(&h);
    assert_eq!((c.r, c.g, c.b), (0x12, 0x34, 0x56));
    let set = load_settings(&file, None);
    assert_eq!(set.draw_colors, vec![hx("#123456")]);

    let mut back = Harness::with(Model::test_from(set));
    back.app_mut().m.c_mut().unwrap().draw.sel = 1;
    back.run();
    back.run();
    open_colors(&mut back, &pen());
    back.click("#123456");
    let c = color(&back);
    assert_eq!((c.r, c.g, c.b), (0x12, 0x34, 0x56));
}

#[test]
fn the_dialogs_colors_preview_and_cancel_takes_them_back() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    h.click("画线设置");
    open_colors(&mut h, &line_color());
    h.click("#F23645");
    type_field(&mut h, &percent(), "26");
    assert_eq!(color(&h), hx("#f2364542"));
    h.key(Key::Escape);
    assert!(!h.has("#F23645"), "Escape left the palette open");
    assert!(h.app().m.draw.draw_dialog, "closing the palette closed the dialog");
    h.click("取消");
    assert_eq!(color(&h), hx("#2962ff80"));
    open_colors(&mut h, &pen());
    h.click("#000000");
    assert_eq!(color(&h), hx("#00000080"));
    assert_eq!(saved(&h, &file), hx("#00000080"));
}

#[test]
fn an_added_color_is_saved_but_the_preview_is_not() {
    let (mut h, _dir, file) = color_app("#2962ff80");
    h.app_mut().m.save();
    h.click("画线设置");
    open_colors(&mut h, &line_color());
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    h.click("添加颜色");
    let c = color(&h);
    assert_eq!((c.r, c.g, c.b), (0x12, 0x34, 0x56));
    assert_eq!(saved(&h, &file), hx("#2962ff80"), "an unconfirmed preview was saved");
    assert_eq!(load_settings(&file, None).draw_colors, vec![hx("#123456")]);
    h.click(&line_color());
    h.click("确认");
    let got = saved(&h, &file);
    assert_eq!((got.r, got.g, got.b), (0x12, 0x34, 0x56));
}

#[test]
fn the_pen_opens_on_the_lines_color_and_follows_the_pick() {
    let (mut h, _dir, _) = color_app("#F23645");
    let r = h.rect(&pen());
    assert!(r.height() > r.width() * 0.8 && r.width() >= 30.0, "not the pen's button: {r:?}");
    open_colors(&mut h, &pen());
    assert!(checked(&h, "#F23645"));
    h.click("#2962FF");
    assert_eq!(color(&h), hx("#2962FF"));
}

#[test]
fn cancelling_a_custom_mix_keeps_an_unset_color_unset() {
    let (mut h, _dir, _) = color_app("");
    h.click("画线设置");
    open_colors(&mut h, &line_color());
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    h.click("取消");
    assert!(!color(&h).is_set(), "{:?}", color(&h));
}

#[test]
fn a_reset_in_the_dialog_reaches_the_palette() {
    let (mut h, _dir, _) = color_app("#2962ff80");
    h.click("画线设置");
    open_colors(&mut h, &line_color());
    h.click("#F23645");
    h.click(&line_color());
    h.click("恢复默认");
    open_colors(&mut h, &line_color());
    assert!(checked(&h, "#2962FF"), "reset left the old color selected");
    type_field(&mut h, &percent(), "37");
    assert_eq!(color(&h), hx("#2962ff5e"));
}
