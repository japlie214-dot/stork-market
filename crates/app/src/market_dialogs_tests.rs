//! news_test.go by the window, the feeds answered by a stub.

use std::sync::Arc;

use parking_lot::Mutex;
use rb_core::{Model, spawn::Spawner};
use rb_lang::{t, tf};
use rb_net::{Response, Stub};

use crate::testing::Harness;

/// The window whose requests are answered by `answer`, held until [`Feed::run`].
struct Feed {
    held: Arc<Mutex<Vec<rb_core::spawn::Work>>>,
    asked: Arc<Mutex<Vec<String>>>,
    rt: tokio::runtime::Runtime,
}

impl Feed {
    fn of(m: &mut Model, answer: impl Fn(&str) -> (u16, &'static str) + Send + Sync + 'static) -> Feed {
        let held = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        m.http = Stub::http(move |r| {
            log.lock().push(r.url.clone());
            let (status, body) = answer(&r.url);
            Ok(Response { status, headers: Vec::new(), body: body.into() })
        });
        Feed { held, asked, rt: tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap() }
    }

    /// Starts holding what is started, leaving what the window started before.
    fn hold(&self, h: &mut Harness) {
        h.app_mut().m.spawner = Spawner::Hold(self.held.clone());
    }

    fn run(&self, h: &mut Harness) {
        h.run();
        for w in std::mem::take(&mut *self.held.lock()) {
            // a stream or a poll never ends on its own
            let _ = self.rt.block_on(async { tokio::time::timeout(std::time::Duration::from_millis(200), w).await });
        }
        h.app_mut().m.drain();
        h.run();
    }

    fn asked(&self, what: &str) -> usize {
        self.asked.lock().iter().filter(|u| u.contains(what)).count()
    }
}

fn yahoo(url: &str) -> (u16, &'static str) {
    let q = url.split("&q=").nth(1).and_then(|r| r.split('&').next()).unwrap_or_default();
    match q {
        "BTC-USD" => (200, r#"{"news":[{"title":"Bitcoin rallies past resistance","publisher":"CoinDesk","link":"https://example.com/btc","providerPublishTime":1700000000},{"title":"dropped: no link","link":"javascript:alert(1)"}]}"#),
        "ETH-USD" => (200, r#"{"news":[{"title":"Ether upgrade lands","publisher":"Decrypt","link":"https://example.com/eth","providerPublishTime":1700000000}]}"#),
        "SOL-USD" => (200, r#"{"news":[{"title":"Solana fees fall","publisher":"Blockworks","link":"https://example.com/sol","providerPublishTime":1700000000}]}"#),
        "BNB-USD" => (200, r#"{"news":[]}"#),
        _ => (503, "down"),
    }
}

/// TestSymbolNewsFollowsTheChart
#[test]
fn symbol_news_follows_the_chart() {
    let mut m = Model::test();
    let feed = Feed::of(&mut m, yahoo);
    let mut h = Harness::with(m);
    feed.hold(&mut h);
    let has = |h: &Harness, s: &str| h.has_text(s) || h.painted().iter().any(|p| p.contains(s));
    h.click(&t("工具"));
    h.click(&t("品种新闻"));
    feed.run(&mut h);
    assert!(h.app().m.news.open);
    assert!(has(&h, "Bitcoin rallies past resistance") && has(&h, "CoinDesk") && !has(&h, "dropped: no link"), "BTC news: {:?}", h.painted());

    let pick = |h: &mut Harness, sym: &str| {
        let name = tf!("切换到 %s", h.app().m.alert_name(sym));
        h.click(&name);
        feed.run(h);
    };
    pick(&mut h, "ETHUSDT");
    assert_eq!(h.app().m.active_cell().symbol, "ETHUSDT");
    assert!(has(&h, "Ether upgrade lands") && !has(&h, "Bitcoin rallies past resistance"), "after ETH: {:?}", h.painted());

    let iv = h.app().m.active_cell().interval.clone();
    h.app_mut().m.open_synced("SOLUSDT", &iv); // as the local API would
    h.app_mut().m.refresh_news(false);
    feed.run(&mut h);
    assert!(has(&h, "Solana fees fall"), "the news did not follow the chart: {:?}", h.painted());

    pick(&mut h, "BNBUSDT");
    let none = tf!("暂时没有 %s 的相关新闻", h.app().m.alert_name("BNBUSDT"));
    assert!(has(&h, &none), "no news for BNB: {:?}", h.painted());
    pick(&mut h, "XRPUSDT");
    assert!(has(&h, &t("新闻加载失败")), "a failing feed: {:?}", h.painted());

    let n = feed.asked("&q=");
    pick(&mut h, "BTCUSDT");
    assert!(feed.asked("&q=") == n && has(&h, "Bitcoin rallies past resistance"), "BTC's news was fetched again");
}

const CALENDAR: &str = r#"[
{"title":"Non-Farm Employment Change","country":"USD","date":"2026-12-18T08:30:00-05:00","impact":"High","forecast":"180K","previous":"150K"},
{"title":"German ZEW Economic Sentiment","country":"EUR","date":"2026-12-15T05:00:00-05:00","impact":"Medium","forecast":"7.1","previous":"6.8"},
{"title":"Crude Oil Inventories","country":"USD","date":"2026-12-16T10:30:00-05:00","impact":"Low","forecast":"-1.2M","previous":"0.8M"},
{"title":"BOJ Policy Rate","country":"JPY","date":"2026-12-17T22:00:00-05:00","impact":"High","actual":"0.50%","forecast":"0.50%","previous":"0.25%"},
{"title":"no date","country":"USD","date":"tomorrow","impact":"High"}
]"#;

/// TestEconomicCalendarFilters
#[test]
fn the_economic_calendar_filters() {
    let mut m = Model::test();
    m.set.chart.zone = "America/New_York".into(); // the days, whatever the machine's zone
    let feed = Feed::of(&mut m, |_| (200, CALENDAR));
    let mut h = Harness::with(m);
    feed.hold(&mut h);
    h.click(&t("工具"));
    h.click(&t("财经日历"));
    feed.run(&mut h);
    assert!(h.app().m.cal.open);
    let all = ["Non-Farm Employment Change", "German ZEW Economic Sentiment", "Crude Oil Inventories", "BOJ Policy Rate"];
    let shows = |h: &Harness, want: &[&str]| {
        for title in all {
            assert_eq!(h.has_text(title), want.contains(&title), "want {want:?} shown");
        }
    };
    shows(&h, &all);
    assert!(!h.has_text("no date") && h.has_text("实际 0.50% · 预期 0.50% · 前值 0.25%") && h.has("高"), "events: {:?}", h.painted());
    for day in ["周二 2026-12-15", "周三 2026-12-16", "周四 2026-12-17", "周五 2026-12-18"] {
        assert!(h.has_text(day), "no heading {day}: {:?}", h.painted());
    }
    h.click(&t("高重要性"));
    shows(&h, &["Non-Farm Employment Change", "BOJ Policy Rate"]);
    h.click("USD");
    shows(&h, &["Non-Farm Employment Change"]);
    h.click_last(&t("全部"));
    shows(&h, &["Non-Farm Employment Change", "Crude Oil Inventories"]);
    h.click(&t("全部货币"));
    shows(&h, &all);

    let mut m = Model::test();
    let feed = Feed::of(&mut m, |_| (429, "down"));
    let mut h = Harness::with(m);
    feed.hold(&mut h);
    h.app_mut().m.open_calendar();
    feed.run(&mut h);
    assert!(h.has_text(&t("财经日历加载失败")), "a failing feed: {:?}", h.painted());
}
