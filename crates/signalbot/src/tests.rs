//! bot_test.go.

use std::{path::Path, sync::Arc};

use chrono::{TimeDelta, TimeZone};
use parking_lot::Mutex;
use rb_market::{Bar, Perp};
use rb_net::{Http, Response, Stub};
use serde_json::{Value, json};

use crate::{
    bot::Bot,
    paper::{follow, load},
    scanner::red_lines,
    telegram::{Callback, Message, Update, User},
    *,
};

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

// Answers like the Bot API and keeps what it was asked.
fn fake_telegram() -> (Http, Calls) {
    let calls: Calls = Arc::default();
    let log = calls.clone();
    let http = Stub::http(move |r| {
        let method = r.url.rsplit('/').next().unwrap_or_default().to_owned();
        let kind = r.get_header("Content-Type").unwrap_or_default();
        let p = if let Some(boundary) = kind.strip_prefix("multipart/form-data; boundary=") {
            let mut p = json!({});
            let body = String::from_utf8_lossy(&r.body);
            for part in body.split(&format!("--{boundary}")) {
                let Some((head, value)) = part.split_once("\r\n\r\n") else { continue };
                let name = head.split("name=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or_default();
                if head.contains("filename=") {
                    p[name] = true.into();
                } else {
                    p[name] = value.strip_suffix("\r\n").unwrap_or(value).into();
                }
            }
            p
        } else {
            serde_json::from_slice(&r.body).expect("json")
        };
        let result = match method.as_str() {
            "sendPhoto" => json!({"message_id": 42, "chat": {"id": 111}}),
            _ => json!(true),
        };
        log.lock().push((method, p));
        Ok(Response::ok(json!({"ok": true, "result": result}).to_string()))
    });
    (http, calls)
}

fn taken(calls: &Calls) -> Vec<(String, Value)> {
    std::mem::take(&mut *calls.lock())
}

fn param<'a>(c: &'a (String, Value), key: &str) -> &'a str {
    c.1[key].as_str().unwrap_or_default()
}

fn msg(chat: i64, text: &str) -> Update {
    let who = User { id: chat, ..Default::default() };
    Update { message: Some(Message { text: text.into(), chat: who.clone(), from: who, id: 0 }), ..Default::default() }
}

fn press(from: i64, data: &str) -> Update {
    let cb = Callback { id: "cb".into(), from: User { id: from, ..Default::default() }, data: data.into() };
    Update { callback: Some(cb), ..Default::default() }
}

// Answers /fapi/v1/klines from bars, by endTime and limit.
fn fake_perp(bars: Arc<Mutex<Vec<Bar>>>) -> Perp {
    let http = Stub::http(move |r| {
        let u: std::collections::HashMap<String, String> = r
            .url
            .split_once('?')
            .map(|(_, q)| q.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect())
            .unwrap_or_default();
        let n = |k: &str| u.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        let (end, limit) = (n("endTime"), n("limit") as usize);
        let rows: Vec<Value> = bars
            .lock()
            .iter()
            .filter(|b| end == 0 || b.t <= end)
            .map(|b| json!([b.t, b.o.to_string(), b.h.to_string(), b.l.to_string(), b.c.to_string(), b.v.to_string()]))
            .collect();
        Ok(Response::ok(json!(rows[rows.len().saturating_sub(limit)..]).to_string()))
    });
    Perp { http, base: "http://perp.test".into(), ..Default::default() }
}

fn time(month: u32, day: u32, hour: u32, min: u32) -> Time {
    beijing().with_ymd_and_hms(2026, month, day, hour, min, 0).unwrap()
}

// A 1m bar opening at t.
fn minute(t: Time, o: f64, h: f64, l: f64, c: f64) -> Bar {
    Bar { t: t.timestamp_millis(), o, h, l, c, v: 1.0, buy: 0.0 }
}

fn clock(t: Time) -> (Arc<Mutex<Time>>, Clock) {
    let now = Arc::new(Mutex::new(t));
    let read = now.clone();
    (now, Arc::new(move || *read.lock()))
}

fn put_signal(dir: &Path, id: &str, at: Time) {
    std::fs::write(dir.join("inbox").join(format!("{id}.png")), "png").unwrap();
    let s = Signal {
        id: id.into(),
        symbol: "ETHUSDC".into(),
        entry: 2421.36,
        stop: 2404.65,
        target: 2454.78,
        image: format!("{id}.png"),
        at,
        ..Default::default()
    };
    std::fs::write(dir.join("inbox").join(format!("{id}.json")), serde_json::to_vec(&s).unwrap()).unwrap();
}

fn record(dir: &Path, id: &str) -> Record {
    load(dir, None).into_iter().find(|r| r.signal.id == id).unwrap_or_else(|| panic!("no record {id}"))
}

fn bot(dir: &Path, http: Http, now: Clock) -> Bot {
    let mut b = Bot::with_base(dir.into(), "http://tg.test/botX".into(), http);
    b.now = now;
    b
}

#[tokio::test]
async fn bot_pairs_sends_and_takes_choices() {
    let (http, calls) = fake_telegram();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = time(11, 9, 14, 0);
    let (now, read) = clock(start);
    let bars = Arc::new(Mutex::new(vec![minute(start - TimeDelta::minutes(1), 2421.0, 2423.0, 2420.0, 2422.5)]));
    let mut b = bot(dir, http.clone(), read);
    b.perp = fake_perp(bars.clone());
    b.checked = start; // no following and no review here

    // nothing goes out before the owner says /start; strangers are ignored
    put_signal(dir, "s1", start);
    b.tick().await;
    b.handle(msg(222, "hello")).await;
    assert!(taken(&calls).is_empty());
    b.handle(msg(111, "/start")).await;
    b.handle(msg(222, "/start")).await;
    let c = taken(&calls);
    assert!(c.len() == 1 && c[0].1["chat_id"] == 111, "{c:?}");
    assert_eq!(Bot::with_base(dir.into(), String::new(), http.clone()).chat, 111);

    // the inbox goes out as a photo with three buttons, kept in sent/
    b.tick().await;
    let c = taken(&calls);
    assert!(c.len() == 1 && c[0].0 == "sendPhoto" && c[0].1["photo"] == true && param(&c[0], "reply_markup").contains("do:s1"), "{c:?}");
    assert!(param(&c[0], "caption").contains("止损 2404.65"), "{c:?}");
    assert_eq!(record(dir, "s1").msg, 42);

    // a stranger's press does nothing; the owner's 下单 fills a paper trade at
    // the last price, sized to lose RISK at the stop, and shows it
    b.handle(press(222, "do:s1")).await;
    b.handle(press(111, "do:s1")).await;
    b.handle(press(111, "skip:s1")).await;
    let r = record(dir, "s1");
    let p = r.paper.expect("a paper trade");
    assert!(r.choice == "do" && p.fill == 2422.5 && (p.qty * (2422.5 - 2404.65) - RISK).abs() < 1e-9, "{p:?}");
    let c = taken(&calls);
    assert!(c.iter().any(|x| x.0 == "editMessageCaption" && param(x, "caption").contains("模拟成交 2422.50")), "{c:?}");

    // 不下 asks why and keeps the answer on the signal
    put_signal(dir, "s2", start);
    b.tick().await;
    taken(&calls);
    b.handle(press(111, "skip:s2")).await;
    let c = taken(&calls);
    assert!(param(c.last().unwrap(), "text").contains("为啥不下"), "{c:?}");
    b.handle(msg(111, "VWAP 下面不追")).await;
    let r = record(dir, "s2");
    assert!(r.choice == "skip" && r.note == "VWAP 下面不追", "{r:?}");

    // a price past the stop opens nothing, and says so
    put_signal(dir, "s3", start);
    b.tick().await;
    taken(&calls);
    bars.lock().push(minute(start, 2410.0, 2410.0, 2400.0, 2401.0));
    b.handle(press(111, "do:s3")).await;
    assert!(record(dir, "s3").paper.is_none());
    let c = taken(&calls);
    assert!(c.iter().any(|x| param(x, "text").contains("已经过了止损")), "{c:?}");

    // unanswered for 10 minutes it expires, and a late press is turned down
    put_signal(dir, "s4", start);
    b.tick().await;
    taken(&calls);
    *now.lock() += TimeDelta::seconds(601);
    b.tick().await;
    b.handle(press(111, "do:s4")).await;
    assert_eq!(record(dir, "s4").choice, "expired");
    for x in taken(&calls) {
        if x.0 == "answerCallbackQuery" {
            assert_eq!(param(&x, "text"), "这个信号已经结束了");
        }
    }

    // a restart picks the open ones up again
    let again = Bot::with_base(dir.into(), String::new(), http);
    assert!(again.open.contains_key("s1") && again.open.contains_key("s2"), "{:?}", again.open.keys());
}

// Every signal is followed to its end: the paper trade of one taken, the plan
// of one let go; the owner hears of the paper trade, and the message of the
// other shows how it would have gone.
#[tokio::test]
async fn follows_to_the_end() {
    let (http, calls) = fake_telegram();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let at = time(11, 9, 14, 0);
    let (now, read) = clock(at);
    let bars: Arc<Mutex<Vec<Bar>>> = Arc::default();
    let mut b = bot(dir, http, read);
    (b.chat, b.perp) = (111, fake_perp(bars.clone()));
    b.checked = at + TimeDelta::hours(24); // the test follows by hand
    put_signal(dir, "taken", at);
    put_signal(dir, "left", at);
    b.tick().await;
    *bars.lock() = vec![minute(at, 2421.0, 2422.0, 2420.0, 2421.36)];
    *now.lock() = at + TimeDelta::minutes(1);
    b.handle(press(111, "do:taken")).await;
    b.handle(press(111, "skip:left")).await;
    taken(&calls);

    // the plan, from the signal's close, is stopped in the next minute; the
    // paper trade filled in that minute counts from the one after, and reaches
    // the target
    let m = |n| at + TimeDelta::minutes(n);
    bars.lock().extend([
        minute(m(1), 2421.0, 2430.0, 2400.0, 2425.0),
        minute(m(2), 2425.0, 2455.0, 2424.0, 2450.0),
        minute(m(3), 2450.0, 2451.0, 2449.0, 2450.0),
    ]);
    *now.lock() = m(3) + TimeDelta::seconds(30); // the last bar still open
    b.follow().await;
    let (took, left) = (record(dir, "taken"), record(dir, "left"));
    assert_eq!(took.paper.and_then(|p| p.exit).map(|x| x.kind).as_deref(), Some("win"));
    assert_eq!(took.plan.map(|x| x.kind).as_deref(), Some("loss"));
    assert_eq!(left.plan.map(|x| x.kind).as_deref(), Some("loss"));
    assert!(b.open.is_empty(), "{:?}", b.open.keys());
    let c = taken(&calls);
    assert!(c.iter().any(|c| c.0 == "sendMessage" && param(c, "text").contains("模拟单止盈 +1.9R")), "{c:?}");
    assert!(c.iter().any(|c| c.0 == "editMessageCaption" && param(c, "caption").contains("照计划做的话：止损 -1.1R")), "{c:?}");
}

// A plan that ends while the owner still decides changes nothing they see: the
// buttons stay and the outcome waits for their choice, here the expiry.
#[tokio::test]
async fn follow_while_deciding() {
    let (http, calls) = fake_telegram();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let at = time(11, 9, 14, 0);
    let (now, read) = clock(at);
    let bars = Arc::new(Mutex::new(vec![minute(at + TimeDelta::minutes(1), 2421.0, 2422.0, 2400.0, 2405.0)]));
    let mut b = bot(dir, http, read);
    (b.chat, b.perp) = (111, fake_perp(bars));
    put_signal(dir, "s", at);
    b.checked = at; // sent, not followed yet
    b.tick().await;
    taken(&calls);
    *now.lock() = at + TimeDelta::minutes(3);
    b.follow().await;
    assert_eq!(record(dir, "s").plan.map(|x| x.kind).as_deref(), Some("loss"));
    let c = taken(&calls);
    assert!(c.is_empty(), "the message changed while the owner decides: {c:?}");
    *now.lock() = at + TimeDelta::minutes(11);
    b.tick().await;
    let c = taken(&calls);
    assert!(c.len() == 1 && param(&c[0], "caption").contains("已过期，没下单\n→ 照计划做的话：止损"), "{c:?}");
}

// The chart goes out at once; Claude's reason comes into the same message when
// it is written, the buttons kept while the owner decides.
#[tokio::test]
async fn reason_later() {
    let (http, calls) = fake_telegram();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = time(11, 9, 14, 0);
    let (_, read) = clock(start);
    let mut b = bot(dir, http, read);
    (b.chat, b.checked) = (111, start);
    let reason = |id: &str, text: &str| std::fs::write(dir.join("inbox").join(format!("{id}.reason")), text).unwrap();

    // a reason before its signal went out waits for it
    put_signal(dir, "s1", start);
    reason("s1", "回踩 EMA20 第一次，结构干净");
    b.reason(&dir.join("inbox").join("s1.reason")).await;
    assert!(taken(&calls).is_empty());
    b.tick().await;
    let c = taken(&calls);
    assert!(c.len() == 2 && c[0].0 == "sendPhoto" && param(&c[0], "caption").contains("Claude 在看图"), "{c:?}");
    let edit = &c[1];
    assert!(
        edit.0 == "editMessageCaption"
            && param(edit, "caption").contains("回踩 EMA20 第一次")
            && !param(edit, "caption").contains("Claude 在看图")
            && edit.1["reply_markup"].to_string().contains("do:s1"),
        "{edit:?}"
    );
    assert_eq!(record(dir, "s1").signal.reason, "回踩 EMA20 第一次，结构干净");

    // one coming after the owner chose goes in too, with no buttons
    put_signal(dir, "s2", start);
    b.tick().await;
    b.handle(press(111, "skip:s2")).await;
    taken(&calls);
    reason("s2", "第3次回踩");
    b.tick().await;
    let c = taken(&calls);
    assert!(c.len() == 1 && param(&c[0], "caption").contains("第3次回踩") && !c[0].1["reply_markup"].to_string().contains("do:s2"), "{c:?}");
    assert_eq!(std::fs::read_dir(dir.join("inbox")).unwrap().count(), 0);
}

#[test]
fn exits() {
    let at = time(11, 9, 14, 0);
    let bar = |m, h, l, c| minute(at + TimeDelta::minutes(m), 100.0, h, l, c);
    for (name, short, bars, want) in [
        ("nothing yet", false, vec![bar(1, 101.0, 99.5, 100.0)], None),
        ("both in one bar: the stop", false, vec![bar(1, 103.0, 98.0, 100.0)], Some("loss")),
        ("short target", true, vec![bar(1, 100.5, 97.9, 98.0)], Some("win")),
        ("a day without either", false, vec![bar(1, 101.0, 99.5, 100.0), bar(24 * 60 - 1, 101.0, 99.5, 100.5)], Some("timeout")),
    ] {
        let (stop, target) = if short { (101.0, 98.0) } else { (99.0, 102.0) };
        let x = follow(short, stop, target, at, &bars);
        assert_eq!(x.map(|x| x.kind).as_deref(), want, "{name}");
    }
    // fees: taker in and at the stop, maker at the target
    let x = |kind: &str, price| Exit { kind: kind.into(), price, ..Default::default() };
    assert!((r_multiple(false, 100.0, 99.0, &x("win", 102.0)) - (2.0 - 0.04)).abs() < 1e-9);
    assert!((r_multiple(false, 100.0, 99.0, &x("loss", 99.0)) - (-1.0 - 0.0796)).abs() < 1e-9);
}

#[test]
fn red_lines_crossed() {
    let thu = time(11, 26, 21, 10);
    let exit = Exit { kind: "loss".into(), at: thu - TimeDelta::minutes(5), ..Default::default() };
    let stopped = Record {
        paper: Some(Paper { at: thu - TimeDelta::hours(1), exit: Some(exit), ..Default::default() }),
        ..Default::default()
    };
    let other = Record { paper: Some(Paper::default()), ..Default::default() };
    let got = red_lines(thu, &[stopped, other]).join("\n");
    for want in ["周四 20 点后", "冷冻期", "已经下了 2 笔", "止损才 5 分钟"] {
        assert!(got.contains(want), "lacks {want:?}:\n{got}");
    }
    let w = red_lines(time(11, 25, 14, 0), &[]);
    assert!(w.is_empty(), "a Wednesday afternoon: {w:?}");
}

#[test]
fn review_in_words() {
    let at = time(11, 24, 14, 0);
    let exit = |kind: &str, price, m| Exit { kind: kind.into(), price, at: at + TimeDelta::minutes(m) };
    let signal = |stop, short, hours| Signal { entry: 100.0, stop, short, at: at + TimeDelta::hours(hours), ..Default::default() };
    let win = exit("win", 102.0, 47);
    let rs = [
        Record {
            signal: signal(99.0, false, 0),
            choice: "do".into(),
            plan: Some(win.clone()),
            paper: Some(Paper { fill: 100.0, at, exit: Some(win), ..Default::default() }),
            ..Default::default()
        },
        Record {
            signal: signal(101.0, true, 1),
            choice: "skip".into(),
            note: "逆着 1 小时".into(),
            plan: Some(exit("win", 98.0, 120)),
            ..Default::default()
        },
        Record { signal: signal(99.0, false, 2), choice: "expired".into(), plan: Some(exit("loss", 99.0, 20)), ..Default::default() },
    ];
    let got = review(at, &rs);
    for want in [
        "共 3 条：下单 1、不下 1",
        "14:00 做多 · 你：下单 → 模拟单止盈 +2.0R（47 分钟后）",
        "（逆着 1 小时）",
        "你下的 1 笔：合计 +2.0R",
        "你没下的 2 条，照计划做合计 +0.9R",
    ] {
        assert!(got.contains(want), "lacks {want:?}:\n{got}");
    }
}

#[test]
fn caption_text() {
    let s = Signal {
        symbol: "ETHUSDC".into(),
        short: true,
        entry: 2000.0,
        stop: 2010.0,
        target: 1980.0,
        qty: 2.0,
        risk: 20.0,
        setup: "趋势回调".into(),
        ..Default::default()
    };
    let got = caption(&s, time(11, 9, 14, 10));
    for want in ["做空 ETHUSDC", "止损 2010.00（+0.50%）", "止盈 1980.00（-1.00%，1:2.0）", "打到止损亏 20.0 U", "14:10 前有效"] {
        assert!(got.contains(want), "caption lacks {want:?}:\n{got}");
    }
}
