//! tqsdk.go's tests (cnfutures_test.go, tqseconds_test.go, tqdiff_test.go).

use std::sync::Arc;

use chrono::{Datelike, NaiveDate, TimeDelta, Weekday};
use parking_lot::Mutex;
use rb_net::{Http, NetError, Request, Response, Stub, WsMsg, WsPeer, ws_pair};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::interval::local_ms;

type Series = Vec<(String, Vec<Bar>)>; // by symbol and duration in ns: "KQ.m@SHFE.au/3600000000000"

/// Stands in for Shinnytech: the login, the name service and the market data,
/// which answers set_chart and subscribe_quote with the changes to its
/// document, a peek_message at a time, as DIFF does.
#[derive(Clone, Default)]
struct FakeTq {
    bars: Arc<Series>,
    /// Sends a change to every market data connection.
    push: Arc<Mutex<Vec<mpsc::UnboundedSender<Value>>>>,
    nfmd: bool, // serves /t/nfmd/front/mobile and drops connections that send focus_datetime
    durations: Arc<Mutex<Vec<i64>>>, // of each set_chart with a market, as sent
    logins: Arc<Mutex<Vec<String>>>,
}

impl FakeTq {
    fn new(bars: Series) -> Self {
        Self { bars: Arc::new(bars), ..Default::default() }
    }

    fn http(&self) -> Http {
        let (rest, ws) = (self.clone(), self.clone());
        Http::new(Stub::new(move |r| Ok(rest.serve(r))).with_ws(move |r| ws.accept(r)))
    }

    fn tq(&self) -> TqSdk {
        let tq = TqSdk::new(self.http());
        tq.set_login("me", "secret");
        tq
    }

    fn serve(&self, r: &Request) -> Response {
        if r.url == AUTH_URL {
            let form: std::collections::HashMap<String, String> =
                url::form_urlencoded::parse(&r.body).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
            let is = |k: &str, v: &str| form.get(k).is_some_and(|x| x == v);
            self.logins.lock().push(form.get("username").cloned().unwrap_or_default());
            if !(is("client_id", CLIENT_ID) && is("grant_type", "password") && is("username", "me") && is("password", "secret")) {
                // as Shinnytech's
                return Response::status(403, r#"{"error":"invalid_grant","error_description":"Invalid user credentials"}"#);
            }
            return Response::ok(r#"{"access_token":"token"}"#);
        }
        if r.url == NAME_SERVICE {
            if r.get_header("Authorization") != Some("Bearer token") {
                return Response::status(401, "");
            }
            let path = if self.nfmd { "/t/nfmd/front/mobile" } else { "/md" };
            return Response::ok(json!({"mdurl": format!("ws://md.test{path}")}).to_string());
        }
        Response::status(404, "")
    }

    fn accept(&self, r: &Request) -> rb_net::Result<rb_net::Ws> {
        let ok = r.get_header("Authorization") == Some("Bearer token")
            && r.get_header("Sec-WebSocket-Extensions").is_some_and(|v| v.contains("permessage-deflate"));
        if !ok {
            return Err(NetError::Bad("WebSocket refused: 400 Bad Request".into()));
        }
        let (ws, peer) = ws_pair();
        let (tx, rx) = mpsc::unbounded_channel();
        self.push.lock().push(tx);
        tokio::spawn(self.clone().talk(peer, rx));
        Ok(ws)
    }

    async fn talk(self, mut peer: WsPeer, mut push: mpsc::UnboundedReceiver<Value>) {
        let mut pending: Vec<Value> = Vec::new();
        let mut peeked = false;
        loop {
            tokio::select! {
                m = peer.rx.recv() => {
                    let Some(WsMsg::Text(m)) = m else { return };
                    let m: Value = serde_json::from_str(&m).unwrap();
                    match m["aid"].as_str() {
                        Some("peek_message") => peeked = true,
                        Some("set_chart") => {
                            if self.nfmd && !m["focus_datetime"].is_null() {
                                return;
                            }
                            pending.extend(self.chart(&m));
                        }
                        Some("subscribe_quote") => {
                            let q: Map<String, Value> = m["ins_list"].as_str().unwrap().split(',')
                                .map(|s| (s.to_owned(), json!({"last_price": "-", "pre_settlement": "-"})))
                                .collect();
                            pending.push(json!({"quotes": q}));
                        }
                        _ => {}
                    }
                }
                Some(d) = push.recv() => pending.push(d),
            }
            if peeked && !pending.is_empty() {
                let b = json!({"aid": "rtn_data", "data": std::mem::take(&mut pending)}).to_string();
                let _ = peer.tx.send(WsMsg::Text(b));
                peeked = false;
            }
        }
    }

    fn push(&self, d: Value) {
        for tx in self.push.lock().iter() {
            let _ = tx.send(d.clone());
        }
    }

    /// What a set_chart changes: the bars in its view, in one change, the
    /// chart ready in the next.
    fn chart(&self, m: &Value) -> Vec<Value> {
        let id = m["chart_id"].as_str().unwrap().to_owned();
        let sym = m["ins_list"].as_str().unwrap_or_default().to_owned();
        if sym.is_empty() {
            return vec![json!({"charts": {id: null}})];
        }
        let dur = m["duration"].as_i64().unwrap();
        self.durations.lock().push(dur);
        let key = format!("{sym}/{dur}");
        let bars = self.bars.iter().find(|s| s.0 == key).map_or(&[][..], |s| &s.1[..]);
        let dur = dur.to_string();
        let width = m["view_width"].as_i64().unwrap();
        let mut right = bars.len() as i64 - 1;
        if let Some(at) = m["focus_datetime"].as_f64() {
            // the first bar at or after it at focus_position
            let i = bars.iter().position(|b| b.t as f64 * 1e6 >= at).unwrap_or(bars.len()) as i64;
            right = i - m["focus_position"].as_i64().unwrap() + width - 1;
        }
        right = right.min(bars.len() as i64 - 1);
        // negative when fewer than view_width bars exist, as Shinnytech sends
        let mut left = right - width + 1;
        let rows: Map<String, Value> = (left.max(0)..=right).map(|i| (i.to_string(), row(bars[i as usize]))).collect();
        if bars.is_empty() {
            (left, right) = (-1, -1);
        }
        vec![
            json!({
                "charts": {&id: {"left_id": left, "right_id": right, "ready": false, "more_data": true}},
                "klines": {&sym: {&dur: {"last_id": bars.len() as i64 - 1, "data": rows}}},
                "mdhis_more_data": true,
            }),
            json!({"charts": {&id: {"left_id": left, "right_id": right, "ready": true, "more_data": false, "state": m}}, "mdhis_more_data": false}),
        ]
    }
}

fn row(b: Bar) -> Value {
    json!({"datetime": b.t * 1_000_000, "open": b.o, "high": b.h, "low": b.l, "close": b.c, "volume": b.v})
}

fn june_first(h: u32) -> i64 {
    local_ms(SHANGHAI, NaiveDate::from_ymd_opt(2026, 6, 1).unwrap().and_hms_opt(h, 0, 0).unwrap())
}

fn made_bars(n: usize, step: i64, close: f64, wick: f64, v: f64) -> Vec<Bar> {
    let start = june_first(9);
    (0..n)
        .map(|i| {
            let p = (500 + i) as f64;
            Bar { t: start + i as i64 * step, o: p, h: p + wick, l: p - 1.0, c: p + close, v, buy: 0.0 }
        })
        .collect()
}

fn hour_bars(n: usize) -> Vec<Bar> {
    made_bars(n, 3_600_000, 1.0, 2.0, 10.0)
}

fn hours_of(n: usize) -> FakeTq {
    FakeTq::new(vec![("KQ.m@SHFE.au/3600000000000".into(), hour_bars(n))])
}

#[tokio::test]
async fn login() {
    let f = FakeTq::default();
    let tq = TqSdk::new(f.http());
    assert!(!tq.has_login());
    let err = tq.klines("SHFE:au", "1h", 0, 10).await.unwrap_err();
    assert_eq!(err.downcast_ref(), Some(&TqError::Login), "no account: {err:#}");
    tq.set_login("me", "wrong");
    assert!(tq.has_login());
    let err = tq.klines("SHFE:au", "1h", 0, 10).await.unwrap_err();
    assert_eq!(err.downcast_ref(), Some(&TqError::Refused), "wrong password: {err:#}");
}

#[tokio::test]
async fn one_login_serves_until_the_account_changes() {
    let f = hours_of(5);
    let tq = f.tq();
    let (a, b) = tokio::join!(tq.klines("SHFE:au", "1h", 0, 2), tq.klines("SHFE:au", "1h", 0, 3));
    assert_eq!((a.unwrap().len(), b.unwrap().len()), (2, 3));
    assert_eq!(f.logins.lock().len(), 1);
    tq.set_login("me", "secret"); // no change
    tq.klines("SHFE:au", "1h", 0, 1).await.unwrap();
    assert_eq!(f.logins.lock().len(), 1);

    let mut ignore = |_: Bar, _: bool, _: i64| {};
    let stream = tq.stream("SHFE:au", "1h", &mut ignore);
    let change = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        tq.set_login("me", "wrong");
    };
    let (err, ()) = tokio::join!(stream, change);
    assert_eq!(err.unwrap_err().to_string(), CHANGED);
}

// The newest bars, those up to a time, and weeks made of the trading days.
#[tokio::test]
async fn klines() {
    let hours = hour_bars(50);
    let mut days = Vec::new(); // three weeks of trading days, opening at midnight as DIFF has them
    let mut d = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
    while d < NaiveDate::from_ymd_opt(2026, 6, 20).unwrap() {
        if !matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            let p = f64::from(d.day());
            let t = local_ms(SHANGHAI, d.and_hms_opt(0, 0, 0).unwrap());
            days.push(Bar { t, o: p, h: p + 10.0, l: p - 10.0, c: p + 1.0, v: 1.0, buy: 0.0 });
        }
        d += TimeDelta::days(1);
    }
    let f = FakeTq::new(vec![("KQ.m@SHFE.au/3600000000000".into(), hours.clone()), ("SHFE.au2608/86400000000000".into(), days.clone())]);
    let tq = f.tq();
    let got = tq.klines("SHFE:au", "1h", 0, 10).await.unwrap();
    assert_eq!(got, hours[40..], "newest");
    let got = tq.klines("SHFE:au", "1h", hours[20].t, 5).await.unwrap();
    assert_eq!(got, hours[16..21], "up to bar 20");
    let weeks = tq.klines("SHFE:au2608", "1w", 0, 10).await.unwrap();
    assert_eq!(weeks.len(), 3, "{weeks:?}");
    let w = weeks[1];
    assert_eq!((w.t, w.o, w.c, w.v), (days[5].t, days[5].o, days[9].c, 5.0));
}

async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("nothing came").expect("the stream ended")
}

fn series(rows: Value) -> Value {
    json!({"klines": {"KQ.m@SHFE.au": {"3600000000000": {"data": rows}}}})
}

// The newest bar as it changes, then the next; the watch list's prices from the
// settlement the day before.
#[tokio::test]
async fn stream_and_watch() {
    let hours = hour_bars(3);
    let f = hours_of(3);
    let tq = f.tq();
    let (tx, mut got) = mpsc::unbounded_channel();
    let streaming = tq.clone();
    let stream = tokio::spawn(async move {
        streaming
            .stream("SHFE:au", "1h", &mut move |b, closed, _| {
                let _ = tx.send((b, closed));
            })
            .await
    });
    next(&mut got).await; // the bar before the newest, as it is on the chart
    assert_eq!(next(&mut got).await, (hours[2], false), "newest");
    let ticked = Bar { c: 540.0, h: 540.0, ..hours[2] };
    f.push(series(json!({"2": {"close": 540, "high": 540}})));
    assert_eq!(next(&mut got).await, (ticked, false), "ticked");
    let fresh = Bar { t: hours[2].t + 3_600_000, o: 540.0, h: 541.0, l: 539.0, c: 541.0, v: 3.0, buy: 0.0 };
    f.push(series(json!({"3": row(fresh)})));
    f.push(json!({"charts": {"openbar1": {"left_id": 2, "right_id": 3}}}));
    assert_eq!(next(&mut got).await, (fresh, false), "fresh");

    let (tx, mut quotes) = mpsc::unbounded_channel();
    let watching = tq.clone();
    let watch = tokio::spawn(async move {
        let names = ["SHFE:au".to_owned(), "SHFE:au2608".to_owned()];
        watching
            .watch(&names, &mut move |t| {
                let _ = tx.send(t);
            })
            .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await; // the subscription in first
    f.push(json!({"quotes": {"SHFE.au2608": {"last_price": 552.5, "pre_settlement": 550, "pre_close": 549}}}));
    assert_eq!(next(&mut quotes).await, Ticker { symbol: "SHFE:au2608".into(), last: 552.5, open: 550.0, quote_volume: 0.0 });
    stream.abort();
    watch.abort();
}

// Dropping a watch takes its quotes off the connection, and only its own.
#[tokio::test]
async fn subscriptions_are_counted() {
    let (tx, mut sent) = mpsc::unbounded_channel();
    let c = Arc::new(Conn { state: Arc::default(), tx, no_focus: false });
    let a = c.subscribe(vec!["b".into(), "a".into()]);
    let b = c.subscribe(vec!["a".into()]);
    drop(a);
    drop(b);
    for want in ["a,b", "a,b", "a", ""] {
        let m: Value = serde_json::from_str(&sent.recv().await.unwrap()).unwrap();
        assert_eq!(m, json!({"aid": "subscribe_quote", "ins_list": want}));
    }
}

#[tokio::test]
async fn free_api_no_focus_keeps_stream_alive() {
    let hours = hour_bars(50);
    let f = FakeTq { nfmd: true, ..hours_of(50) };
    let tq = f.tq();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let streaming = tq.clone();
    let stream = tokio::spawn(async move {
        streaming
            .stream("SHFE:au", "1h", &mut move |b, _, _| {
                let _ = tx.send(b);
            })
            .await
    });
    for _ in 0..2 {
        next(&mut updates).await;
    }
    let got = tq.klines("SHFE:au", "1h", hours[20].t, 5).await.unwrap();
    assert_eq!(got, hours[16..21], "nfmd older page");
    let older = tq.klines("SHFE:au", "1h", hours[0].t - 1, 5).await.unwrap();
    assert!(older.is_empty(), "nfmd before start: {older:?}");
    assert!(!stream.is_finished(), "nfmd pagination severed live stream");
    stream.abort();
}

// TqSdk has bars of seconds as of any length: set_chart asks for 5, 15 and 30
// seconds by their nanoseconds, the newest come and the page before them, and
// the newest bar streams as it changes (#113).
#[tokio::test]
async fn seconds() {
    let secs = |s: i64| made_bars(40, s * 1000, 0.5, 1.0, 2.0);
    let f = FakeTq::new([5, 15, 30].map(|s| (format!("KQ.m@SHFE.au/{}", s * 1_000_000_000), secs(s))).to_vec());
    let tq = f.tq();
    for (iv, s) in [("5s", 5), ("15s", 15), ("30s", 30)] {
        let want = secs(s);
        let got = tq.klines("SHFE:au", iv, 0, 10).await.unwrap();
        assert_eq!((got.len(), got[9], got[1].t - got[0].t), (10, want[39], s * 1000), "{iv} newest");
        let older = tq.klines("SHFE:au", iv, want[20].t, 5).await.unwrap();
        assert_eq!(older, want[16..21], "{iv} up to bar 20");
        assert_eq!(std::mem::take(&mut *f.durations.lock()), [s * 1_000_000_000; 2], "{iv}");
    }

    let newest = secs(15)[39];
    let (tx, mut got) = mpsc::unbounded_channel();
    let stream = tokio::spawn(async move {
        tq.stream("SHFE:au", "15s", &mut move |b, _, _| {
            let _ = tx.send(b);
        })
        .await
    });
    while next(&mut got).await != newest {}
    stream.abort();
}

#[test]
fn quote_patch_replaces_and_deletes() {
    let mut book = Map::new();
    let apply = |book: &mut Map<String, Value>, body: &str| {
        let Value::Object(patch) = serde_json::from_str(body).unwrap() else { panic!("not an object") };
        merge_diff(book, patch);
    };
    apply(&mut book, r#"{"quotes":{"gold":{"last_price":550.5,"pre_close":548}}}"#);
    apply(&mut book, r#"{"quotes":{"gold":{"last_price":"-"}}}"#);
    let gold = at(&book, &["quotes", "gold"]);
    assert!(num(gold, "last_price").is_nan() && num(gold, "pre_close") == 548.0, "partial patch lost previous close or kept a stale price");
    apply(&mut book, r#"{"quotes":{"gold":null}}"#);
    assert!(!at(&book, &["quotes"]).unwrap().contains_key("gold"), "deleted quote still present");
    apply(&mut book, r#"{"quotes":{"gold":{"last_price":551}}}"#);
    let gold = at(&book, &["quotes", "gold"]);
    assert!(num(gold, "last_price") == 551.0 && num(gold, "pre_close").is_nan(), "recreated quote inherited its old fields");
}

#[test]
fn grouped_intervals() {
    for key in ["1d", "1h", "5s", "3m"] {
        assert!(grouping(key).unwrap().is_none(), "{key}");
    }
    for (key, n) in [("2d", 2), ("1w", 5), ("2w", 10), ("1M", 22), ("3M", 66)] {
        let g = grouping(key).unwrap().unwrap();
        assert_eq!((g.base.as_str(), g.n, g.weekdays, g.shift), ("1d", n, true, 43_200_000), "{key}");
    }
    assert!(grouping("60m").is_err());
}
