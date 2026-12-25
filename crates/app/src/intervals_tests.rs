//! wave3_test.go, toolbar_test.go: the bar sizes' menu, the user's own and the
//! box a typed digit opens.

use egui::Key;
use rb_core::{Model, settings::load_settings};
use rb_lang::{t, tf};

use crate::testing::Harness;

/// savedApp: a model whose settings go to a file.
fn saved() -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    (Harness::with(m), dir)
}

fn kept(dir: &tempfile::TempDir) -> rb_core::settings::Settings {
    load_settings(&dir.path().join("settings.json"), None)
}

fn interval(h: &Harness) -> String {
    h.app().m.active_cell().interval.clone()
}

fn chip(name: &str) -> String {
    tf!("顶栏周期 %s", name)
}

fn menu_open(h: &Harness) -> bool {
    h.has(&t("添加周期"))
}

fn open_menu(h: &mut Harness) {
    if !menu_open(h) {
        h.click(&t("切换周期"));
    }
}

/// TestFavoriteIntervals, TestStarredIntervalsOnTheBar
#[test]
fn stars_put_bar_sizes_on_the_top_bar() {
    let (mut h, dir) = saved();
    open_menu(&mut h);
    for name in ["3分", "30分", "2小时"] {
        assert!(h.has(name), "the menu lacks {name}");
    }
    h.click(&tf!("把%s放到顶栏", "3分"));
    h.click(&tf!("把%s从顶栏移除", "1分"));
    assert_eq!(h.app().m.set.fav_intervals, ["3m", "5m", "15m", "1h", "4h", "1d", "1w"]);
    assert!(menu_open(&h), "the menu closed on a star");
    assert_eq!(kept(&dir).fav_intervals, h.app().m.set.fav_intervals);
    h.click("30分");
    assert_eq!(interval(&h), "30m");
    assert!(!menu_open(&h));
    assert!(h.has(&chip("30分")), "the one chosen is on the top bar");
    assert!(h.has(&chip("3分")) && !h.has(&chip("1分")));
    h.click(&chip("3分"));
    assert_eq!(interval(&h), "3m");
    assert_eq!(kept(&dir).charts[0].interval, "3m");
}

fn add(h: &mut Harness, n: &str, enter: bool) {
    open_menu(h);
    h.click(&t("周期数量"));
    h.type_text(n);
    if enter {
        h.key(Key::Enter);
    } else {
        h.click(&t("添加周期"));
    }
}

/// TestMenuMakesIntervals
#[test]
fn the_menus_foot_makes_bar_sizes() {
    let (mut h, dir) = saved();
    for (n, iv, enter) in [("2", "2d", false), ("5", "5d", true), ("15", "15d", false), ("2", "2d", true)] {
        add(&mut h, n, enter);
        assert_eq!(interval(&h), iv, "{n} days: {}", h.app().m.iv_new.err);
        assert!(!menu_open(&h));
    }
    assert_eq!(h.app().m.set.custom_intervals, ["2d", "5d", "15d"]);
    assert_eq!(kept(&dir).custom_intervals.len(), 3);
    add(&mut h, "400", false);
    assert!(menu_open(&h));
    assert_eq!((interval(&h).as_str(), h.app().m.set.custom_intervals.len()), ("2d", 3));
    assert!(h.has_text(&t("没有这个周期：最多 1440 分、24 小时、365 日、52 周、12 个月")));
    h.click("月");
    h.app_mut().m.iv_new.n.clear();
    add(&mut h, "3", false);
    assert_eq!(interval(&h), "3M");
    assert!(h.app().m.set.custom_intervals.iter().any(|k| k == "3M"));
    open_menu(&mut h);
    // the days made are further down the list
    let at = h.rect("2日线").center();
    h.wheel_at(at, -20.0);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.run();
    h.click(&tf!("把%s放到顶栏", "5日线"));
    h.click(&tf!("删除自定义周期%s", "15日线"));
    assert!(h.app().m.set.fav_intervals.iter().any(|k| k == "5d"));
    assert!(!h.app().m.set.custom_intervals.iter().any(|k| k == "15d"));
    assert!(menu_open(&h));
    h.click("5日线");
    assert_eq!(interval(&h), "5d");
}

/// TestQuickInterval
#[test]
fn a_digit_typed_switches_the_bar_size() {
    let (mut h, dir) = saved();
    let quick = |h: &mut Harness, digit: &str, more: &str| {
        h.type_text(digit);
        assert!(h.app().m.iv_quick.open, "{digit} typed");
        if !more.is_empty() {
            h.type_text(more);
        }
    };
    for (digit, more, name, iv) in [("5", "", "5分", "5m"), ("4", "h", "4小时", "4h"), ("1", "M", "月线", "1M"), ("1", "m", "1分", "1m"), ("2", "40", "4小时", "4h"), ("1", "d", "日线", "1d")] {
        quick(&mut h, digit, more);
        assert!(h.has_text(&t(name)) && h.has_text(&t("回车切换")), "{digit}{more}: no {name}");
        h.key(Key::Enter);
        assert!(!h.app().m.iv_quick.open);
        assert_eq!(interval(&h), iv, "{digit}{more}");
    }
    quick(&mut h, "7", "");
    assert!(h.has_text("7分") && h.has_text(&t("回车切换，并加进周期菜单")));
    h.key(Key::Enter);
    assert_eq!(interval(&h), "7m");
    assert_eq!(h.app().m.set.custom_intervals, ["7m"]);
    assert_eq!(kept(&dir).custom_intervals, ["7m"]);
    open_menu(&mut h);
    let at = h.rect("5分").center();
    h.wheel_at(at, -3.0);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.run();
    assert!(h.has(&tf!("删除自定义周期%s", "7分")));
    assert!(!h.has(&tf!("删除自定义周期%s", "5分")), "one built in can be deleted");
    h.click(&tf!("删除自定义周期%s", "7分"));
    assert!(h.app().m.set.custom_intervals.is_empty());
    h.key(Key::Escape);
    assert!(!menu_open(&h));
    quick(&mut h, "2", "5h");
    assert!(h.has_text(&t("没有这个周期")));
    h.key(Key::Escape);
    assert!(!h.app().m.iv_quick.open);
    quick(&mut h, "6", "00");
    assert!(h.app().m.iv_quick.open && h.has_text("10小时"), "600 is 10 hours");
    h.type_text("7");
    assert!(!h.app().m.iv_quick.open);
    assert!(h.app().m.search.open);
    assert_eq!(h.app().m.search.query, "6007");
    h.key(Key::Escape); // empties the search
    h.key(Key::Escape);
    assert!(!h.app().m.search.open);
    quick(&mut h, "2", "40");
    assert!(h.app().m.iv_quick.open && !h.app().m.search.open, "240 went to the symbol search");
}
