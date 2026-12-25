//! tabs_test.go: what of it is the model's.

use rb_core::{Model, settings::load_settings};

/// quickTab adds a tab as 快速创建 does, the market of the tab shown picked.
fn quick_tab(m: &mut Model) {
    m.tab_add();
    let sym = m.active_cell().symbol.clone();
    m.choose(&sym);
}

fn file(name: &str) -> std::path::PathBuf {
    let dir = tempfile::tempdir().unwrap().keep();
    dir.join(name)
}

/// TestTabsShareFeeds: the tab not shown stays fed by the one feed of its
/// market and bars.
#[test]
fn tabs_share_feeds() {
    let mut m = Model::test();
    quick_tab(&mut m);
    m.show_tab(0);
    let shown = m.active_id();
    let hidden = m.tabs[1].cells[0].id;
    assert_ne!(shown, hidden);
    assert!(!m.tabs[1].cells[0].bars.is_empty());
    let key = m.feed_key("BTCUSDT", "1h");
    let feed = m.feeds.values().find(|f| f.key == key).expect("a feed");
    assert!(feed.cells.contains(&hidden), "{:?}", feed.cells);
}

/// TestTabsKeepTheirOwnCharts
#[test]
fn tabs_keep_their_own_charts() {
    let mut m = Model::test();
    m.set_layout("2h");
    let first = m.active_id();
    quick_tab(&mut m);
    assert_eq!((m.tabs.len(), m.tab_index()), (2, 1));
    let second = m.active_id();
    assert_ne!(first, second);
    assert_eq!((m.set.layout.as_str(), m.active_cell().symbol.as_str(), m.cells().len()), ("2h", "BTCUSDT", 2));
    m.set_layout("4");
    m.open("ETHUSDT", "4h");
    assert_eq!((m.active_cell().symbol.as_str(), m.set.layout.as_str()), ("ETHUSDT", "4"));
    m.show_tab(0);
    assert_eq!((m.set.layout.as_str(), m.active_cell().symbol.as_str(), m.active_id()), ("2h", "BTCUSDT", first));
    assert_eq!(m.active_cell().bars.len(), 600);
    m.show_tab(1);
    assert_eq!((m.set.layout.as_str(), m.active_cell().symbol.as_str(), m.active_id()), ("4", "ETHUSDT", second));
    m.close_tab(1);
    assert_eq!((m.tabs.len(), m.tab_index(), m.active_id(), m.set.layout.as_str()), (1, 0, first, "2h"));
}

/// TestTabsComeBack
#[test]
fn tabs_come_back_from_the_file() {
    let file = file("settings.json");
    let mut m = Model::test();
    m.file = file.clone();
    m.set_layout("2h");
    quick_tab(&mut m);
    m.set_layout("4");
    m.open("ETHUSDT", "4h");
    m.save();
    let set = load_settings(&file, None);
    assert_eq!((set.tabs.len(), set.tab), (2, 1));
    assert_eq!((set.tabs[1].charts[0].symbol.as_str(), set.tabs[0].layout.as_str()), ("ETHUSDT", "2h"));
    let b = Model::test_from(set);
    assert_eq!((b.tabs.len(), b.tab_index(), b.set.layout.as_str()), (2, 1, "4"));
    assert!(b.tabs[0].cells[0].bars.is_empty(), "a tab not shown keeps bars before it asked for them");
}

/// TestTabsFromBeforeThem
#[test]
fn settings_from_before_the_tabs_are_one_tab() {
    let file = file("settings.json");
    std::fs::write(&file, r#"{"Layout":"2h","Charts":[{"Symbol":"ETHUSDT","Interval":"4h"},{"Symbol":"SOLUSDT","Interval":"1h"}],"Active":1}"#).unwrap();
    let set = load_settings(&file, None);
    assert_eq!((set.tabs.len(), set.tab, set.tabs[0].layout.as_str(), set.tabs[0].charts.len()), (1, 0, "2h", 2));
    assert_eq!((set.tabs[0].active, set.layout.as_str(), set.charts.len()), (1, "2h", 2));
}

/// TestTabsFollowTheirMarkets, TestTabStripShowsTheMove: the markets of the
/// tabs not shown are followed, and a tab shows its market's price and move.
#[test]
fn the_tabs_markets_are_followed_and_show_their_move() {
    let mut m = Model::test();
    m.tab_add();
    m.choose("ETHUSDT");
    m.tab_add();
    m.choose("SOLUSDT");
    m.show_tab(0);
    let quoted = m.quoted_symbols();
    assert!(quoted.iter().any(|s| s == "ETHUSDT") && quoted.iter().any(|s| s == "SOLUSDT"), "{quoted:?}");
    m.quotes.insert("ETHUSDT".into(), rb_market::Ticker { symbol: "ETHUSDT".into(), open: 2.0, last: 3.0, ..Default::default() });
    let (last, chg) = m.tab_move(1);
    assert_eq!(last, Some(3.0));
    assert_eq!(chg, Some(0.5));
    m.close_tab(2);
    let quoted = m.quoted_symbols();
    assert!(!quoted.iter().any(|s| s == "SOLUSDT") || m.watched("SOLUSDT"), "{quoted:?}");
}
