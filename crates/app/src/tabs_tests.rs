//! tabs_test.go, workspace_test.go: the strip, its menu and the saved layouts.

use egui::{Event, Key, Modifiers, PointerButton, vec2};
use rb_core::{Model, settings::load_settings};
use rb_lang::{t, tf};

use crate::testing::Harness;

/// quickTab adds a tab as 快速创建 does, the market of the tab shown picked.
fn quick_tab(m: &mut Model) {
    m.tab_add();
    let sym = m.active_cell().symbol.clone();
    m.choose(&sym);
}

/// layoutApp: the layout `id`, its charts from the second on as `charts`.
fn layout_app(id: &str, charts: &[(&str, &str)]) -> Model {
    let mut m = Model::test();
    m.set_layout(id);
    let ids = m.cell_ids();
    for (i, (sym, iv)) in charts.iter().enumerate() {
        m.on(ids[i + 1], |m| m.open(sym, iv));
    }
    m
}

fn tab(sym: &str) -> String {
    tf!("显示标签 %s", sym)
}

fn second_chart(h: &Harness) -> (String, String) {
    let c = &h.app().m.cells()[1];
    (c.symbol.clone(), c.interval.clone())
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

/// The market the strip asked for, picked.
fn choose(h: &mut Harness, sym: &str) {
    h.app_mut().m.choose(sym);
    h.run();
}

fn pending(h: &Harness) -> bool {
    let m = &h.app().m;
    m.search.open && m.search.pend_tab.is_some()
}

/// TestTabAddAsksFirst
#[test]
fn the_plus_asks_first_how_the_tab_starts() {
    let mut h = Harness::new();
    h.app_mut().m.set_layout("2h");
    h.run();
    h.click(&t("新建标签"));
    assert_eq!(h.app().m.tabs.len(), 1, "the answer before the tab");
    h.click(&t("快速创建"));
    assert!(h.app().m.tabs.len() == 1 && pending(&h));
    choose(&mut h, "ETHUSDT");
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.set.layout.as_str(), m.cells().len(), m.active_cell().symbol.as_str()), (2, "2h", 2, "ETHUSDT"));
}

/// TestTabAddBlank
#[test]
fn a_blank_tab_has_one_chart_and_the_market_picked() {
    let mut h = Harness::with(layout_app("2h", &[("ETHUSDT", "5m")]));
    h.click(&t("新建标签"));
    h.click(&t("全新空白图表"));
    assert!(h.app().m.tabs.len() == 1 && pending(&h));
    choose(&mut h, "SOLUSDT");
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.set.layout.as_str(), m.cells().len(), m.active_cell().symbol.as_str()), (2, "", 1, "SOLUSDT"));
}

/// The new-tab key opens the + 's menu (keys.go).
#[test]
fn the_new_tab_key_opens_the_menu() {
    let mut h = Harness::new();
    h.key_with(Modifiers::COMMAND, Key::T);
    assert!(h.has(&t("全新空白图表")) && h.has(&t("快速创建")));
}

/// TestTabsFromTheMenu, TestTabsBlankFromTheMenu
#[test]
fn tabs_from_the_layout_menu() {
    let mut h = Harness::with(layout_app("2h", &[("ETHUSDT", "5m")]));
    h.click(&t("选择布局"));
    h.click(&t("新标签页"));
    h.click(&t("全新空白图表"));
    assert!(h.app().m.tabs.len() == 1 && pending(&h));
    assert!(!h.has(&t("新标签页")), "the layout menu stayed open");
    choose(&mut h, "SOLUSDT");
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.tab_index(), m.set.layout.as_str(), m.cells().len()), (2, 1, "", 1));
    // the menu's line for a tab not shown shows it
    h.click(&t("选择布局"));
    h.click_last(&tab("BTC"));
    assert_eq!(h.app().m.tab_index(), 0);
}

/// TestTabStripClicks
#[test]
fn the_strip_shows_and_closes_tabs() {
    let mut h = Harness::new();
    let m = &mut h.app_mut().m;
    m.set_layout("2h");
    quick_tab(m);
    m.set_layout("4");
    m.open("ETHUSDT", "1h");
    h.run();
    h.click(&tab("BTC"));
    assert_eq!((h.app().m.tab_index(), h.app().m.set.layout.as_str()), (0, "2h"));
    h.click(&tab("ETH"));
    assert_eq!((h.app().m.tab_index(), h.app().m.set.layout.as_str()), (1, "4"));
    h.click(&tf!("关闭标签 %s", "ETH"));
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.tab_index(), m.set.layout.as_str()), (1, 0, "2h"));
    assert!(!h.has(&tf!("关闭标签 %s", "BTC")), "a tab with the one tab left shows its ×");
}

/// TestTabClickAsksForItsMarket
#[test]
fn a_click_on_the_tab_shown_asks_for_its_market() {
    let mut h = Harness::new();
    h.app_mut().m.tab_add();
    h.app_mut().m.choose("ETHUSDT");
    h.run();
    h.click(&tab("ETH"));
    assert!(h.app().m.search.open && h.app().m.search.tab == 1);
    choose(&mut h, "SOLUSDT");
    let m = &h.app().m;
    assert_eq!((m.tab_index(), m.active_cell().symbol.as_str(), m.tabs[0].cells[0].symbol.as_str()), (1, "SOLUSDT", "BTCUSDT"));
    h.click(&tab("BTC"));
    let m = &h.app().m;
    assert!(!m.search.open);
    assert_eq!((m.tab_index(), m.tabs[1].cells[0].symbol.as_str()), (0, "SOLUSDT"));
}

fn middle(h: &mut Harness, from: egui::Pos2, to: egui::Pos2) {
    h.kit.hover_at(from);
    h.kit.step();
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Middle, pressed, modifiers: Modifiers::NONE };
    h.kit.event(button(from, true));
    h.kit.step();
    h.kit.hover_at(to);
    h.kit.step();
    h.kit.event(button(to, false));
    h.run();
}

/// TestTabStripAsABrowsers
#[test]
fn keys_and_the_middle_button_as_a_browsers() {
    let mut h = Harness::new();
    for sym in ["ETHUSDT", "SOLUSDT", "BNBUSDT"] {
        quick_tab(&mut h.app_mut().m);
        h.app_mut().m.open(sym, "1h");
    }
    h.run();
    for (key, want) in [(Key::Num2, 1), (Key::Num1, 0), (Key::Num9, 3), (Key::Num8, 3)] {
        h.key_with(Modifiers::COMMAND, key);
        assert_eq!(h.app().m.tab_index(), want, "{key:?}");
        assert!(!h.app().m.iv_quick.open);
    }
    let at = h.rect(&tab("SOL")).center();
    middle(&mut h, at, at + vec2(0.0, 40.0));
    assert_eq!(h.app().m.tabs.len(), 4, "a middle press let go elsewhere closed a tab");
    middle(&mut h, at, at);
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.tab_symbol(2).as_str(), m.tab_index()), (3, "BNBUSDT", 2));
}

/// TestTabDragReorders
#[test]
fn a_tab_dragged_onto_another_takes_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut h = Harness::new();
    h.app_mut().m.file = file.clone();
    for sym in ["ETHUSDT", "SOLUSDT"] {
        quick_tab(&mut h.app_mut().m);
        h.app_mut().m.open(sym, "1h");
    }
    h.run();
    let order = |h: &Harness| (0..h.app().m.tabs.len()).map(|i| h.app().m.tab_symbol(i)).collect::<Vec<_>>();
    let drag = |h: &mut Harness, from: &str, onto: &str| {
        let (f, o) = (h.rect(&tab(from)).center(), h.rect(&tab(onto)).center());
        // past the other's middle, as a tab landing on it is
        h.drag(f, o + vec2(if o.x > f.x { 4.0 } else { -4.0 }, 0.0));
    };
    drag(&mut h, "BTC", "SOL");
    assert_eq!(order(&h), ["ETHUSDT", "SOLUSDT", "BTCUSDT"]);
    assert_eq!((h.app().m.tab_index(), h.app().m.active_cell().symbol.as_str()), (1, "SOLUSDT"));
    drag(&mut h, "BTC", "ETH");
    assert_eq!(order(&h), ["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
    assert_eq!(h.app().m.tab_index(), 2);
    h.click(&tab("ETH"));
    assert_eq!((h.app().m.tab_index(), h.app().m.active_cell().symbol.as_str()), (1, "ETHUSDT"));
    drag(&mut h, "SOL", "BTC");
    let s = load_settings(&file, None);
    let back: Vec<&str> = s.tabs.iter().map(|t| t.charts[t.active as usize].symbol.as_str()).collect();
    assert_eq!(back, ["SOLUSDT", "BTCUSDT", "ETHUSDT"]);
    assert_eq!(s.tab, 2);
}

/// TestNewTabKeepsTheLayout
#[test]
fn quick_creation_keeps_the_layout() {
    let mut m = layout_app("2h", &[("ETHUSDT", "5m")]);
    let first = m.active_id();
    quick_tab(&mut m);
    assert_eq!((m.set.layout.as_str(), m.cells().len()), ("2h", 2));
    assert_ne!(m.active_id(), first);
    assert_ne!(m.tabs[1].cells[1].id, m.tabs[0].cells[1].id);
    assert_eq!((m.cells()[1].symbol.as_str(), m.cells()[1].interval.as_str()), ("ETHUSDT", "5m"));
}

/// TestTabAddFromSavedLayout, TestNewTabFromASavedLayout
#[test]
fn the_plus_starts_a_tab_from_a_saved_layout() {
    let mut m = layout_app("2h", &[("ETHUSDT", "5m")]);
    m.save_workspace("我的布局 1");
    m.set_layout("s");
    m.open("BTCUSDT", "1h");
    let mut h = Harness::with(m);
    h.click(&t("新建标签"));
    h.click(&tf!("用布局 %s 新建", "我的布局 1"));
    assert!(h.app().m.tabs.len() == 1 && pending(&h));
    choose(&mut h, "ETHUSDT");
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.tab_index(), m.set.layout.as_str(), m.cells().len()), (2, 1, "2h", 2));
    assert!(!m.search.open);
    assert_eq!(second_chart(&h), pair("ETHUSDT", "5m"));
}

/// TestTabsSavedFromTheMenu
#[test]
fn the_layout_menus_plus_asks_for_the_market_first() {
    let mut m = layout_app("2h", &[("ETHUSDT", "5m")]);
    m.save_workspace("我的布局 1");
    let mut h = Harness::with(m);
    h.click(&t("选择布局"));
    let row = h.rect(&tf!("打开布局 %s", "我的布局 1"));
    let plus = h.rect(&tf!("用布局 %s 新建", "我的布局 1"));
    let del = h.rect(&tf!("删除布局 %s", "我的布局 1"));
    let gap = row.max.x - del.max.x;
    assert!((4.0..=12.0).contains(&gap), "the × sits {gap} from the row's end");
    let gap = del.min.x - plus.max.x;
    assert!((4.0..=12.0).contains(&gap), "the + and the × are {gap} apart");
    h.click(&tf!("用布局 %s 新建", "我的布局 1"));
    assert!(h.app().m.tabs.len() == 1 && pending(&h));
    assert!(!h.has(&t("新标签页")), "the layout menu stayed open");
    h.key(Key::Escape);
    h.key(Key::Escape);
    let m = &h.app().m;
    assert!(m.tabs.len() == 1 && m.search.pend_tab.is_none() && !m.search.open, "a search left makes no tab");
    h.click(&t("选择布局"));
    h.click(&tf!("用布局 %s 新建", "我的布局 1"));
    choose(&mut h, "SOLUSDT");
    let m = &h.app().m;
    assert_eq!((m.tabs.len(), m.tab_index(), m.set.layout.as_str(), m.cells().len(), m.active_cell().symbol.as_str()), (2, 1, "2h", 2, "SOLUSDT"));
    assert_eq!(second_chart(&h), pair("ETHUSDT", "5m"));
    assert_ne!(m.tabs[0].cells[0].id, m.tabs[1].cells[0].id);
}

/// TestSavedLayout
#[test]
fn saving_and_opening_a_layout_from_the_menu() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = layout_app("2h", &[("ETHUSDT", "5m")]);
    m.file = file.clone();
    let ids = m.cell_ids();
    m.on(ids[1], |m| m.add_indicator("rsi"));
    let mut h = Harness::with(m);
    h.click(&t("选择布局"));
    h.click(&t("把现在的布局和每个图表存下来"));
    h.click(&t("保存"));
    let w = &h.app().m.set.workspaces;
    assert_eq!((w.len(), w[0].name.as_str(), w[0].charts.len()), (1, "我的布局 1", 2));
    h.app_mut().m.set_layout("s");
    h.app_mut().m.open("SOLUSDT", "1d");
    h.run();
    if !h.has(&tf!("打开布局 %s", "我的布局 1")) {
        h.click(&t("选择布局"));
    }
    h.click(&tf!("打开布局 %s", "我的布局 1"));
    let m = &h.app().m;
    assert_eq!((m.set.layout.as_str(), m.shown_cells(), m.cells().len()), ("2h", 2, 2));
    assert_eq!((m.cells()[0].symbol.as_str(), m.cells()[0].interval.as_str()), ("BTCUSDT", "1h"));
    let c = &m.cells()[1];
    assert_eq!((c.symbol.as_str(), c.interval.as_str(), c.indicators.len(), c.indicators[0].kind.as_str()), ("ETHUSDT", "5m", 1, "rsi"));
    assert!(c.share.is_some());
    let sol = m.feed_key("SOLUSDT", "1d");
    assert!(m.feeds.values().all(|f| f.key != sol) && m.feeds.len() == 2, "{}", m.feeds.len());
    let s = load_settings(&file, None);
    assert_eq!((s.layout.as_str(), s.workspaces.len(), s.workspaces[0].charts[1].symbol.as_str(), s.workspace.as_str()), ("2h", 1, "ETHUSDT", "我的布局 1"));
    // Changed and saved again, the layout opened is saved over, not twice.
    let id = h.app().m.cell_ids()[1];
    h.app_mut().m.on(id, |m| m.open("SOLUSDT", "4h"));
    h.run();
    if !h.has(&t("把现在的布局和每个图表存下来")) {
        h.click(&t("选择布局"));
    }
    h.click(&t("把现在的布局和每个图表存下来"));
    h.click(&t("覆盖"));
    let w = &h.app().m.set.workspaces;
    assert_eq!((w.len(), w[0].charts[1].symbol.as_str()), (1, "SOLUSDT"));
}
