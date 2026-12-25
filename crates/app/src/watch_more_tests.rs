//! watchlist_test.go and watchdeck_test.go in the window: long lists, keys,
//! sections by venue, a quote while naming and English.

use egui::{Key, Modifiers};
use rb_core::{Model, watchlist::WatchRow};
use rb_lang::t;

use crate::testing::Harness;

fn long(watch: Vec<String>) -> Harness {
    let mut m = Model::test();
    m.set.watch = watch;
    let mut h = Harness::with(m);
    h.run();
    h
}

fn coins() -> Vec<String> {
    (0..80).map(|i| format!("WATCH{i:02}USDT")).collect()
}

/// The row named `name` is whole above the market's detail.
fn in_view(h: &Harness, name: &str) {
    let row = h.rect(name);
    let detail = h.rect(&t("拖动调整商品详情的高度"));
    assert!(row.height() > 20.0 && row.min.y >= 0.0 && row.max.y <= detail.min.y + 1.0, "row {row:?}, detail {detail:?}");
}

/// TestWatchKeysRevealLastRow
#[test]
fn up_wraps_to_the_last_row_and_shows_it() {
    let mut watch = Model::test().set.watch;
    watch.extend(coins());
    let mut h = long(watch);
    h.key(Key::ArrowUp);
    h.run();
    assert_eq!(h.app().m.active_cell().symbol, "WATCH79USDT");
    in_view(&h, "WATCH79/USDT");
}

/// TestWatchAddsAtBottomInView
#[test]
fn a_market_added_is_scrolled_to() {
    let mut h = long(coins());
    h.key_with(Modifiers::ALT, Key::W);
    h.run();
    assert_eq!(h.app().m.set.watch.last().map(String::as_str), Some("BTCUSDT"));
    in_view(&h, "BTC/USDT");
}

/// TestCurrentSymbolWatchToggle
#[test]
fn alt_w_and_the_star_watch_and_drop_the_shown_market() {
    let mut h = Harness::new();
    h.key_with(Modifiers::ALT, Key::W);
    assert!(!h.app().m.watched("BTCUSDT") && h.has_text(&rb_lang::tf!("已把 %s 移出自选", "BTC")), "{:?}", h.painted());
    h.key_with(Modifiers::ALT, Key::W);
    assert!(h.app().m.watched("BTCUSDT") && h.has_text(&rb_lang::tf!("已把 %s 加入自选", "BTC")));
    let (name, plus, star) = (h.rect(&t("切换品种")), h.rect(&t("对比")), h.rect(&t("将当前品种移出自选")));
    assert!(star.min.x >= plus.max.x && star.min.x - plus.max.x <= 12.0 && star.center().y >= name.min.y && star.center().y <= name.max.y, "star {star:?} beside {plus:?}");
    h.click(&t("将当前品种移出自选"));
    assert!(!h.app().m.watched("BTCUSDT") && !h.app().m.search.open && h.app().m.active_cell().symbol == "BTCUSDT");
    h.click(&t("将当前品种加入自选"));
    assert!(h.app().m.watched("BTCUSDT"));
    h.kit.set_size(egui::vec2(960.0, 560.0));
    h.run();
    h.run();
    h.click(&t("将当前品种移出自选"));
    assert!(!h.app().m.watched("BTCUSDT"), "at the narrowest window");
}

/// TestWatchlistVenueSections
#[test]
fn a_data_sources_market_gets_its_venues_section() {
    let mut m = Model::test();
    m.set.watch = vec!["Oanda:XAUUSD".into(), "Biquote:XAUUSD".into()];
    let rows: Vec<WatchRow> = m.watch_rows();
    let heads: Vec<String> = rows.iter().filter(|r| r.sym.is_empty()).map(|r| format!("{}={}", r.sec.key, r.sec.label)).collect();
    assert_eq!(heads, ["oanda=Oanda", "bq=Biquote"]);
    let syms: Vec<&str> = rows.iter().filter(|r| !r.sym.is_empty()).map(|r| r.sym.as_str()).collect();
    assert_eq!(syms, ["Oanda:XAUUSD", "Biquote:XAUUSD"]);
}

/// TestWatchKeys
#[test]
fn space_and_the_arrows_step_through_the_watchlist() {
    let mut h = Harness::new();
    let shown = |h: &Harness| h.app().m.active_cell().symbol.clone();
    for (mods, key, want) in [
        (Modifiers::NONE, Key::Space, "ETHUSDT"),
        (Modifiers::NONE, Key::ArrowDown, "SOLUSDT"),
        (Modifiers::SHIFT, Key::Space, "ETHUSDT"),
        (Modifiers::NONE, Key::ArrowUp, "BTCUSDT"),
        (Modifiers::NONE, Key::ArrowUp, "ADAUSDT"),
        (Modifiers::NONE, Key::ArrowDown, "BTCUSDT"),
    ] {
        h.key_with(mods, key);
        assert_eq!(shown(&h), want, "{mods:?} {key:?}");
    }
    h.click(&t("加密货币")); // folds the section
    h.key(Key::Space);
    assert_eq!(shown(&h), "BTCUSDT", "a folded section's market stepped to");
    h.click(&t("加密货币"));
    h.click(&t("图表设置"));
    h.key(Key::Space);
    assert_eq!(shown(&h), "BTCUSDT", "Space under the settings");
}

/// TestWatchQuoteUpdatesWhileNaming
#[test]
fn a_quote_coming_while_a_list_is_named_keeps_the_typing() {
    let mut h = Harness::new();
    h.click(&t("切换自选列表"));
    h.click(&t("新建自定义列表…"));
    h.type_text("Live");
    let m = &mut h.app_mut().m;
    let day = m.now();
    let eth = m.quotes.get_mut("ETHUSDT").unwrap();
    eth.last = 1234.5;
    m.quotes.get_mut("BTCUSDT").unwrap().quote_volume = 9e9;
    let _ = day;
    h.run();
    h.type_text(" quotes");
    h.key(Key::Enter);
    assert_eq!(h.app().m.set.active_deck, "Live quotes");
}

/// TestWatchDeckEnglish
#[test]
fn the_watchlist_and_its_menus_show_no_chinese_in_english() {
    let _lang = rb_lang::scoped("en");
    let mut m = Model::test();
    m.set.watch = ["BTCUSDT", "CME:NQ", "US:NVDA", "ETHUSDT"].map(String::from).to_vec();
    m.set.watch_decks = vec![serde_json::from_str(r#"{"Name":"Mine","Groups":[{"Name":"Alpha","Symbols":["BTCUSDT"]},{"Name":"Beta"}]}"#).unwrap()];
    m.set.active_deck = "Mine".into();
    m.set.flags.insert("BTCUSDT".into(), "red".into());
    let mut h = Harness::with(m);
    let clean = |h: &mut Harness, at: &str| {
        h.run();
        for s in h.painted() {
            assert!(!s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{at}: {s:?}");
        }
    };
    clean(&mut h, "watchlist");
    h.click("Switch watchlist");
    assert!(h.has("New custom list…"));
    clean(&mut h, "lists' menu");
    h.key(Key::Escape);
    h.click("Filter by flag");
    assert!(h.has("All flagged"));
    clean(&mut h, "flag filter");
    h.key(Key::Escape);
    h.right_click("BTC/USDT");
    clean(&mut h, "row menu");
    h.key(Key::Escape);
    h.right_click("Alpha");
    clean(&mut h, "section menu");
    h.key(Key::Escape);
    h.click(&t("打开品种搜索"));
    clean(&mut h, "symbol search");
    h.type_text("pepe");
    clean(&mut h, "symbol search results");
}

/// TestWatchDetail's drag of the top edge.
#[test]
fn the_details_top_edge_drags_it_higher_within_limits() {
    let mut h = Harness::new();
    let height = |h: &Harness| h.app().m.set.chart.watch_detail_h;
    let start = height(&h);
    let drag = |h: &mut Harness, dy: f32| {
        let at = h.rect(&t("拖动调整商品详情的高度")).center();
        h.drag(at, at + egui::vec2(0.0, dy));
    };
    drag(&mut h, -40.0);
    assert!((height(&h) - start - 40.0).abs() < 1.0, "{} from {start}", height(&h));
    drag(&mut h, -600.0);
    assert_eq!(height(&h), f64::from(rb_core::view::DETAIL_MAX_H));
    drag(&mut h, 600.0);
    assert_eq!(height(&h), f64::from(rb_core::view::DETAIL_MIN_H));
}
