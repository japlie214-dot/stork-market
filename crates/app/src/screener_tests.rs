//! screener_test.go by the window, the markets' bars answered by a stub.

use std::{sync::Arc, time::Duration};

use parking_lot::Mutex;
use rb_core::{Model, screener::ScreenerPrefs, settings::load_settings, spawn::Spawner};
use rb_lang::{t, tf};
use rb_market::Bar;
use rb_net::{Response, Stub};

use crate::testing::Harness;

const WATCH: [&str; 6] = ["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT", "ADAUSDT"];

/// Hourly bars whose closes move by `step(i)` each.
fn bars(start: f64, last_vol: f64, step: impl Fn(usize) -> f64) -> Vec<Bar> {
    let mut p = start;
    let mut prev = start;
    (0..90)
        .map(|i| {
            p *= step(i);
            let o = if i > 0 { prev } else { p };
            prev = p;
            let v = if i == 89 { last_vol } else { 100.0 };
            Bar { t: 1_700_000_000_000 + i as i64 * 3_600_000, o, h: f64::max(o, p) * 1.003, l: f64::min(o, p) * 0.997, c: p, v, ..Default::default() }
        })
        .collect()
}

fn flat(i: usize) -> f64 {
    if i % 2 == 0 { 1.002 } else { 0.998 }
}

fn dataset(sym: &str) -> Vec<Bar> {
    match sym {
        "BTCUSDT" => bars(82000.0, 260.0, |i| if i % 2 == 1 { 1.0090 } else { 0.9947 }),
        "ETHUSDT" => bars(3100.0, 100.0, |i| if i < 60 { 1.001 } else if i < 86 { 0.994 } else { 1.022 }),
        "SOLUSDT" => bars(185.0, 100.0, |i| if i < 72 { flat(i) } else { 0.982 }),
        "BNBUSDT" => bars(640.0, 190.0, |i| if i < 72 { flat(i) } else { 1.018 }),
        "XRPUSDT" => bars(2.4, 110.0, |i| if i % 2 == 1 { 0.991 } else { 1.0053 }),
        _ => bars(0.85, 100.0, |i| 1.0 + 0.001 * (i as f64 * 0.7).cos()),
    }
}

/// The window whose klines a stub answers, the work held until [`Scan::run`].
struct Scan {
    held: Arc<Mutex<Vec<rb_core::spawn::Work>>>,
    asked: Arc<Mutex<Vec<String>>>,
    rt: tokio::runtime::Runtime,
}

impl Scan {
    fn model() -> (Model, Scan) {
        let mut m = Model::test();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let http = Stub::http(move |r| {
            let sym = r.url.split("symbol=").nth(1).and_then(|s| s.split('&').next()).unwrap_or_default().to_string();
            if !r.url.contains("klines") {
                return Ok(Response { status: 404, headers: Vec::new(), body: Vec::new() });
            }
            log.lock().push(sym.clone());
            let rows: Vec<String> = dataset(&sym).iter().map(|b| format!(r#"[{},"{}","{}","{}","{}","{}",{},"0",0,"0","0","0"]"#, b.t, b.o, b.h, b.l, b.c, b.v, b.t + 3_599_999)).collect();
            Ok(Response { status: 200, headers: Vec::new(), body: format!("[{}]", rows.join(",")).into_bytes() })
        });
        m.http = http.clone();
        m.bin = rb_market::Binance::new(http);
        m.set.draw_tools = false;
        m.set.watch = WATCH.map(String::from).to_vec();
        m.c_mut().unwrap().bars = Arc::new(dataset("BTCUSDT"));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        (m, Scan { held: Arc::default(), asked, rt })
    }

    fn window(m: Model, scan: &Scan) -> Harness {
        let mut h = Harness::with(m);
        h.app_mut().m.spawner = Spawner::Hold(scan.held.clone());
        h
    }

    fn run(&self, h: &mut Harness) {
        h.run();
        for w in std::mem::take(&mut *self.held.lock()) {
            // a stream or a poll never ends on its own
            let _ = self.rt.block_on(async { tokio::time::timeout(Duration::from_millis(200), w).await });
        }
        h.app_mut().m.drain();
        h.run();
    }
}

fn open_from_tools(h: &mut Harness, scan: &Scan) {
    h.click(&t("工具"));
    h.click(&t("技术扫描器"));
    scan.run(h);
}

fn visible(h: &Harness) -> Vec<String> {
    h.app().m.screener_visible_rows().into_iter().map(|r| r.symbol).collect()
}

/// TestScreenerUI, and TestScreenerParallelAndStaleGen's counts.
#[test]
fn the_screener_scans_filters_sorts_and_opens_a_market() {
    let (m, scan) = Scan::model();
    let mut h = Scan::window(m, &scan);
    open_from_tools(&mut h, &scan);
    assert!(h.app().m.screener.open);
    // the chart's own market is read from its bars, the rest asked for
    assert_eq!(scan.asked.lock().len(), 5, "{:?}", scan.asked.lock());
    assert!(h.app().m.screener.rows.iter().all(|r| r.ready && !r.loading && r.err.is_empty()), "{:?}", h.app().m.screener.rows);
    let says = |h: &Harness, s: &str| h.has_text(s) || h.painted().iter().any(|p| p.contains(s));
    let scanned = tf!("已扫描 %d/%d", 6, 6);
    for want in ["技术扫描器", "5m", "15m", "1h", "4h", "1d", "刷新", "全部", "超卖 RSI<30", "超买 RSI>70", "放量 >1.5x", "品种", "最新价", "涨跌", "RSI(14)", "MACD", "EMA 趋势", "量比", "综合评级", "金叉", "多头排列", "空头排列"] {
        assert!(says(&h, &t(want)), "no {want}: {:?}", h.painted());
    }
    assert!(says(&h, &scanned) && says(&h, "2.6x"), "{:?}", h.painted());

    h.click(&t("买入"));
    assert!(!visible(&h).is_empty() && h.app().m.screener_visible_rows().iter().all(|r| r.rating >= rb_core::screener::ScreenerRating::Buy));
    h.click(&t("超卖 RSI<30"));
    assert_eq!(visible(&h), ["SOLUSDT"]);
    h.click(&t("放量 >1.5x"));
    let rows = h.app().m.screener_visible_rows();
    assert!(rows.len() == 2 && rows.iter().all(|r| r.rvol >= 1.5), "{rows:?}");
    h.click_last(&t("全部"));
    assert_eq!(visible(&h).len(), 6);

    let prefs = |h: &Harness| h.app().m.set.screener.clone();
    h.click("RSI(14)");
    assert!(prefs(&h).sort_col == "rsi" && prefs(&h).sort_desc);
    assert_eq!(visible(&h)[0], "BNBUSDT");
    h.click("RSI(14)");
    assert!(!prefs(&h).sort_desc);
    assert_eq!(visible(&h)[0], "SOLUSDT");
    h.click(&t("综合评级"));
    assert!(prefs(&h).sort_col == "rating" && prefs(&h).sort_desc);

    h.click("4h");
    scan.run(&mut h);
    assert_eq!(prefs(&h).interval, "4h");
    h.click(&tf!("切换到 %s", "ETH/USDT"));
    let c = h.app().m.active_cell();
    assert!(!h.app().m.screener.open && c.symbol == "ETHUSDT" && c.interval == "4h", "{} {}", c.symbol, c.interval);
    h.key_with(egui::Modifiers::ALT, egui::Key::S);
    assert!(h.app().m.screener.open && !h.app().m.screener.rows.is_empty());
    h.click_last(&t("关闭"));
    assert!(!h.app().m.screener.open && h.app().m.screener.rows.is_empty(), "closed, the rows are dropped");

    // an answer for a scan since closed is dropped
    h.app_mut().m.open_screener();
    h.app_mut().m.close_screener();
    scan.run(&mut h);
    assert!(h.app().m.screener.rows.is_empty());
}

/// The screener's words in English.
#[test]
fn the_screener_shows_no_chinese_in_english() {
    let _lang = rb_lang::scoped("en");
    let (m, scan) = Scan::model();
    let mut h = Scan::window(m, &scan);
    h.click("Tools");
    h.click("Technical screener");
    scan.run(&mut h);
    for s in h.painted() {
        assert!(!s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "English showed {s:?}");
    }
    for want in ["Technical screener", "Scanned 6/6", "Uptrend", "Downtrend", "Oversold RSI<30", "High vol >1.5x"] {
        assert!(h.has_text(want) || h.painted().iter().any(|s| s.contains(want)), "no {want}: {:?}", h.painted());
    }
}

/// TestScreenerKeepsChoices
#[test]
fn the_screener_opens_again_on_what_was_picked() {
    let dir = std::env::temp_dir().join(format!("rustbar-screener-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.json");
    let (mut m, scan) = Scan::model();
    m.file = file.clone();
    let mut h = Scan::window(m, &scan);
    open_from_tools(&mut h, &scan);
    h.click("4h");
    scan.run(&mut h);
    h.click(&t("超卖 RSI<30"));
    h.click("RSI(14)");
    let want = ScreenerPrefs { interval: "4h".into(), filter: "oversold".into(), sort_col: "rsi".into(), sort_desc: true };
    let saved = load_settings(&file, None).screener;
    assert_eq!(saved, want);

    let (mut m, scan) = Scan::model();
    m.set.screener = saved;
    let mut h = Scan::window(m, &scan);
    open_from_tools(&mut h, &scan);
    assert_eq!(h.app().m.set.screener, want);
    assert_eq!(visible(&h), ["SOLUSDT"]);
    let _ = std::fs::remove_dir_all(dir);
}
