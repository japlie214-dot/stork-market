//! watchdeck_test.go: the user's own lists and the flags, from their menus.

use rb_core::{Model, settings::load_settings};
use rb_lang::t;

use crate::testing::Harness;

fn saved() -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    (Harness::with(m), dir)
}

/// TestWatchDecks: a copy of the list by market, its sections renamed, added
/// and deleted, then the list deleted.
#[test]
fn a_list_of_the_users_own_from_its_menus() {
    let (mut h, dir) = saved();
    h.click(&t("切换自选列表"));
    h.click(&t("复制当前为自定义列表"));
    let groups = |h: &Harness| h.app().m.deck().unwrap().groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
    assert_eq!(h.app().m.deck().unwrap().name, t("我的自选"));
    assert_eq!(groups(&h), [t("加密货币")]);
    h.click(&t("切换自选列表"));
    h.click(&t("添加分区…"));
    h.type_text("CHINA HK");
    h.key(egui::Key::Enter);
    assert_eq!(groups(&h), [t("加密货币"), "CHINA HK".into()]);
    h.right_click("CHINA HK");
    h.click(&t("删除分区"));
    assert_eq!(groups(&h), [t("加密货币")]);
    let s = load_settings(&dir.path().join("settings.json"), None);
    assert_eq!((s.active_deck, s.watch_decks.len()), (t("我的自选"), 1));
    h.click(&t("切换自选列表"));
    h.click(&t("删除列表"));
    assert!(h.app().m.deck().is_none());
    assert!(load_settings(&dir.path().join("settings.json"), None).watch_decks.is_empty());
}

/// TestWatchFlags: a flag from the row's menu, and the filter by it.
#[test]
fn flags_from_the_row_menu_filter_the_list() {
    let (mut h, dir) = saved();
    h.right_click("SOL/USDT");
    h.click(&t("旗标"));
    h.click(&t("蓝旗"));
    assert_eq!(load_settings(&dir.path().join("settings.json"), None).flags.get("SOLUSDT").map(String::as_str), Some("blue"));
    h.click(&t("按旗标筛选"));
    h.click(&t("所有带旗标的"));
    let rows: Vec<String> = h.app().m.watch_rows().into_iter().filter(|r| !r.sym.is_empty()).map(|r| r.sym).collect();
    assert_eq!(rows, ["SOLUSDT"]);
    h.click(&t("按旗标筛选"));
    h.click(&t("紫旗"));
    assert!(h.has_text(&t("没有带这种旗标的品种：右键一行，或点它左边，给它加上旗标")));
}

// watchlist_test.go in the window: the column's edge, its columns, sorting and
// removing.

/// Stocks and futures among the coins, their quotes told apart.
fn mixed() -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    m.set.watch = ["BTCUSDT", "CME:NQ", "US:NVDA", "ETHUSDT", "CME:MNQ", "US:AAPL", "SOLUSDT"].map(String::from).to_vec();
    for (i, s) in m.set.watch.clone().into_iter().enumerate() {
        if s.contains(':') {
            m.quotes.insert(s.clone(), rb_market::Ticker { symbol: s, open: 100.0, last: 100.0 + i as f64, ..Default::default() });
        }
    }
    (Harness::with(m), dir)
}

fn kept(dir: &tempfile::TempDir) -> rb_core::settings::Settings {
    load_settings(&dir.path().join("settings.json"), None)
}

#[test]
fn the_columns_edge_drags_its_width_within_limits() {
    let (mut h, dir) = mixed();
    let edge = |h: &Harness| h.rect(&t("拖动调整自选列表的宽度"));
    let w0 = h.app().m.set.chart.watch_w;
    let drag = |h: &mut Harness, dx: f32| {
        h.kit.run_steps(30);
        let at = h.rect(&t("拖动调整自选列表的宽度")).center();
        h.drag(at, at + egui::vec2(dx, 0.0));
    };
    let x0 = edge(&h).min.x;
    drag(&mut h, -60.0);
    assert_eq!(h.app().m.set.chart.watch_w, w0 + 60.0);
    assert_eq!(kept(&dir).chart.watch_w, w0 + 60.0);
    assert!((edge(&h).min.x - (x0 - 60.0)).abs() <= 1.0);
    assert!(h.has(&t("涨跌")), "no column of moves in price, wide");
    drag(&mut h, 400.0);
    assert_eq!(h.app().m.set.chart.watch_w, f64::from(rb_core::view::WATCH_MIN_W));
    assert!(!h.has(&t("涨跌")), "the moves in price still show, narrow");
    assert!(h.has(&t("涨跌%")));
    h.app_mut().m.set.chart.watch_w = f64::from(rb_core::view::WATCH_MAX_W);
    assert_eq!(crate::watch::width(h.app(), 900.0), 900.0 - rb_core::view::CHART_MIN_W);
}

#[test]
fn delete_over_the_chart_keeps_the_market_and_over_the_list_drops_it() {
    let (mut h, _dir) = mixed();
    h.click_at(h.plot().center());
    h.key(egui::Key::Delete);
    let shown = h.app().m.active_cell().symbol.clone();
    assert!(h.app().m.set.watch.contains(&shown));
    h.click("ETH/USDT");
    h.key(egui::Key::Backspace);
    assert!(!h.app().m.set.watch.iter().any(|s| s == "ETHUSDT"), "{:?}", h.app().m.set.watch);
}

#[test]
fn a_column_sorts_one_way_the_other_and_back_and_holds_the_drag() {
    let (mut h, _dir) = mixed();
    h.app_mut().m.quotes.insert("CME:NQ".into(), rb_market::Ticker { symbol: "CME:NQ".into(), open: 100.0, last: 200.0, ..Default::default() });
    let futures = |h: &Harness| h.app().m.watch_rows().into_iter().filter(|r| r.sec.key == "futures" && !r.sym.is_empty()).map(|r| r.sym).collect::<Vec<_>>();
    for want in [["CME:NQ", "CME:MNQ"], ["CME:MNQ", "CME:NQ"], ["CME:NQ", "CME:MNQ"]] {
        h.kit.run_steps(30);
        h.click(&t("最新价"));
        assert_eq!(futures(&h), want, "{:?}", h.app().m.set.watch_sort);
    }
    assert_eq!(h.app().m.set.watch_sort.col, "", "three clicks leave it sorted");
}

#[test]
fn columns_are_picked_dragged_kept_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    m.set.chart.watch_w = 480.0;
    let mut h = Harness::with(m);
    let shown = |h: &Harness| ["最新价", "涨跌", "涨跌%", "成交额"].map(|n| h.has(&t(n)));
    assert_eq!(shown(&h), [true, true, true, false]);
    let pick = |h: &mut Harness, item: &str| {
        h.click(&t("自选列表的列"));
        h.click(&t(item)); // the menu's row comes before the header's name
        h.key(egui::Key::Escape);
    };
    pick(&mut h, "成交额");
    assert_eq!(shown(&h), [true, true, true, true]);
    pick(&mut h, "涨跌");
    assert_eq!(shown(&h), [true, false, true, true]);
    h.right_click(&t("最新价"));
    assert!(h.has(&t("恢复默认的列和列宽")), "a right click on the header");
    h.key(egui::Key::Escape);
    let name = rb_lang::tf!("拖动调整「%s」列宽", t("最新价"));
    h.kit.run_steps(30);
    let at = h.rect(&name).center();
    h.drag(at, at - egui::vec2(30.0, 0.0));
    let price = rb_core::view::PRICE_COL_W;
    let width = |h: &Harness| h.rect(&t("最新价")).width();
    assert!((width(&h) - (price + 30.0)).abs() <= 0.5, "{}", width(&h));
    let mut again = Model::test_from(kept(&dir));
    again.file = dir.path().join("settings.json");
    let mut b = Harness::with(again);
    assert_eq!(shown(&b), [true, false, true, true], "columns not kept");
    assert!((width(&b) - (price + 30.0)).abs() <= 0.5);
    b.click(&t("成交额"));
    let rows = b.app().m.watch_rows();
    assert_eq!((b.app().m.set.watch_sort.col.as_str(), rows[1].sym.as_str()), ("vol", "BTCUSDT"));
    // a double click on an edge gives the column its own width back
    b.kit.run_steps(30);
    let at = b.rect(&name).center();
    b.double_click_at(at);
    assert!((width(&b) - price).abs() <= 0.5, "{}", width(&b));
    pick(&mut b, "恢复默认的列和列宽");
    assert!(b.app().m.set.watch_cols.is_empty());
    assert_eq!(shown(&b), [true, true, true, false]);
}

#[test]
fn a_hovered_rows_button_removes_it_from_the_list_shown() {
    let remove = rb_lang::tf!("移出自选 %s", "ETH");
    for custom in [false, true] {
        let mut m = Model::test();
        if custom {
            m.set.active_deck = "Mine".into();
            let group = rb_core::watchlist::WatchGroup { name: "Main".into(), symbols: vec!["BTCUSDT".into(), "ETHUSDT".into()], ..Default::default() };
            m.set.watch_decks = vec![rb_core::watchlist::WatchDeck { name: "Mine".into(), groups: vec![group], ..Default::default() }];
        }
        let mut h = Harness::with(m);
        assert!(!h.has(&remove), "shown before hover");
        let below = h.rect("ETH/USDT").max.y;
        let under = |h: &Harness| h.app().m.watch_rows().iter().any(|r| r.sym == "SOLUSDT").then(|| h.rect("SOL/USDT"));
        let next = under(&h);
        h.hover("ETH/USDT");
        assert_eq!(under(&h), next, "hover moved the row below, under {below}");
        let (row, button) = (h.rect("ETH/USDT"), h.rect(&remove));
        assert!(row.contains_rect(button), "{button:?} leaves {row:?}");
        h.click(&remove);
        assert_eq!(h.app().m.active_cell().symbol, "BTCUSDT");
        assert!(!h.app().m.watched("ETHUSDT") && !h.has("ETH/USDT"));
        assert_eq!(h.app().m.set.watch.iter().any(|s| s == "ETHUSDT"), custom, "from a list of one's own only");
    }
}
