//! twelve_app_test.go: the settings' part. TestFeedBadge is with the chart's
//! status.

use rb_core::{Model, settings::load_settings, spawn::Spawner, twelve::TwelveSettings};
use rb_lang::t;
use rb_net::{Http, Response, Stub};

use super::Reload;
use crate::testing::Harness;

/// A stand-in Twelve Data that knows one key, my-key.
fn fake_twelve() -> Model {
    let mut m = Model::test();
    let stub = Stub::new(|r| {
        Ok(if !r.url.contains("apikey=my-key") {
            Response::status(401, r#"{"code":401,"message":"**apikey** parameter is incorrect","status":"error"}"#)
        } else {
            Response::ok(r#"{"current_usage":1,"plan_limit":8,"daily_usage":12,"plan_daily_limit":800,"plan_category":"basic"}"#)
        })
    });
    m.twelve.http = Http::new(stub);
    m.twelve.base = "https://twelve.test".into();
    m
}

/// Clicks 测试连接 and lets its answer in.
fn test_key(h: &mut Harness, want: &str) {
    h.click(&t("测试连接"));
    for _ in 0..200 {
        h.run();
        if h.has_text(want) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("no word {want:?}: {:?}", h.app().m.twelve_check);
}

#[test]
fn twelve_data_settings() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut m = fake_twelve();
    m.file = dir.path().join("settings.json");
    m.spawner = Spawner::Tokio(rt.handle().clone());
    let mut h = Harness::with(m);
    let open = |h: &mut Harness| {
        h.click(&t("图表设置"));
        h.click(&t("数据源"));
        h.wheel_at(egui::pos2(660.0, 450.0), -30.0);
        h.run();
    };
    open(&mut h);
    h.click(&t("Twelve Data API Key"));
    h.type_text("wrong");
    h.run();
    test_key(&mut h, &rb_core::app::err_text(&rb_market::TwelveError::Key.into()));
    h.app_mut().m.set.twelve_data.key = "my-key".into(); // as typed over it
    test_key(&mut h, "已连接 · basic 套餐 · 今天用了 12 / 800 次");
    h.click(&t("确认"));
    assert!(h.app().m.set.twelve_data.key().is_empty(), "used with 优先 off");

    h.app_mut().settings_ui.reload = None;
    open(&mut h);
    h.click(&t("优先用于外汇与延迟市场"));
    h.click(&t("确认"));
    let set = h.app().m.set.twelve_data.clone();
    assert_eq!(set.key(), "my-key");
    assert!(matches!(h.app().settings_ui.reload, Some(Reload::Same)), "the window does not start over");
    h.app_mut().m.twelve.key = set.key(); // as the window starting over reads it
    let m = &h.app().m;
    for (sym, served) in [("FX:EURUSD", true), ("XETR:SAP", true), ("TSE:7203", true), ("CME:NQ", false), ("US:AAPL", false), ("BTCUSDT", false)] {
        assert_eq!(m.twelve_serves(sym), served, "{sym}");
    }
    let (source, _, profile) = m.kline_profile("XETR:SAP");
    assert_eq!((source.as_str(), profile.as_str()), ("TwelveData", "user-key"));
    assert!(m.feed_key("XETR:SAP", "1h").ends_with(" twelve"));
    assert_eq!(m.feed_meta("XETR:SAP"), rb_market::TWELVE_META);
    let saved = load_settings(&m.file, None).twelve_data;
    assert_eq!(saved, TwelveSettings { key: "my-key".into(), first: true });

    open(&mut h);
    h.app_mut().m.set.twelve_data.key = "other".into();
    h.click(&t("取消"));
    assert_eq!(h.app().m.set.twelve_data.key, "my-key");
}

/// The key is this machine's alone: an export leaves it out, and an import
/// keeps the key the machine has, used as the setup prefers.
#[test]
fn twelve_data_key_stays_on_the_machine() {
    let mut a = Model::test();
    a.set.twelve_data = TwelveSettings { key: "a-twelve-key".into(), first: true };
    let data = a.bundle().unwrap();
    assert!(!String::from_utf8_lossy(&data).contains("a-twelve-key"));
    let dir = tempfile::tempdir().unwrap();
    let mut b = Model::test();
    b.custom.dir = Some(dir.path().to_path_buf());
    b.set.twelve_data = TwelveSettings { key: "b-twelve-key".into(), first: false };
    let taken = b.take_bundle(&data).unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, taken).unwrap();
    let got = load_settings(&file, None).twelve_data;
    assert_eq!(got, TwelveSettings { key: "b-twelve-key".into(), first: true });
    assert_eq!(got.key(), "b-twelve-key");
    b.twelve.key = got.key();
    assert!(b.twelve_serves("FX:EURUSD"));
}

/// TestFeedBadge: the badge beside the chart's status says how its prices
/// come, and its tooltip names the source and why (#136).
#[test]
fn feed_badge() {
    for (sym, badge, tip) in [
        ("BTCUSDT", "实时", "实时行情，来自 Binance"),
        ("SSE:600795", "实时", "实时行情，来自 自动（东方财富 / 腾讯 / 通达信）"),
        ("SHFE:au", "实时", "实时行情，来自 信易科技（天勤）"),
        ("CME:NQ", "延迟 10 分钟", "行情来自 Yahoo Finance，延迟 10 分钟：CME 期货的免费行情都晚到，价格是交易所的真实成交"),
        ("XETR:SAP", "延迟 15 分钟", "行情来自 Yahoo Finance，延迟 15 分钟：Xetra股票的免费行情都晚到，价格是交易所的真实成交。在「设置 › 数据源」填上 Twelve Data API Key 可以换成实时行情"),
        ("TSE:7203", "延迟 20 分钟", "行情来自 Yahoo Finance，延迟 20 分钟：东京证券交易所股票的免费行情都晚到，价格是交易所的真实成交。在「设置 › 数据源」填上 Twelve Data API Key 可以换成实时行情"),
    ] {
        let mut h = Harness::new();
        h.app_mut().m.open_synced(sym, "1h");
        let c = h.app_mut().m.c_mut().unwrap();
        (c.stream, c.loading, c.err) = (rb_core::cell::LIVE, false, String::new());
        h.run();
        assert!(h.has_text(badge), "{sym}: no badge {badge:?}");
        assert!(badge == "实时" || !h.has_text("实时"), "{sym}");
        assert_eq!(h.app().m.feed_tip(sym), tip, "{sym}");
    }
}
