//! Go's trading_test.go, entry_test.go and order_time_test.go. Most of them
//! drive the Binance, OKX and Bitget adapters.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

use chrono::{Local, TimeZone};
use parking_lot::Mutex;
use rb_net::{NetError, Request, Response};
use serde_json::{Value, json};

use crate::{
    Client,
    binance::binance_order,
    bitget::{bitget_order, bitget_order_rows},
    bitget_uta::uta_order,
    client::{Row, obj},
    okx::okx_order,
    testutil::*,
    types::*,
    *,
};

use Exchange::{Binance, Bitget, OKX};
use Market::{Perpetual, Spot};

const VENUES: [Exchange; 3] = [Binance, OKX, Bitget];

fn counter() -> Arc<AtomicUsize> {
    Arc::default()
}

fn spot_symbol(ex: Exchange) -> &'static str {
    if ex == OKX { "BTC-USDT" } else { "BTCUSDT" }
}

fn perp_symbol(ex: Exchange) -> &'static str {
    if ex == OKX { "BTC-USDT-SWAP" } else { "BTCUSDT" }
}

fn order(symbol: &str, side: &str, kind: &str, amount: &str, client_id: &str) -> OrderRequest {
    OrderRequest {
        symbol: symbol.into(),
        side: side.into(),
        kind: kind.into(),
        amount: amount.into(),
        client_id: client_id.into(),
        ..Default::default()
    }
}

fn dropped(message: &str) -> rb_net::Result<Response> {
    Err(NetError::Io(message.into()))
}

#[tokio::test]
async fn private_balances_and_signatures() {
    for (ex, market, data, free, total) in [
        (
            Binance,
            Spot,
            r#"{"balances":[{"asset":"USDT","free":"0.123456789123456789","locked":"0.000000000000000001"}]}"#,
            "0.123456789123456789",
            "0.123456789123456790",
        ),
        (Binance, Perpetual, r#"[{"asset":"USDT","availableBalance":"80.25","balance":"100.25"}]"#, "80.25", "100.25"),
        (
            OKX,
            Spot,
            r#"[{"details":[{"ccy":"USDT","availBal":"80.25","cashBal":"100.25","frozenBal":"20"}]}]"#,
            "80.25",
            "100.25",
        ),
        (Bitget, Spot, r#"[{"coin":"USDT","available":"80.25","frozen":"10","locked":"10"}]"#, "80.25", "100.25"),
        (
            Bitget,
            Perpetual,
            r#"[{"marginCoin":"USDT","available":"80.25","accountEquity":"100.25","locked":"20","crossedMaxAvailable":"106.5","isolatedMaxAvailable":"72.25"}]"#,
            "80.25",
            "100.25",
        ),
    ] {
        let c = wire_client(ex, market, move |r| {
            signed(ex, r);
            reply(envelope(ex, data))
        });
        let got = c.balances().await.unwrap_or_else(|e| panic!("{ex} {market}: {e}"));
        assert_eq!(got.len(), 1, "{ex} {market}");
        assert_eq!((got[0].asset.as_str(), got[0].free.as_str(), got[0].total.as_str()), ("USDT", free, total));
    }
}

#[tokio::test]
async fn spot_order_units_and_cancel() {
    for ex in VENUES {
        for kind in ["market", "limit"] {
            let calls = counter();
            let c = wire_client(ex, Spot, move |r| {
                let call = calls.fetch_add(1, SeqCst) + 1;
                signed(ex, r);
                if call == 2 {
                    // The cancel acknowledgement is a venue-specific identity.
                    return reply(envelope(
                        ex,
                        if ex == OKX { r#"[{"ordId":"123","sCode":"0"}]"# } else { r#"{"orderId":"123"}"# },
                    ));
                }
                if ex == Binance {
                    assert_eq!(query(r, "quantity"), "1.25");
                    assert_eq!(query(r, "type"), kind.to_uppercase());
                    if kind == "limit" {
                        assert_eq!(query(r, "price"), "100");
                    }
                    return reply(r#"{"orderId":123,"clientOrderId":"review123","symbol":"BTCUSDT"}"#);
                }
                let b = body(r);
                if ex == OKX {
                    assert_eq!((&b["sz"], &b["tdMode"]), (&json!("1.25"), &json!("cash")));
                    if kind == "market" {
                        assert_eq!(b["tgtCcy"], "base_ccy");
                    }
                    return reply(envelope(ex, r#"[{"ordId":"123","clOrdId":"review123","sCode":"0"}]"#));
                }
                assert_eq!(b["size"], "1.25");
                reply(envelope(ex, r#"{"orderId":"123","clientOid":"review123"}"#))
            });
            let mut r = order(spot_symbol(ex), "sell", kind, "1.25", "review123");
            if kind == "limit" {
                r.price = "100".into();
            }
            let o = c.place(r).await.unwrap_or_else(|e| panic!("{ex} {kind}: {e}"));
            assert_eq!(o.id, "123");
            c.cancel(&o).await.unwrap_or_else(|e| panic!("cancel {ex} {kind}: {e}"));
        }
    }
    for ex in VENUES {
        let c = wire_client(ex, Spot, move |r| {
            if ex == Binance {
                assert_eq!((query(r, "quoteOrderQty"), query(r, "quantity")), ("25".into(), String::new()));
                return reply(r#"{"orderId":1}"#);
            }
            let b = body(r);
            if ex == OKX {
                assert_eq!(b["tgtCcy"], "quote_ccy");
                return reply(envelope(ex, r#"[{"ordId":"1"}]"#));
            }
            assert_eq!(b["size"], "25");
            reply(envelope(ex, r#"{"orderId":"1"}"#))
        });
        let mut r = order(spot_symbol(ex), "buy", "market", "25", "");
        r.quantity_unit = "quote".into();
        c.place(r).await.unwrap_or_else(|e| panic!("quote {ex}: {e}"));
    }
}

fn position_fixture(ex: Exchange, side: &str, mode: &str, amount: &str) -> String {
    let sign = if side == "short" && (mode == "net" || ex == Binance) { "-" } else { "" };
    match ex {
        Binance => {
            let ps = if mode == "net" { "BOTH".to_owned() } else { mode.to_uppercase() };
            format!(
                r#"[{{"symbol":"BTCUSDT","positionAmt":"{sign}{amount}","positionSide":"{ps}","entryPrice":"100","markPrice":"100","unRealizedProfit":"1","marginType":"cross"}}]"#
            )
        }
        OKX => format!(
            r#"[{{"instId":"BTC-USDT-SWAP","pos":"{sign}{amount}","posSide":"{mode}","avgPx":"100","markPx":"100","upl":"1","mgnMode":"cross"}}]"#
        ),
        _ => {
            let pm = if mode == "net" { "one_way_mode" } else { "hedge_mode" };
            format!(
                r#"[{{"symbol":"BTCUSDT","total":"{amount}","holdSide":"{side}","posMode":"{pm}","openPriceAvg":"100","markPrice":"100","unrealizedPL":"1","marginMode":"crossed"}}]"#
            )
        }
    }
}

fn position(symbol: &str, side: &str, position_side: &str, margin: &str, amount: &str) -> Position {
    Position {
        symbol: symbol.into(),
        side: side.into(),
        position_side: position_side.into(),
        margin_mode: margin.into(),
        amount: amount.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn close_respects_reviewed_amount_and_direction() {
    for ex in VENUES {
        for side in ["long", "short"] {
            for hedged in [false, true] {
                let mode = if hedged { side } else { "net" };
                let writes = counter();
                let seen = writes.clone();
                let c = wire_client(ex, Perpetual, move |r| {
                    if r.method == "GET" {
                        if path_of(r).ends_with("symbolConfig") {
                            return reply(r#"[{"symbol":"BTCUSDT","marginType":"CROSSED"}]"#);
                        }
                        return reply(envelope(ex, &position_fixture(ex, side, mode, "5")));
                    }
                    seen.fetch_add(1, SeqCst);
                    let want = if side == "short" { "buy" } else { "sell" };
                    if ex == Binance {
                        assert_eq!((query(r, "quantity"), query(r, "side")), ("1".into(), want.to_uppercase()));
                        if hedged {
                            assert_eq!(query(r, "positionSide"), side.to_uppercase());
                            assert!(!has_query(r, "reduceOnly"));
                        } else {
                            assert_eq!(query(r, "reduceOnly"), "true");
                        }
                        return reply(r#"{"orderId":1}"#);
                    }
                    let b = body(r);
                    if ex == OKX {
                        assert_eq!((&b["sz"], &b["side"], &b["posSide"]), (&json!("1"), &json!(want), &json!(mode)));
                        if !hedged {
                            assert_eq!(b["reduceOnly"], true);
                        }
                        return reply(envelope(ex, r#"[{"ordId":"1"}]"#));
                    }
                    assert_eq!((&b["size"], &b["tradeSide"]), (&json!("1"), &json!("close")));
                    let wire_side = if !hedged {
                        want
                    } else if side == "short" {
                        "sell"
                    } else {
                        "buy"
                    };
                    assert_eq!(b["side"], wire_side);
                    reply(envelope(ex, r#"{"orderId":"1"}"#))
                });
                let p = position(perp_symbol(ex), side, mode, "cross", "1");
                c.close(&p).await.unwrap_or_else(|e| panic!("{ex} {side} {mode}: {e}"));
                assert_eq!(writes.load(SeqCst), 1);
            }
        }
    }
}

#[tokio::test]
async fn protect_uses_fixed_reduction_and_reports_partial_failure() {
    for ex in VENUES {
        let writes = counter();
        let seen = writes.clone();
        let c = wire_client(ex, Perpetual, move |r| {
            if r.method == "GET" {
                return reply(envelope(ex, &position_fixture(ex, "long", "net", "5")));
            }
            let write = seen.fetch_add(1, SeqCst) + 1;
            if ex == Binance {
                assert_eq!((query(r, "quantity"), query(r, "reduceOnly")), ("1".into(), "true".into()));
                assert_eq!(query(r, "closePosition"), "");
                assert_eq!(path_of(r), "/fapi/v1/algoOrder");
            } else {
                let b = body(r);
                if ex == OKX {
                    assert_eq!((&b["sz"], &b["reduceOnly"]), (&json!("1"), &json!(true)));
                    if write == 1 {
                        assert_eq!(b["slOrdPx"], "-1");
                    }
                } else {
                    assert_eq!((&b["size"], &b["holdSide"]), (&json!("1"), &json!("buy")));
                }
            }
            if write == 2 {
                return reply(match ex {
                    Binance => r#"{"code":-1100,"msg":"rejected"}"#,
                    OKX => r#"{"code":"51000","msg":"rejected"}"#,
                    _ => r#"{"code":"40000","msg":"rejected"}"#,
                });
            }
            let ack = match ex {
                Binance => r#"{"algoId":7}"#,
                OKX => r#"[{"algoId":"7"}]"#,
                _ => r#"{"orderId":"7"}"#,
            };
            reply(envelope(ex, ack))
        });
        let p = position(perp_symbol(ex), "long", "net", "cross", "1");
        let e = c.protect(&p, "90", "110").await.unwrap_err();
        let partial: &PartialError = e.downcast_ref().unwrap_or_else(|| panic!("{ex}: {e}"));
        assert_eq!((partial.succeeded.len(), partial.succeeded[0].id.as_str()), (1, "7"));
        assert_eq!(writes.load(SeqCst), 2);
    }
}

#[tokio::test]
async fn input_validation_and_unknown_outcomes() {
    for ex in VENUES {
        let calls = counter();
        let seen = calls.clone();
        let c = wire_client(ex, Spot, move |_| {
            seen.fetch_add(1, SeqCst);
            dropped("transport contains secret-private URL")
        });
        for amount in ["0", "-1", "NaN", "1e3", "1/2", ".5"] {
            let r = order(spot_symbol(ex), "sell", "market", amount, "");
            assert!(c.place(r).await.is_err(), "invalid amount accepted: {amount}");
        }
        assert_eq!(calls.load(SeqCst), 0, "invalid input reached venue");
        let e = c.place(order(spot_symbol(ex), "sell", "market", "1", "review123")).await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap_or_else(|| panic!("{ex}: {e}")).client_id, "review123");
        assert_eq!(calls.load(SeqCst), 1);
        assert!(!format!("{e:#}").contains("secret-private"));
    }
}

#[tokio::test]
async fn malformed_responses_do_not_become_success() {
    for ex in VENUES {
        for data in ["null", "{}", r#"{"unexpected":"x"}"#, "[]", "[null]"] {
            let c = wire_client(ex, Spot, move |_| reply(envelope(ex, data)));
            let e = c.place(order(spot_symbol(ex), "sell", "market", "1", "review123")).await.unwrap_err();
            assert!(unknown_outcome(&e).is_some(), "{ex} {data}: missing unknown outcome: {e}");
            let o = Order { id: "1".into(), symbol: spot_symbol(ex).into(), ..Default::default() };
            assert!(c.cancel(&o).await.is_err(), "{ex} {data}: malformed cancel became success");
        }
        for data in ["null", "{}", r#"{"unexpected":"x"}"#, "[null]"] {
            let c = wire_client(ex, Spot, move |_| reply(envelope(ex, data)));
            assert!(c.balances().await.is_err(), "{ex} {data}: malformed balance became success");
        }
    }
}

#[tokio::test]
async fn exchange_errors_are_typed_and_redacted() {
    for ex in VENUES {
        let c = wire_client(ex, Spot, |_| reply(r#"{"code":"-123","msg":"key-private secret-private pass-private"}"#));
        let e = c.balances().await.unwrap_err();
        assert!(api_error(&e).is_some() && !e.to_string().contains("private"), "{ex}: unredacted error {e}");
    }
    let c = wire_client(OKX, Spot, |_| reply(r#"{"code":"0","data":[{"sCode":"50004","sMsg":"timeout"}]}"#));
    let e = c.place(order("BTC-USDT", "sell", "market", "1", "review123")).await.unwrap_err();
    assert!(unknown_outcome(&e).is_some(), "{e}");
}

#[tokio::test]
async fn demo_hosts_and_margin_mode_mismatch() {
    let c = wire_client(Binance, Spot, |r| {
        assert_eq!(r.host(), "demo-api.binance.com");
        reply(r#"{"balances":[]}"#)
    });
    c.balances().await.unwrap();
    let writes = counter();
    let seen = writes.clone();
    let c = wire_client(Binance, Perpetual, move |r| {
        if r.method != "GET" {
            seen.fetch_add(1, SeqCst);
        }
        reply(r#"[{"symbol":"BTCUSDT","marginType":"CROSSED"}]"#)
    });
    let mut r = order("BTCUSDT", "buy", "market", "1", "");
    r.margin_mode = "isolated".into();
    assert!(c.place(r).await.is_err());
    assert_eq!(writes.load(SeqCst), 0);
}

// A dropped socket through a proxy must not blank a read-only query page.
// Writes are never replayed: the first attempt may have reached the venue even
// though the response was lost.
#[tokio::test]
async fn reads_retry_and_writes_do_not() {
    let calls = counter();
    let seen = calls.clone();
    let c = wire_client(Binance, Perpetual, move |_| {
        if seen.fetch_add(1, SeqCst) < 2 {
            return dropped("proxy connect: connection reset by peer");
        }
        reply(r#"[{"asset":"USDT","availableBalance":"10","balance":"10"}]"#)
    });
    assert_eq!(c.balances().await.unwrap().len(), 1);
    assert_eq!(calls.load(SeqCst), 3);

    let writes = counter();
    let seen = writes.clone();
    let c = wire_client(Binance, Spot, move |_| {
        seen.fetch_add(1, SeqCst);
        dropped("proxy connect: connection reset by peer")
    });
    let e = c.place(order("BTCUSDT", "buy", "market", "1", "retry123")).await.unwrap_err();
    assert!(unknown_outcome(&e).is_some(), "{e}");
    assert_eq!(writes.load(SeqCst), 1, "write was replayed");
}

#[tokio::test]
async fn read_error_names_endpoint_and_cause() {
    let c = wire_client(Binance, Perpetual, |_| dropped("dial tcp: i/o timeout"));
    let e = c.balances().await.unwrap_err().to_string();
    assert!(e.contains("/fapi/v2/balance") && e.contains("i/o timeout"), "{e}");
}

// The request layer itself, whatever the adapters do with it.
#[tokio::test]
async fn a_write_is_sent_once_and_its_doubt_is_kept() {
    for (status, answer) in [
        (200, "not json"),
        (200, r#"{"code":"0","data":[]} trailing"#),
        (200, "{}"),
        (200, r#"{"code":"0"}"#),
        (502, r#"{"code":"1","msg":"bad gateway"}"#),
        (200, r#"{"code":"50004","msg":"timeout"}"#),
        (302, ""),
    ] {
        let calls = counter();
        let seen = calls.clone();
        let c = wire_client(OKX, Spot, move |_| {
            seen.fetch_add(1, SeqCst);
            Ok(Response::status(status, answer))
        });
        let e = c.request("POST", "/api/v5/trade/order", Default::default(), Some(json!({})), "id1").await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap_or_else(|| panic!("{answer}: {e}")).client_id, "id1");
        assert_eq!(calls.load(SeqCst), 1, "{answer}");
    }
}

#[tokio::test]
async fn numbers_keep_the_venues_spelling() {
    let c = wire_client(Binance, Spot, |_| reply(r#"{"a":0.00001000,"b":[12345678901234567890123,true,null,"x"]}"#));
    let v = c.request("GET", "/x", Default::default(), None, "").await.unwrap();
    assert_eq!(v, json!({"a": "0.00001000", "b": ["12345678901234567890123", true, null, "x"]}));
}

#[tokio::test]
async fn a_stale_clock_is_the_only_resend() {
    let calls = counter();
    let seen = calls.clone();
    let c = wire_client(Binance, Spot, move |r| {
        signed(Binance, r);
        seen.fetch_add(1, SeqCst);
        Ok(Response::status(400, r#"{"code":-1021,"msg":"Timestamp outside recvWindow"}"#))
    });
    let e = c.request("POST", "/api/v3/order", Default::default(), None, "id1").await.unwrap_err();
    assert_eq!(api_error(&e).unwrap().code, "-1021");
    assert_eq!(calls.load(SeqCst), 3);
}

// An empty position filter asks the venue for every position instead of
// sending an empty symbol that some exchanges reject.
#[tokio::test]
async fn positions_without_symbol_query_all() {
    for (ex, path, data) in [
        (
            Binance,
            "/fapi/v2/positionRisk",
            r#"[{"symbol":"BTCUSDT","positionAmt":"0.01","entryPrice":"1","markPrice":"1","unRealizedProfit":"0","marginType":"CROSSED","positionSide":"BOTH","leverage":"1"}]"#,
        ),
        (
            OKX,
            "/api/v5/account/positions",
            r#"[{"instId":"BTC-USDT-SWAP","pos":"1","avgPx":"1","markPx":"1","upl":"0","mgnMode":"crossed","posSide":"net","lever":"1"}]"#,
        ),
    ] {
        let c = wire_client(ex, Perpetual, move |r| {
            signed(ex, r);
            assert_eq!(path_of(r), path);
            assert!(!has_query(r, "symbol") && !has_query(r, "instId"), "{}", r.url);
            reply(envelope(ex, data))
        });
        assert_eq!(c.positions("").await.unwrap().len(), 1, "{ex}");
    }
    let mut c = wire_client(Bitget, Perpetual, |r| {
        assert!(!has_query(r, "symbol"), "{}", r.url);
        reply(envelope(
            Bitget,
            r#"{"list":[{"symbol":"BTCUSDT","total":"1","posSide":"long","holdMode":"one_way_mode","marginMode":"crossed","avgPrice":"1","markPrice":"1","unrealisedPnl":"0"}]}"#,
        ))
    });
    c.cfg.account_mode = "unified".into();
    assert_eq!(c.positions("").await.unwrap().len(), 1);
}

// --- entry_test.go

#[tokio::test]
async fn entry_protection_is_attached_or_explicitly_pending() {
    for (ex, unified) in [(Binance, false), (OKX, false), (Bitget, false), (Bitget, true)] {
        for kind in ["market", "limit"] {
            let writes = counter();
            let seen = writes.clone();
            let mut c = wire_client(ex, Perpetual, move |r| {
                let path = path_of(r);
                if path == "/fapi/v2/positionRisk" {
                    return reply("[]");
                }
                if path == "/fapi/v1/premiumIndex" {
                    return reply(r#"{"symbol":"BTCUSDT","markPrice":"100"}"#);
                }
                if r.method == "GET" {
                    return reply(r#"[{"symbol":"BTCUSDT","marginType":"CROSSED"}]"#);
                }
                seen.fetch_add(1, SeqCst);
                if ex == Binance {
                    assert_eq!((path.as_str(), query(r, "quantity")), ("/fapi/v1/order", "1".into()));
                    return reply(r#"{"orderId":123,"clientOrderId":"entry1","status":"NEW","executedQty":"0"}"#);
                }
                let b = body(r);
                if ex == OKX {
                    let attached = b["attachAlgoOrds"].as_array().unwrap();
                    assert_eq!(attached.len(), 1);
                    for (k, v) in [
                        ("slTriggerPx", "90"),
                        ("tpTriggerPx", "110"),
                        ("slOrdPx", "-1"),
                        ("tpOrdPx", "-1"),
                        ("slTriggerPxType", "mark"),
                    ] {
                        assert_eq!(attached[0][k], v, "{k}");
                    }
                    return reply(envelope(OKX, r#"[{"ordId":"123","clOrdId":"entry1","sCode":"0"}]"#));
                }
                if unified {
                    assert_eq!(path, "/api/v3/trade/place-order");
                    for (k, v) in
                        [("stopLoss", "90"), ("takeProfit", "110"), ("slOrderType", "market"), ("slTriggerBy", "mark")]
                    {
                        assert_eq!(b[k], v, "{k}");
                    }
                } else {
                    // Bitget preset TP/SL sends only trigger prices. A "0"
                    // execute price is rejected with 40808; absence means
                    // market execution.
                    assert_eq!(path, "/api/v2/mix/order/place-order");
                    assert_eq!(
                        (&b["presetStopLossPrice"], &b["presetStopSurplusPrice"]),
                        (&json!("90"), &json!("110"))
                    );
                    assert!(b.get("presetStopLossExecutePrice").is_none(), "{b}");
                    assert!(b.get("presetStopSurplusExecutePrice").is_none(), "{b}");
                }
                reply(envelope(Bitget, r#"{"orderId":"123","clientOid":"entry1"}"#))
            });
            if unified {
                c.cfg.account_mode = "unified".into();
            }
            let mut r = order(perp_symbol(ex), "buy", kind, "1", "entry1");
            (r.margin_mode, r.position_side) = ("cross".into(), "net".into());
            if kind == "limit" {
                r.price = "100".into();
            }
            let got = c.place_entry(r, "90", "110").await.unwrap_or_else(|e| panic!("{ex} {unified} {kind}: {e}"));
            assert_eq!((writes.load(SeqCst), got.pending), (1, ex == Binance));
            let o = &got.order;
            assert_eq!(
                [&o.id, &o.client_id, &o.amount, &o.side, &o.stop_loss, &o.take_profit],
                ["123", "entry1", "1", "buy", "90", "110"]
            );
        }
    }
}

#[tokio::test]
async fn entry_rejects_invalid_protection_before_sending() {
    for (market, side, sl, tp, reduce, position_side) in [
        (Spot, "buy", "90", "110", false, ""),
        (Perpetual, "buy", "-1", "110", false, "net"),
        (Perpetual, "buy", "101", "110", false, "net"),
        (Perpetual, "sell", "110", "101", false, "net"),
        (Perpetual, "buy", "90", "80", false, "net"),
        (Perpetual, "buy", "90", "110", true, "net"),
        (Perpetual, "sell", "110", "90", false, "long"),
    ] {
        let c = wire_client(Binance, market, |r| panic!("invalid entry reached exchange: {}", r.url));
        let mut r = order("BTCUSDT", side, "limit", "1", "");
        (r.price, r.reduce_only, r.position_side) = ("100".into(), reduce, position_side.into());
        assert!(c.place_entry(r, sl, tp).await.is_err(), "accepted {side} {sl} {tp}");
    }
}

#[tokio::test]
async fn entry_without_stops_is_an_ordinary_spot_order() {
    let c = wire_client(Binance, Spot, |r| {
        assert_eq!((r.method.as_str(), path_of(r).as_str()), ("POST", "/api/v3/order"));
        reply(r#"{"orderId":1}"#)
    });
    let got = c.place_entry(order("BTCUSDT", "sell", "market", "1", "entry1"), "", "").await.unwrap();
    assert!(!got.pending);
    assert_eq!([&got.order.client_id, &got.order.amount], ["entry1", "1"]);
}

#[tokio::test]
async fn replacement_creates_every_exit_before_canceling_old_ones() {
    for fail in ["", "create", "cancel"] {
        let sequence: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = sequence.clone();
        let c = wire_client(Binance, Perpetual, move |r| {
            if r.method == "GET" {
                return reply(position_fixture(Binance, "long", "net", "5"));
            }
            let mut sequence = seen.lock();
            if r.method == "POST" {
                let kind = query(r, "type");
                sequence.push(kind.clone());
                assert_eq!(query(r, "quantity"), "1", "replacement exceeded reviewed amount");
                if fail == "create" && kind == "TAKE_PROFIT_MARKET" {
                    return reply(r#"{"code":-1100,"msg":"rejected"}"#);
                }
                return reply(format!(r#"{{"algoId":{}}}"#, sequence.len()));
            }
            sequence.push("cancel".into());
            if fail == "cancel" {
                return reply(r#"{"code":-2011,"msg":"order not found"}"#);
            }
            reply(r#"{"algoId":12}"#)
        });
        let old = [Order {
            id: "12".into(),
            symbol: "BTCUSDT".into(),
            side: "sell".into(),
            kind: "stop_loss".into(),
            position_side: "net".into(),
            algo: true,
            ..Default::default()
        }];
        let p = position("BTCUSDT", "long", "net", "cross", "1");
        let got = c.replace_protection(&p, &old, "90", "110").await;
        let mut want = vec!["STOP_MARKET", "TAKE_PROFIT_MARKET", "cancel"];
        if fail == "create" {
            want.truncate(2);
        }
        assert_eq!(*sequence.lock(), want, "{fail}");
        match got {
            Ok(orders) => assert!(fail.is_empty() && orders.len() == 2, "{fail}: {orders:?}"),
            Err(e) => {
                let partial: &PartialError = e.downcast_ref().unwrap_or_else(|| panic!("{fail}: {e}"));
                assert!(!fail.is_empty() && !partial.succeeded.is_empty(), "{fail}: {e}");
            }
        }
    }
}

#[tokio::test]
async fn replacement_rejects_unrelated_orders_before_writing() {
    for (symbol, kind, side, position_side, algo) in [
        ("BTCUSDT", "limit", "", "", false),
        ("ETHUSDT", "stop_loss", "", "", true),
        ("BTCUSDT", "stop_loss", "buy", "short", true),
    ] {
        let c = wire_client(Binance, Perpetual, |r| panic!("unrelated replacement reached exchange: {}", r.url));
        let old = [Order {
            id: "1".into(),
            symbol: symbol.into(),
            kind: kind.into(),
            side: side.into(),
            position_side: position_side.into(),
            algo,
            ..Default::default()
        }];
        let p = position("BTCUSDT", "long", "long", "", "1");
        assert!(c.replace_protection(&p, &old, "90", "110").await.is_err(), "{symbol} {kind}");
    }
}

#[tokio::test]
async fn persisted_protection_ids_reach_every_exit() {
    let ids: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = ids.clone();
    let c = wire_client(Binance, Perpetual, move |r| {
        if r.method == "GET" {
            return reply(position_fixture(Binance, "long", "net", "5"));
        }
        let mut ids = seen.lock();
        ids.push(query(r, "clientAlgoId"));
        reply(format!(r#"{{"algoId":{}}}"#, ids.len()))
    });
    let p = position("BTCUSDT", "long", "net", "cross", "1");
    let orders = c.protect_with_client_ids(&p, "90", "110", "journalSL1", "journalTP1").await.unwrap();
    assert_eq!(*ids.lock(), ["journalSL1", "journalTP1"]);
    assert_eq!(orders.len(), 2);
    assert_eq!([&orders[0].amount, &orders[0].stop_loss, &orders[1].take_profit], ["1", "90", "110"]);
    assert!(orders[0].reduce_only);
    assert!(c.protect_with_client_ids(&p, "90", "110", "same", "same").await.is_err(), "duplicate ids accepted");
}

fn row(v: Value) -> Row {
    obj(&v).clone()
}

#[test]
fn protective_queries_keep_position_side_and_both_triggers() {
    let b = binance_order(
        &row(
            json!({"algoId":"1","symbol":"BTCUSDT","orderType":"STOP_MARKET","positionSide":"BOTH","reduceOnly":true,"triggerPrice":"90"}),
        ),
        true,
    );
    assert_eq!((b.position_side.as_str(), b.reduce_only, b.stop_loss.as_str()), ("net", true, "90"));
    let o = okx_order(
        &row(json!({"algoId":"1","instId":"BTC-USDT-SWAP","posSide":"short","slTriggerPx":"110","tpTriggerPx":"90"})),
        true,
    );
    assert_eq!([&o.position_side, &o.stop_loss, &o.take_profit, &o.kind], ["short", "110", "90", "tpsl"]);
    let u = uta_order(
        &row(json!({"orderId":"1","symbol":"BTCUSDT","posSide":"long","qty":"1","stopLoss":"90","takeProfit":"110"})),
        "tpsl",
    )
    .unwrap();
    assert_eq!([&u.position_side, &u.stop_loss, &u.take_profit], ["long", "90", "110"]);
}

#[tokio::test]
async fn attached_okx_oco_exits_are_visible_after_entry_fill() {
    let kinds: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = kinds.clone();
    let c = wire_client(OKX, Perpetual, move |r| {
        if path_of(r) == "/api/v5/trade/orders-pending" {
            return reply(envelope(OKX, "[]"));
        }
        let kind = query(r, "ordType");
        seen.lock().push(kind.clone());
        if kind == "oco" {
            return reply(envelope(
                OKX,
                r#"[{"algoId":"oco1","instId":"BTC-USDT-SWAP","posSide":"net","side":"sell","ordType":"oco","slTriggerPx":"90","tpTriggerPx":"110","sz":"1"}]"#,
            ));
        }
        reply(envelope(OKX, "[]"))
    });
    let orders = c.orders("BTC-USDT-SWAP", false).await.unwrap();
    assert!(kinds.lock().contains(&"oco".to_owned()) && kinds.lock().contains(&"conditional".to_owned()));
    assert_eq!(orders.len(), 1);
    assert_eq!([&orders[0].stop_loss, &orders[0].take_profit, &orders[0].kind], ["90", "110", "tpsl"]);
}

#[tokio::test]
async fn cancel_never_accepts_another_orders_acknowledgment() {
    for ex in VENUES {
        let c = wire_client(ex, Spot, move |_| {
            reply(envelope(
                ex,
                if ex == OKX { r#"[{"ordId":"another","sCode":"0"}]"# } else { r#"{"orderId":"another"}"# },
            ))
        });
        let o = Order { id: "reviewed".into(), symbol: spot_symbol(ex).into(), ..Default::default() };
        let e = c.cancel(&o).await.unwrap_err();
        assert!(unknown_outcome(&e).is_some(), "{ex} acknowledged unrelated cancel: {e}");
    }
}

#[tokio::test]
async fn binance_market_preflight_blocks_wrong_side_before_entry() {
    for (side, sl, tp) in
        [("buy", "110", ""), ("buy", "", "90"), ("sell", "90", ""), ("sell", "", "110"), ("buy", "100", "")]
    {
        let quotes = counter();
        let seen = quotes.clone();
        let c = wire_client(Binance, Perpetual, move |r: &Request| {
            assert_eq!(r.method, "GET", "wrong-side protection submitted entry");
            assert_eq!((path_of(r).as_str(), query(r, "symbol")), ("/fapi/v1/premiumIndex", "BTCUSDT".into()));
            seen.fetch_add(1, SeqCst);
            assert_eq!(r.host(), "demo-fapi.binance.com");
            assert!(r.get_header("X-MBX-APIKEY").is_none() && !has_query(r, "signature") && !has_query(r, "timestamp"));
            reply(r#"{"symbol":"BTCUSDT","markPrice":"100"}"#)
        });
        let r = order("BTCUSDT", side, "market", "1", "");
        assert!(c.place_entry(r, sl, tp).await.is_err(), "{side} {sl} {tp}");
        assert_eq!(quotes.load(SeqCst), 1);
    }
}

async fn entry_is_refused(c: Client) -> bool {
    c.place_entry(order("BTCUSDT", "buy", "market", "1", ""), "90", "").await.is_err()
}

#[tokio::test]
async fn binance_failed_mark_preflight_never_submits_entry() {
    for data in [
        "null",
        "[]",
        r#"{"symbol":"ETHUSDT","markPrice":"100"}"#,
        r#"{"symbol":"BTCUSDT"}"#,
        r#"{"symbol":"BTCUSDT","markPrice":"NaN"}"#,
        r#"{"symbol":"BTCUSDT","markPrice":"0"}"#,
        r#"{"symbol":"BTCUSDT","markPrice":"-1"}"#,
        r#"{"symbol":"BTCUSDT","markPrice":"100"} trailing"#,
    ] {
        let c = wire_client(Binance, Perpetual, move |r| {
            assert_eq!(r.method, "GET", "entry submitted after failed mark preflight");
            reply(data)
        });
        assert!(entry_is_refused(c).await, "accepted invalid quote {data}");
    }
    for status in [429, 500] {
        let c = wire_client(Binance, Perpetual, move |r| {
            assert_eq!(r.method, "GET", "entry submitted after quote rejection");
            Ok(Response::status(status, "{}"))
        });
        assert!(entry_is_refused(c).await);
    }
    let c = wire_client(Binance, Perpetual, |r| {
        assert_eq!(r.method, "GET", "entry submitted after quote connection failure");
        dropped("connection unavailable")
    });
    assert!(entry_is_refused(c).await);
}

#[tokio::test]
async fn bitget_null_order_lists_are_empty() {
    for history in [false, true] {
        let calls = counter();
        let seen = calls.clone();
        let c = wire_client(Bitget, Perpetual, move |r| {
            seen.fetch_add(1, SeqCst);
            let mut data = r#"{"entrustedList":null,"endId":null}"#;
            if history && path_of(r) == "/api/v2/mix/order/orders-history" {
                data = r#"{"entrustedList":[{"orderId":"normal11","symbol":"BTCUSDT","side":"buy","size":"1","state":"filled"}],"endId":"normal11"}"#;
            }
            if history && query(r, "planType") == "profit_loss" {
                data = r#"{"entrustedList":[{"orderId":"protect1","symbol":"BTCUSDT","planType":"profit_plan","posSide":"long","size":"1","triggerPrice":"110","planStatus":"executed"}],"endId":"protect1"}"#;
            }
            reply(envelope(Bitget, data))
        });
        let orders = c.orders("BTCUSDT", history).await.unwrap();
        assert_eq!((orders.len(), calls.load(SeqCst)), (if history { 2 } else { 0 }, 3), "history={history}");
    }
}

#[test]
fn bitget_null_list_exception_does_not_hide_malformed_responses() {
    for v in [
        json!(null),
        json!([]),
        json!({}),
        json!({"entrustedList": ""}),
        json!({"entrustedList": {}}),
        json!({"entrustedList": [null]}),
    ] {
        assert!(bitget_order_rows(&v).is_err(), "accepted {v}");
    }
    for v in [json!({"entrustedList": null}), json!({"entrustedList": []})] {
        assert!(bitget_order_rows(&v).unwrap().is_empty(), "{v}");
    }
}

#[tokio::test]
async fn protected_entry_cannot_reduce_or_reverse_an_opposing_net_position() {
    for (side, amount, sl, tp) in
        [("buy", "1", "90", "110"), ("buy", "6", "90", "110"), ("sell", "1", "110", "90"), ("sell", "6", "110", "90")]
    {
        for kind in ["market", "limit"] {
            let held = if side == "sell" { "long" } else { "short" };
            let c = wire_client(Binance, Perpetual, move |r| {
                assert_eq!(r.method, "GET", "protected entry reduced or reversed an opposing position");
                if path_of(r) == "/fapi/v1/premiumIndex" {
                    return reply(r#"{"symbol":"BTCUSDT","markPrice":"100"}"#);
                }
                assert_eq!(path_of(r), "/fapi/v2/positionRisk");
                reply(position_fixture(Binance, held, "net", "5"))
            });
            let mut r = order("BTCUSDT", side, kind, amount, "");
            r.position_side = "net".into();
            if kind == "limit" {
                r.price = "100".into();
            }
            assert!(c.place_entry(r, sl, tp).await.is_err(), "{side} {amount} {kind}");
        }
    }
}

// --- order_time_test.go

#[test]
fn order_time_parses_milliseconds_seconds_and_rfc3339() {
    assert_eq!(order_time_text(""), "—");
    let at = Local.with_ymd_and_hms(2026, 12, 12, 6, 26, 10).unwrap();
    let want = at.format("%Y-%m-%d %H:%M:%S").to_string();
    assert_eq!(order_time_text(&at.timestamp_millis().to_string()), want);
    assert_eq!(order_time_text(&at.timestamp().to_string()), want);
    let got = order_time_text("2026-12-06T05:04:05Z");
    assert!(!got.is_empty() && got != "2026-12-06T05:04:05Z", "{got}");
    let fraction = format!("{}.068", at.timestamp());
    assert_eq!(order_time_text(&fraction), want);
    assert_eq!(order_time_compact(&fraction), at.format("%m-%d %H:%M:%S").to_string());
    // Go truncates the float's nanoseconds the same way.
    assert!((order_time_value(&fraction) - (at.timestamp_millis() + 68)).abs() <= 1);
}

#[test]
fn exchange_orders_parse_their_time() {
    for (name, o) in [
        ("binance", binance_order(&row(json!({"orderId":"1","symbol":"BTCUSDT","time":"1733475845000"})), false)),
        ("okx", okx_order(&row(json!({"ordId":"1","instId":"BTC-USDT-SWAP","cTime":"1733475845000"})), false)),
        ("bitget", bitget_order(&row(json!({"orderId":"1","symbol":"BTCUSDT","createTime":"1733475845000"})), false)),
    ] {
        assert_eq!(o.time, "1733475845000", "{name}");
        assert_ne!(order_time_text(&o.time), "—");
    }
}

// Market orders have no limit price; the order table falls back to the fill.
#[test]
fn display_price_uses_the_fill_for_market_orders() {
    for (price, avg, want) in [
        ("", "50205.3", "50205.3"),
        ("0", "46285.16", "46285.16"),
        ("46067", "", "46067"),
        ("46067", "46067.5", "46067"),
        ("", "0", ""),
    ] {
        let o = Order { price: price.into(), avg_price: avg.into(), ..Default::default() };
        assert_eq!(display_price(&o), want, "{price}/{avg}");
    }
}

// The same promises at the request layer, independent of any adapter.
#[tokio::test]
async fn request_retries_reads_only_and_redacts() {
    let calls = counter();
    let seen = calls.clone();
    let c = wire_client(OKX, Spot, move |r| {
        signed(OKX, r);
        if seen.fetch_add(1, SeqCst) < 2 {
            return dropped("connection reset by peer");
        }
        reply(envelope(OKX, r#"[{"a":"1"}]"#))
    });
    assert!(c.request("GET", "/x", crate::client::values(&[("b", "2 3"), ("a", "")]), None, "").await.is_ok());
    assert_eq!(calls.load(SeqCst), 3);

    let calls = counter();
    let seen = calls.clone();
    let c = wire_client(Bitget, Spot, move |r| {
        signed(Bitget, r);
        seen.fetch_add(1, SeqCst);
        dropped("dial tcp: i/o timeout secret-private")
    });
    let e = c.request("GET", "/api/x", Default::default(), None, "").await.unwrap_err().to_string();
    assert!(e.contains("GET /api/x") && e.contains("i/o timeout") && !e.contains("secret-private"), "{e}");
    assert_eq!(calls.load(SeqCst), 3);
    let e = c.request("POST", "/api/x", Default::default(), Some(json!({"a":"1"})), "id1").await.unwrap_err();
    assert_eq!(unknown_outcome(&e).unwrap().client_id, "id1");
    assert_eq!(calls.load(SeqCst), 4, "write was replayed");

    let c = wire_client(Bitget, Spot, |_| reply(r#"{"code":"40000","msg":"key-private secret-private pass-private"}"#));
    let e = c.request("POST", "/api/x", Default::default(), None, "id1").await.unwrap_err();
    assert!(api_error(&e).is_some() && unknown_outcome(&e).is_none());
    assert!(!e.to_string().contains("private"), "{e}");
}

#[test]
fn an_order_in_doubt_is_known_by_the_id_its_venue_gives_it() {
    use crate::{client::OrderFate as F, hyperliquid::hl_cloid};
    let id = "ob0123456789abcdef01234567";
    let on = |exchange| {
        let cfg = Config { exchange, market: Perpetual, api_key: format!("0x{}", "0".repeat(40)), secret: "01".repeat(32), ..Default::default() };
        Client { cfg, ..wire_client(Binance, Perpetual, |_| reply("{}")) }
    };
    let row = |client_id: &str| vec![Order { id: "9".into(), client_id: client_id.into(), ..Default::default() }];
    assert_eq!(on(Binance).fate_of(id, &row(id)), F::Found);
    assert_eq!(on(Binance).fate_of(id, &row("ob-other")), F::Absent);
    assert_eq!(on(Exchange::Hyperliquid).fate_of(id, &row(&hl_cloid(id).unwrap())), F::Found);
    assert_eq!(on(Exchange::Hyperliquid).fate_of(id, &row("")), F::Absent);
    assert_eq!(on(Exchange::Exness).fate_of(id, &row("")), F::CannotTell);
    assert_eq!(on(Binance).fate_of("", &row("")), F::CannotTell);
}
