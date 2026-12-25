//! yahoo_test.go, the Yahoo tests of market_test.go and intervals_test.go.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicUsize, Ordering},
};

use chrono::{TimeZone, Weekday};
use rb_net::{Request, Response, Stub, Transport};
use serde_json::json;

use super::*;
use crate::{
    instrument::{FUTURES, us_session},
    listed::LONDON,
};

const H: i64 = 3_600_000;

fn at_ms(tz: Tz, y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    tz.with_ymd_and_hms(y, m, d, h, mi, s).earliest().expect("a time").timestamp_millis()
}

/// Unix ms of a time in 2026 in New York.
fn ny(m: u32, d: u32, h: u32, mi: u32) -> i64 {
    at_ms(NEW_YORK, 2026, m, d, h, mi, 0)
}

fn clock(t: i64, tz: Tz) -> chrono::DateTime<Tz> {
    local(tz, t)
}

fn hm_of(t: i64, tz: Tz) -> (u32, u32) {
    let d = local(tz, t);
    (d.hour(), d.minute())
}

fn inst(id: &str) -> Instrument {
    instrument_of(id).expect(id)
}

fn yahoo(http: Http) -> Yahoo {
    Yahoo { http, ..Default::default() }
}

fn chart_body(gran: &str, ts: &[i64], close: &[f64], vol: &[f64], extra: &str) -> String {
    let meta = format!(r#"{{"exchangeTimezoneName":"America/New_York","dataGranularity":"{gran}"{extra}}}"#);
    let meta: Value = serde_json::from_str(&meta).expect("meta");
    json!({"chart": {"result": [{"meta": meta, "timestamp": ts,
        "indicators": {"quote": [{"open": close, "high": close, "low": close, "close": close, "volume": vol}]}}], "error": null}})
    .to_string()
}

fn chart(gran: &str, ts: &[i64], close: &[f64], vol: &[f64], extra: &str, interval: &str) -> anyhow::Result<Chart> {
    parse_chart(chart_body(gran, ts, close, vol, extra).as_bytes(), interval)
}

#[test]
fn parse_chart_folds_the_quote() {
    // Minutes, the quote 58 seconds into the last one, higher.
    let c = chart("1m", &[600, 660, 718], &[1., 2., 3.], &[4., 5., 0.], "", "1m").unwrap();
    assert_eq!(c.bars.len(), 2);
    assert_eq!(c.bars[1], Bar { t: 660_000, o: 2., h: 3., l: 2., c: 3., v: 5., buy: 0. });
    // Ten minutes late, the quote can be the only row: no bar opens there.
    assert!(chart("1m", &[718], &[3.], &[0.], "", "1m").unwrap().bars.is_empty());
    let s = |m, d, h, mi, sec| at_ms(NEW_YORK, 2026, m, d, h, mi, sec) / 1000;
    let mon = s(10, 26, 0, 0, 0);
    let thu = s(10, 29, 1, 23, 19);
    let c = chart("1wk", &[mon - 7 * 86_400, mon, thu], &[10., 11., 9.], &[100., 200., 50.], "", "1wk").unwrap();
    assert_eq!(c.bars.len(), 2);
    assert_eq!((c.bars[1].c, c.bars[1].l, c.bars[1].v), (9., 9., 200.));
    // The week the clocks go forward opens an hour less than a week after.
    let (mar2, mar9) = (s(3, 2, 0, 0, 0), s(3, 9, 0, 0, 0));
    let c = chart("1wk", &[mar2 - 7 * 86_400, mar2, mar9], &[1., 2., 3.], &[1., 1., 1.], "", "1wk").unwrap();
    assert_eq!(c.bars.len(), 3);

    let fut = r#","instrumentType":"FUTURE""#;
    let n = |m, d, h, mi, sec| s(m, d, h, mi, sec);
    let cases: [(&str, &str, [i64; 3], &str, usize, i64); 13] = [
        ("Sunday evening", "1d", [n(12, 3, 0, 0, 0), n(12, 4, 0, 0, 0), n(12, 6, 22, 57, 34)], fut, 3, n(12, 7, 0, 0, 0)),
        ("Sunday evening, later", "1d", [n(12, 3, 0, 0, 0), n(12, 4, 0, 0, 0), n(12, 6, 22, 57, 39)], fut, 3, n(12, 7, 0, 0, 0)),
        ("past midnight, still a quote", "1d", [n(12, 3, 0, 0, 0), n(12, 4, 0, 0, 0), n(12, 7, 0, 5, 2)], fut, 3, n(12, 7, 0, 0, 0)),
        ("past midnight, listed", "1d", [n(12, 3, 0, 0, 0), n(12, 4, 0, 0, 0), n(12, 7, 0, 0, 0)], fut, 3, n(12, 7, 0, 0, 0)),
        ("Monday's own", "1d", [n(12, 4, 0, 0, 0), n(12, 7, 0, 0, 0), n(12, 7, 11, 39, 27)], fut, 2, n(12, 7, 0, 0, 0)),
        ("Monday evening trades Tuesday", "1d", [n(12, 4, 0, 0, 0), n(12, 7, 0, 0, 0), n(12, 7, 18, 30, 0)], fut, 3, n(12, 8, 0, 0, 0)),
        ("Friday after the close", "1d", [n(12, 3, 0, 0, 0), n(12, 4, 0, 0, 0), n(12, 4, 16, 59, 0)], fut, 2, n(12, 4, 0, 0, 0)),
        ("clocks back", "1d", [n(10, 29, 0, 0, 0), n(10, 30, 0, 0, 0), n(11, 1, 19, 0, 0)], fut, 3, n(11, 2, 0, 0, 0)),
        ("clocks forward", "1d", [n(3, 5, 0, 0, 0), n(3, 6, 0, 0, 0), n(3, 8, 19, 0, 0)], fut, 3, n(3, 9, 0, 0, 0)),
        ("a stock's Monday", "1d", [n(12, 3, 9, 30, 0), n(12, 4, 9, 30, 0), n(12, 7, 10, 15, 0)], "", 3, n(12, 7, 9, 30, 0)),
        ("a future's week", "1wk", [n(11, 23, 0, 0, 0), n(11, 30, 0, 0, 0), n(12, 6, 22, 57, 34)], fut, 3, n(12, 7, 0, 0, 0)),
        ("a future's month", "1mo", [n(4, 1, 0, 0, 0), n(5, 1, 0, 0, 0), n(5, 31, 19, 0, 0)], fut, 3, n(6, 1, 0, 0, 0)),
        ("a stock's month", "1mo", [n(11, 1, 0, 0, 0), n(12, 1, 0, 0, 0), n(12, 7, 11, 50, 37)], "", 2, n(12, 1, 0, 0, 0)),
    ];
    for (name, gran, ts, extra, bars, last) in cases {
        let got = chart(gran, &ts, &[1., 2., 3.], &[10., 20., 5.], extra, gran).expect(name);
        let b = got.bars[got.bars.len() - 1];
        assert_eq!((got.bars.len(), b.t, b.c), (bars, last * 1000, 3.), "{name}");
    }
    let jp = |d, h, mi| at_ms(TOKYO, 2026, 12, d, h, mi, 0) / 1000;
    let c = chart("1d", &[jp(3, 9, 0), jp(4, 9, 0), jp(7, 15, 45)], &[1., 2., 3.], &[1., 1., 0.], r#","exchangeTimezoneName":"Asia/Tokyo""#, "1d").unwrap();
    assert_eq!(c.bars.len(), 3);
    assert_eq!(c.bars[2].t, jp(7, 9, 0) * 1000);
    // Hours asked as 1h come back as 60m.
    chart("60m", &[3600], &[1.], &[1.], "", "1h").unwrap();
    // Nothing traded in the range: no bars, no error.
    let empty = br#"{"chart":{"result":[{"meta":{"dataGranularity":"1d"},"indicators":{"quote":[{}]}}],"error":null}}"#;
    assert!(parse_chart(empty, "1h").unwrap().bars.is_empty());
}

#[test]
fn session_start_by_market() {
    let (nq, aapl, eur) = (inst("CME:NQ"), inst("US:AAPL"), inst("FX:EURUSD"));
    let utc = |m, d, h, mi| at_ms(chrono_tz::UTC, 2026, m, d, h, mi, 0);
    let cases = [
        (&nq, ny(10, 29, 1, 30), ny(10, 28, 18, 0)),
        (&nq, ny(10, 28, 18, 0), ny(10, 28, 18, 0)),
        (&nq, ny(10, 28, 16, 59), ny(10, 27, 18, 0)),
        (&nq, ny(1, 15, 3, 0), ny(1, 14, 18, 0)),
        (&aapl, ny(10, 28, 15, 55), ny(10, 28, 9, 30)),
        (&aapl, ny(1, 15, 10, 30), ny(1, 15, 9, 30)),
        (&eur, utc(11, 27, 21, 0), utc(11, 27, 0, 0)),
        (&eur, utc(7, 2, 23, 30), utc(7, 2, 23, 0)),
        (&eur, utc(7, 2, 22, 30), utc(7, 1, 23, 0)),
    ];
    for (i, at, want) in cases {
        assert_eq!(i.session_start(at), want, "{} at {}", i.code, clock(at, NEW_YORK));
    }
}

#[test]
fn group_bars_from_the_session() {
    let (nq, aapl, eur) = (inst("CME:NQ"), inst("US:AAPL"), inst("FX:EURUSD"));
    let hourly = |from: i64, n: i64, skip: fn(i64) -> bool| -> Vec<Bar> {
        (0..n)
            .filter(|i| !skip(from + i * H))
            .map(|i| {
                let f = i as f64;
                Bar { t: from + i * H, o: f, h: f + 0.5, l: f - 0.5, c: f, v: 1., buy: 0. }
            })
            .collect()
    };
    let opens = |got: &[Bar], tz: Tz, f: &str| -> Vec<String> { got.iter().map(|b| clock(b.t, tz).format(f).to_string()).collect() };
    let bars = hourly(ny(10, 27, 20, 0), 21, |t| hm_of(t, NEW_YORK).0 == 17);
    let got = group_bars(&bars, 4, H, &|t| nq.session_start(t), bars[0].t);
    assert_eq!(opens(&got, NEW_YORK, "%H:%M"), ["22:00", "02:00", "06:00", "10:00", "14:00"]);
    let g = got[1];
    assert_eq!((g.o, g.c, g.h, g.l, g.v), (6., 9., 9.5, 5.5, 4.));
    assert_eq!(got[got.len() - 1].v, 3.);
    let day = hourly(ny(10, 28, 9, 30), 7, |_| false);
    let got = group_bars(&day, 4, H, &|t| aapl.session_start(t), day[0].t);
    assert_eq!(got.len(), 2);
    assert_eq!(hm_of(got[1].t, NEW_YORK), (13, 30));
    assert_eq!((got[0].v, got[1].v), (4., 3.));
    let p = Yahoo::default().plan(&eur, "1d").unwrap();
    assert_eq!((p.src.name, p.group), ("1h", 24));
    let days = hourly(at_ms(LONDON, 2026, 10, 24, 0, 0, 0), 74, |_| false);
    let got = group_bars(&days, 24, H, &|t| eur.session_start(t), days[0].t);
    assert_eq!(opens(&got, LONDON, "%d %H:%M"), ["24 00:00", "25 00:00", "26 00:00", "27 00:00"]);
    assert_eq!((got[1].v, got[1].c), (25., 48.));
}

fn params(url: &str) -> (String, HashMap<String, String>) {
    let u = url::Url::parse(url).expect("a URL");
    (u.path().to_owned(), u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
}

/// (interval, period1, period2) of each request.
type Asks = Arc<parking_lot::Mutex<Vec<(String, i64, i64)>>>;

/// Serves hourly, minute and daily bars of every market, as Yahoo does: from
/// `days` ago on, not in the hour before 18:00 New York time, and only as far
/// back as Yahoo keeps them. It records what it was asked.
fn fake_yahoo(days: i64) -> (Http, Asks) {
    let first = Utc::now().timestamp() - days * 86_400;
    let asked = Asks::default();
    let log = asked.clone();
    let http = Stub::http(move |r| {
        let (path, q) = params(&r.url);
        let num = |k: &str| q.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        let (mut p1, mut p2) = (num("period1"), num("period2"));
        let iv = q.get("interval").cloned().unwrap_or_default();
        log.lock().push((iv.clone(), p1, p2));
        let size = granularity(&iv);
        let now = Utc::now().timestamp();
        let lim = match iv.as_str() {
            "1m" => 30,
            "5m" | "15m" | "30m" => 60,
            "1h" => 730,
            _ => 0,
        };
        let refuse = |status: u16, code: &str, text: String| {
            Ok(Response::status(status, format!(r#"{{"chart":{{"result":null,"error":{{"code":"{code}","description":"{text}"}}}}}}"#)))
        };
        if lim > 0 && p1 < now - lim * 86_400 {
            return refuse(422, "Unprocessable Entity", format!("{iv} data not available"));
        }
        if iv == "1m" && p2 - p1 > 8 * 86_400 {
            return refuse(422, "Unprocessable Entity", "Only 8 days worth of 1m granularity data are allowed to be fetched per request.".into());
        }
        if p2 <= first {
            return refuse(400, "Bad Request", format!("Data doesn't exist for startDate = {p1}, endDate = {p2}"));
        }
        if size >= 86_400 {
            // Yahoo stretches daily ranges to whole days
            (p1, p2) = (p1 / 86_400 * 86_400, (p2 / 86_400 + 1) * 86_400);
        }
        let start = p1.max(first);
        let stock = !path.ends_with("%3DF") && !path.ends_with("=F");
        let (open, closes) = if q.get("includePrePost").is_some_and(|v| v == "true") { (4 * 60, 20 * 60) } else { (570, 16 * 60) };
        let (mut ts, mut cl, mut vol) = (Vec::new(), Vec::new(), Vec::new());
        let mut t = start / size * size;
        while t < p2 && t <= now {
            let at = local(NEW_YORK, t * 1000);
            let m = i64::from(at.hour() * 60 + at.minute());
            let weekend = matches!(at.weekday(), Weekday::Sat | Weekday::Sun);
            let shut = size < 86_400 && (at.hour() == 17 || stock && (weekend || m < open || i64::from(at.hour()) * 60 >= closes));
            if !shut {
                ts.push(t);
                cl.push((t / size % 1000) as f64 / 4.0);
                // Yahoo gives the bar holding period1 no volume
                vol.push(if t <= p1 && p1 < t + size { 0.0 } else { 1.0 });
            }
            t += size;
        }
        Ok(Response::ok(chart_body(&iv, &ts, &cl, &vol, "")))
    });
    (http, asked)
}

#[tokio::test]
async fn yahoo_klines_pages() {
    let (http, asked) = fake_yahoo(400);
    let y = yahoo(http);
    for iv in ["1h", "4h", "1m"] {
        let first = y.klines("CME:MNQ", iv, 0, 1000).await.unwrap();
        assert_eq!(first.len(), 1000, "{iv}");
        let older = y.klines("CME:MNQ", iv, first[0].t - 1, 1000).await.unwrap();
        assert_eq!(older.len(), 1000, "{iv}");
        assert!(older[older.len() - 1].t < first[0].t, "{iv}");
        let all: Vec<Bar> = older.iter().chain(&first).copied().collect();
        assert!(all.windows(2).all(|w| w[1].t > w[0].t), "{iv}");
        assert!(all.iter().all(|b| b.v != 0.0), "{iv}: a bar lost its volume");
        if iv == "4h" {
            let nq = inst("CME:MNQ");
            let offset = |t: i64| {
                use chrono::Offset;
                clock(t, NEW_YORK).offset().fix().local_minus_utc()
            };
            for b in &all {
                let from = nq.session_start(b.t);
                let h = hm_of(b.t, NEW_YORK).0;
                assert!((h + 6) % 4 == 0 || offset(b.t) != offset(from), "a 4-hour bar opens at {}", clock(b.t, NEW_YORK));
            }
            let g = older[older.len() - 1];
            assert!(g.v == 4.0 || hm_of(g.t, NEW_YORK).0 == 14, "the older page's last group has {} hours", g.v);
        }
    }
    let days = y.klines("CME:MNQ", "1d", 0, 300).await.unwrap();
    assert_eq!(days.len(), 300);
    asked.lock().clear();
    let rest = y.klines("CME:MNQ", "1d", days[0].t - 1, 300).await.unwrap();
    // A page short of 300 asks for the rest at once, not in widening steps.
    assert_eq!(asked.lock().len(), 2, "{:?}", asked.lock());
    assert!(!rest.is_empty() && rest.len() < 300 && rest[rest.len() - 1].t < days[0].t, "{}", rest.len());
    asked.lock().clear();
    let mut mins: Vec<Bar> = Vec::new();
    let mut end = 0;
    loop {
        let page = y.klines("US:AAPL", "1m", end, 1000).await.unwrap();
        let n = page.len();
        if n > 0 {
            end = page[0].t - 1;
        }
        mins.splice(0..0, page);
        if n < 1000 {
            break;
        }
    }
    let span = Utc::now().timestamp_millis() - mins[0].t;
    assert!((26 * DAY..=30 * DAY).contains(&span), "minutes reach back {} days", span / DAY);
    assert_eq!(y.klines("US:AAPL", "1m", 0, 3000).await.unwrap().len(), 3000);
    for (iv, p1, p2) in asked.lock().iter() {
        assert!(p2 - p1 <= 7 * 86_400 + 60, "asked for {iv} {p1} {p2}");
    }
    assert!(y.klines("CME:XX", "1h", 0, 10).await.is_err(), "an unknown market's bars");
}

/// Streams until `n` bars came.
async fn stream_n(y: &Yahoo, id: &str, iv: &str, n: usize) -> Vec<Bar> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut f = move |b: Bar, _: bool, _: i64| {
        let _ = tx.send(b);
    };
    let mut got = Vec::new();
    tokio::select! {
        r = y.stream(id, iv, &mut f) => panic!("the stream ended: {r:?}"),
        () = async {
            while got.len() < n {
                got.push(rx.recv().await.expect("a bar"));
            }
        } => {}
    }
    got
}

#[tokio::test(start_paused = true)]
async fn yahoo_stream() {
    let (http, asked) = fake_yahoo(10);
    let y = Yahoo { every: Duration::from_millis(1), ..yahoo(http) };
    let got = stream_n(&y, "US:AAPL", "1h", 4).await;
    // The bar before the newest comes again only when an hour older.
    let again = if got[1].t - got[0].t > H { got[1].t } else { got[0].t };
    assert!(got[1].t == got[3].t && got[2].t == again && got[1].t - got[0].t >= H && got[2].v != 0.0, "{got:?}");
    let asked = asked.lock();
    assert!(Utc::now().timestamp() - asked[0].1 >= 3 * 86_400);
    assert_eq!(asked[1].1 * 1000, got[1].t - H - 1000);
}

/// A future's days, streamed while one trades that Yahoo has yet to list:
/// every poll lands on one bar, at midnight New York time.
#[tokio::test(start_paused = true)]
async fn yahoo_stream_day_quote() {
    let now = local(NEW_YORK, Utc::now().timestamp_millis());
    let mut today = now.date_naive();
    if now.hour() >= 18 {
        today = today.succ_opt().unwrap();
    }
    let midnight = |d: NaiveDate| local_ms(NEW_YORK, d.and_time(NaiveTime::MIN)) / 1000;
    let listed: Vec<i64> = (1..=40)
        .rev()
        .map(|n| today - TimeDelta::days(n))
        .filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun))
        .map(midnight)
        .collect();
    let last = listed[listed.len() - 1];
    let tick = AtomicUsize::new(0);
    let http = Stub::http(move |r| {
        let p1: i64 = params(&r.url).1["period1"].parse().unwrap();
        let quote = Utc::now().timestamp() + 1 + tick.fetch_add(1, Ordering::Relaxed) as i64;
        let mut ts: Vec<i64> = listed.iter().copied().filter(|&d| d >= p1).collect();
        ts.push(quote);
        let cl: Vec<f64> = (0..ts.len()).map(|i| 2000.0 + i as f64).collect();
        Ok(Response::ok(chart_body("1d", &ts, &cl, &cl, r#","instrumentType":"FUTURE""#)))
    });
    let y = Yahoo { every: Duration::from_millis(1), ..yahoo(http) };
    let opens: HashSet<i64> = stream_n(&y, "CME:GC", "1d", 8).await.iter().map(|b| b.t).collect();
    assert_eq!(opens, HashSet::from([midnight(today) * 1000, last * 1000]));
}

#[tokio::test]
async fn yahoo_quotes_partly() {
    let down = Arc::new(parking_lot::Mutex::new(HashSet::<String>::new()));
    let d = down.clone();
    let http = Stub::http(move |r| {
        let (path, q) = params(&r.url);
        let syms: Vec<&str> = q.get("symbols").map_or(Vec::new(), |s| s.split(',').collect());
        let spark = path.ends_with("/spark");
        if spark && !d.lock().contains(&format!("spark {}", syms[0])) {
            let out: serde_json::Map<String, Value> =
                syms.iter().map(|s| (s.to_string(), json!({"close": [2], "chartPreviousClose": 1}))).collect();
            return Ok(Response::ok(Value::Object(out).to_string()));
        }
        if !spark && !d.lock().contains(&path.replace("%3D", "=")) {
            let now = Utc::now().timestamp() / 3600 * 3600;
            return Ok(Response::ok(chart_body("1h", &[now - 3600, now], &[1.1, 1.2], &[1., 1.], "")));
        }
        Ok(Response::status(500, ""))
    });
    let y = yahoo(http);
    let mut ids: Vec<String> = vec!["FX:EURUSD".into(), "FX:GBPUSD".into()];
    ids.extend((0..25).map(|i| format!("US:S{i:02}")));
    down.lock().extend(["/v8/finance/chart/EURUSD=X".to_string(), "spark S20".to_string()]);
    let got = y.quotes(&ids).await.unwrap();
    assert_eq!(got.len(), 21);
    assert_eq!((&*got[0].symbol, &*got[1].symbol, &*got[20].symbol), ("FX:GBPUSD", "US:S00", "US:S19"));
    down.lock().extend(["/v8/finance/chart/GBPUSD=X".to_string(), "spark S00".to_string()]);
    assert!(y.quotes(&ids).await.is_err(), "all down");
}

#[test]
fn parse_spark_takes_the_last_close() {
    let body = br#"{"NQ=F":{"timestamp":[1],"symbol":"NQ=F","close":[29739.5,null],"chartPreviousClose":29979.5},"AAPL":{"close":[343.83],"chartPreviousClose":347.1},"ZZZ":{"close":[null]}}"#;
    let by = [("NQ=F", "CME:NQ"), ("AAPL", "US:AAPL"), ("ZZZ", "US:ZZZ")].into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let got = parse_spark(body, &by).unwrap();
    let t = |s: &str, open, last| Ticker { symbol: s.into(), open, last, ..Default::default() };
    assert_eq!(got, [t("CME:NQ", 29979.5, 29739.5), t("US:AAPL", 347.1, 343.83)]);
}

#[test]
fn parse_search_keeps_new_york() {
    let body = br#"{"quotes":[
        {"symbol":"AAPL","quoteType":"EQUITY","exchange":"NMS","shortname":"Apple Inc.","longname":"Apple Inc."},
        {"symbol":"SAAPL=F","quoteType":"FUTURE","exchange":"CME","shortname":"Apple Inc Stock Futures"},
        {"symbol":"AAPL.TO","quoteType":"EQUITY","exchange":"TOR","shortname":"APPLE CDR"},
        {"symbol":"BRK-B","quoteType":"EQUITY","exchange":"NYQ","shortname":"Berkshire Hathaway Inc. New"},
        {"symbol":"QQQ","quoteType":"ETF","exchange":"NGM","shortname":"Invesco QQQ Trust, Series 1"},
        {"symbol":"APC","quoteType":"EQUITY","exchange":"GER","shortname":"Apple Inc. R"},
        {"symbol":"BRKB-USD","quoteType":"CRYPTOCURRENCY","exchange":"CCC"}]}"#;
    let got = parse_search(body).unwrap();
    let ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["US:AAPL", "US:BRK-B", "US:QQQ"]);
    assert_eq!((&*got[0].name, &*got[1].ticker), ("Apple Inc.", "BRK-B"));
}

#[test]
fn instruments_of_yahoo() {
    for (id, want) in [("CME:NQ", "NQ=F"), ("CME:MNQ", "MNQ=F"), ("US:AAPL", "AAPL"), ("US:BRK-B", "BRK-B")] {
        assert_eq!(inst(id).ticker, want);
        assert!(is_yahoo(id), "{id}");
    }
    for id in ["BTCUSDT", "CME:XX", "US:", "NASDAQ:AAPL"] {
        assert!(instrument_of(id).is_none(), "{id} is a market");
    }
    for f in FUTURES.iter() {
        assert!(f.tick > 0.0 && f.delay == Duration::from_secs(600) && f.ticker.ends_with("=F"), "{f:?}");
        let m = 1.0 % f.tick;
        assert!(m <= 1e-9 || (m - f.tick).abs() <= 1e-9, "{} ticks of {} don't make a point", f.code, f.tick);
    }
}

#[test]
fn plan_of_each_size() {
    let (nq, aapl) = (inst("CME:NQ"), inst("US:AAPL"));
    let cases = [
        (&nq, false, "1h", "1h", 1, false),
        (&nq, false, "4h", "1h", 4, false),
        (&nq, true, "1m", "1m", 1, true),
        (&nq, true, "5m", "5m", 1, true),
        (&nq, true, "15m", "15m", 1, true),
        (&nq, true, "1h", "30m", 2, true),
        (&nq, true, "4h", "30m", 8, true),
        (&nq, true, "1d", "1d", 1, false),
        (&nq, true, "1w", "1wk", 1, false),
        (&aapl, true, "4h", "1h", 4, false),
    ];
    for (i, rth, iv, src, group, filtered) in cases {
        let p = Yahoo { rth, ..Default::default() }.plan(i, iv).unwrap();
        assert_eq!((p.src.name, p.group, p.rth), (src, group, filtered), "{} {iv} rth {rth}", i.code);
    }
    let p = Yahoo::default().plan(&nq, "7m").unwrap();
    assert_eq!((p.src.name, p.group), ("1m", 7));
    let at = |h, m| ny(10, 28, h, m);
    for (t, want) in [(at(9, 29), false), (at(9, 30), true), (at(16, 14), true), (at(16, 15), false), (at(18, 0), false), (at(3, 0), false)] {
        assert_eq!(in_rth(t), want, "{}", clock(t, NEW_YORK));
    }
}

#[tokio::test(start_paused = true)]
async fn yahoo_rth() {
    let (http, _) = fake_yahoo(400);
    let mut y = Yahoo { rth: true, ..yahoo(http.clone()) };
    let hours = y.klines("CME:NQ", "1h", 0, 1000).await.unwrap();
    // Half hours go back 60 days: about 40 days of 7 hours.
    assert!(hours.len() >= 200 && hours.len() < 1000, "{}", hours.len());
    assert!(Utc::now().timestamp_millis() - hours[0].t <= 60 * DAY);
    for b in &hours {
        let (h, m) = hm_of(b.t, NEW_YORK);
        let min = h * 60 + m;
        assert!((570..=930).contains(&min) && min % 60 == 30 && (b.v == 2.0 || b.t == hours[hours.len() - 1].t), "{} of {}", clock(b.t, NEW_YORK), b.v);
    }
    let quarters = y.klines("CME:NQ", "15m", 0, 1000).await.unwrap();
    assert!(quarters.iter().all(|b| in_rth(b.t)));
    let eth = yahoo(http).klines("CME:NQ", "15m", 0, 1000).await.unwrap();
    assert_eq!(quarters.len(), 1000);
    assert!(eth[0].t > quarters[0].t);
    y.every = Duration::from_millis(1);
    for b in stream_n(&y, "CME:NQ", "1h", 4).await {
        assert!(in_rth(b.t) && since_midnight(b.t) % H == 1_800_000, "streamed an hour at {}", clock(b.t, NEW_YORK));
    }
}

#[tokio::test]
async fn yahoo_eth() {
    let (http, asked) = fake_yahoo(400);
    let y = Yahoo { eth: true, ..yahoo(http.clone()) };
    let hours = y.klines("US:AAPL", "1h", 0, 300).await.unwrap();
    let mut sessions = HashSet::new();
    for b in &hours {
        let (h, m) = hm_of(b.t, NEW_YORK);
        assert!(m == 0 && (4..20).contains(&h) && (b.v == 2.0 || b.t == hours[hours.len() - 1].t), "{} of {}", clock(b.t, NEW_YORK), b.v);
        sessions.insert(us_session(b.t));
    }
    assert_eq!(sessions.len(), 3, "{sessions:?}");
    assert!(asked.lock().iter().all(|a| a.0 == "30m"), "{:?}", asked.lock());
    let rth = yahoo(http.clone()).klines("US:AAPL", "15m", 0, 200).await.unwrap();
    assert!(rth.iter().all(|b| us_session(b.t) == Session::Regular));
    let eth = y.klines("CME:NQ", "15m", 0, 50).await.unwrap();
    let plain = yahoo(http).klines("CME:NQ", "15m", 0, 50).await.unwrap();
    assert_eq!(eth, plain, "ETH changed a future's bars");
}

const NVDA: &str = include_str!("../testdata/yahoo_nvda_5m_prepost.json");

#[test]
fn parse_chart_pre_post() {
    let c = parse_chart(NVDA.as_bytes(), "5m").unwrap();
    let r: Vec<ChartResult> = results(NVDA.as_bytes()).unwrap();
    let p = trading_periods(&r[0].meta.sessions);
    assert_eq!(p.len(), 3);
    assert!(p[0].session == Session::Pre && p[2].session == Session::Post && p[1].start == p[0].end, "{p:?}");
    let count = |s| c.bars.iter().filter(|b| us_session(b.t) == s).count();
    assert_eq!((c.bars.len(), count(Session::Pre), count(Session::Regular), count(Session::Post)), (192, 66, 78, 48));
    let last = c.bars[c.bars.len() - 1];
    assert_eq!((hm_of(last.t, NEW_YORK), last.c), ((19, 55), 133.63));
    let p = trading_periods(&json!([[{"start":10,"end":20}],[{"start":30,"end":40}]]));
    assert_eq!(p.len(), 2);
    assert_eq!(p[1], TradingPeriod { start: 30, end: 40, session: Session::Regular });
}

#[test]
fn parse_extended_after_hours_and_before() {
    let q = parse_extended(NVDA.as_bytes()).unwrap().expect("after hours");
    assert_eq!((q.session, q.price, q.base, hm_of(q.at, NEW_YORK)), (Session::Post, 133.63, 138.81, (19, 59)));
    assert!((q.change() - (133.63 / 138.81 - 1.0)).abs() <= 1e-12);
    let mut r: Value = serde_json::from_str(NVDA).unwrap();
    let cut = |r: &mut Value, n: usize| {
        let res = &mut r["chart"]["result"][0];
        res["timestamp"].as_array_mut().unwrap().truncate(n);
        res["indicators"]["quote"][0]["close"].as_array_mut().unwrap().truncate(n);
    };
    // Cut at 15:00: the regular session's.
    let ts = r["chart"]["result"][0]["timestamp"].as_array().unwrap();
    let n = ts.iter().rposition(|t| hm_of(t.as_i64().unwrap() * 1000, NEW_YORK).0 < 15).unwrap() + 1;
    cut(&mut r, n);
    assert_eq!(parse_extended(r.to_string().as_bytes()).unwrap(), None);
    // Before 9:30: the pre-market's, from the day before's close.
    cut(&mut r, 10);
    assert_eq!(parse_extended(r.to_string().as_bytes()).unwrap().expect("pre-market").session, Session::Pre);
}

#[test]
fn parse_chart_close_only_rows() {
    let body = |gran: &str, ts: &[i64], o: &[f64], h: &[f64], l: &[f64], c: &[f64], v: &[f64]| {
        json!({"chart": {"result": [{"meta": {"exchangeTimezoneName": "America/Sao_Paulo", "dataGranularity": gran}, "timestamp": ts,
            "indicators": {"quote": [{"open": o, "high": h, "low": l, "close": c, "volume": v}]}}], "error": null}})
        .to_string()
    };
    let days = body("1d", &[1797339600, 1797426000], &[39.37, 0.], &[39.6, 0.], &[38.86, 0.], &[39.04, 38.91], &[63693800., 0.]);
    let days = parse_chart(days.as_bytes(), "1d").unwrap();
    assert_eq!(days.bars.len(), 2);
    assert_eq!(days.bars[1], Bar { t: 1797426000_000, o: 38.91, h: 38.91, l: 38.91, c: 38.91, v: 0., buy: 0. });
    let weeks = body("1wk", &[1797217200, 1797455130], &[39.99, 0.], &[40.24, 0.], &[38.86, 0.], &[39.04, 38.91], &[114457700., 0.]);
    let weeks = parse_chart(weeks.as_bytes(), "1wk").unwrap();
    assert_eq!(weeks.bars.len(), 1);
    assert_eq!((weeks.bars[0].l, weeks.bars[0].c), (38.86, 38.91));
}

#[test]
fn parse_chart_applies_adjusted_close() {
    let body = br#"{"chart":{"result":[{"meta":{"exchangeTimezoneName":"America/New_York","dataGranularity":"1d"},"timestamp":[8640000,8726400],"indicators":{"quote":[{"open":[10,20],"high":[12,22],"low":[8,18],"close":[10,20],"volume":[100,200]}],"adjclose":[{"adjclose":[5,20]}]}}],"error":null}}"#;
    let c = parse_chart(body, "1d").unwrap();
    assert_eq!(c.bars.len(), 2);
    assert_eq!(c.bars[0], Bar { t: 8640000000, o: 5., h: 6., l: 4., c: 5., v: 100., buy: 0. });
    assert_eq!(c.bars[1], Bar { t: 8726400000, o: 20., h: 22., l: 18., c: 20., v: 200., buy: 0. });
}

#[tokio::test]
async fn yahoo_chart_asks_for_adjusted_close() {
    let stub = Stub::new(|_: &Request| {
        Ok(Response::ok(r#"{"chart":{"result":[{"meta":{"dataGranularity":"1d"},"timestamp":[8640000],"indicators":{"quote":[{"open":[10],"high":[12],"low":[8],"close":[10],"volume":[100]}],"adjclose":[{"adjclose":[5]}]}}],"error":null}}"#))
    });
    let seen = stub.seen();
    let y = yahoo(Http::new(stub));
    let i = Instrument { code: "AAPL".into(), ticker: "AAPL".into(), ..Default::default() };
    let bars = y.fetch_chart(&i, yahoo_interval("1d").unwrap(), 100, 200, false).await.unwrap();
    let seen = seen.lock();
    assert_eq!((seen.len(), bars.len(), bars[0].c), (1, 1, 5.0));
    let q = params(&seen[0].url).1;
    assert_eq!((&*q["includeAdjustedClose"], &*q["events"]), ("true", "div,split"));
}

#[test]
fn parse_chart_skips_and_checks_sizes() {
    let body = br#"{"chart":{"result":[{"meta":{"timezone":"EDT","exchangeTimezoneName":"America/New_York","dataGranularity":"1d"},"timestamp":[8640000,8726400,8812800],"events":{"splits":{"8726400":{"date":8726400,"numerator":4,"denominator":1}}},"indicators":{"quote":[{"open":[1,null,3],"high":[2,null,4],"low":[0.5,null,2.5],"close":[1.5,null,3.5],"volume":[10,null,30]}]}}],"error":null}}"#;
    let c = parse_chart(body, "1d").unwrap();
    assert_eq!((c.bars.len(), c.skipped, c.splits, &*c.timezone), (2, 1, 1, "America/New_York"));
    assert_eq!(c.bars[1], Bar { t: 8812800000, o: 3., h: 4., l: 2.5, c: 3.5, v: 30., buy: 0. });
    let e = parse_chart(body, "1h").unwrap_err();
    assert!(e.to_string().contains("got 1d"), "{e}");
    let intraday = br#"{"chart":{"result":[{"meta":{"exchangeTimezoneName":"America/New_York","dataGranularity":"1m","tradingPeriods":[[{"start":180,"end":300}]]},"timestamp":[180,240,300],"indicators":{"quote":[{"open":[1,2,3],"high":[1,2,3],"low":[1,2,3],"close":[1,2,3],"volume":[5,6,0]}]}}],"error":null}}"#;
    let c = parse_chart(intraday, "1m").unwrap();
    assert_eq!((c.bars.len(), c.skipped, c.bars[1].t), (2, 1, 240000), "closing quote kept as a bar");
    let sunday = br#"{"chart":{"result":[{"meta":{"dataGranularity":"1m","tradingPeriods":[[{"start":600,"end":900}]]},"timestamp":[480,540,600],"indicators":{"quote":[{"open":[1,2,3],"high":[1,2,3],"low":[1,2,3],"close":[1,2,3],"volume":[5,6,7]}]}}],"error":null}}"#;
    assert_eq!(parse_chart(sunday, "1m").unwrap().bars.len(), 3);
    assert!(parse_chart(br#"{"chart":{"result":null,"error":{"code":"Not Found","description":"No data found, symbol may be delisted"}}}"#, "1d").is_err());
}

#[tokio::test]
async fn yahoo_new_sizes() {
    let (http, asked) = fake_yahoo(400);
    let nq = inst("CME:MNQ");
    for (iv, asks, size, rth) in [
        ("3m", "1m", 3 * 60_000, false),
        ("30m", "30m", 30 * 60_000, false),
        ("2h", "1h", 2 * H, false),
        ("12h", "1h", 12 * H, false),
        ("2h", "30m", 2 * H, true),
        ("1M", "1mo", 0, false),
    ] {
        asked.lock().clear();
        let y = Yahoo { rth, ..yahoo(http.clone()) };
        let bars = y.klines("CME:MNQ", iv, 0, 50).await.unwrap();
        assert!(!bars.is_empty(), "{iv}");
        assert_eq!(asked.lock()[0].0, asks, "{iv}");
        if size == 0 {
            continue;
        }
        for b in bars {
            let start = if rth { rth_start(b.t) } else { nq.session_start(b.t) };
            assert_eq!((b.t - start) % size, 0, "{iv} (rth {rth}): a bar at {}", clock(b.t, NEW_YORK));
        }
    }
}

/// Never answers: a request the app gives up on.
struct Never;

#[async_trait]
impl Transport for Never {
    async fn send(&self, _: Request) -> rb_net::Result<Response> {
        std::future::pending().await
    }
    async fn stream(&self, _: Request) -> rb_net::Result<rb_net::Streaming> {
        std::future::pending().await
    }
    async fn ws(&self, _: Request) -> rb_net::Result<rb_net::Ws> {
        std::future::pending().await
    }
}

// A request dropped (a chart switched away) is not Yahoo failing: it must not
// send every chart to the backup for the cool-off.
#[tokio::test(start_paused = true)]
async fn yahoo_cancel_is_not_a_failure() {
    let y = Yahoo { base: "https://yahoo.test".into(), ..Yahoo::new(Http::new(Never)) };
    let mut f = |_: Bar, _: bool, _: i64| {};
    let wait = Duration::from_millis(10);
    assert!(tokio::time::timeout(wait, y.stream("US:AAPL", "1d", &mut f)).await.is_err(), "the backup answered");
    assert!(tokio::time::timeout(wait, y.klines("US:AAPL", "1d", 0, 1)).await.is_err());
    assert!(!y.on_backup());
}
