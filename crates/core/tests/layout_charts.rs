//! layout_test.go: what a layout does to its charts, their feeds and syncing.

use rb_core::{Model, settings::load_settings};

fn charts(m: &Model) -> Vec<String> {
    m.cells()[..m.shown_cells()].iter().map(|c| format!("{} {}", c.symbol, c.interval)).collect()
}

/// TestSetLayout
#[test]
fn a_layout_takes_its_charts_and_gives_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = Model::test();
    m.add_indicator("ma");
    m.file = file.clone();
    m.set_layout("4");
    assert_eq!((m.cells().len(), m.shown_cells()), (4, 4));
    for c in &m.cells()[1..] {
        assert_eq!((c.symbol.as_str(), c.interval.as_str(), c.indicators.len()), ("BTCUSDT", "1h", 1));
    }
    let ids = m.cell_ids();
    m.on(ids[1], |m| m.c_mut().unwrap().indicators[0].params[0] = 99.0);
    assert_ne!(m.cells()[0].indicators[0].params[0], 99.0, "the charts share their indicators");
    let key = m.feed_key("BTCUSDT", "1h");
    assert_eq!(m.feeds.len(), 1);
    assert_eq!(m.feeds.values().next().unwrap().cells.len(), 4);
    m.on(ids[2], |m| m.open("ETHUSDT", "5m"));
    m.set_active(3);
    m.set_layout("2h");
    assert_eq!((m.shown_cells(), m.active), (2, 0));
    assert!(m.cells()[2].share.is_none() && m.cells()[3].share.is_none(), "hidden charts keep feeds");
    assert_eq!(m.feeds.len(), 1);
    assert_eq!(m.feeds.values().find(|f| f.key == key).unwrap().cells.len(), 2);
    m.set_layout("4");
    let c = &m.cells()[2];
    assert_eq!((c.symbol.as_str(), c.interval.as_str(), c.share.is_some(), m.cells().len()), ("ETHUSDT", "5m", true, 4));
    m.set_active(2);
    let s = load_settings(&file, None);
    assert_eq!((s.layout.as_str(), s.charts.len(), s.charts[2].symbol.as_str(), s.active), ("4", 4, "ETHUSDT", 2));
    assert_eq!(s.charts[1].indicators[0].params[0], 99.0);
    m.set_layout("s");
    assert_eq!((m.set.layout.as_str(), m.shown_cells(), m.active), ("", 1, 0));
}

/// TestSyncMarketsAndBars
#[test]
fn synced_charts_take_the_market_and_the_bars() {
    let mut m = Model::test();
    m.set_layout("3h");
    let ids = m.cell_ids();
    m.on(ids[1], |m| m.open("ETHUSDT", "5m"));
    m.on(ids[2], |m| m.open("SOLUSDT", "1d"));
    m.choose("XRPUSDT");
    assert_eq!(charts(&m), ["XRPUSDT 1h", "ETHUSDT 5m", "SOLUSDT 1d"]);
    m.set.sync.symbol = true;
    m.sync_charts(true, false);
    assert_eq!(charts(&m), ["XRPUSDT 1h", "XRPUSDT 5m", "XRPUSDT 1d"]);
    m.set.sync.interval = true;
    m.sync_charts(false, true);
    assert_eq!(charts(&m), ["XRPUSDT 1h"; 3]);
    m.set_active(2);
    m.choose("DOGEUSDT");
    m.open_synced("DOGEUSDT", "15m");
    assert_eq!(charts(&m), ["DOGEUSDT 15m"; 3]);
    assert_eq!(m.feeds.len(), 1);
}

/// TestIndicatorsPerChart
#[test]
fn each_chart_has_its_own_indicators() {
    let mut m = Model::test();
    m.set_layout("2v");
    m.set_active(1);
    m.add_indicator("rsi");
    assert_eq!((m.cells()[0].indicators.len(), m.cells()[1].indicators.len()), (0, 1));
}

/// TestRTHReopensFutures: the hours changed, the futures shown load again,
/// on a feed of their own for those hours.
#[test]
fn changed_trading_hours_reload_the_futures() {
    let mut m = Model::test();
    m.set_layout("3h");
    let ids = m.cell_ids();
    for &id in &ids[1..] {
        m.on(id, |m| m.open("CME:NQ", "1h"));
    }
    let share = |m: &Model, i: usize| m.cells()[i].share;
    let (plain, before) = (share(&m, 0), share(&m, 1));
    m.set.futures_rth = true;
    m.reopen(rb_core::layout::has_sessions);
    assert_eq!(share(&m, 0), plain, "not only the futures reload");
    assert!(share(&m, 1) != before && share(&m, 1) == share(&m, 2));
    assert_eq!(m.feeds[&share(&m, 1).unwrap()].key, "CME:NQ 1h rth");
}
