//! layout_test.go, window_test.go, watchfold_test.go: the charts of a layout,
//! and the parts of the window that fold and move.

use egui::{Key, Rect, pos2, vec2};
use rb_core::{Model, settings::load_settings};
use rb_lang::{t, tf};

use crate::testing::Harness;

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

fn rect(h: &Harness, i: usize) -> Rect {
    let app = h.app();
    app.charts.cells[&app.m.cell_ids()[i]].rect
}

fn active(h: &Harness) -> usize {
    let m = &h.app().m;
    m.cell_ids().iter().position(|&id| id == m.active_id()).unwrap()
}

fn charts(h: &Harness) -> Vec<String> {
    let m = &h.app().m;
    m.cells()[..m.shown_cells()].iter().map(|c| format!("{} {}", c.symbol, c.interval)).collect()
}

/// TestPressActivates
#[test]
fn a_press_activates_its_chart() {
    let mut h = Harness::with(layout_app("2h", &[("ETHUSDT", "1h")]));
    h.click_at(rect(&h, 1).min + vec2(100.0, 200.0));
    assert_eq!(active(&h), 1);
    h.click(&tf!("顶栏周期 %s", t("5分")));
    assert_eq!(charts(&h), ["BTCUSDT 1h", "ETHUSDT 5m"]);
    h.click("SOL/USDT");
    assert_eq!(charts(&h), ["BTCUSDT 1h", "SOLUSDT 5m"]);
    assert_eq!(active(&h), 1);
    h.click_at(rect(&h, 0).min + vec2(100.0, 200.0));
    assert_eq!(active(&h), 0);
}

/// TestWatchlistClickSyncsMarkets
#[test]
fn a_click_on_the_watchlist_syncs_the_markets() {
    let mut m = layout_app("3h", &[("ETHUSDT", "5m"), ("XRPUSDT", "1d")]);
    m.set.sync.symbol = true;
    let mut h = Harness::with(m);
    h.click("SOL/USDT");
    assert_eq!(charts(&h), ["SOLUSDT 1h", "SOLUSDT 5m", "SOLUSDT 1d"]);
}

/// TestSplitterDrags
#[test]
fn the_line_between_two_charts_drags() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = layout_app("2h", &[("ETHUSDT", "1h")]);
    m.file = file.clone();
    let mut h = Harness::with(m);
    let (l, r) = (rect(&h, 0), rect(&h, 1));
    let at = pos2((l.max.x + r.min.x) / 2.0, l.min.y + 200.0);
    h.drag(at, at + vec2(100.0, 0.0));
    assert!((rect(&h, 0).width() - l.width() - 100.0).abs() <= 1.5, "{} was {}", rect(&h, 0).width(), l.width());
    assert!((rect(&h, 1).width() - r.width() + 100.0).abs() <= 1.5);
    let s = load_settings(&file, None);
    let kept = s.splits["2h"][0].as_ref().unwrap();
    assert!(s.splits["2h"].len() == 1 && kept[0] > kept[1], "{:?}", s.splits);
    let at = pos2((rect(&h, 0).max.x + rect(&h, 1).min.x) / 2.0, l.min.y + 200.0);
    h.drag(at, at + vec2(1000.0, 0.0));
    let min = rb_core::layout::MIN_CELL_W;
    assert!((rect(&h, 1).width() - min).abs() <= 1.5, "{} dragged over, want {min}", rect(&h, 1).width());
}

/// TestMaximize
#[test]
fn a_chart_is_maximized_and_put_back() {
    let mut h = Harness::with(layout_app("4", &[("ETHUSDT", "1h"), ("SOLUSDT", "1h"), ("XRPUSDT", "1h")]));
    let r = rect(&h, 2);
    // the chart's menu maximizes it
    h.right_click_at(r.min + vec2(100.0, 100.0));
    h.click(&t("最大化这个图表"));
    assert_eq!((h.app().m.maxed, active(&h)), (Some(2), 2));
    let got = rect(&h, 2);
    assert!(got.width() > 1.9 * r.width() && got.height() > 2.0 * r.height() - 12.0, "{got:?} was {r:?}");
    h.right_click_at(got.min + vec2(100.0, 100.0));
    h.click(&t("还原布局"));
    assert_eq!(h.app().m.maxed, None);
    assert_eq!(rect(&h, 2), r);
}

/// TestDrawToolsFoldAway, TestDrawToolsToggleComesBack
#[test]
fn the_drawing_tools_fold_away_and_come_back() {
    let mut m = Model::test();
    m.set.draw_tools = false;
    let mut h = Harness::with(m);
    assert!(!h.has(&t("光标")));
    let folded = h.plot();
    h.click(&t("画图工具栏：展开"));
    assert!(h.app().m.set.draw_tools && h.has(&t("光标")));
    assert!(h.plot().min.x > folded.min.x);
    assert!(!h.has(&t("画图工具栏：展开")), "the » lingers");
    h.click(&t("画图工具栏：收起"));
    assert!(!h.app().m.set.draw_tools && h.has(&t("画图工具栏：展开")));
    assert_eq!(h.plot(), folded);
}

/// TestWatchlistGoesWhereChosen
#[test]
fn the_watchlist_goes_where_chosen() {
    let mut m = Model::test();
    m.set.draw_tools = false;
    let mut h = Harness::with(m);
    assert!(h.rect("ETH/USDT").min.x > 900.0, "on the right");
    let place = |h: &mut Harness, label: &str, key: &str| {
        h.click(&t("自选列表的位置"));
        h.click(&tf!("自选列表：%s", t(label)));
        assert_eq!(h.app().m.set.chart.watchlist, key);
    };
    place(&mut h, "放在图表下方", "bottom");
    assert!(h.rect("ETH/USDT").min.y > h.app().area.max.y, "under the charts");
    assert!(h.app().area.width() > 1300.0, "the charts span the window: {}", h.app().area);
    place(&mut h, "隐藏", "hidden");
    assert!(!h.has("ETH/USDT"));
    place(&mut h, "放在图表右边", "");
    assert!(h.has("ETH/USDT"));
}

/// TestWatchFold
#[test]
fn the_watchlist_folds_to_a_strip() {
    let mut h = Harness::new();
    let (w, before) = (h.app().m.set.chart.watch_w, h.plot().width());
    h.click(&t("折叠自选列表"));
    assert!(h.app().m.set.chart.watch_folded && h.plot().width() > before);
    h.click(&t("打开自选列表"));
    let st = &h.app().m.set.chart;
    assert!(!st.watch_folded && st.watch_w == w);
    assert_eq!(h.plot().width(), before);
}

/// TestCurrentSymbolWatchToggle: the key and the star by the market's name.
#[test]
fn the_shown_market_is_watched_and_dropped() {
    let mut h = Harness::new();
    h.key_with(egui::Modifiers::ALT, Key::W);
    assert!(!h.app().m.watched("BTCUSDT"));
    h.key_with(egui::Modifiers::ALT, Key::W);
    assert!(h.app().m.watched("BTCUSDT"));
    h.click(&t("将当前品种移出自选"));
    assert!(!h.app().m.watched("BTCUSDT") && !h.app().m.search.open);
    h.click(&t("将当前品种加入自选"));
    assert!(h.app().m.watched("BTCUSDT"));
}
