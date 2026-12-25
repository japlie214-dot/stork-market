//! watchext_test.go and watchfold_test.go: the watchlist's Ext column and its
//! folding away; with what of watchdeck_test.go is not in watchdeck_tests.rs.

use std::sync::Arc;

use parking_lot::Mutex;
use rb_core::{Model, spawn::Spawner, view::SortBy};
use rb_lang::t;
use rb_market as market;
use rb_net::{Request, Response, Stub};

use crate::testing::Harness;

type Held = Arc<Mutex<Vec<rb_core::spawn::Work>>>;
type Seen = Arc<Mutex<Vec<Request>>>;

/// A coin and three US stocks, their moves out of the regular hours served by
/// a scanner of the test's own: AAPL up 2.01%, TSLA down 0.49%, MSFT none.
fn ext_model(watch_w: f64, coins_only: bool) -> (Model, Held, Seen) {
    let stub = Stub::new(|_| {
        Ok(Response::ok(
            r#"{"data":[{"s":"NASDAQ:AAPL","d":["AAPL",true,102.01,2.01]},{"s":"NASDAQ:TSLA","d":["TSLA",true,99.51,-0.49]},{"s":"NASDAQ:MSFT","d":["MSFT",true,null,null]}]}"#,
        ))
    });
    let seen = stub.seen();
    let held = Held::default();
    let mut m = Model::test();
    m.tv = market::TVScan { http: rb_net::Http::new(stub), ..Default::default() };
    m.set.watch = ["BTCUSDT", "US:AAPL", "US:TSLA", "US:MSFT"].map(String::from).to_vec();
    if coins_only {
        m.set.watch.truncate(1);
    }
    for s in m.set.watch.clone().iter().skip(1) {
        m.quotes.insert(s.clone(), market::Ticker { symbol: s.clone(), open: 100.0, last: 101.0, ..Default::default() });
    }
    m.set.chart.watch_w = watch_w;
    m.spawner = Spawner::Hold(held.clone());
    (m, held, seen)
}

/// Runs the requests the window started, and shows what they brought.
fn answer(h: &mut Harness, held: &Held) {
    let jobs = std::mem::take(&mut *held.lock());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for job in jobs {
        rt.block_on(job);
    }
    h.app_mut().m.drain();
    h.run();
}

fn asked(seen: &Seen) -> usize {
    seen.lock().iter().filter(|r| r.url.contains("scanner") || r.url.contains("scan")).count()
}

/// TestWatchExtColumn
#[test]
fn a_us_stocks_move_out_of_hours_shows_in_the_ext_column() {
    let (m, held, seen) = ext_model(520.0, false);
    let mut h = Harness::with(m);
    answer(&mut h, &held);
    assert!(h.has(&t("盘前/后")), "no Ext column");
    let painted = h.painted();
    assert!(painted.iter().any(|s| s == "+2.01%") && painted.iter().any(|s| s == "-0.49%"), "{painted:?}");
    let session = crate::chartkinds::session_name(market::ext_session(chrono::DateTime::from_timestamp_millis(h.app().m.now()).unwrap()));
    assert!(h.has(&session), "no dot for {session}");
    assert!(!h.app().m.watch_ext.quotes.get("US:MSFT").is_some_and(|q| q.base > 0.0));
    h.app_mut().m.ask_watch_ext();
    answer(&mut h, &held);
    assert_eq!(asked(&seen), 1, "asked again within the minute");
}

/// TestWatchExtSortAndHide
#[test]
fn the_ext_column_sorts_by_the_move_and_asks_nothing_once_hidden() {
    let (m, held, seen) = ext_model(520.0, false);
    let mut h = Harness::with(m);
    answer(&mut h, &held);
    let us = |h: &Harness| h.app().m.watch_rows().into_iter().map(|r| r.sym).filter(|s| market::is_us_stock(s)).collect::<Vec<_>>();
    h.click(&t("盘前/后"));
    assert_eq!(h.app().m.set.watch_sort, SortBy { col: "ext".into(), desc: true });
    assert_eq!(us(&h), ["US:AAPL", "US:TSLA", "US:MSFT"]);
    h.click(&t("盘前/后"));
    assert_eq!(us(&h), ["US:TSLA", "US:AAPL", "US:MSFT"], "low to high, the one without last");
    h.click(&t("自选列表的列"));
    h.click(&t("盘前/后")); // the menu's row comes before the header's name
    h.key(egui::Key::Escape);
    assert!(!h.has(&t("盘前/后")) && !h.painted().iter().any(|s| s == "+2.01%"), "Ext still shows: {:?}", h.painted());
    let before = asked(&seen);
    h.app_mut().m.watch_ext.asked = 0; // a minute on
    h.run();
    answer(&mut h, &held);
    assert_eq!(asked(&seen), before, "hidden, it asked again");
}

/// TestWatchExtNotForCoins
#[test]
fn a_list_of_coins_has_no_ext_column_and_asks_nothing() {
    let (m, held, seen) = ext_model(520.0, true);
    let mut h = Harness::with(m);
    answer(&mut h, &held);
    assert!(!h.has(&t("盘前/后")) && h.has(&t("涨跌%")));
    assert_eq!(asked(&seen), 0);
}

/// TestWatchFold
#[test]
fn the_watchlist_folds_away_from_its_bar_and_back() {
    let mut h = Harness::new();
    let search = h.rect(&t("打开品种搜索"));
    let fold = h.rect(&t("折叠自选列表"));
    assert!(fold.min.x > search.min.x && fold.max.x >= crate::testing::SIZE.x - 16.0 && (fold.center().y - search.center().y).abs() < 1.0, "{fold:?} {search:?}");
    let (w, before) = (h.app().m.set.chart.watch_w, h.app().m.active_cell().plot_w);
    h.click(&t("折叠自选列表"));
    assert!(h.app().m.set.chart.watch_folded && h.app().m.active_cell().plot_w > before);
    assert!(h.rect(&t("打开自选列表")).min.y <= search.max.y, "the strip's button is not at its top");
    h.click(&t("打开自选列表"));
    assert!(!h.app().m.set.chart.watch_folded && h.app().m.set.chart.watch_w == w);
    assert_eq!(h.app().m.active_cell().plot_w, before);
}

/// TestWatchBandFold
#[test]
fn the_band_under_the_charts_folds_to_a_strip_and_back() {
    let mut m = Model::test();
    m.set.chart.watchlist = "bottom".into();
    let mut h = Harness::with(m);
    h.run();
    let fold = h.rect(&t("折叠自选列表"));
    let plot = h.plot();
    let (height, before) = (h.app().m.set.chart.watch_h, h.app().m.active_cell().plot_h);
    assert!((fold.center().y - plot.max.y) > 0.0, "{fold:?}");
    h.click(&t("折叠自选列表"));
    assert!(h.app().m.set.chart.watch_folded && h.app().m.active_cell().plot_h > before);
    h.click(&t("打开自选列表"));
    assert!(!h.app().m.set.chart.watch_folded && h.app().m.set.chart.watch_h == height);
    assert_eq!(h.app().m.active_cell().plot_h, before);
}

/// TestWatchFlags: the row's left edge
#[test]
fn a_click_on_a_rows_left_edge_flags_it_red_and_another_takes_it_off() {
    let mut h = Harness::new();
    let shown = h.app().m.active_cell().symbol.clone();
    assert!(!h.has(&t("加红旗")), "a flag to click with no pointer on a row");
    h.hover("ETH/USDT");
    h.click(&t("加红旗"));
    assert_eq!(h.app().m.set.flags.get("ETHUSDT").map(String::as_str), Some("red"));
    assert_eq!(h.app().m.active_cell().symbol, shown, "the flag opened the market");
    h.click(&rb_lang::tf!("清除%s", t("红旗")));
    assert!(h.app().m.set.flags.is_empty());
}

/// TestListedNamesWhole: a listed market's name under its symbol, not cut
#[test]
fn listed_names_show_whole_under_their_symbols() {
    let listed = ["CME:MES", "CME:MNQ", "SSE:000001", "HKEX:HSI", "CME:MGC"];
    let mut m = Model::test();
    m.set.watch = listed.map(String::from).to_vec();
    for s in listed {
        m.quotes.insert(s.into(), market::Ticker { symbol: s.into(), open: 3600.0, last: 3680.15, quote_volume: 1e8, ..Default::default() });
    }
    let h = Harness::with(m);
    for sym in listed {
        let name = h.app().m.after(sym).trim().to_string();
        assert!(!name.is_empty(), "{sym} has no name");
        let whole = h.kit.output().shapes.iter().any(|c| match &c.shape {
            egui::Shape::Text(t) => t.galley.text() == name && t.pos.x + t.galley.size().x <= c.clip_rect.max.x + 0.5,
            _ => false,
        });
        assert!(whole, "{sym}: {name:?} is not there whole: {:?}", h.painted());
    }
}

/// TestSymbolSearch
#[test]
fn the_search_opens_from_the_bar_a_key_or_a_letter_and_picks_or_watches() {
    let mut m = Model::test();
    m.set.chart.watchlist = "hidden".into();
    let mut h = Harness::with(m);
    let open = |h: &Harness| h.app().m.search.open;
    let symbol = |h: &Harness| h.app().m.active_cell().symbol.clone();
    h.click(&t("切换品种"));
    h.type_text("pepe");
    assert!(open(&h) && h.has("PEPEUSDT · Binance"), "{} {:?} {:?}", open(&h), h.app().m.search.query, h.painted().iter().filter(|s| s.contains("PEPE")).collect::<Vec<_>>());
    h.click(&format!("{} PEPEUSDT", t("加入自选")));
    assert!(h.app().m.watched("PEPEUSDT") && symbol(&h) == "BTCUSDT" && open(&h));
    h.click(&format!("{} PEPEUSDT", t("移出自选")));
    assert!(!h.app().m.watched("PEPEUSDT"));
    let watch = h.app().m.set.watch.clone();
    h.click("PEPEUSDT · Binance");
    assert!(symbol(&h) == "PEPEUSDT" && !open(&h) && h.app().m.set.watch == watch);
    h.key_with(egui::Modifiers::COMMAND, egui::Key::K);
    assert!(open(&h), "Cmd+K did not open it");
    h.key(egui::Key::Escape);
    assert!(!open(&h), "Escape did not close it");
    h.type_text("b");
    h.type_text("tc");
    assert!(open(&h) && h.app().m.search.query.eq_ignore_ascii_case("btc"), "{:?}", h.app().m.search.query);
    h.key(egui::Key::Enter);
    assert!(symbol(&h) == "BTCUSDT" && !open(&h) && h.app().m.set.watch == watch, "{}", symbol(&h));
}

/// TestChoicesKeptAcrossRestart
#[test]
fn choices_made_in_the_window_come_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = Model::test();
    m.file = file.clone();
    m.c_mut().unwrap().indicators.clear();
    m.add_indicator("ma").unwrap();
    let mut h = Harness::with(m);
    h.click(&t("最新价"));
    h.click(&t("按旗标筛选"));
    h.click(&t("所有带旗标的"));
    h.click(&t("隐藏画线"));
    h.click(&t("收起指标"));
    h.key_with(egui::Modifiers::ALT, egui::Key::D);
    h.key_with(egui::Modifiers::ALT, egui::Key::A);
    h.click_last(&t("全部")); // the alerts', after the bottom bar's
    h.key(egui::Key::Escape);
    let s = rb_core::settings::load_settings(&file, None);
    let h = Harness::with(Model::test_from(s));
    let set = &h.app().m.set;
    assert_eq!(set.watch_sort, SortBy { col: "last".into(), desc: true });
    assert!(set.flag_filter == "any" && set.hide_drawings && set.order_book && set.alerts_every, "{:?} {} {} {}", set.flag_filter, set.hide_drawings, set.order_book, set.alerts_every);
    assert!(h.app().m.active_cell().ind_collapsed, "the indicators' rows are not folded");
    assert!(h.has_text(&t("没有带这种旗标的品种：右键一行，或点它左边，给它加上旗标")) && h.has(&t("展开指标")));
}

/// TestWatchlistLook
#[test]
fn the_names_column_is_unnamed_and_the_search_sits_beside_the_columns_menu() {
    let h = Harness::new();
    assert!(!h.painted().contains(&t("品种")), "the header names the column");
    let (bar, search, cols) = (h.rect(&t("切换自选列表")), h.rect(&t("打开品种搜索")), h.rect(&t("自选列表的列")));
    assert!((cols.center().y - bar.center().y).abs() <= 1.0 && (search.center().y - cols.center().y).abs() <= 1.0 && search.max.x <= cols.min.x, "{bar:?} {search:?} {cols:?}");
}
