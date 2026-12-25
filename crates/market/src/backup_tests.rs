//! backup_test.go, against stubbed Sina, Naver and Cboe. (The cancelled
//! request is in yahoo_tests.rs.)

use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeZone;
use rb_net::{Response, Stub};

use super::*;
use crate::yahoo::YahooRest;

fn backup(answer: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Backup {
    Backup::new(Stub::http(move |r| Ok(answer(r))))
}

fn ok(body: &str) -> Response {
    Response::ok(body.to_owned())
}

fn ids(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn open_times(bars: &[Bar], loc: Tz) -> Vec<String> {
    bars.iter().map(|b| local(loc, b.t).format("%m-%d %H:%M").to_string()).collect()
}

fn at_ms(tz: Tz, y: i32, m: u32, d: u32, h: u32, mi: u32) -> i64 {
    tz.with_ymd_and_hms(y, m, d, h, mi, 0).earliest().expect("time").timestamp_millis()
}

#[test]
fn backup_market_mapping() {
    for id in ["US:AAPL", "CME:NQ", "CME:ES", "FX:EURUSD", "KRX:000660", "TSE:7203", "CBOE:VIX", "TVC:NI225"] {
        assert!(market_of(id).is_some(), "{id} has no backup source");
    }
    // Micro contracts really are different products.
    for id in ["CME:MNQ", "CME:MES", "CME:MGC", "SSE:000001"] {
        assert!(!Backup::default().has(id), "{id} should have no backup source");
    }
}

fn assert_quotes(got: &[Ticker], want: &[(&str, f64, f64)]) {
    assert_eq!(got.len(), want.len(), "{got:?}");
    for q in got {
        let w = want.iter().find(|w| w.0 == q.symbol).expect("a symbol asked");
        assert_eq!((q.open, q.last), (w.1, w.2), "{}", q.symbol);
    }
}

#[tokio::test]
async fn backup_quotes_sina() {
    let b = backup(|r| {
        assert!(r.url.starts_with("https://hq.sinajs.cn/list="), "unexpected quote URL {}", r.url);
        assert_eq!(r.get_header("Referer"), Some(SINA_REF), "Sina needs its Referer");
        let mut us = [""; 27];
        (us[0], us[1], us[26]) = ("苹果", "345.8700", "346.8500");
        let s = format!(
            "var hq_str_gb_aapl=\"{}\";\n{}\n{}",
            us.join(","),
            r#"var hq_str_hf_NQ="26771.920,,26784.500,26786.250,27120.000,26621.500,12:52:19,26937.750,26923.750,0,1,1,2026-12-07,纳斯达克指数期货,0";"#,
            r#"var hq_str_fx_seurusd="12:52:10,1.081900,1.082000,1.082600,21,1.081500,1.083500,1.081400,1.081900,欧元兑美元即期汇率,-0.060000,-0.000700,0.001942,,1.207800,1.079100,,2026-12-07";"#,
        );
        Response::ok(encoding_rs::GBK.encode(&s).0.into_owned())
    });
    let got = b.quotes(&ids(&["US:AAPL", "CME:NQ", "FX:EURUSD"])).await.unwrap();
    assert_quotes(&got, &[("US:AAPL", 346.85, 345.87), ("CME:NQ", 26937.75, 26771.92), ("FX:EURUSD", 1.0826, 1.0819)]);
}

#[tokio::test]
async fn backup_quotes_naver() {
    let b = backup(|r| {
        if r.url.contains("worldstock") && !r.url.contains("/index/") {
            ok(r#"{"datas":[{"reutersCode":"7203.T","closePrice":"3,506.0","compareToPreviousClosePrice":"32.0"}]}"#)
        } else if r.url.contains("domestic") {
            ok(r#"{"datas":[{"itemCode":"000660","closePrice":"1,245,000","compareToPreviousClosePrice":"-8,000"}]}"#)
        } else if r.url.contains("/index/") {
            ok(r#"{"closePrice":"21.67","compareToPreviousClosePrice":"3.21"}"#)
        } else {
            panic!("unexpected Naver URL {}", r.url)
        }
    });
    let got = b.quotes(&ids(&["TSE:7203", "KRX:000660", "CBOE:VIX"])).await.unwrap();
    assert_quotes(&got, &[("TSE:7203", 3474., 3506.), ("KRX:000660", 1253000., 1245000.), ("CBOE:VIX", 18.46, 21.67)]);
}

#[tokio::test]
async fn backup_us_minute_bars() {
    let b = backup(|r| {
        if r.url.contains("reinstatement/AAPL_qfq.js") {
            return ok(r#"var AAPL_qfq= {"data":[{"d":"2026-11-12","f":"1","c":"0"}]};"#);
        }
        assert!(r.url.contains("US_MinKService.getMinK") && r.url.contains("type=60"), "unexpected Sina URL {}", r.url);
        ok(concat!(
            "/*<script>location.href='//sina.com';</script>*/\n",
            r#"var _x=([{"d":"2026-12-04 15:30:00","o":"344.595","h":"346.750","l":"344.490","c":"345.690","v":"3740597"},"#,
            r#"{"d":"2026-12-04 16:00:00","o":"345.700","h":"346.000","l":"345.000","c":"345.870","v":"100"}]);"#
        ))
    });
    let bars = b.klines("US:AAPL", "1h", 0, 2).await.unwrap();
    assert_eq!(bars.len(), 2, "{bars:?}");
    // Sina stamps a bar at its end: the day's last, of half an hour, at 16:00.
    assert_eq!((bars[1].t, bars[1].c, bars[1].v), (at_ms(NEW_YORK, 2026, 12, 4, 15, 30), 345.87, 100.0));
}

fn sina(rows: &[&str]) -> String {
    let rows: Vec<String> = rows.iter().map(|d| format!(r#"{{"d":"{d}","o":"10","h":"12","l":"9","c":"11","v":"5"}}"#)).collect();
    format!("var _x=([{}]);", rows.join(","))
}

fn naver(rows: &[&str]) -> String {
    let rows: Vec<String> = rows
        .iter()
        .map(|d| format!(r#"{{"localDate":"{d}","openPrice":10,"highPrice":12,"lowPrice":9,"closePrice":11,"accumulatedTradingVolume":5}}"#))
        .collect();
    format!("[{}]", rows.join(","))
}

// The backup's bars open when Yahoo's do, or the cache keeps a period twice.
// The times wanted are those Yahoo answered on 2026-12-23.
#[tokio::test]
async fn backup_opens_as_yahoo() {
    let us_days = ["2026-12-18", "2026-12-21", "2026-12-22", "2026-12-23"];
    let naver_days = ["20261218", "20261221", "20261222", "20261223"];
    let us_hours = [
        "2026-12-21 10:30:00", "2026-12-21 11:30:00", "2026-12-21 12:30:00", "2026-12-21 13:30:00",
        "2026-12-21 14:30:00", "2026-12-21 15:30:00", "2026-12-21 16:00:00",
    ];
    let us_halves = ["2026-12-21 10:00:00", "2026-12-21 10:30:00", "2026-12-21 11:00:00"];
    // Beijing time, 13 hours on from New York.
    let nq_hours = ["2026-12-22 05:00:00", "2026-12-22 08:00:00", "2026-12-22 09:00:00", "2026-12-22 12:00:00", "2026-12-22 13:00:00"];
    let nq_quarters = ["2026-12-21 22:30:00", "2026-12-21 22:45:00", "2026-12-21 23:30:00", "2026-12-21 23:45:00"];
    let days = ["12-18 09:30", "12-21 09:30", "12-22 09:30", "12-23 09:30"];
    let asia = ["12-18 09:00", "12-21 09:00", "12-22 09:00", "12-23 09:00"];
    let plain = (false, false);
    let (rth, eth) = ((true, false), (false, true));
    let cases: [(&str, &str, &str, (bool, bool), String, Tz, &[&str]); 14] = [
        ("US days", "US:MU", "1d", plain, sina(&us_days), NEW_YORK, &days),
        ("Tokyo", "TSE:7203", "1d", plain, naver(&naver_days), TOKYO, &asia),
        ("Seoul", "KRX:005930", "1d", plain, naver(&naver_days), SEOUL, &asia),
        ("Nikkei", "TVC:NI225", "1d", plain, naver(&naver_days), TOKYO, &asia),
        ("VIX", "CBOE:VIX", "1d", plain, naver(&naver_days), NEW_YORK, &["12-18 03:00", "12-21 03:00", "12-22 03:00", "12-23 03:00"]),
        ("two days", "US:MU", "2d", plain, sina(&us_days), NEW_YORK, &["12-18 09:30", "12-22 09:30"]),
        ("US weeks", "US:MU", "1w", plain, sina(&us_days), NEW_YORK, &["12-14 00:00", "12-21 00:00"]),
        ("US months", "US:MU", "1M", plain, sina(&["2026-10-30", "2026-11-02", "2026-11-30", "2026-12-01"]), NEW_YORK, &["10-01 00:00", "11-01 00:00", "12-01 00:00"]),
        ("VIX weeks", "CBOE:VIX", "1w", plain, naver(&naver_days), NEW_YORK, &["12-14 01:00", "12-21 01:00"]),
        ("US hours", "US:MU", "1h", plain, sina(&us_hours), NEW_YORK, &["12-21 09:30", "12-21 10:30", "12-21 11:30", "12-21 12:30", "12-21 13:30", "12-21 14:30", "12-21 15:30"]),
        ("US 4 hours", "US:MU", "4h", plain, sina(&us_hours), NEW_YORK, &["12-21 09:30", "12-21 13:30"]),
        ("US hours, extended", "US:MU", "1h", eth, sina(&us_halves), NEW_YORK, &["12-21 09:00", "12-21 10:00"]),
        ("NQ 4 hours", "CME:NQ", "4h", plain, sina(&nq_hours), NEW_YORK, &["12-21 14:00", "12-21 18:00", "12-21 22:00"]),
        ("NQ hours, regular", "CME:NQ", "1h", rth, sina(&nq_quarters), NEW_YORK, &["12-21 09:30", "12-21 10:30"]),
    ];
    for (name, id, iv, (rth, eth), body, loc, want) in cases {
        let mut b = backup(move |r| {
            if r.url.contains("reinstatement/") {
                return ok(r#"var MU_qfq= {"data":[{"d":"2020-01-02","f":"1","c":"0"}]};"#);
            }
            ok(&body)
        });
        (b.rth, b.eth) = (rth, eth);
        let bars = b.klines(id, iv, 0, 100).await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert_eq!(open_times(&bars, loc), want, "{name}");
    }
}

// The VIX's days from Cboe's CSV, when Naver is down, open when Yahoo's do too.
#[tokio::test]
async fn backup_cboe_days_open_as_yahoo() {
    let b = backup(|r| {
        if r.host() != "cdn.cboe.com" {
            return Response::status(503, "");
        }
        ok("DATE,OPEN,HIGH,LOW,CLOSE\n07/06/2026,17,18,16,17.5\n12/21/2026,17.74,17.94,16.85,17\n")
    });
    let bars = b.klines("CBOE:VIX", "1d", 0, 10).await.unwrap();
    assert_eq!(open_times(&bars, NEW_YORK), ["07-06 03:00", "12-21 03:00"]);
}

// A chart's own hours reach the backup: with the extended hours on, an hour
// opens on the hour there too.
#[tokio::test]
async fn yahoo_backup_keeps_the_hours() {
    let http = Stub::http(|r| {
        Ok(if r.host().contains("yahoo") {
            Response::status(429, "")
        } else if r.url.contains("reinstatement/") {
            Response::status(404, "")
        } else {
            ok(r#"var _x=([{"d":"2026-12-21 10:30:00","o":"10","h":"12","l":"9","c":"11","v":"5"}]);"#)
        })
    });
    let y = Yahoo { eth: true, ..Yahoo::new(http) };
    let bars = y.klines("US:MU", "1h", 0, 10).await.unwrap();
    assert_eq!(open_times(&bars, NEW_YORK), ["12-21 10:00"]);
}

// Only a period held twice is a repeat, not a day opening at an odd time.
#[test]
fn yahoo_repeats() {
    let at = |loc: Tz, times: &[&str]| -> Vec<Bar> {
        times
            .iter()
            .map(|s| Bar { t: local_ms(loc, NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time")), ..Default::default() })
            .collect()
    };
    let cases: [(&str, &str, &str, bool, Vec<Bar>, bool); 9] = [
        ("a day twice", "TSE:7203", "1d", false, at(TOKYO, &["2026-12-21 09:00", "2026-12-22 00:00", "2026-12-22 09:00"]), true),
        ("odd opens", "CME:NQ", "1d", false, at(NEW_YORK, &["2026-11-25 00:00", "2026-11-26 09:30", "2026-11-27 00:00"]), false),
        ("an afternoon's open", "US:MU", "1d", false, at(NEW_YORK, &["2026-12-21 13:00", "2026-12-22 09:30"]), false),
        ("days for weeks", "US:MU", "1w", false, at(NEW_YORK, &["2026-12-21 09:30", "2026-12-22 09:30"]), true),
        ("weeks", "CBOE:VIX", "1w", false, at(NEW_YORK, &["2026-12-14 01:00", "2026-12-21 01:00"]), false),
        ("two days twice", "US:MU", "2d", false, at(NEW_YORK, &["2026-12-22 00:00", "2026-12-22 09:30"]), true),
        ("an hour twice", "US:MU", "1h", false, at(NEW_YORK, &["2026-12-22 09:30", "2026-12-22 10:00", "2026-12-22 10:30"]), true),
        ("hours", "US:MU", "1h", false, at(NEW_YORK, &["2026-12-21 15:30", "2026-12-22 09:30", "2026-12-22 10:30"]), false),
        ("extended hours", "US:MU", "1h", true, at(NEW_YORK, &["2026-12-22 08:00", "2026-12-22 09:00", "2026-12-22 10:00"]), false),
    ];
    for (name, id, iv, eth, bars, want) in cases {
        let y = Yahoo { eth, ..Default::default() };
        assert_eq!(y.repeats(id, iv, &bars), want, "{name}");
    }
}

// The bar still trading keeps moving while the backup streams it.
#[tokio::test(start_paused = true)]
async fn backup_stream_updates_the_newest_bar() {
    let asked = AtomicUsize::new(0);
    let mut b = backup(move |r| {
        if r.url.contains("reinstatement/") {
            return Response::status(404, "");
        }
        let n = asked.fetch_add(1, Ordering::Relaxed) + 1;
        ok(&format!(r#"var _x=([{{"d":"2026-12-22","o":"10","h":"20","l":"9","c":"{}","v":"5"}}]);"#, 10 + n))
    });
    b.every = Duration::from_millis(1);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut push = move |bar: Bar, _: bool, _: i64| {
        let _ = tx.send(bar.c);
    };
    let mut closes = Vec::new();
    tokio::select! {
        r = b.stream("US:MU", "1d", &mut push) => panic!("the stream ended: {r:?}"),
        () = async {
            while closes.len() < 3 {
                closes.push(rx.recv().await.expect("a close"));
            }
        } => {}
    }
    assert_eq!(closes, [11., 12., 13.], "the newest bar's price each time");
}

// Sina's daily lines are raw prices; the backup puts them on the qfq basis.
#[tokio::test]
async fn backup_us_days_apply_qfq() {
    let b = backup(|r| {
        if r.url.contains("reinstatement/AAPL_qfq.js") {
            return ok(r#"var AAPL_qfq= {"data":[{"d":"2026-11-12","f":"1","c":"0"},{"d":"2026-08-10","f":"1","c":"-0.27"}]};"#);
        }
        assert!(r.url.contains("US_MinKService.getDailyK"), "unexpected Sina URL {}", r.url);
        ok(concat!(
            r#"var _x=([{"d":"2026-08-01","o":"100","h":"110","l":"90","c":"105","v":"500"},"#,
            r#"{"d":"2026-12-04","o":"100","h":"110","l":"90","c":"105","v":"1000"}]);"#
        ))
    });
    let bars = b.klines("US:AAPL", "1d", 0, 2).await.unwrap();
    assert_eq!(bars.len(), 2, "{bars:?}");
    assert_eq!((bars[0].c, bars[0].o, bars[0].h, bars[0].l), (104.73, 99.73, 109.73, 89.73), "old bar not adjusted");
    assert_eq!((bars[1].c, bars[1].v), (105., 1000.), "latest bar changed");
}

// Sina dates its days; Yahoo's open at 9:30 New York time.
#[tokio::test]
async fn backup_us_days_open_at_930() {
    let b = backup(|r| {
        if r.url.contains("reinstatement/") {
            return ok(r#"var MU_qfq= {"data":[{"d":"2026-01-02","f":"1","c":"0"}]};"#);
        }
        ok(concat!(
            r#"var _x=([{"d":"2026-10-30","o":"100","h":"110","l":"90","c":"105","v":"500"},"#,
            r#"{"d":"2026-12-18","o":"100","h":"110","l":"90","c":"105","v":"1000"}]);"#
        ))
    });
    let bars = b.klines("US:MU", "1d", 0, 2).await.unwrap();
    // Summer time and winter time: 13:30 and 14:30 UTC.
    let want = [at_ms(chrono_tz::UTC, 2026, 10, 30, 13, 30), at_ms(chrono_tz::UTC, 2026, 12, 18, 14, 30)];
    assert_eq!(bars.iter().map(|b| b.t).collect::<Vec<_>>(), want);
}

#[tokio::test]
async fn backup_future_grouping() {
    let b = backup(|r| {
        assert!(r.url.contains("GlobalService.getMink") && r.url.contains("symbol=NQ"), "unexpected Sina URL {}", r.url);
        assert!(r.url.contains("type=60"), "a 2h chart should be built from hourly bars, got {}", r.url);
        // Sina stamps the end; shifted back these open inside one 2-hour bucket.
        ok(concat!(
            r#"var _x=([{"d":"2026-12-07 14:00:00","o":"100","h":"110","l":"90","c":"105","v":"0"},"#,
            r#"{"d":"2026-12-07 15:00:00","o":"105","h":"115","l":"100","c":"110","v":"0"}]);"#
        ))
    });
    let bars = b.klines("CME:NQ", "2h", 0, 3).await.unwrap();
    assert_eq!(bars.len(), 1, "{bars:?}");
    assert_eq!((bars[0].o, bars[0].h, bars[0].l, bars[0].c), (100., 115., 90., 110.));
}

/// A Feed that stands in for the backup.
#[derive(Default)]
struct StandIn {
    called: AtomicUsize,
    bars: Vec<Bar>,
}

#[async_trait]
impl Feed for StandIn {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        self.called.fetch_add(1, Ordering::Relaxed);
        Ok(self.bars.clone())
    }
    async fn stream(&self, _: &str, _: &str, _: OnBar<'_>) -> anyhow::Result<()> {
        Ok(())
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<Symbol>> {
        Ok(Vec::new())
    }
    async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[async_trait]
impl Quoter for StandIn {
    async fn quotes(&self, _: &[String]) -> anyhow::Result<Vec<Ticker>> {
        self.called.fetch_add(1, Ordering::Relaxed);
        Ok(vec![Ticker { symbol: "US:AAPL".into(), last: 1., ..Default::default() }])
    }
}

#[async_trait]
impl Searcher for StandIn {
    async fn search(&self, _: &str) -> anyhow::Result<Vec<Instrument>> {
        Ok(Vec::new())
    }
}

impl YahooBackup for StandIn {
    fn has(&self, _: &str) -> bool {
        true
    }
}

/// A Yahoo that answers 429, with `stand_in` behind it; and how often it was
/// asked.
fn throttled(stand_in: Arc<StandIn>) -> (Yahoo, Arc<AtomicUsize>) {
    let asked: Arc<AtomicUsize> = Arc::default();
    let log = asked.clone();
    let http = Stub::http(move |_| {
        log.fetch_add(1, Ordering::Relaxed);
        Ok(Response::status(429, "Too Many Requests"))
    });
    let y = Yahoo { http, base: "https://yahoo.test".into(), backup: Some(stand_in), ..Default::default() };
    (y, asked)
}

#[tokio::test]
async fn yahoo_falls_back_and_rests() {
    let stub = Arc::new(StandIn { bars: vec![Bar { t: 1000, c: 2., ..Default::default() }], ..Default::default() });
    let (mut y, asked) = throttled(stub.clone());
    y.rest = Some(Arc::new(YahooRest::default()));
    let got = y.klines("US:AAPL", "1d", 0, 1).await.unwrap();
    assert_eq!((got.len(), got[0].c), (1, 2.));
    let counts = || (asked.load(Ordering::Relaxed), stub.called.load(Ordering::Relaxed));
    assert_eq!(counts(), (1, 1));
    // After a failure all chart copies go straight to the backup for a while.
    let copy = Yahoo { rth: true, ..y.clone() };
    copy.klines("US:AAPL", "1d", 0, 1).await.unwrap();
    assert_eq!(counts(), (1, 2), "cool-off failed");
    y.quotes(&ids(&["US:AAPL"])).await.unwrap();
    assert_eq!(asked.load(Ordering::Relaxed), 1, "quotes asked Yahoo during the cool-off");
}

#[tokio::test]
async fn yahoo_uses_backup_search_on_failure() {
    let (y, asked) = throttled(Arc::default());
    assert!(y.search("AAPL").await.unwrap().is_empty());
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}
