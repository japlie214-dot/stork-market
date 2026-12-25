//! The object tree's indicators, drawings and alerts (objtree.go).

use egui::{Key, Modifiers};
use rb_core::{Model, alerts::PriceAlert, drawing::{Drawing, Point}, settings::load_settings};
use rb_lang::{t, tf};

use crate::testing::Harness;

fn scene() -> Harness {
    let mut m = Model::test();
    m.add_indicator("rsi");
    let bars = m.active_cell().bars.clone();
    let line = |id, p| Drawing { id, kind: "hline".into(), pts: vec![Point { t: bars[500].t, p }], ..Default::default() };
    m.set_drawings(vec![line(1, 80000.0), line(2, 81000.0)]);
    m.set.alerts.push(PriceAlert { id: 7, symbol: "BTCUSDT".into(), price: 90000.0, cond: "cross".into(), active: true, ..Default::default() });
    m.draw.tree_open = true;
    Harness::with(m)
}

#[test]
fn indicators_are_hidden_set_up_and_deleted() {
    let mut h = scene();
    for name in ["指标", "画线", "价格警报"] {
        assert!(h.has(&t(name)), "no {name}");
    }
    h.click_last(&t("隐藏指标"));
    assert!(h.app().m.active_cell().indicators[0].hidden);
    h.click_last(&t("显示指标"));
    assert!(!h.app().m.active_cell().indicators[0].hidden);
    h.click_last(&t("指标设置"));
    assert!(!h.app().m.draw.tree_open && h.app().m.ind.dialog);
    h.click(&t("取消"));
    h.app_mut().m.draw.tree_open = true;
    h.run();
    h.click_last(&t("删除指标"));
    assert!(h.app().m.active_cell().indicators.is_empty());
    assert!(h.has_text(&t("还没有指标。顶栏「指标」里添加")));
}

fn first(h: &Harness, name: &str) -> egui::Pos2 {
    use egui_kittest::kittest::Queryable;
    h.kit.query_all_by_label(name).next().unwrap().rect().center()
}

#[test]
fn drawings_step_lock_hide_select_and_go_with_undo() {
    let mut h = scene();
    let ids = |h: &Harness| h.app().m.drawings().iter().map(|d| d.id).collect::<Vec<_>>();
    // the topmost is listed first: down takes it under the other
    let at = first(&h, &t("下移"));
    h.click_at(at);
    assert_eq!(ids(&h), [2, 1]);
    let at = first(&h, &t("锁定画线"));
    h.click_at(at);
    assert!(h.app().m.drawings()[1].locked);
    let at = first(&h, &t("隐藏这条画线"));
    h.click_at(at);
    assert!(h.app().m.drawings()[1].hidden);
    let at = first(&h, &t("删除画线"));
    h.click_at(at);
    assert_eq!(ids(&h), [2]);
    // a click on a row selects its drawing on the chart
    h.click(&tf!("在图表上选中%s", t("水平线")));
    assert!(!h.app().m.draw.tree_open);
    assert_eq!(h.app().m.active_cell().draw.sel, 2);
    assert!(!h.app().m.active_cell().draw.undo.is_empty(), "nothing to undo");
}

#[test]
fn alerts_pause_and_are_deleted() {
    let mut h = scene();
    h.click_last(&t("暂停这个警报"));
    assert!(!h.app().m.set.alerts[0].active);
    assert!(h.has(&t("恢复这个警报")));
    h.click_last(&t("删除警报"));
    assert!(h.app().m.set.alerts.is_empty());
}

/// TestObjectTree: the tree lists the chart's indicators, drawings and
/// alerts; its eyes hide and show, its locks lock, its trash deletes with an
/// undo, its arrows restack, and a click on a drawing selects it on the chart.
#[test]
fn object_tree() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    m.set.magnet = false;
    m.add_indicator("ma");
    let mut h = Harness::with(m);
    for (tool, y) in [("hline", 200.0), ("text", 400.0)] {
        h.app_mut().m.pick_tool(tool);
        h.run();
        h.click_at(h.xy(300.0, y));
    }
    for (symbol, price) in [("BTCUSDT", 90000.0), ("ETHUSDT", 3000.0)] {
        h.app_mut().m.add_alert(PriceAlert { symbol: symbol.into(), price, cond: "up".into(), once: true, ..Default::default() });
    }
    h.app_mut().m.custom.notices.clear(); // the notices of the alerts added name them
    h.run();
    h.click(&t("对象树"));
    assert!(h.app().m.draw.tree_open && h.app().modal_open(), "not open");
    let ma = format!("MA {}", h.app().m.active_cell().indicators[0].param_text());
    for s in [t("指标"), t("画线"), t("价格警报"), t("水平线"), t("文字"), "上穿 90,000.00".into()] {
        assert!(h.painted().contains(&s) || h.has_text(&s), "no {s}");
    }
    let words = h.painted();
    assert!(words.contains(&ma) && words.contains(&"上穿 90,000.00".to_string()), "no {ma} in {words:?}");
    assert!(!words.contains(&"上穿 3,000.00".to_string()), "lists another market's alert");
    let ds = h.app().m.drawings().to_vec();
    let (line, textid) = (ds[0].id, ds[1].id);
    let click_first = |h: &mut Harness, name: &str| {
        let at = first(h, &t(name));
        h.click_at(at);
    };
    // the topmost, the text, first: down it goes under the line
    click_first(&mut h, "下移");
    assert_eq!(h.app().m.drawings().iter().map(|d| d.id).collect::<Vec<_>>(), [textid, line]);
    click_first(&mut h, "隐藏这条画线"); // the line, now on top
    assert!(h.app().m.drawings()[1].hidden);
    click_first(&mut h, "锁定画线");
    assert!(h.app().m.drawings()[1].locked);
    h.click_last(&t("隐藏指标")); // the dialog's over the legend's
    assert!(h.app().m.active_cell().indicators[0].hidden);
    let kept = load_settings(&dir.path().join("settings.json"), None);
    let d = &kept.drawings["BTCUSDT"][1];
    assert!(d.id == line && d.hidden && d.locked && kept.charts[0].indicators[0].hidden, "kept {:?}", kept.drawings);
    click_first(&mut h, "暂停这个警报");
    assert!(!h.app().m.set.alerts[0].active, "the alert still watches");
    click_first(&mut h, "删除画线"); // the line
    assert_eq!(h.app().m.drawings().iter().map(|d| d.id).collect::<Vec<_>>(), [textid]);
    h.click(&tf!("在图表上选中%s", t("文字")));
    assert!(!h.app().m.draw.tree_open);
    assert_eq!(h.app().m.active_cell().draw.sel, textid);
    h.key_with(Modifiers::COMMAND, Key::Z);
    assert_eq!(h.app().m.drawings().len(), 2, "Ctrl+Z did not bring the line back");
    h.key_with(Modifiers::ALT, Key::O);
    assert!(h.app().m.draw.tree_open, "Alt+O did not open it");
    h.click_last(&t("删除指标"));
    assert!(h.app().m.active_cell().indicators.is_empty());
    click_first(&mut h, "删除警报");
    let left = &h.app().m.set.alerts;
    assert!(left.len() == 1 && left[0].symbol == "ETHUSDT", "alerts {left:?}");
    for s in ["还没有指标。顶栏「指标」里添加", "这个品种还没有警报。价格轴上点 ⊕ 添加"] {
        assert!(h.has_text(&t(s)), "no {s}");
    }
    // from the chart's menu too
    h.click(&t("关闭"));
    assert!(!h.app().m.draw.tree_open);
    h.right_click_at(h.xy(400.0, 300.0));
    h.click(&t("对象树…"));
    assert!(h.app().m.draw.tree_open, "the chart's menu did not open it");
}

/// TestAnchoredVWAP, its ninth step: the tree names the average and says
/// where it is now.
#[test]
fn an_anchored_vwap_says_its_latest_average() {
    let mut m = Model::test();
    let bars = m.active_cell().bars.clone();
    m.set_drawings(vec![Drawing { id: 1, kind: "avwap".into(), pts: vec![Point { t: bars[100].t, p: bars[100].c }], ..Default::default() }]);
    m.draw.tree_open = true;
    let h = Harness::with(m);
    let (_, pts) = rb_core::avwap::compute_anchored_vwap(&bars, bars[100].t).unwrap();
    let want = format!("VWAP {}", crate::util::comma_price(&h.app().m, "BTCUSDT", pts.last().unwrap().vwap));
    let words = h.painted();
    assert!(words.contains(&t("锚定 VWAP")) && words.contains(&want), "no {want} in {words:?}");
}
