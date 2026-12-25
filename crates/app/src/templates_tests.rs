//! workspace_test.go: indicator templates.

use rb_core::{Model, settings::load_settings};
use rb_lang::{t, tf};

use crate::testing::Harness;

/// TestIndicatorTemplate: 存为模板 keeps the chart's indicators by name; a
/// click on the template puts them all back as they were set, the + adds them
/// after the chart's own, and the file keeps the template.
#[test]
fn a_template_keeps_and_puts_back_the_indicators() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = Model::test();
    m.file = file.clone();
    m.add_indicator("ma");
    m.add_indicator("macd");
    m.c_mut().unwrap().indicators[0].params[0] = 33.0;
    let mut h = Harness::with(m);
    h.click(&t("指标模板"));
    h.click(&t("把图上的指标存为模板"));
    h.click(&t("保存"));
    let tps = &h.app().m.set.templates;
    assert_eq!((tps.len(), tps[0].name.as_str()), (1, "MA + MACD"));
    let ids: Vec<i64> = h.app().m.active_cell().indicators.iter().map(|i| i.id).collect();
    for id in ids {
        h.app_mut().m.remove_indicator(id);
    }
    h.run();
    h.click(&tf!("套用模板 %s", "MA + MACD"));
    let ind = &h.app().m.active_cell().indicators;
    assert_eq!(ind.len(), 2);
    assert_eq!((ind[0].kind.as_str(), ind[0].params[0], ind[1].kind.as_str()), ("ma", 33.0, "macd"));
    h.app_mut().m.c_mut().unwrap().indicators[0].params[0] = 7.0;
    assert_eq!(h.app().m.set.templates[0].indicators[0].params[0], 33.0, "the chart shares its indicators with the template");
    let s = load_settings(&file, None);
    assert_eq!((s.templates.len(), s.templates[0].indicators.len()), (1, 2));
    h.click(&tf!("追加模板 %s", "MA + MACD"));
    let ind = &h.app().m.active_cell().indicators;
    assert_eq!(ind.len(), 4);
    assert_eq!((ind[0].params[0], ind[2].params[0]), (7.0, 33.0));
    let mut ids: Vec<i64> = ind.iter().map(|i| i.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "indicators share ids");
    h.click(&tf!("删除模板 %s", "MA + MACD"));
    assert!(h.app().m.set.templates.is_empty());
}
