//! tencent_test.go, against a stubbed Tencent. An Eastmoney that hangs up is a
//! transport error here.

use std::{collections::HashMap, sync::Arc, time::Duration};

use chrono::{Datelike, NaiveDate, Weekday};
use parking_lot::Mutex;
use rb_net::{NetError, Response, Stub};
use serde_json::json;

use super::*;
use crate::{
    adjustment::PriceAdjustment,
    binance::Ticker,
    feed::{Feed, Quoter},
    interval::{local, local_ms},
    listed::SHANGHAI,
};

#[derive(Default)]
pub(crate) struct FakeTencent {
    pub(crate) mkline: HashMap<&'static str, Vec<[&'static str; 6]>>, // "sh600795/m5"
    pub(crate) minutes: &'static str,                                 // hk00700's day/query's days
    pub(crate) quotes: HashMap<&'static str, &'static str>,           // "sh600795": the line's value
}

impl FakeTencent {
    pub(crate) fn answer(&self, url: &str) -> Response {
        let u = url::Url::parse(url).expect("url");
        let get = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default();
        let param = get("param");
        let p: Vec<&str> = param.split(',').collect();
        let reply = |code: &str, fields: serde_json::Value| {
            Response::ok(json!({"code": 0, "msg": "", "data": {code: fields}}).to_string())
        };
        match u.path() {
            "/appstock/app/fqkline/get" | "/appstock/app/hkfqkline/get" => {
                let (code, unit, n) = (p[0], p[1], p[4].parse::<usize>().unwrap_or(0));
                let end = if p[3].is_empty() { "2026-12-02" } else { p[3] };
                let mut d = NaiveDate::parse_from_str(end, "%Y-%m-%d").expect("end");
                let mut rows = Vec::new();
                while rows.len() < n.min(640) && d.year() >= 2020 {
                    let weekday = !matches!(d.weekday(), Weekday::Sat | Weekday::Sun);
                    let next = |days| (d + chrono::TimeDelta::days(days)).month() != d.month();
                    let last = weekday && (d.to_string() == end || next(1) || d.weekday() == Weekday::Fri && next(3));
                    if unit == "week" && d.weekday() == Weekday::Fri || unit == "day" && weekday || unit == "month" && last {
                        rows.push(json!([d.to_string(), "5.000", "5.100", "5.200", "4.900", "1000.000"]));
                    }
                    d = d.pred_opt().expect("day");
                }
                rows.reverse();
                // An index's are not adjusted.
                let adjusted = code != "sh000001" && code != "hkHSI" && p[5] == "qfq";
                let key = format!("{}{unit}", if adjusted { "qfq" } else { "" });
                reply(code, json!({key: rows, "qt": {code: ["1", "国电电力", &code[2..], "5.42", "5.46"], "market": "x"}}))
            }
            // The n stamped before p[2], 800 at most.
            "/appstock/app/kline/mkline" => {
                let mut rows = self.mkline.get(format!("{}/{}", p[0], p[1]).as_str()).cloned().unwrap_or_default();
                if !p[2].is_empty() {
                    rows.retain(|r| r[0] < p[2]);
                }
                let n = p[3].parse::<usize>().unwrap_or(0).min(800);
                rows.drain(..rows.len().saturating_sub(n));
                reply(p[0], json!({p[1]: rows}))
            }
            "/appstock/app/day/query" => {
                let code = get("code");
                Response::ok(format!(r#"{{"code":0,"msg":"","data":{{"{code}":{{"data":{}}}}}}}"#, self.minutes))
            }
            path => match path.strip_prefix("/q=") {
                Some(codes) => Response::ok(
                    codes.split(',').filter_map(|c| self.quotes.get(c).map(|v| format!("v_{c}=\"{v}\";\n"))).collect::<String>(),
                ),
                None => Response::status(404, ""),
            },
        }
    }

    // An Eastmoney whose servers hang up, with this Tencent; and what was asked.
    fn serve(self) -> (Eastmoney, Arc<Mutex<Vec<String>>>) {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        let http = Stub::http(move |r| {
            if r.url.starts_with("http://east.test") {
                return Err(NetError::Io("EOF".into()));
            }
            log.lock().push(r.url.replace("%2C", ","));
            Ok(self.answer(&r.url))
        });
        let e = Eastmoney {
            http,
            his: "http://east.test".into(),
            push: "http://east.test".into(),
            tencent: "http://tencent.test".into(),
            every: Duration::from_millis(10),
            ..Default::default()
        };
        (e, asked)
    }
}

fn times(bars: &[Bar], loc: chrono_tz::Tz) -> Vec<String> {
    bars.iter().map(|b| local(loc, b.t).format("%m-%d %H:%M").to_string()).collect()
}

fn shanghai_at(s: &str) -> i64 {
    local_ms(SHANGHAI, chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"))
}

// While Eastmoney hangs up, Tencent answers: its bars as Eastmoney's would be
// (opening at their beginnings, A shares' volumes in shares), Hong Kong's
// minutes made of its prices each minute, the prices and names.
#[tokio::test]
async fn tencent_answers_for_eastmoney() {
    let row = |at, o, c, h, l, v| [at, o, c, h, l, v];
    let flat = |at, o, c, h, l| [at, o, c, h, l, "100"];
    let f = FakeTencent {
        mkline: HashMap::from([
            // The opening auction's minute, then the first.
            ("sh600795/m1", vec![
                row("202612020930", "5.46", "5.46", "5.46", "5.46", "3644.00"),
                row("202612020931", "5.45", "5.41", "5.45", "5.41", "25560.00"),
            ]),
            ("sh600795/m5", vec![
                row("202612020935", "5.46", "5.44", "5.47", "5.43", "60000.00"),
                row("202612021450", "5.42", "5.42", "5.43", "5.42", "7219.00"),
            ]),
            ("sh600795/m60", vec![
                flat("202612011030", "5.33", "5.40", "5.41", "5.30"),
                flat("202612011130", "5.40", "5.42", "5.44", "5.39"),
                flat("202612011400", "5.42", "5.45", "5.50", "5.41"),
                flat("202612011500", "5.45", "5.46", "5.48", "5.44"),
                flat("202612021030", "5.46", "5.44", "5.47", "5.40"),
                flat("202612021130", "5.44", "5.42", "5.45", "5.38"),
                flat("202612021400", "5.42", "5.43", "5.44", "5.41"),
            ]),
        ]),
        minutes: r#"[
            {"date":"20261202","data":["0930 347.200 732401 1","0931 349.600 1041811 1","0932 349.000 1245403 1","0935 350.000 1300000 1"]},
            {"date":"20261201","data":["1559 350.200 20000000 1","1600 350.000 20595458 1"]}]"#,
        quotes: HashMap::from([
            ("sh600795", "1~国电电力~600795~5.42~5.46~5.46~928190"),
            ("hkHSI", "100~恒生指数~HSI~22648.750~22800.890~22635.020"),
            ("hk00005", "100~汇丰控股~00005~0.000~98.000~0"),
        ]),
    };
    let (e, asked) = f.serve();
    let get = async |sym: &str, iv: &str, end: i64, limit: usize| {
        e.klines(sym, iv, end, limit).await.unwrap_or_else(|err| panic!("{sym} {iv}: {err:#}"))
    };
    let hk_zone = chrono_tz::Asia::Hong_Kong;

    let days = get("SSE:600795", "1d", 0, 3).await;
    assert_eq!(times(&days, SHANGHAI), ["11-30 09:30", "12-01 09:30", "12-02 09:30"]);
    assert_eq!((days[2].v, days[2].c), (100000.0, 5.1));
    assert_eq!(times(&get("SSE:000001", "1d", 0, 1).await, SHANGHAI), ["12-02 09:30"]);
    // The weeks to Friday 11-20 and 11-27, at their Mondays.
    assert_eq!(times(&get("SSE:600795", "1w", 0, 2).await, SHANGHAI), ["11-16 09:30", "11-23 09:30"]);
    // A page of 1,000 days takes two of Tencent's, the second before the
    // first's.
    let page = get("SSE:600795", "1d", shanghai_at("2026-11-20 15:00"), 1000).await;
    assert_eq!((page.len(), page.last().map(|b| b.t)), (1000, Some(shanghai_at("2026-11-20 09:30"))));
    let second = asked.lock().iter().filter(|a| a.contains("/appstock/app/fqkline/get?param=sh600795,day,,2")).count();
    assert_eq!(second, 2, "{:?}", asked.lock());

    let one = get("SSE:600795", "1m", 0, 10).await;
    assert_eq!(times(&one, SHANGHAI), ["12-02 09:30"]);
    assert_eq!((one[0].o, one[0].c, one[0].v), (5.46, 5.41, (3644.0 + 25560.0) * 100.0));
    assert_eq!(times(&get("SSE:600795", "5m", 0, 10).await, SHANGHAI), ["12-02 09:30", "12-02 14:45"]);
    let four = get("SSE:600795", "4h", 0, 10).await;
    assert_eq!(times(&four, SHANGHAI), ["12-01 09:30", "12-02 09:30"]);
    assert_eq!((four[0].o, four[0].c, four[0].h, four[0].v), (5.33, 5.46, 5.50, 40000.0));

    let hk = get("HKEX:00700", "1m", 0, 10).await;
    assert_eq!(times(&hk, hk_zone), ["12-01 15:58", "12-01 15:59", "12-02 09:30", "12-02 09:31", "12-02 09:34"]);
    let b = hk[2];
    assert_eq!((b.o, b.c, b.h, b.l, b.v), (347.2, 349.6, 349.6, 347.2, 1041811.0), "9:30, the auction's in it");
    assert_eq!((hk[3].o, hk[3].c, hk[3].v), (349.6, 349.0, 1245403.0 - 1041811.0));
    assert_eq!(times(&get("HKEX:00700", "5m", 0, 10).await, hk_zone), ["12-02 09:30"]);

    let ids = ["SSE:600795", "HKEX:HSI", "HKEX:00005"].map(String::from);
    let q = e.quotes(&ids).await.expect("quotes");
    let ticker = |id: &str, last, open| Ticker { symbol: id.into(), last, open, quote_volume: 0.0 };
    assert_eq!(q, [ticker("SSE:600795", 5.42, 5.46), ticker("HKEX:HSI", 22648.75, 22800.89)]);
    let s = e.symbols(&ids[..2]).await.expect("symbols");
    assert_eq!((s[0].desc.as_str(), s[0].tick, s[1].desc.as_str(), s[1].tick), ("国电电力", 0.01, "恒生指数", 0.01));

    let mut streamed = Vec::new();
    let mut push = |b: Bar, _, _| streamed.push(b);
    let stream = tokio::time::timeout(Duration::from_millis(500), e.stream("SSE:600795", "5m", &mut push)).await;
    assert!(stream.is_err(), "the stream ended: {stream:?}");
    assert!(streamed.len() >= 4 && streamed[3].c == 5.42, "{streamed:?}");
}

#[tokio::test]
async fn raw_days_from_tencent() {
    let (mut e, asked) = FakeTencent::default().serve();
    e.adjustment = PriceAdjustment::None;
    let days = e.klines("SSE:600795", "1d", 0, 3).await.expect("days");
    assert_eq!((days.len(), days[2].c), (3, 5.1));
    let last = asked.lock().last().cloned().unwrap_or_default();
    assert!(last.ends_with(','), "{last} wants no qfq");
}

/// The stamps, at their ends, of an A share's bars of `m` minutes on the
/// weekdays `from`..`to`: 0935 to 1130 and 1305 to 1500 of 5, and of 1 the
/// opening auction's 0930 first when `auction` says.
fn a_share_stamps(from: &str, to: &str, m: u32, auction: bool) -> Vec<String> {
    let day = |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date");
    let (mut d, end) = (day(from), day(to));
    let mut out = Vec::new();
    while d <= end {
        if !matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            let date = d.format("%Y%m%d").to_string();
            if m == 1 && auction {
                out.push(format!("{date}0930"));
            }
            for (open, close) in [(9 * 60 + 30, 11 * 60 + 30), (13 * 60, 15 * 60)] {
                let mut t = open + m;
                while t <= close {
                    out.push(format!("{date}{:02}{:02}", t / 60, t % 60));
                    t += m;
                }
            }
        }
        d = d.succ_opt().expect("day");
    }
    out
}

// Eastmoney keeps an A share's newest minutes only: the bars before its first
// are Tencent's, pages of 800 back, and grouped bars only of whole days.
#[tokio::test]
async fn tencent_keeps_the_older_minutes() {
    let rows = |from, m| -> Vec<[&'static str; 6]> {
        a_share_stamps(from, "2026-12-02", m, true)
            .into_iter()
            .map(|s| [&*s.leak(), "5.00", "5.00", "5.00", "5.00", "1.00"])
            .collect()
    };
    let f = FakeTencent {
        mkline: HashMap::from([("sh600795/m5", rows("2026-10-01", 5)), ("sh600795/m1", rows("2026-11-25", 1))]),
        ..Default::default()
    };
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = asked.clone();
    let http = Stub::http(move |r| {
        if r.url.starts_with("http://his-older.test") {
            let u = url::Url::parse(&r.url).expect("url");
            let klt: u32 = u.query_pairs().find(|p| p.0 == "klt").expect("klt").1.parse().expect("klt");
            let lines: Vec<String> = a_share_stamps("2026-12-02", "2026-12-02", klt, false)
                .iter()
                .map(|s| format!("{}-{}-{} {}:{},5.00,5.00,5.00,5.00,7", &s[..4], &s[4..6], &s[6..8], &s[8..10], &s[10..]))
                .collect();
            return Ok(Response::ok(json!({"rc": 0, "data": {"klines": lines}}).to_string()));
        }
        log.lock().push(r.url.replace("%2C", ","));
        Ok(f.answer(&r.url))
    });
    let e = Eastmoney {
        http,
        his: "http://his-older.test".into(),
        push: "http://his-older.test".into(),
        tencent: "http://tencent.test".into(),
        ..Default::default()
    };
    let steady = |bars: &[Bar], step: i64| {
        for w in bars.windows(2) {
            let d = w[1].t - w[0].t;
            assert!(d == step || d == 90 * 60_000 + step || d >= 17 * 3_600_000, "{:?}", times(w, SHANGHAI));
        }
    };
    let get = async |iv: &str, end: i64, limit: usize| e.klines("SSE:600795", iv, end, limit).await.expect("bars");

    let page = get("5m", 0, 1000).await;
    assert_eq!(page.len(), 1000);
    steady(&page, 300_000);
    assert_eq!((page[951].v, page[952].v, times(&page[952..953], SHANGHAI)[0].as_str()), (100.0, 700.0, "12-02 09:30"));
    let count = |s: &str| asked.lock().iter().filter(|a| a.contains(s)).count();
    assert_eq!(count("/appstock/app/kline/mkline?param=sh600795,m5,202612020935,800"), 1, "{:?}", asked.lock());
    assert_eq!(count("/appstock/app/kline/mkline"), 2);
    let older = get("5m", page[0].t - 1, 1000).await;
    assert_eq!(older.len(), 1000);
    let mut joined = older.clone();
    joined.push(page[0]);
    steady(&joined, 300_000);
    let first = get("5m", older[0].t - 1, 1000).await;
    assert_eq!((first.len(), times(&first[..1], SHANGHAI)[0].as_str()), (2160 - 2000, "10-01 09:30"));
    // 3 minutes of Tencent's 1: 800 of them begin inside a day, left out.
    let three = get("3m", 0, 200).await;
    assert_eq!(three.len(), 200);
    steady(&three, 180_000);
    for b in three {
        assert!([300.0, 400.0, 2100.0].contains(&b.v), "a short 3 minutes: {b:?}");
    }
}

#[tokio::test]
async fn tencent_new_sizes() {
    let row = |at, o, c, h, l| [at, o, c, h, l, "100"];
    let f = FakeTencent {
        mkline: HashMap::from([
            ("sh600795/m1", vec![
                row("202612020930", "5.46", "5.46", "5.46", "5.46"),
                row("202612020931", "5.45", "5.41", "5.45", "5.41"),
                row("202612020932", "5.41", "5.42", "5.43", "5.40"),
                row("202612020933", "5.42", "5.44", "5.44", "5.42"),
                row("202612020934", "5.44", "5.43", "5.45", "5.43"),
            ]),
            ("sh600795/m30", vec![row("202612021400", "5.41", "5.43", "5.43", "5.39"), row("202612021430", "5.42", "5.42", "5.43", "5.41")]),
            ("sh600795/m60", vec![
                row("202612011030", "5.33", "5.40", "5.41", "5.30"),
                row("202612011130", "5.40", "5.42", "5.44", "5.39"),
                row("202612011400", "5.42", "5.45", "5.50", "5.41"),
                row("202612011500", "5.45", "5.46", "5.48", "5.44"),
                row("202612021030", "5.46", "5.44", "5.47", "5.40"),
            ]),
        ]),
        minutes: r#"[
            {"date":"20261202","data":["0930 347.200 732401 1","0931 349.600 1041811 1","0932 349.000 1245403 1","0935 350.000 1300000 1"]},
            {"date":"20261201","data":["1559 350.200 20000000 1","1600 350.000 20595458 1"]}]"#,
        ..Default::default()
    };
    let (e, asked) = f.serve();
    let hk = chrono_tz::Asia::Hong_Kong;
    let cases: [(&str, &str, &str, chrono_tz::Tz, &[&str]); 7] = [
        ("SSE:600795", "3m", "sh600795,m1,", SHANGHAI, &["12-02 09:30", "12-02 09:33"]),
        ("SSE:600795", "30m", "sh600795,m30,", SHANGHAI, &["12-02 13:30", "12-02 14:00"]),
        ("SSE:600795", "2h", "sh600795,m60,", SHANGHAI, &["12-01 09:30", "12-01 13:00", "12-02 09:30"]),
        ("SSE:600795", "12h", "sh600795,m60,", SHANGHAI, &["12-01 09:30", "12-02 09:30"]),
        ("SSE:600795", "1M", "sh600795,month,", SHANGHAI, &["10-01 09:30", "11-01 09:30", "12-01 09:30"]),
        ("HKEX:00700", "3m", "day/query", hk, &["12-02 09:30", "12-02 09:33"]),
        ("HKEX:00700", "30m", "day/query", hk, &["12-02 09:30"]),
    ];
    for (sym, iv, asks, tz, want) in cases {
        let bars = e.klines(sym, iv, 0, 3).await.unwrap_or_else(|err| panic!("{sym} {iv}: {err:#}"));
        assert_eq!(times(&bars, tz), want, "{sym} {iv}");
        let last = asked.lock().last().cloned().unwrap_or_default();
        assert!(last.contains(asks), "{sym} {iv}: asked {last}");
    }
    let b = e.klines("SSE:600795", "3m", 0, 3).await.expect("3m")[0];
    assert_eq!((b.o, b.c, b.h, b.l, b.v), (5.46, 5.44, 5.46, 5.40, 40000.0), "the first 3 minutes");
    let b = e.klines("SSE:600795", "1M", 0, 1).await.expect("1M")[0];
    assert_eq!((b.o, b.c, b.v), (5.0, 5.1, 100000.0), "this month");
}
