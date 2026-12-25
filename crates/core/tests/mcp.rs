mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::{Mcp, drive, get, post, serve};
use rb_core::{Model, footprint::{Footprint, FpBar, FpRow}, liqs::LiqFeed};
use rb_deriv::Liquidation;
use rb_net::{Response, Stub};
use serde_json::{Value, json};

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

/// Go's fakeDerivs: Binance's answers for a perpetual, never a socket.
fn derivs(price: f64, oi_now: f64) -> rb_net::Http {
    Stub::http(move |r| {
        let (path, query) = r.url.split_once('?').unwrap_or((&r.url, ""));
        let q = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).unwrap_or_default().to_string();
        let number = |name: &str| q(name).parse::<i64>().unwrap_or(0);
        let now = now();
        let out: Value = if path.ends_with("/fapi/v1/openInterest") {
            json!({"symbol": q("symbol"), "openInterest": oi_now.to_string(), "time": now})
        } else if path.ends_with("/futures/data/openInterestHist") {
            let period = match q("period").as_str() { "5m" => 300_000, "15m" => 900_000, _ => 3_600_000 };
            let limit = number("limit");
            let mut end = match number("endTime") { 0 => now, e => e } / period * period;
            if number("endTime") == 0 {
                end -= period; // as Binance's, a period behind
            }
            (0..limit).rev().map(|i| {
                let t = end - i * period;
                // the half hour seeding the regimes
                let oi = if limit == 7 { 100_000.0 + (6 - i) as f64 * 200.0 } else { 100_000.0 + (t / period % 7) as f64 * 100.0 };
                json!({"symbol": q("symbol"), "sumOpenInterest": oi.to_string(), "sumOpenInterestValue": (oi * 80_000.0).to_string(), "timestamp": t})
            }).collect()
        } else if path.ends_with("/fapi/v1/premiumIndex") {
            json!({"symbol": q("symbol"), "markPrice": "80016", "indexPrice": "80000", "lastFundingRate": "0.0001", "nextFundingTime": now + 3_600_000})
        } else if path.ends_with("/fapi/v1/fundingInfo") {
            json!([{"symbol": "BTCUSDT", "fundingIntervalHours": 4}])
        } else if path.ends_with("/fapi/v1/klines") {
            let iv = match q("interval").as_str() { "1m" => 60_000, "5m" => 300_000, "15m" => 900_000, _ => 3_600_000 };
            let end = now / iv * iv;
            (0..number("limit")).rev().map(|i| {
                let c = (price * (1.0 - i as f64 * 0.0002)).to_string();
                json!([end - i * iv, c, c, c, c, "10", 0, "0", 1, "5", "0", "0"])
            }).collect()
        } else {
            return Ok(Response { status: 404, headers: Vec::new(), body: b"{}".to_vec() });
        };
        Ok(Response::ok(out.to_string()))
    })
}

#[tokio::test]
async fn mcp() {
    let mut m = Model::test();
    m.open("BTCUSDT.P", "1h");
    let mut bars = rb_core::model::fake_bars(600, 3_600_000);
    let end = now() / 3_600_000 * 3_600_000;
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = end - (599 - i as i64) * 3_600_000;
    }
    let last = bars[599].c;
    let c = m.c_mut().unwrap();
    (c.loading, c.stream, c.bars) = (false, rb_core::cell::LIVE, std::sync::Arc::new(bars));
    m.http = derivs(last * 0.999, 101_500.0);
    let mut c = Mcp { addr: serve(&mut m), key: String::new(), id: 0 };

    let init = c.call(&mut m, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "openbar-test", "version": "1"}})).await;
    assert!(init["protocolVersion"] == "2025-06-18" && init["serverInfo"]["name"] == "rustbar" && !init["capabilities"]["tools"].is_null(), "{init}");
    let older = c.call(&mut m, "initialize", json!({"protocolVersion": "2024-11-05"})).await;
    assert_eq!(older["protocolVersion"], "2024-11-05");
    let newer = c.call(&mut m, "initialize", json!({"protocolVersion": "2099-01-01"})).await;
    assert_eq!(newer["protocolVersion"], "2025-06-18");
    let a = drive(&mut m, c.post(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))).await;
    assert!(a.status == 202 && a.body.is_empty(), "a notification: {}", a.status);
    assert_eq!(c.call(&mut m, "ping", Value::Null).await, json!({}));

    let listed = c.call(&mut m, "tools/list", json!({})).await;
    let mut names = Vec::new();
    for t in listed["tools"].as_array().unwrap() {
        assert!(t["description"] != "" && t["inputSchema"]["type"] == "object", "{t}");
        names.push(t["name"].as_str().unwrap());
    }
    for want in ["chart_state", "chart_bars", "footprint", "gex_report", "derivatives", "liquidations", "liquidation_levels", "pine_read", "pine_write", "edgar"] {
        assert!(names.contains(&want), "no tool {want} in {names:?}");
    }
    // nothing that trades
    assert!(!names.iter().any(|n| ["order", "trade", "position", "cancel"].iter().any(|w| n.contains(w))), "{names:?}");

    let (st, bad, text) = c.tool(&mut m, "chart_state", json!({})).await;
    assert!(!bad && st["symbol"] == "BTCUSDT.P" && st["interval"] == "1h", "{text}");
    let (b, bad, text) = c.tool(&mut m, "chart_bars", json!({"limit": 3})).await;
    assert!(!bad && b["count"] == 3 && b["bars"].as_array().unwrap().len() == 3, "{text}");

    let (d, bad, text) = c.tool(&mut m, "derivatives", json!({})).await;
    assert!(
        !bad && d["openInterest"] == 101_500.0 && d["basisBps"] == 2.0 && d["fundingIntervalHours"] == 4.0 && d["fundingRate8h"] == 0.0002
            && !d["regimes"]["15m"].is_null() && d["regimes"]["15m"]["regime"] == "new-longs",
        "{text}"
    );
    let (_, bad, text) = c.tool(&mut m, "derivatives", json!({"symbol": "BTCUSDT"})).await;
    assert!(bad, "a spot pair's derivatives: {text}");

    let (_, bad, text) = c.tool(&mut m, "liquidations", Value::Null).await;
    assert!(bad, "liquidations not followed: {text}");
    let at = now();
    m.liqs.feeds.insert("BTCUSDT.P".into(), LiqFeed {
        sym: "BTCUSDT.P".into(),
        since: at - 600_000,
        list: vec![
            Liquidation { t: at - 120_000, long: true, price: 80_000.0, qty: 2.0, notional: 160_000.0, ..Default::default() },
            Liquidation { t: at - 1000, price: 80_100.0, qty: 1.0, notional: 80_100.0, ..Default::default() },
        ],
        ..Default::default()
    });
    let (l, bad, text) = c.tool(&mut m, "liquidations", json!({"minutes": 1})).await;
    assert!(
        !bad && l["count"] == 2 && l["longsUsdt"] == 0.0 && l["shortsUsdt"] == 80_100.0 && l["recent"].as_array().unwrap().len() == 2
            && l["pace"].as_object().unwrap().len() == 3,
        "{text}"
    );

    let (lv, bad, text) = c.tool(&mut m, "liquidation_levels", json!({"window": "12h"})).await;
    assert!(!bad && !lv["shortsAbove"].is_null() && !lv["longsBelow"].is_null() && lv["bars"] == 145, "{text}");
    assert!(c.tool(&mut m, "liquidation_levels", json!({"window": "1y"})).await.1, "a window it has not");

    let (_, bad, text) = c.tool(&mut m, "footprint", json!({})).await;
    assert!(bad, "a footprint not shown: {text}");
    let cell = m.c_mut().unwrap();
    let bar_t = cell.bars.last().unwrap().t;
    let mut fp = Footprint::new(cell.r#gen, 10.0);
    let rows = [(8000, 1.0, 4.0), (8001, 2.0, 1.0), (7999, 0.5, 0.0)].into_iter().map(|(k, bid, ask)| (k, FpRow { bid, ask })).collect();
    fp.bars.insert(bar_t, FpBar { rows: Some(rows), buy: 5.0, sell: 3.5, ..Default::default() });
    cell.fp = Some(fp);
    let (f, bad, text) = c.tool(&mut m, "footprint", json!({"time": bar_t})).await;
    assert!(
        !bad && f["delta"] == 1.5 && f["poc"] == 80_000.0 && f["levels"].as_array().unwrap().len() == 3 && f["levels"][0]["price"] == 80_010.0,
        "{text}"
    );

    m.gex.fetch = Some(std::sync::Arc::new(|_| {
        Box::pin(async {
            let opt = |strike: f64, call: bool| rb_market::deribit::DeribitOption {
                strike,
                call,
                oi: 100.0,
                iv: 0.5,
                underlying: 80_000.0,
                index: 80_000.0,
                expiry: chrono::Utc::now() + chrono::Duration::days(10),
            };
            Ok(vec![opt(85_000.0, true), opt(75_000.0, false)])
        })
    }));
    let (g, bad, text) = c.tool(&mut m, "gex_report", json!({"coin": "BTC"})).await;
    assert!(!bad && g["coin"] == "BTC" && g["indexPrice"] != 0.0 && !g["levels"].as_array().unwrap().is_empty(), "gex_report: {text}");

    // What a client gets wrong.
    for (msg, code) in [
        (json!({"jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": {"name": "nope"}}), -32602),
        (json!({"jsonrpc": "2.0", "id": 99, "method": "resources/list"}), -32601),
    ] {
        let rep = drive(&mut m, c.post(msg)).await.json();
        assert_eq!(rep["error"]["code"], code, "{rep}");
    }
    let batch = drive(&mut m, c.post(json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}, {"jsonrpc": "2.0", "method": "notifications/initialized"}, {"jsonrpc": "2.0", "id": 2, "method": "ping"}]))).await;
    assert_eq!(batch.json().as_array().unwrap().len(), 2);
    assert_eq!(drive(&mut m, c.post(json!([]))).await.status, 400);
    assert_eq!(drive(&mut m, post(&c.addr, "/mcp", "{bad")).await.json()["error"]["code"], -32700);
    let a = drive(&mut m, get(&c.addr, "/mcp")).await;
    assert!(a.status == 405 && a.head.contains("allow: post"), "{}", a.head);
    let plain = drive(&mut m, common::send(&c.addr, "POST", "/mcp", "Content-Type: text/plain\r\n", b"{}")).await;
    assert_eq!(plain.status, 415);
}
