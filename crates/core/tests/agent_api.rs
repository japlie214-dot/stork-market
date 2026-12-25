mod common;

use std::sync::Arc;

use chrono::TimeZone as _;
use common::{JSON, drive, get, post, send, serve};
use rb_core::{
    Model,
    agent_api::{format_bars_csv, validate_port_input},
    compare::CompareSeries,
    geom::Rect,
    settings::load_settings,
    style::{HexColor, Zone},
};
use rb_market::Bar;

#[test]
fn bars_as_csv() {
    let utc = Zone::Named(chrono_tz::UTC);
    assert_eq!(format_bars_csv(&[], utc), b"time,timestamp_ms,open,high,low,close,volume\n");
    let at = |h| chrono::Utc.with_ymd_and_hms(2026, 6, 1, h, 0, 0).unwrap().timestamp_millis();
    let (ts1, ts2) = (at(12), at(13));
    let bars = [
        Bar { t: ts1, o: 80000.5, h: 80500.25, l: 79900.0, c: 80250.75, v: 1234.5678, ..Default::default() },
        Bar { t: ts2, o: 80250.75, h: 80800.0, l: 80100.1, c: 80750.0, v: 900.0, ..Default::default() },
    ];
    let want = format!(
        "time,timestamp_ms,open,high,low,close,volume\n2026-06-01T12:00:00Z,{ts1},80000.5,80500.25,79900,80250.75,1234.5678\n2026-06-01T13:00:00Z,{ts2},80250.75,80800,80100.1,80750,900\n"
    );
    assert_eq!(String::from_utf8(format_bars_csv(&bars, utc)).unwrap(), want);
    let shanghai = format_bars_csv(&bars[..1], Zone::Named(chrono_tz::Asia::Shanghai));
    let want = format!("time,timestamp_ms,open,high,low,close,volume\n2026-06-01T20:00:00+08:00,{ts1},80000.5,80500.25,79900,80250.75,1234.5678\n");
    assert_eq!(String::from_utf8(shanghai).unwrap(), want);
}

#[test]
fn a_typed_port() {
    assert_eq!(validate_port_input(" "), Some(19837));
    assert_eq!(validate_port_input("1024"), Some(1024));
    for bad in ["80", "1023", "65536", "x", "-1"] {
        assert_eq!(validate_port_input(bad), None, "{bad}");
    }
}

#[tokio::test]
async fn local_api_is_opt_in_and_binds_loopback_only() {
    let mut m = Model::test();
    m.spawner = rb_core::spawn::Spawner::Tokio(tokio::runtime::Handle::current());
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = reservation.local_addr().unwrap();
    m.set.local_api_port = i64::from(addr.port());
    m.sync_local_api();
    assert!(m.api.server.is_none() && m.set.local_api_key.is_empty());
    drop(reservation);
    assert!(m.start_local_api_on("0.0.0.0:0").is_err());
    assert!(m.api.server.is_none());
    m.set.local_api = true;
    m.sync_local_api();
    assert_eq!(m.api.addr, addr.to_string());
    assert_eq!(m.set.local_api_key.len(), 26);
    m.set.local_api = false;
    m.sync_local_api();
    assert!(m.api.server.is_none() && m.api.addr.is_empty() && m.api.err.is_empty());
}

#[tokio::test]
async fn local_api_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut m = Model::test();
    m.file = file.clone();
    m.add_indicator("ma").unwrap();
    m.c_mut().unwrap().compares = vec![CompareSeries { symbol: "ETHUSDT".into(), color: HexColor::parse("#ff9800").unwrap(), ..Default::default() }];
    let addr = serve(&mut m);
    assert!(addr.starts_with("127.0.0.1:"), "{addr}");

    let st = drive(&mut m, get(&addr, "/api/state")).await;
    assert_eq!(st.status, 200);
    let st = st.json();
    assert_eq!((&st["symbol"], &st["interval"], &st["barCount"], &st["replayActive"]), (&"BTCUSDT".into(), &"1h".into(), &600.into(), &false.into()), "{st}");
    assert!(st["lastPrice"].as_f64().unwrap() > 0.0 && !st["watchlist"].as_array().unwrap().is_empty());
    assert_eq!(st["indicators"].as_array().unwrap().len(), 1);
    assert_eq!(st["compares"], serde_json::json!(["ETHUSDT"]));

    let bars = drive(&mut m, get(&addr, "/api/bars?limit=10")).await.json();
    assert_eq!((&bars["symbol"], &bars["interval"], &bars["count"]), (&"BTCUSDT".into(), &"1h".into(), &10.into()));
    let t: Vec<i64> = bars["bars"].as_array().unwrap().iter().map(|b| b["t"].as_i64().unwrap()).collect();
    assert!(t.len() == 10 && t.is_sorted_by(|a, b| a < b), "{t:?}");

    let csv = drive(&mut m, get(&addr, "/api/export.csv")).await;
    assert!(csv.status == 200 && csv.head.contains("content-type: text/csv"), "{}", csv.head);
    assert!(csv.head.contains("content-disposition: attachment; filename=\"btcusdt-1h.csv\""), "{}", csv.head);
    let lines: Vec<&str> = std::str::from_utf8(&csv.body).unwrap().trim().split('\n').collect();
    assert_eq!((lines.len(), lines[0]), (601, "time,timestamp_ms,open,high,low,close,volume"));

    // no window, then one that answers
    assert_eq!(drive(&mut m, get(&addr, "/api/snapshot.png")).await.status, 503);
    m.api.snapshot = Some(Arc::new(|rect, reply| {
        assert_eq!(rect.w, 800.0);
        let _ = reply.send(Ok(b"\x89PNG stand-in".to_vec()));
    }));
    assert_eq!(drive(&mut m, get(&addr, "/api/snapshot.png")).await.status, 503, "not drawn yet");
    m.c_mut().unwrap().bounds = Rect::new(0.0, 0.0, 800.0, 500.0);
    let png = drive(&mut m, get(&addr, "/api/snapshot.png")).await;
    assert!(png.status == 200 && png.head.contains("content-type: image/png") && png.body.starts_with(b"\x89PNG"), "{}", png.head);

    let alert = drive(&mut m, post(&addr, "/api/alert", r#"{"price":85000,"cond":"up","note":"Breakout level"}"#)).await;
    assert_eq!(alert.status, 200);
    let alert = alert.json();
    assert!(alert["ok"] == true && alert["id"].as_i64().unwrap() > 0 && alert["symbol"] == "BTCUSDT" && alert["price"] == 85000.0 && alert["cond"] == "up", "{alert}");
    let saved = load_settings(&file, None);
    assert!(saved.alerts.len() == 1 && saved.alerts[0].price == 85000.0 && saved.alerts[0].once, "{:?}", saved.alerts);

    let drawn = drive(&mut m, post(&addr, "/api/drawing", r##"{"kind":"hline","price":82500,"color":"#ff9800","text":"Key resistance"}"##)).await;
    assert_eq!(drawn.status, 200);
    let drawn = drawn.json();
    assert!(drawn["ok"] == true && drawn["id"].as_i64().unwrap() > 0 && drawn["kind"] == "hline", "{drawn}");
    for body in [r#"{"kind":"trend","price":79000,"price2":83000}"#, r#"{"kind":"text","price":81000,"text":"Support zone"}"#] {
        assert_eq!(drive(&mut m, post(&addr, "/api/drawing", body)).await.status, 200, "{body}");
    }
    let saved = load_settings(&file, None);
    let d = &saved.drawings["BTCUSDT"];
    assert!(d.len() == 3 && d[0].kind == "hline" && d[0].pts[0].p == 82500.0, "{d:?}");

    let note = drive(&mut m, post(&addr, "/api/notes", r#"{"text":"AI detected bullish engulfing near 80k"}"#)).await;
    assert_eq!(note.status, 200);
    let note = note.json();
    assert!(note["ok"] == true && note["note"]["author"] == "agent" && note["note"]["interval"] == "1h" && note["note"]["price"].as_f64().unwrap() > 0.0, "{note}");
    let list = drive(&mut m, get(&addr, "/api/notes")).await.json();
    assert!(list["symbol"] == "BTCUSDT" && list["notes"].as_array().unwrap().len() == 1 && list["notes"][0]["author"] == "agent", "{list}");
    let all = drive(&mut m, get(&addr, "/api/notes?symbol=%2A")).await.json();
    assert_eq!((all["symbol"].as_str(), all["notes"].as_array().unwrap().len()), (Some("*"), 1));

    for (method, path, body, want) in [
        ("POST", "/api/state", "", 405),
        ("GET", "/api/chart", "", 405),
        ("DELETE", "/api/notes", "", 405),
        ("GET", "/api/bars?limit=abc", "", 400),
        ("POST", "/api/chart", "{bad", 400),
        ("POST", "/api/chart", r#"{"interval":"999x"}"#, 400),
        ("POST", "/api/chart", r#"["ETHUSDT","4h"]"#, 400),
        ("POST", "/api/chart", "{}", 400),
        ("POST", "/api/alert", r#"{"price":-10}"#, 400),
        ("POST", "/api/alert", r#"{"price":100,"cond":"bogus"}"#, 400),
        ("POST", "/api/drawing", r#"{"kind":"circle","price":100}"#, 400),
        ("POST", "/api/drawing", r#"{"kind":"trend","price":100}"#, 400),
        ("POST", "/api/drawing", r#"{"kind":"hline","price":100,"color":"red"}"#, 400),
        ("POST", "/api/notes", r#"{"text":"   "}"#, 400),
        ("GET", "/api/nothing", "", 404),
    ] {
        let headers = if body.is_empty() { "" } else { JSON };
        let a = drive(&mut m, send(&addr, method, path, headers, body.as_bytes())).await;
        assert!(a.status == want && a.json()["error"].as_str().is_some_and(|e| !e.is_empty()), "{method} {path} {body}: {} want {want}", a.status);
    }

    // what a web page could send
    let origin = format!("{JSON}Origin: https://evil.example\r\n");
    assert_eq!(drive(&mut m, send(&addr, "POST", "/api/notes", &origin, br#"{"text":"csrf"}"#)).await.status, 403);
    assert_eq!(drive(&mut m, send(&addr, "GET", "/api/state", "Origin: null\r\n", b"")).await.status, 403);
    assert_eq!(drive(&mut m, send(&addr, "POST", "/mcp", &origin, b"{}")).await.status, 403);
    for host in ["evil.example:19836", "127.0.0.1.evil.example", "192.168.1.2"] {
        let a = drive(&mut m, send(&addr, "GET", "/api/state", &format!("Host: {host}\r\n"), b"")).await;
        assert_eq!(a.status, 403, "{host}");
    }
    for host in ["localhost", "LocalHost:1", "[::1]:19837"] {
        let a = drive(&mut m, send(&addr, "GET", "/api/state", &format!("Host: {host}\r\n"), b"")).await;
        assert_eq!(a.status, 200, "{host}");
    }
    let plain = drive(&mut m, send(&addr, "POST", "/api/notes", "Content-Type: text/plain\r\n", br#"{"text":"plain"}"#)).await;
    assert_eq!(plain.status, 415);
    assert_eq!(drive(&mut m, send(&addr, "POST", "/api/notes", "", br#"{"text":"none"}"#)).await.status, 415);
    // past 1 MiB the body is cut, and so is no JSON
    let big = format!(r#"{{"text":"{}"}}"#, "x".repeat(1 << 20));
    assert_eq!(drive(&mut m, post(&addr, "/api/notes", &big)).await.status, 400);
    assert_eq!(m.set.notes["BTCUSDT"].len(), 1);

    let res = drive(&mut m, post(&addr, "/api/chart", r#"{"symbol":"ETHUSDT","interval":"4h"}"#)).await;
    assert_eq!(res.status, 200);
    let res = res.json();
    assert_eq!((&res["ok"], &res["symbol"], &res["interval"]), (&true.into(), &"ETHUSDT".into(), &"4h".into()));
    // a perpetual has no bars of seconds: the answer says the minutes shown
    let res = drive(&mut m, post(&addr, "/api/chart", r#"{"symbol":"ETHUSDT.P","interval":"15s"}"#)).await.json();
    assert_eq!((&res["symbol"], &res["interval"]), (&"ETHUSDT.P".into(), &"1m".into()), "{res}");
    assert_eq!(drive(&mut m, get(&addr, "/api/snapshot.png")).await.status, 503, "no bars just after a switch");

    m.stop_local_api();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(tokio::net::TcpStream::connect(&addr).await.is_err(), "still listening");
}
