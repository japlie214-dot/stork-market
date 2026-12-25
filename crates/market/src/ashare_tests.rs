//! ashare_test.go and adjustment_test.go: the provider chosen and the price
//! adjustment, against stubbed Eastmoney and Tencent and a local TDX.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;
use rb_net::{NetError, Response, Stub};

use crate::{
    adjustment::PriceAdjustment,
    ashare::AShareSource,
    binance::{Symbol, Ticker},
    eastfeed::EAST_GATES,
    eastmoney::Eastmoney,
    feed::{Feed, Quoter},
    instrument::instrument_of,
    interval::{local_ms, parse_interval},
    listed::SHANGHAI,
    market::Bar,
    tdx::tests::{bars_body, frame, history_server, quote_body, server},
    tencent::{tencent_code, tests::FakeTencent},
};

fn shanghai_at(s: &str) -> i64 {
    local_ms(SHANGHAI, chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"))
}

fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn param(url: &str, k: &str) -> String {
    let u = url::Url::parse(url).expect("url");
    u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default()
}

type Asked = Arc<Mutex<Vec<String>>>;

/// An Eastmoney and a Tencent of their own hosts (the rests are kept by host),
/// answered by `east` and `qq` (`None`, a hang-up), noting the URLs of each.
struct Net {
    e: Eastmoney,
    east: Asked,
    qq: Asked,
}

fn net(
    east: impl Fn(&str) -> Option<Response> + Send + Sync + 'static,
    qq: impl Fn(&str) -> Option<Response> + Send + Sync + 'static,
) -> Net {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let (his, tencent) = (format!("http://east{n}.ashare.test"), format!("http://qq{n}.ashare.test"));
    let (east_log, qq_log) = (Asked::default(), Asked::default());
    let (el, ql, h) = (east_log.clone(), qq_log.clone(), his.clone());
    let http = Stub::http(move |r| {
        let got = if r.url.starts_with(&h) {
            el.lock().push(r.url.clone());
            east(&r.url)
        } else {
            ql.lock().push(r.url.replace("%2C", ","));
            qq(&r.url)
        };
        got.ok_or_else(|| NetError::Io("EOF".into()))
    });
    let e = Eastmoney { http, his: his.clone(), push: his, tencent, every: Duration::from_millis(1), ..Default::default() };
    Net { e, east: east_log, qq: qq_log }
}

fn count(a: &Asked) -> usize {
    a.lock().len()
}

fn hang_up(_: &str) -> Option<Response> {
    None
}

fn fake(f: FakeTencent) -> impl Fn(&str) -> Option<Response> + Send + Sync + 'static {
    move |u| Some(f.answer(u))
}

fn down() -> Option<Response> {
    Some(Response::status(503, "offline failure"))
}

/// Streams until `n` bars came.
async fn stream_n(e: &Eastmoney, id: &str, iv: &str, n: usize) -> Vec<Bar> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut f = move |b: Bar, _: bool, _: i64| {
        let _ = tx.send(b);
    };
    let mut got = Vec::new();
    tokio::select! {
        r = e.stream(id, iv, &mut f) => panic!("the stream ended: {r:?}"),
        () = async {
            while got.len() < n {
                got.push(rx.recv().await.expect("a bar"));
            }
        } => {}
        () = tokio::time::sleep(Duration::from_secs(5)) => panic!("{id}: {got:?} in 5 seconds"),
    }
    got
}

/// (name, the setting, Eastmoney's fqt, Tencent's, the open answered).
const CASES: [(&str, &str, &str, &str, f64); 4] =
    [("default", "", "1", "qfq", 1.0), ("backward", "hfq", "2", "hfq", 10.0), ("raw", "raw", "0", "", 5.0), ("unknown", "unknown", "1", "qfq", 1.0)];

fn adjustment_reply(code: &str, unit: &str) -> Response {
    Response::ok(format!(
        r#"{{"data":{{"{code}":{{"qfq{unit}":[["2026-10-29","1",2,"3",0,"8"]],"hfq{unit}":[["2026-10-29",10,"11",12,"9",8]],"{unit}":[["2026-10-29","5",6,"7",4,"8"]]}}}}}}"#
    ))
}

fn klines_reply(rows: &str) -> Response {
    Response::ok(format!(r#"{{"data":{{"klines":[{rows}]}}}}"#))
}

fn east_day(open: f64) -> Response {
    klines_reply(&format!(r#""2026-10-29,{open},{},{},{},8""#, open + 1.0, open + 2.0, open - 1.0))
}

#[tokio::test]
async fn price_adjustment_requests_and_parsing() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent] {
        for (name, mode, fqt, fq, open) in CASES {
            for (interval, unit, klt, start) in
                [("1d", "day", "101", "2026-10-29 09:30"), ("1w", "week", "102", "2026-10-26 09:30"), ("1M", "month", "103", "2026-10-01 09:30")]
            {
                let n = net(move |_| Some(east_day(open)), move |_| Some(adjustment_reply("sh600795", unit)));
                let e = Eastmoney { a_share_source: source, adjustment: mode.into(), ..n.e };
                let got = e.klines("SSE:600795", interval, 0, 2).await.unwrap();
                let want = Bar { t: shanghai_at(start), o: open, c: open + 1.0, h: open + 2.0, l: open - 1.0, v: 800.0, buy: 0.0 };
                assert_eq!(got, [want], "{source:?}/{name}/{interval}");
                assert_eq!(count(&n.east) + count(&n.qq), 1);
                if source == AShareSource::Eastmoney {
                    let u = n.east.lock()[0].clone();
                    assert_eq!((param(&u, "secid"), param(&u, "fqt"), param(&u, "klt")), ("1.600795".into(), fqt.into(), klt.into()), "{u}");
                } else {
                    let u = n.qq.lock()[0].clone();
                    assert!(u.contains("/appstock/app/fqkline/get?"), "{u}");
                    assert_eq!(param(&u, "param"), format!("sh600795,{unit},,,3,{fq}"));
                }
            }
        }
    }
}

#[tokio::test]
async fn tencent_adjusted_stock_rejects_raw() {
    for mode in [PriceAdjustment::Forward, PriceAdjustment::Backward] {
        for unit in ["day", "week", "month"] {
            for null in [false, true] {
                let (mut key, mut other) = (format!("qfq{unit}"), format!("hfq{unit}"));
                if mode == PriceAdjustment::Backward {
                    std::mem::swap(&mut key, &mut other);
                }
                let field = if null { format!(r#""{key}":null,"#) } else { String::new() };
                let body = format!(r#"{{"data":{{"sh600795":{{{field}"{other}":[["2026-10-29","1","2","3","0","8"]],"{unit}":[["2026-10-29","5","6","7","4","8"]]}}}}}}"#);
                let n = net(hang_up, move |_| Some(Response::ok(body.clone())));
                let e = Eastmoney { a_share_source: AShareSource::Tencent, adjustment: mode, ..n.e };
                let got = e.tencent_days(&instrument_of("SSE:600795").unwrap(), unit, 0, 2).await;
                assert!(got.as_ref().is_err_and(|e| format!("{e:#}").contains("no ")), "raw bars taken as adjusted: {got:?}");
            }
        }
    }
}

#[tokio::test]
async fn adjustment_preserves_auto_routing() {
    for (name, mode, fqt, fq, open) in &CASES[..3] {
        let (mode, fqt, fq, open) = (*mode, *fqt, *fq, *open);
        for (interval, unit) in [("1d", "day"), ("1w", "week"), ("1M", "month")] {
            for outcome in ["eastmoney", "tencent", "both-fail", "tencent-raw-only"] {
                let tdx_calls = Arc::new(AtomicUsize::new(0));
                let calls = tdx_calls.clone();
                let address = server(move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Some(frame(0x052d, &[0, 0], false))
                });
                let n = net(
                    move |u| {
                        assert_eq!(param(u, "fqt"), fqt);
                        if outcome != "eastmoney" {
                            return down();
                        }
                        Some(klines_reply(r#""2026-10-29,20,21,22,19,8""#))
                    },
                    move |u| {
                        assert!(param(u, "param").ends_with(&format!(",{fq}")), "{u}");
                        match outcome {
                            "both-fail" => down(),
                            "tencent-raw-only" => Some(Response::ok(format!(r#"{{"data":{{"sh600795":{{"{unit}":[["2026-10-29","5","6","7","4","8"]]}}}}}}"#))),
                            _ => Some(adjustment_reply("sh600795", unit)),
                        }
                    },
                );
                let e = Eastmoney { adjustment: mode.into(), every: Duration::ZERO, minute_history: true, tdx: address, ..n.e };
                let got = e.klines("SSE:600795", interval, 0, 10).await;
                let what = format!("{name}/{interval}/{outcome}: {got:?}");
                let failure = outcome == "both-fail" || outcome == "tencent-raw-only" && PriceAdjustment::from(mode) != PriceAdjustment::None;
                assert_eq!(got.is_err(), failure, "{what}");
                assert_eq!((count(&n.east), tdx_calls.load(Ordering::SeqCst)), (1, 0), "{what}");
                assert_eq!(count(&n.qq), usize::from(outcome != "eastmoney"), "{what}");
                if let Ok(got) = got {
                    assert_eq!(got.len(), 1, "{what}");
                    let want = match outcome {
                        "eastmoney" => 20.0,
                        _ => open,
                    };
                    assert_eq!(got[0].o, want, "{what}");
                }
            }
        }
    }
}

#[tokio::test]
async fn unsupported_adjustment_requests_raw() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent] {
        for mode in [PriceAdjustment::Forward, PriceAdjustment::Backward, PriceAdjustment::None] {
            for sym in ["SSE:600795", "SSE:000001", "HKEX:HSI"] {
                for interval in ["5m", "1d", "1w", "1M"] {
                    if sym == "SSE:600795" && interval != "5m" || sym == "HKEX:HSI" && interval == "5m" {
                        continue;
                    }
                    let code = tencent_code(&instrument_of(sym).unwrap());
                    let n = net(
                        move |u| {
                            assert_eq!(param(u, "fqt"), "0", "{u}");
                            let date = if interval == "5m" { "2026-10-29 09:35" } else { "2026-10-29" };
                            Some(klines_reply(&format!(r#""{date},5,6,7,4,8""#)))
                        },
                        move |u| {
                            let p = param(u, "param");
                            let p: Vec<&str> = p.split(',').collect();
                            Some(if interval == "5m" {
                                assert_eq!(p[1], "m5", "{u}");
                                Response::ok(format!(r#"{{"data":{{"{code}":{{"m5":[["202610290935","5","6","7","4","8"]]}}}}}}"#))
                            } else {
                                assert_eq!(p[p.len() - 1], "", "{u}");
                                adjustment_reply(&code, p[1])
                            })
                        },
                    );
                    let e = Eastmoney { a_share_source: source, adjustment: mode, ..n.e };
                    let got = e.klines(sym, interval, 0, 2).await;
                    let what = format!("{source:?}/{mode:?}/{sym}/{interval}: {got:?}");
                    let got = got.expect(&what);
                    assert_eq!((got.len(), got[0].o, got[0].c), (1, 5.0, 6.0), "{what}");
                }
            }
        }
    }
}

#[tokio::test]
async fn tdx_adjustments_remain_raw() {
    for (interval, category) in [("5m", 0u16), ("1d", 9), ("1w", 5), ("1M", 6)] {
        let row = [Bar { t: shanghai_at("2026-10-29 09:30"), o: 5.0, c: 6.0, h: 7.0, l: 4.0, v: 8.0, buy: 0.0 }];
        let address = server(move |p| {
            assert_eq!(u16::from_le_bytes([p[20], p[21]]), category, "TDX category");
            Some(frame(0x052d, &bars_body(&row, false, category), false))
        });
        for (name, mode, ..) in CASES {
            let e = Eastmoney { a_share_source: AShareSource::Tdx, adjustment: mode.into(), tdx: address.clone(), ..Default::default() };
            let got = e.klines("SSE:600795", interval, 0, 2).await.unwrap();
            assert_eq!((got.len(), got[0].o, got[0].c), (1, 5.0, 6.0), "{interval}/{name}");
            assert_eq!(e.effective_adjustment("SSE:600795", parse_interval(interval).unwrap()), PriceAdjustment::None);
        }
    }
}

#[tokio::test]
async fn adjustment_streaming() {
    for source in [AShareSource::Auto, AShareSource::Eastmoney, AShareSource::Tencent] {
        for (name, mode, fqt, fq, open) in CASES {
            let n = net(
                move |u| {
                    assert_eq!(param(u, "fqt"), fqt);
                    if source == AShareSource::Auto {
                        return down();
                    }
                    Some(east_day(open))
                },
                move |u| {
                    assert!(param(u, "param").ends_with(&format!(",{fq}")), "{u}");
                    Some(adjustment_reply("sh600795", "day"))
                },
            );
            let e = Eastmoney { a_share_source: source, adjustment: mode.into(), ..n.e };
            let got = stream_n(&e, "SSE:600795", "1d", 1).await;
            assert_eq!((got[0].o, got[0].c), (open, open + 1.0), "{source:?}/{name}");
            if source == AShareSource::Eastmoney {
                assert_eq!(count(&n.qq), 0, "strict stream crossed providers");
            }
            if source == AShareSource::Tencent {
                assert_eq!(count(&n.east), 0, "strict stream crossed providers");
            }
        }
    }
}

const INTERVALS: [&str; 18] = ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "12h", "1d", "1w", "1M", "7m", "45m", "6h", "2d", "2w", "3M"];

#[tokio::test]
async fn a_share_strict_klines_empty_and_error() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx] {
        for failure in [false, true] {
            for interval in INTERVALS {
                let what = format!("{source:?}/{interval}/error={failure}");
                let tdx_calls = Arc::new(AtomicUsize::new(0));
                let calls = tdx_calls.clone();
                let address = server(move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    (!failure).then(|| frame(0x052d, &[0, 0], false))
                });
                let n = net(
                    move |_| if failure { down() } else { Some(klines_reply("")) },
                    move |_| {
                        if failure {
                            return down();
                        }
                        Some(Response::ok(r#"{"data":{"sh600795":{"m1":[],"m5":[],"m15":[],"m30":[],"m60":[],"qfqday":[],"qfqweek":[],"qfqmonth":[]}}}"#))
                    },
                );
                let e = Eastmoney { a_share_source: source, tdx: address, ..n.e };
                let got = e.klines("SSE:600795", interval, 0, 10).await;
                assert_eq!(got.is_err(), failure, "{what}: {got:?}");
                assert!(got.unwrap_or_default().is_empty(), "{what}");
                let used = [count(&n.east), count(&n.qq), tdx_calls.load(Ordering::SeqCst)];
                let chosen = match source {
                    AShareSource::Eastmoney => 0,
                    AShareSource::Tencent => 1,
                    _ => 2,
                };
                for (i, calls) in used.into_iter().enumerate() {
                    assert_eq!(calls > 0, i == chosen, "{what}: {used:?}");
                }
            }
        }
    }
}

// Tencent chosen, its test servers stand where Eastmoney's would (his, push).
#[tokio::test]
async fn tencent_strict_uses_his_push_without_auto() {
    let f = FakeTencent {
        mkline: HashMap::from([("sh600795/m5", vec![["202612020935", "5", "6", "7", "4", "8"]])]),
        quotes: HashMap::from([("sh600795", "1~国电电力~600795~17~18")]),
        ..Default::default()
    };
    let http = Stub::http(move |r| Ok(f.answer(&r.url)));
    let e = Eastmoney {
        a_share_source: AShareSource::Tencent,
        http,
        his: "http://his.strict.test".into(),
        push: "http://push.strict.test".into(),
        ..Default::default()
    };
    for interval in ["5m", "1d", "1w", "1M", "2d", "2w", "3M"] {
        let got = e.klines("SSE:600795", interval, 0, 2).await;
        assert!(got.as_ref().is_ok_and(|g| !g.is_empty()), "strict {interval} using his: {got:?}");
    }
    let got = e.quotes(&strings(&["SSE:600795"])).await.unwrap();
    assert_eq!(got, [Ticker { symbol: "SSE:600795".into(), last: 17.0, open: 18.0, ..Default::default() }]);
    e.symbols(&strings(&["SSE:600795"])).await.unwrap();
}

#[tokio::test]
async fn a_share_chosen_stream() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx] {
        let in_ = instrument_of("SSE:600795").unwrap();
        let day = shanghai_at("2026-12-02 09:30");
        let row = |t| Bar { t, o: 27.0, c: 27.0, h: 27.0, l: 27.0, v: 100.0, buy: 0.0 };
        let (address, _) = history_server(&in_, &[row(day - 86_400_000), row(day)]);
        let n = net(
            |_| Some(klines_reply(r#""2026-12-01,7,7,7,7,1","2026-12-02,7,7,7,7,1""#)),
            |_| Some(Response::ok(r#"{"data":{"sh600795":{"qfqday":[["2026-12-01","17","17","17","17","1"],["2026-12-02","17","17","17","17","1"]]}}}"#)),
        );
        let e = Eastmoney { a_share_source: source, tdx: address, ..n.e };
        let got = stream_n(&e, &in_.id, "1d", 2).await;
        let want = match source {
            AShareSource::Eastmoney => 7.0,
            AShareSource::Tencent => 17.0,
            _ => 27.0,
        };
        assert_eq!((got[0].c, got[1].c), (want, want), "{source:?}");
        assert!(source == AShareSource::Eastmoney || count(&n.east) == 0, "stream crossed to Eastmoney");
        assert!(source == AShareSource::Tencent || count(&n.qq) == 0, "stream crossed to Tencent");
    }
}

#[tokio::test]
async fn a_share_hk_always_auto() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx] {
        let n = net(hang_up, fake(FakeTencent::default()));
        let e = Eastmoney { a_share_source: source, tdx: "127.0.0.1:1".into(), ..n.e };
        let got = e.klines("HKEX:00700", "1d", 0, 2).await.unwrap();
        assert_eq!(got.len(), 2, "{source:?}: HK automatic fallback");
        stream_n(&e, "HKEX:00700", "1d", 2).await;
        e.symbols(&strings(&["HKEX:00700"])).await.expect("HK symbols automatic fallback");
    }
}

#[tokio::test]
async fn tdx_symbols_use_local_metadata() {
    let n = net(|_| down(), |_| down());
    let e = Eastmoney { a_share_source: AShareSource::Tdx, tdx: "127.0.0.1:1".into(), ..n.e };
    let got: Vec<Symbol> = e.symbols(&strings(&["SSE:000001", "SZSE:000001"])).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].desc.as_str(), got[1].base.as_str(), got[1].tick), ("上证指数", "000001", 0.01));
    assert_eq!(count(&n.east) + count(&n.qq), 0);
}

// Anything unknown is read as the automatic source.
#[tokio::test]
async fn a_share_invalid_source_keeps_auto() {
    let n = net(hang_up, fake(FakeTencent::default()));
    let e = Eastmoney { a_share_source: AShareSource::from("unknown"), ..n.e };
    assert_eq!(e.klines("SSE:600795", "1d", 0, 2).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_share_mixed_quotes_and_watch() {
    for source in [AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx] {
        let address = server(move |p| {
            assert!(source == AShareSource::Tdx && p.len() == 29 && &p[23..29] == b"600795", "wrong TDX quotes: {p:?}");
            Some(frame(0x053e, &quote_body(&[(1, "600795", 2700, 100)]), true))
        });
        let n = net(
            move |u| {
                let secids = param(u, "secids");
                if secids == "116.00700" {
                    return down();
                }
                assert!(source == AShareSource::Eastmoney && secids == "1.600795", "wrong Eastmoney quotes: {secids}");
                Some(Response::ok(r#"{"data":{"diff":[{"f12":"600795","f13":1,"f2":7,"f18":8}]}}"#))
            },
            move |u| {
                Some(match url::Url::parse(u).expect("url").path() {
                    "/q=hk00700" => Response::ok(r#"v_hk00700="100~腾讯控股~00700~107~108";"#),
                    "/q=sh600795" => {
                        assert_eq!(source, AShareSource::Tencent, "A-share quotes crossed to Tencent");
                        Response::ok(r#"v_sh600795="1~国电电力~600795~17~18";"#)
                    }
                    path => panic!("mixed quotes not separated: {path}"),
                })
            },
        );
        let e = Eastmoney { a_share_source: source, tdx: address, ..n.e };
        let ids = strings(&["HKEX:00700", "SSE:600795"]);
        let got = e.quotes(&ids).await.unwrap();
        let last = match source {
            AShareSource::Eastmoney => 7.0,
            AShareSource::Tencent => 17.0,
            _ => 27.0,
        };
        let t = |symbol: &str, last, open| Ticker { symbol: symbol.into(), last, open, ..Default::default() };
        let want = [t("SSE:600795", last, last + 1.0), t("HKEX:00700", 107.0, 108.0)];
        assert_eq!(got, want, "{source:?}");
        // Eastmoney's refusal rests this server; keep the next A-share poll independent.
        EAST_GATES.lock().remove(&e.push);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut f = move |q: Ticker| {
            let _ = tx.send(q);
        };
        let mut watched = Vec::new();
        tokio::select! {
            r = e.watch(&ids, &mut f) => panic!("{source:?}: the watch ended: {r:?}"),
            () = async {
                while watched.len() < 2 {
                    watched.push(rx.recv().await.expect("a quote"));
                }
            } => {}
        }
        assert_eq!(watched, want, "{source:?}");
    }
}

#[tokio::test]
async fn a_share_auto_only_adds_tdx_supported_intraday() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let address = server(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        None
    });
    let http = Stub::http(|r| Ok(if r.url.contains("/api/") { klines_reply("") } else { Response::status(503, "unexpected") }));
    let e = Eastmoney { http, his: "http://only.auto.test".into(), tdx: address, ..Default::default() };
    for interval in ["1d", "1w", "1M", "2d", "2w", "3M", "1s"] {
        let got = e.klines("SSE:600795", interval, 0, 10).await;
        assert!(got.as_ref().is_ok_and(Vec::is_empty), "auto {interval}: {got:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "auto {interval} crossed to raw TDX");
    }
}
