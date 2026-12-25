//! eastfeed_test.go (and intervals_test.go's Eastmoney sizes), against a
//! stubbed Eastmoney. Each test has its own base URL: the rests are kept by it.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_net::{Http, NetError, Request, Response, Stub, Streaming, Transport, Ws};
use tokio::time::Instant;

use super::*;
use crate::{
    eastmoney::{Suggestion, found},
    instrument::is_yahoo,
    listed::{HONG_KONG, KOLKATA, SEOUL, SHANGHAI, TOKYO, is_listed},
    yahoo::Yahoo,
};

const NY: chrono_tz::Tz = crate::instrument::NEW_YORK;

fn local_at(tz: chrono_tz::Tz, s: &str) -> i64 {
    local_ms(tz, NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"))
}

fn times(bars: &[Bar], tz: chrono_tz::Tz) -> Vec<String> {
    bars.iter().map(|b| local(tz, b.t).format("%m-%d %H:%M").to_string()).collect()
}

fn inst(id: &str) -> Instrument {
    instrument_of(id).expect(id)
}

fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn base() -> String {
    static N: AtomicUsize = AtomicUsize::new(0);
    format!("http://east{}.test", N.fetch_add(1, Ordering::Relaxed))
}

type Klines = Arc<Mutex<HashMap<&'static str, Vec<String>>>>;

/// Answers as Eastmoney does, with bars by klt, and notes what was asked.
struct FakeEast {
    klines: Klines, // by "secid/klt"
    asked: Arc<Mutex<Vec<String>>>,
}

impl FakeEast {
    fn last(&self) -> String {
        self.asked.lock().last().cloned().expect("asked")
    }
    fn set(&self, key: &'static str, rows: &[&str]) {
        self.klines.lock().insert(key, strings(rows));
    }
}

fn east_answer(r: &Request, klines: &Klines) -> Response {
    if r.get_header("Referer") != Some("https://quote.eastmoney.com/") {
        return Response::status(403, "");
    }
    let u = url::Url::parse(&r.url).expect("url");
    let get = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default();
    match u.path() {
        "/api/qt/stock/kline/get" => {
            let key = format!("{}/{}", get("secid"), get("klt"));
            let Some(k) = klines.lock().get(key.as_str()).cloned() else { return Response::ok(r#"{"rc":0,"data":null}"#) };
            let n: usize = get("lmt").parse().unwrap_or(0);
            let k = &k[k.len().saturating_sub(n)..];
            Response::ok(format!(r#"{{"rc":0,"data":{{"code":"x","klines":["{}"]}}}}"#, k.join(r#"",""#)))
        }
        "/api/qt/ulist.np/get" => Response::ok(r#"{"rc":0,"data":{"total":3,"diff":[{"f2":5.38,"f12":"600795","f13":1,"f14":"国电电力","f18":5.26},{"f2":"-","f12":"00005","f13":116,"f18":"-"},{"f2":22958.65,"f12":"HSI","f13":100,"f18":23094.83}]}}"#),
        "/api/qt/stock/get" => Response::ok(match get("secid").as_str() {
            "116.00700" => r#"{"rc":0,"data":{"f57":"00700","f58":"腾讯控股","f59":3}}"#,
            "100.HSI" => r#"{"rc":0,"data":{"f57":"HSI","f58":"HSI Index","f59":2}}"#,
            _ => r#"{"rc":0,"data":null}"#,
        }),
        _ => Response::status(404, ""),
    }
}

/// 5-minute bars from `from` to `to`, the `i0`th on: the ith closing at
/// 10+i/100 with volume i+1.
fn five_minutes(day: &str, from: &str, to: &str, i0: usize) -> Vec<String> {
    let at = |s: &str| NaiveDateTime::parse_from_str(&format!("{day} {s}"), "%Y-%m-%d %H:%M").expect("time");
    let (mut t, end) = (at(from), at(to));
    let mut out = Vec::new();
    for i in i0.. {
        t += chrono::TimeDelta::minutes(5);
        if t > end {
            break;
        }
        let p = 10.0 + i as f64 / 100.0;
        out.push(format!("{},{:.2},{:.2},{:.2},{:.2},{},0", t.format("%Y-%m-%d %H:%M"), p, p + 0.01, p + 0.02, p - 0.01, 1 + i));
    }
    out
}

fn new_fake_east() -> (FakeEast, Eastmoney) {
    let day = "2026-10-29";
    // Shanghai's morning and afternoon, Hong Kong's longer ones.
    let mut cn = five_minutes(day, "09:30", "11:30", 0);
    cn.extend(five_minutes(day, "13:00", "15:00", 24));
    let mut hk = five_minutes(day, "09:30", "12:00", 0);
    hk.extend(five_minutes(day, "13:00", "16:00", 30));
    let f = FakeEast { klines: Klines::default(), asked: Arc::default() };
    f.set("1.600795/1", &["2026-10-29 09:31,5.30,5.31,5.32,5.29,1200,0", "2026-10-29 13:01,5.31,5.33,5.34,5.30,800,0"]);
    f.klines.lock().insert("1.600795/5", cn);
    f.klines.lock().insert("116.00700/5", hk);
    f.set("1.600795/101", &["2026-10-27,5.20,5.22,5.25,5.18,100,0", "2026-10-28,5.22,5.26,5.27,5.21,200,0", "2026-10-29,5.26,5.38,5.40,5.25,300,0"]);
    f.set("1.600795/102", &["2026-10-23,5.00,5.20,5.30,4.90,1000,0", "2026-10-29,5.20,5.38,5.40,5.15,600,0"]);
    let (klines, log) = (f.klines.clone(), f.asked.clone());
    let http = Stub::http(move |r| {
        let u = url::Url::parse(&r.url).expect("url");
        log.lock().push(format!("{}?{}", u.path(), u.query().unwrap_or_default()));
        Ok(east_answer(r, &klines))
    });
    let url = base();
    let e = Eastmoney { http, base: url.clone(), his: url.clone(), push: url, every: Duration::from_millis(10), ..Default::default() };
    (f, e)
}

#[test]
fn listed_instruments() {
    let m = |n: u64| Duration::from_secs(n * 60);
    for (id, ticker, venue, index, yahoo, tick, delay) in [
        ("SSE:600795", "1.600795", "上交所", false, false, 0.01, m(0)),
        ("SSE:000001", "1.000001", "上交所", true, false, 0.01, m(0)),
        ("SZSE:000001", "0.000001", "深交所", false, false, 0.01, m(0)),
        ("SZSE:399006", "0.399006", "深交所", true, false, 0.01, m(0)),
        ("HKEX:00700", "116.00700", "港交所", false, false, 0.001, m(0)),
        ("HKEX:HSI", "100.HSI", "港交所", true, false, 0.01, m(0)),
        ("HKEX:HSTECH", "124.HSTECH", "港交所", true, false, 0.01, m(0)),
        ("KRX:000660", "000660.KS", "韩国交易所", false, true, 1.0, m(20)),
        ("TSE:7203", "7203.T", "东京证券交易所", false, true, 0.1, m(20)),
        ("TSE:130A", "130A.T", "东京证券交易所", false, true, 0.1, m(20)),
        ("TVC:NI225", "^N225", "日经", true, true, 0.01, m(30)),
        ("CBOE:VIX", "^VIX", "Cboe", true, true, 0.01, m(15)),
        ("NSE:RELIANCE", "RELIANCE.NS", "印度国家证券交易所", false, true, 0.01, m(0)),
        ("NSE:M&M", "M&M.NS", "印度国家证券交易所", false, true, 0.01, m(0)),
        ("NSE:BAJAJ-AUTO", "BAJAJ-AUTO.NS", "印度国家证券交易所", false, true, 0.01, m(0)),
        ("NSE:NIFTY", "^NSEI", "印度国家证券交易所", true, true, 0.01, m(0)),
        ("BSE:SENSEX", "^BSESN", "孟买证券交易所", true, true, 0.01, m(15)),
    ] {
        let i = inst(id);
        assert_eq!((&*i.id, &*i.ticker, &*i.venue, i.index, i.tick, i.delay), (id, ticker, venue, index, tick, delay), "{id}");
        assert_eq!((is_yahoo(id), is_eastmoney(id), is_listed(id)), (yahoo, !yahoo, true), "{id}");
    }
    for id in ["SZSE:830799", "SSE:60079", "HKEX:700", "HKEX:XYZ", "KRX:A00660", "TSE:720", "TSE:0720", "TSE:130a", "TSE:72030", "CBOE:SPX", "BTCUSDT", "SSE:", "NSE:", "NSE:reliance", "NSE:-AB", "BSE:500325"] {
        assert!(instrument_of(id).is_none(), "{id}");
    }
    assert!(!is_listed("BTCUSDT") && !is_listed("BTCUSDT.P") && is_listed("US:AAPL") && is_listed("CME:NQ"));
    assert_eq!(inst("TSE:7203").minutes(), 330);
}

#[test]
fn listed_sessions() {
    for (id, tz, t, session) in [
        ("SSE:600795", SHANGHAI, "2026-10-29 14:30", "2026-10-29 09:30"),
        ("HKEX:00700", HONG_KONG, "2026-10-29 09:30", "2026-10-29 09:30"),
        ("KRX:000660", SEOUL, "2026-10-29 15:00", "2026-10-29 09:00"),
        ("TSE:7203", TOKYO, "2026-10-29 15:20", "2026-10-29 09:00"),
        ("NSE:RELIANCE", KOLKATA, "2026-10-29 15:20", "2026-10-29 09:15"),
        ("CBOE:VIX", NY, "2026-10-29 10:00", "2026-10-29 03:00"),
        ("CBOE:VIX", NY, "2026-03-08 12:00", "2026-03-08 03:00"),
        ("US:AAPL", NY, "2026-10-29 15:00", "2026-10-29 09:30"),
        ("CME:NQ", NY, "2026-10-29 10:00", "2026-10-28 18:00"),
    ] {
        assert_eq!(inst(id).session_start(local_at(tz, t)), local_at(tz, session), "{id} at {t}");
    }
}

#[tokio::test]
async fn eastmoney_klines() {
    let (f, e) = new_fake_east();
    let get = async |sym: &str, iv: &str, end: i64, limit: usize| {
        e.klines(sym, iv, end, limit).await.unwrap_or_else(|err| panic!("{sym} {iv}: {err:#}"))
    };
    let one = get("SSE:600795", "1m", 0, 10).await;
    assert_eq!(times(&one, SHANGHAI), ["10-29 09:30", "10-29 13:00"]);
    assert_eq!((one[0].v, one[0].o, one[0].c, one[0].h, one[0].l), (120000.0, 5.30, 5.31, 5.32, 5.29));
    let a = f.last();
    assert!(a.contains("secid=1.600795") && a.contains("klt=1&lmt=400") && a.contains("fqt=0"), "{a}");
    let cases: [(&str, &str, chrono_tz::Tz, &[&str], usize); 4] = [
        ("SSE:600795", "1h", SHANGHAI, &["10-29 09:30", "10-29 10:30", "10-29 13:00", "10-29 14:00"], 12),
        ("SSE:600795", "4h", SHANGHAI, &["10-29 09:30"], 48),
        ("HKEX:00700", "1h", HONG_KONG, &["10-29 09:30", "10-29 10:30", "10-29 11:30", "10-29 13:00", "10-29 14:00", "10-29 15:00"], 12),
        ("HKEX:00700", "4h", HONG_KONG, &["10-29 09:30", "10-29 14:00"], 42),
    ];
    for (sym, iv, tz, want, first) in cases {
        let bars = get(sym, iv, 0, 100).await;
        assert!(f.last().contains("klt=5&lmt=2500"), "{sym} {iv}: asked {}", f.last());
        assert_eq!(times(&bars, tz), want, "{sym} {iv}");
        let lot = if tz == SHANGHAI { 100.0 } else { 1.0 };
        let b = bars[0];
        assert_eq!((b.v, b.o, b.c), ((first * (first + 1) / 2) as f64 * lot, 10.0, 10.0 + (first - 1) as f64 / 100.0 + 0.01), "{sym} {iv}");
    }
    let hk = get("HKEX:00700", "1h", 0, 100).await;
    assert_eq!((hk[2].v, hk[3].o), ((25 + 26 + 27 + 28 + 29 + 30) as f64, 10.30), "Hong Kong's noon");
    let day = get("SSE:600795", "1d", 0, 2).await;
    assert_eq!(times(&day, SHANGHAI), ["10-28 09:30", "10-29 09:30"]);
    assert_eq!(day[1].v, 30000.0);
    let a = f.last();
    assert!(a.contains("klt=101") && a.contains("end=20500101") && a.contains("lmt=3"), "{a}");
    let older = get("SSE:600795", "1d", day[1].t - 1, 2).await;
    assert_eq!(times(&older, SHANGHAI), ["10-27 09:30", "10-28 09:30"]);
    assert!(f.last().contains("end=20261029"), "{}", f.last());
    assert_eq!(times(&get("SSE:600795", "1w", 0, 5).await, SHANGHAI), ["10-19 09:30", "10-26 09:30"]);
    let noon = get("SSE:600795", "1h", local_at(SHANGHAI, "2026-10-29 12:00"), 100).await;
    assert_eq!(times(&noon, SHANGHAI), ["10-29 09:30", "10-29 10:30"]);
    assert!(e.klines("SZSE:000002", "1d", 0, 10).await.is_err(), "a market Eastmoney lacks");
    assert!(e.klines("US:AAPL", "1d", 0, 10).await.is_err(), "a US stock from Eastmoney");
}

#[test]
fn eastmoney_groups_only_whole_hours() {
    let i = inst("SSE:600795");
    let bars: Vec<Bar> = ["10:05", "10:10", "10:30", "10:35", "13:00"]
        .iter()
        .map(|s| Bar { t: local_at(SHANGHAI, &format!("2026-10-29 {s}")), o: 1., h: 1., l: 1., c: 1., v: 1., buy: 0. })
        .collect();
    let got = i.group(&bars, &i.starts(Duration::from_secs(3600), 1));
    assert_eq!(times(&got, SHANGHAI), ["10-29 10:30", "10-29 13:00"]);
}

#[tokio::test(start_paused = true)]
async fn eastmoney_quotes() {
    let (f, e) = new_fake_east();
    let q = e.quotes(&strings(&["SSE:600795", "HKEX:00005", "HKEX:HSI", "US:AAPL", "BTCUSDT"])).await.unwrap();
    let t = |s: &str, open, last| Ticker { symbol: s.into(), open, last, ..Default::default() };
    assert_eq!(q, [t("SSE:600795", 5.26, 5.38), t("HKEX:HSI", 23094.83, 22958.65)]);
    assert!(f.last().contains("secids=1.600795%2C116.00005%2C100.HSI"), "{}", f.last());
    let s = e.symbols(&strings(&["HKEX:00700", "HKEX:HSI"])).await.unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0], Symbol { name: "HKEX:00700".into(), base: "00700".into(), tick: 0.001, desc: "腾讯控股".into(), ..Default::default() });
    assert_eq!((&*s[1].desc, s[1].tick), ("恒生指数", 0.01));
    assert!(e.symbols(&strings(&["SSE:600000"])).await.is_err(), "a market Eastmoney does not know");
    let mut got = Vec::new();
    let mut push = |t: Ticker| got.push(t);
    let watched = tokio::time::timeout(Duration::from_millis(500), e.watch(&strings(&["SSE:600795"]), &mut push)).await;
    assert!(watched.is_err(), "{watched:?}");
    assert!(got.len() >= 2 && got[1].last == 5.38, "{got:?}");
}

#[tokio::test(start_paused = true)]
async fn eastmoney_stream() {
    let (f, e) = new_fake_east();
    for (iv, want, ask) in [
        ("1m", ["10-29 09:30", "10-29 13:00"], "klt=1&lmt=2"),
        ("1h", ["10-29 13:00", "10-29 14:00"], "klt=5&lmt=200"),
        ("1d", ["10-28 09:30", "10-29 09:30"], "klt=101&lmt=2"),
    ] {
        let mut got: Vec<Bar> = Vec::new();
        let mut push = |b: Bar, _: bool, _: i64| got.push(b);
        let r = tokio::time::timeout(Duration::from_millis(500), e.stream("SSE:600795", iv, &mut push)).await;
        assert!(r.is_err(), "{iv}: {r:?}");
        assert!(got.len() >= 4, "{iv}: {got:?}");
        assert_eq!(times(&got[2..4], SHANGHAI), want, "{iv}");
        assert!(f.last().contains(ask), "{iv}: asked {}", f.last());
    }
}

#[test]
fn found_markets_of_a_search() {
    let s = |code: &str, name: &str, market| Suggestion { code: code.into(), name: name.into(), market, ..Default::default() };
    let got = found(&[
        s("600795", "国电电力", 1), s("000001", "上证指数", 1), s("000001", "平安银行", 0), s("830799", "艾融软件", 0),
        s("00700", "腾讯控股", 116), s("HSI", "恒生指数", 100), s("N225", "日经225", 100), s("000660", "SK海力士", 177),
        s("7203", "丰田汽车", 176), s("SKHY", "SK海力士", 105), s("07709", "南方东英SK海力士", 116),
    ]);
    let ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
    let zh: Vec<&str> = got.iter().map(|i| i.alias.as_str()).collect();
    assert_eq!(ids, ["SSE:600795", "SSE:000001", "SZSE:000001", "HKEX:00700", "HKEX:HSI", "KRX:000660", "TSE:7203", "US:SKHY", "HKEX:07709"]);
    assert_eq!(zh, ["国电电力", "上证指数", "平安银行", "腾讯控股", "恒生指数", "SK海力士", "丰田汽车", "SK海力士", "南方东英SK海力士"]);
    assert!(got[1].index && !got[2].index && got[4].ticker == "100.HSI", "{got:?}");
}

#[tokio::test]
async fn yahoo_listed() {
    let http = Stub::http(|r| {
        let u = url::Url::parse(&r.url).expect("url");
        let name = match u.path() {
            "/v8/finance/chart/000660.KS" => "SK hynix Inc.",
            "/v8/finance/chart/%5EVIX" => "CBOE Volatility Index",
            "/v8/finance/chart/7203.T" => "Toyota Motor Corporation",
            _ => "",
        };
        Ok(Response::ok(format!(r#"{{"chart":{{"result":[{{"meta":{{"longName":"{name}","priceHint":2}}}}]}}}}"#)))
    });
    let y = Yahoo { http, ..Default::default() };
    let s = y.symbols(&strings(&["KRX:000660", "CBOE:VIX", "TSE:7203"])).await.unwrap();
    assert_eq!(s.len(), 3);
    assert_eq!((s[0].tick, &*s[0].desc), (1.0, "SK hynix Inc."));
    assert_eq!((s[1].tick, &*s[1].desc), (0.01, "恐慌指数"));
    assert_eq!((s[2].tick, &*s[2].desc), (0.1, "Toyota Motor Corporation"));
    assert!(y.symbols(&strings(&["SSE:600795"])).await.is_err(), "Yahoo looked up an A share");
    assert!(y.klines("HKEX:00700", "1h", 0, 10).await.is_err(), "Yahoo's bars of a Hong Kong share");
    assert_eq!(y.quotes(&strings(&["SSE:600795"])).await.unwrap(), []);
}

#[test]
fn eastmoney_every() {
    for (source, want) in [(AShareSource::Auto, 5), (AShareSource::Eastmoney, 5), (AShareSource::Tencent, 5), (AShareSource::Tdx, 15)] {
        for every in [0, 2] {
            let e = Eastmoney { a_share_source: source, every: Duration::from_secs(every), ..Default::default() };
            let want = if every > 0 { every } else { want };
            assert_eq!(e.every(), Duration::from_secs(want), "{source:?} {every}");
        }
    }
}

#[test]
fn eastmoney_pace() {
    let (cn, hk) = (inst("SSE:600795"), inst("HKEX:HSI"));
    for (i, at, want) in [
        (&cn, "2026-10-29 09:24", false), (&cn, "2026-10-29 09:26", true), (&cn, "2026-10-29 11:40", true),
        (&cn, "2026-10-29 12:00", false), (&cn, "2026-10-29 15:10", true), (&cn, "2026-10-29 15:20", false),
        (&cn, "2026-10-31 10:00", false),
        (&hk, "2026-10-29 12:10", true), (&hk, "2026-10-29 12:30", false), (&hk, "2026-10-29 16:10", true), (&hk, "2026-10-29 16:20", false),
    ] {
        assert_eq!(i.trading(local_at(SHANGHAI, at)), want, "{} at {at}", i.id);
    }
    let s = Duration::from_secs;
    for source in [AShareSource::Auto, AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx] {
        let both = [cn.clone(), hk.clone()];
        let back = [hk.clone(), cn.clone()];
        let (cn, hk) = (std::slice::from_ref(&cn), std::slice::from_ref(&hk));
        let cases: [(&str, &[Instrument], &str, u64, u64); 13] = [
            ("ashare_open", cn, "2026-10-29 10:00", 5, 15),
            ("ashare_lunch", cn, "2026-10-29 12:10", 60, 180),
            ("ashare_night", cn, "2026-10-29 20:00", 60, 180),
            ("ashare_weekend", cn, "2026-10-31 10:00", 60, 180),
            ("hk_open", hk, "2026-10-29 10:00", 5, 5),
            ("hk_closing_auction", hk, "2026-10-29 12:10", 5, 5),
            ("hk_lunch", hk, "2026-10-29 12:30", 60, 60),
            ("hk_night", hk, "2026-10-29 20:00", 60, 60),
            ("mixed_open", &both, "2026-10-29 10:00", 5, 15),
            ("mixed_hk_trading", &both, "2026-10-29 12:10", 5, 15),
            ("mixed_hk_first", &back, "2026-10-29 12:10", 5, 15),
            ("mixed_closed", &both, "2026-10-29 12:30", 60, 180),
            ("empty", &[], "2026-10-29 10:00", 60, 60),
        ];
        for (name, ins, at, want, tdx) in cases {
            let mut e = Eastmoney { a_share_source: source, ..Default::default() };
            let at = local_at(SHANGHAI, at);
            assert_eq!(e.pace(ins, at), s(if source == AShareSource::Tdx { tdx } else { want }), "{source:?} {name}");
            e.every = s(2);
            assert_eq!(e.pace(ins, at), s(if want == 60 { 24 } else { 2 }), "{source:?} {name}, override");
        }
    }
}

const OK_SYMBOL: &str = r#"{"rc":0,"data":{"f57":"600795","f58":"国电电力","f59":2}}"#;

/// Never answers while `stuck`, as a server a request is dropped on.
struct Stuck {
    stuck: Arc<AtomicBool>,
    then: Stub,
}

#[async_trait]
impl Transport for Stuck {
    async fn send(&self, req: Request) -> rb_net::Result<Response> {
        if self.stuck.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        self.then.send(req).await
    }
    async fn stream(&self, req: Request) -> rb_net::Result<Streaming> {
        self.then.stream(req).await
    }
    async fn ws(&self, req: Request) -> rb_net::Result<Ws> {
        self.then.ws(req).await
    }
}

#[tokio::test(start_paused = true)]
async fn eastmoney_rests() {
    let url = base();
    {
        let mut gates = EAST_GATES.lock();
        let g = gates.entry(url.clone()).or_default();
        (g.rest, g.rest_max) = (Duration::from_millis(150), Duration::from_millis(250));
    }
    let asked = Arc::new(AtomicUsize::new(0));
    let hang_up = Arc::new(AtomicBool::new(true));
    let stuck = Arc::new(AtomicBool::new(false));
    let (a, h) = (asked.clone(), hang_up.clone());
    let then = Stub::new(move |r| {
        a.fetch_add(1, Ordering::Relaxed);
        if h.load(Ordering::Relaxed) {
            return Err(NetError::Io("EOF".into()));
        }
        Ok(Response::ok(if r.url.contains("secid=1.600000") { r#"{"rc":0,"data":null}"# } else { OK_SYMBOL }))
    });
    let e = Eastmoney { http: Http::new(Stuck { stuck: stuck.clone(), then }), his: url.clone(), push: url, ..Default::default() };
    let count = || asked.load(Ordering::Relaxed);
    let sleep = |ms| tokio::time::sleep(Duration::from_millis(ms));
    let good = strings(&["SSE:600795"]);
    // East only: the source chosen keeps Tencent out.
    let resting = |r: &anyhow::Result<Vec<Symbol>>| r.as_ref().is_err_and(is_eastmoney_resting);

    let r = e.symbols(&good).await;
    assert!(r.is_err() && !resting(&r) && count() == 1, "hung up: {r:?}, {} asked", count());
    let k = e.klines("SSE:600795", "1d", 0, 10).await;
    assert!(k.as_ref().is_err_and(is_eastmoney_resting) && count() == 1, "resting: {k:?}, {} asked", count());
    sleep(200).await;
    assert!(e.symbols(&good).await.is_err() && count() == 2);
    sleep(200).await; // past the first rest's length, not the second's
    let r = e.symbols(&good).await;
    assert!(resting(&r) && count() == 2, "the longer rest: {r:?}");
    hang_up.store(false, Ordering::Relaxed);
    sleep(100).await;
    assert_eq!(e.symbols(&good).await.unwrap()[0].desc, "国电电力");
    assert_eq!(count(), 3);
    // The rest after that is a short one again.
    hang_up.store(true, Ordering::Relaxed);
    let _ = e.symbols(&good).await;
    sleep(200).await;
    hang_up.store(false, Ordering::Relaxed);
    assert!(e.symbols(&good).await.is_ok() && count() == 5);
    let r = e.symbols(&strings(&["SSE:600000"])).await;
    assert!(r.is_err() && !resting(&r), "an unknown market: {r:?}");
    assert!(e.symbols(&good).await.is_ok() && count() == 7, "an unknown market made OpenBar rest: {}", count());
    // A request dropped is no failure.
    stuck.store(true, Ordering::Relaxed);
    assert!(tokio::time::timeout(Duration::from_millis(30), e.symbols(&good)).await.is_err());
    stuck.store(false, Ordering::Relaxed);
    assert!(e.symbols(&good).await.is_ok(), "a dropped request made OpenBar rest");
}

#[tokio::test(start_paused = true)]
async fn eastmoney_asks_less_at_night() {
    let (_, e) = new_fake_east();
    for stream in [false, true] {
        let gap = async |at: &str| {
            TEST_NOW.set(Some(local_at(SHANGHAI, at)));
            let mut seen: Vec<Instant> = Vec::new();
            let names = strings(&["SSE:600795"]);
            let timeout = Duration::from_millis(300);
            if stream {
                let mut n = 0;
                let mut f = |_: Bar, _: bool, _: i64| {
                    n += 1;
                    if n % 2 == 1 {
                        seen.push(Instant::now());
                    }
                };
                let _ = tokio::time::timeout(timeout, e.stream("SSE:600795", "1d", &mut f)).await;
            } else {
                let mut f = |_: Ticker| seen.push(Instant::now());
                let _ = tokio::time::timeout(timeout, e.watch(&names, &mut f)).await;
            }
            TEST_NOW.set(None);
            assert!(seen.len() >= 2, "at {at}: asked {} times", seen.len());
            seen[1] - seen[0]
        };
        let (day, night) = (gap("2026-10-29 10:00").await, gap("2026-10-29 20:00").await);
        assert!(day <= Duration::from_millis(60) && night >= Duration::from_millis(100), "stream {stream}: {day:?} by day, {night:?} at night");
    }
}

#[tokio::test(start_paused = true)]
async fn eastmoney_gap() {
    let url = base();
    let gap = Duration::from_millis(80);
    EAST_GATES.lock().entry(url.clone()).or_default().gap = gap;
    let at: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let log = at.clone();
    let http = Stub::http(move |_| {
        log.lock().push(Instant::now());
        Ok(Response::ok(OK_SYMBOL))
    });
    let e = Eastmoney { http, push: url, a_share_source: AShareSource::Eastmoney, ..Default::default() };
    let start = Instant::now();
    let names = strings(&["SSE:600795"]);
    let ask = || e.symbols(&names);
    let late = async {
        // Their turns taken: this one's is after them.
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(tokio::time::timeout(Duration::from_millis(30), ask()).await.is_err(), "it waited its turn");
    };
    let _ = tokio::join!(ask(), ask(), ask(), ask(), late);
    let mut at = at.lock().clone();
    at.sort();
    assert_eq!(at.len(), 4);
    for (i, got) in at.iter().enumerate() {
        assert!(*got - start >= gap * i as u32, "request {i} came {:?} after the start", *got - start);
    }
}

#[tokio::test]
async fn eastmoney_servers_rest_apart() {
    let (his, push) = (base(), base());
    let p = push.clone();
    let http = Stub::http(move |r| {
        if r.url.starts_with(&p) {
            return Err(NetError::Io("EOF".into()));
        }
        Ok(Response::ok(r#"{"rc":0,"data":{"klines":["2026-10-29,5.26,5.38,5.40,5.25,300"]}}"#))
    });
    let e = Eastmoney { http, his, push, ..Default::default() };
    assert!(e.quotes(&strings(&["SSE:600795"])).await.is_err(), "quotes from a server hanging up");
    let s = e.symbols(&strings(&["SSE:600795"])).await;
    assert!(s.as_ref().is_err_and(is_eastmoney_resting), "push2 not resting: {s:?}");
    assert_eq!(e.klines("SSE:600795", "1d", 0, 10).await.unwrap().len(), 1, "bars while push2 rests");
}

#[tokio::test]
async fn eastmoney_new_sizes() {
    let (f, e) = new_fake_east();
    f.set("1.600795/1", &["2026-10-29 09:31,5.30,5.31,5.32,5.29,1,0", "2026-10-29 09:32,5.31,5.32,5.33,5.30,2,0", "2026-10-29 09:33,5.32,5.33,5.34,5.31,3,0", "2026-10-29 09:34,5.33,5.34,5.35,5.32,4,0"]);
    f.set("1.600795/30", &["2026-10-29 10:00,5.30,5.31,5.32,5.29,10,0", "2026-10-29 10:30,5.31,5.33,5.34,5.30,20,0"]);
    f.set("1.600795/103", &["2026-09-30,5.00,5.20,5.30,4.90,1000,0", "2026-10-29,5.20,5.38,5.40,5.15,600,0"]);
    let cases: [(&str, &str, &str, chrono_tz::Tz, &[&str]); 6] = [
        ("SSE:600795", "3m", "klt=1&lmt=400", SHANGHAI, &["10-29 09:30", "10-29 09:33"]),
        ("SSE:600795", "30m", "klt=30&lmt=500", SHANGHAI, &["10-29 09:30", "10-29 10:00"]),
        ("SSE:600795", "2h", "klt=5&lmt=2500", SHANGHAI, &["10-29 09:30", "10-29 13:00"]),
        ("SSE:600795", "12h", "klt=5&lmt=2500", SHANGHAI, &["10-29 09:30"]),
        ("HKEX:00700", "2h", "klt=5&lmt=2500", HONG_KONG, &["10-29 09:30", "10-29 11:30", "10-29 14:00"]),
        ("SSE:600795", "1M", "klt=103", SHANGHAI, &["09-01 09:30", "10-01 09:30"]),
    ];
    for (sym, iv, asks, tz, want) in cases {
        let bars = e.klines(sym, iv, 0, 100).await.unwrap_or_else(|err| panic!("{sym} {iv}: {err:#}"));
        assert_eq!(times(&bars, tz), want, "{sym} {iv}");
        assert!(f.last().contains(asks), "{sym} {iv}: asked {}", f.last());
    }
    let b = e.klines("SSE:600795", "3m", 0, 10).await.unwrap()[0];
    assert_eq!((b.o, b.c, b.h, b.l, b.v), (5.30, 5.33, 5.34, 5.29, 600.0), "the first 3 minutes");
    let b = e.klines("SSE:600795", "2h", 0, 10).await.unwrap()[0];
    assert_eq!((b.v, b.o), ((24 * 25 / 2) as f64 * 100.0, 10.0), "the morning's 2 hours");
}
