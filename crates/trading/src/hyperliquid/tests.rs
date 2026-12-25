use std::sync::Arc;

use parking_lot::Mutex;
use rb_net::{NetError, Request, Response, Stub};
use serde_json::{Value, json};

use super::*;
use crate::entry::is_protection_type;

const ADDR: &str = "0x0000000000000000000000000000000000000001";
const SECRET: &str = "012345678901234567890123456789012345678901234567890123456789abcd";
const OK_RESTING: &str =
    r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":9,"status":"new"}}]}}}"#;
const BTC_META: &str = r#"{"universe":[{"name":"BTC","szDecimals":5,"maxLeverage":50}]}"#;
const BOOK: &str =
    r#"{"coin":"BTC","levels":[[{"px":"59900","sz":"2"}],[{"px":"60100","sz":"2"}]],"time":"1700000000000"}"#;
const POSITIONS: &str = r#"{"marginSummary":{"accountValue":"120"},"withdrawable":"100","assetPositions":[{"position":{"coin":"BTC","szi":"0.01","entryPx":"59000","markPx":"60000","unrealizedPnl":"10","leverage":{"value":"5","type":"cross"}}}]}"#;

/// What was sent: the route and the body.
type Log = Arc<Mutex<Vec<(String, Value)>>>;

/// Routes "METHOD /path type=T", else "METHOD /path".
fn client(
    market: Market,
    api_key: &str,
    route: impl Fn(&str, &Value) -> Option<(u16, String)> + Send + Sync + 'static,
) -> (Client, Log) {
    let log = Log::default();
    let seen = log.clone();
    let http = Stub::http(move |r: &Request| {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let path = url::Url::parse(&r.url).unwrap().path().to_owned();
        let plain = format!("{} {path}", r.method);
        let key = match body["type"].as_str() {
            Some(t) => format!("{plain} type={t}"),
            None => plain.clone(),
        };
        seen.lock().push((key.clone(), body.clone()));
        match route(&key, &body).or_else(|| route(&plain, &body)) {
            Some((status, text)) => Ok(Response::status(status, text)),
            None => Err(NetError::Io(format!("route not found: {key}"))),
        }
    });
    let cfg = Config {
        exchange: Exchange::Hyperliquid,
        market,
        api_key: api_key.into(),
        secret: SECRET.into(),
        ..Default::default()
    };
    (Client::new(cfg, http).unwrap(), log)
}

fn ok(body: &str) -> Option<(u16, String)> {
    Some((200, body.to_owned()))
}

/// The bodies sent to /exchange.
fn writes(log: &Log) -> Vec<Value> {
    log.lock().iter().filter(|(k, _)| k == "POST /exchange").map(|(_, b)| b.clone()).collect()
}

fn request(symbol: &str, side: &str, kind: &str, amount: &str, price: &str, id: &str) -> OrderRequest {
    OrderRequest {
        symbol: symbol.into(),
        side: side.into(),
        kind: kind.into(),
        amount: amount.into(),
        price: price.into(),
        client_id: id.into(),
        ..Default::default()
    }
}

fn row(v: Value) -> Row {
    v.as_object().unwrap().clone()
}

#[test]
fn cloid_mapping() {
    let id = "ob0123456789abcdef01234567";
    let cloid = hl_cloid(id).unwrap();
    assert!(cloid.len() == 34 && cloid.starts_with("0x"), "cloid {cloid} is not 0x + 32 hex");
    hex::decode(&cloid[2..]).unwrap();
    assert_eq!(hl_cloid(id).unwrap(), cloid);
    assert_eq!(hl_cloid(""), None);
    // A venue cloid read back is used as it is, and 16 hex bytes need no digest.
    assert_eq!(hl_cloid("0x000000000000000000000000000000AB").unwrap(), "0x000000000000000000000000000000ab");
    assert_eq!(hl_cloid(&format!("ob{}", "0a".repeat(16))).unwrap(), format!("0x{}", "0a".repeat(16)));
}

#[tokio::test]
async fn full_flow() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=clearinghouseState" => ok(POSITIONS),
        "POST /info type=meta" => ok(BTC_META),
        "POST /info type=allMids" => ok(r#"{"BTC":"60000"}"#),
        "POST /info type=l2Book" => ok(BOOK),
        "POST /info type=frontendOpenOrders" => ok(r#"[{"oid":7,"cloid":"0x00000000000000000000000000000001","coin":"BTC","side":"B","orderType":"limit","sz":"0.01","limitPx":"59000","timestamp":1700000000000}]"#),
        "POST /info type=userFills" => {
            ok(r#"[{"oid":7,"coin":"BTC","side":"B","sz":"0.01","px":"60000","timestamp":1700000000000}]"#)
        }
        "POST /exchange" => ok(r#"{"status":"ok","response":{"type":"default","data":{"statuses":[{"resting":{"oid":9,"status":"new"}}]}}}"#),
        _ => None,
    });
    let balances = c.balances().await.unwrap();
    assert_eq!((balances.len(), balances[0].free.as_str(), balances[0].locked.as_str()), (1, "100", "20"));
    let positions = c.positions("BTCUSDT").await.unwrap();
    assert_eq!((positions.len(), positions[0].mark_price.as_str()), (1, "60000"));
    let open = c.orders("BTCUSDT", false).await.unwrap();
    assert_eq!((open.len(), open[0].id.as_str()), (1, "7"));
    let history = c.orders("BTCUSDT", true).await.unwrap();
    assert_eq!((history.len(), history[0].status.as_str()), (1, "filled"));
    // A market entry is an IOC limit priced off the book.
    let o = c.place(request("BTCUSDT", "buy", "market", "0.01", "", "ob2")).await.unwrap();
    assert_eq!(o.client_id, "ob2");
    let mut close = request("BTCUSDT", "sell", "market", "0.01", "", "ob3");
    close.reduce_only = true;
    c.place(close).await.unwrap();
    let sent = writes(&log);
    let prices: Vec<&str> = sent.iter().map(|b| b["action"]["orders"][0]["p"].as_str().unwrap()).collect();
    assert_eq!(prices, ["60160", "59840"]);
    assert_eq!(sent[0]["action"]["orders"][0]["t"], json!({"limit": {"tif": "Ioc"}}));
    assert_eq!(sent[1]["action"]["orders"][0]["r"], json!(true));
    c.protect(&positions[0], "55000", "65000").await.unwrap();
    c.cancel(&o).await.unwrap();
    c.account_leverages("BTCUSDT").await.unwrap();
    let sent = writes(&log);
    assert_eq!(sent.len(), 5);
    for body in &sent {
        let v = body["signature"]["v"].as_i64().unwrap();
        assert!(v == 27 || v == 28, "invalid signature V={v}");
        assert!(body["nonce"].as_i64().unwrap() > 0);
    }
    for (body, tpsl) in [(&sent[2], "sl"), (&sent[3], "tp")] {
        assert_eq!(body["action"]["grouping"], "positionTpsl");
        let wire = &body["action"]["orders"][0];
        assert_eq!((&wire["b"], &wire["r"], &wire["s"]), (&json!(false), &json!(true), &json!("0.01")));
        assert_eq!(wire["t"]["trigger"]["tpsl"], tpsl);
        assert_eq!(wire["t"]["trigger"]["isMarket"], json!(true));
    }
    // By-cloid cancels travel in `cancels`; a `byCloid` key is rejected.
    let cancel = &sent[4]["action"];
    assert_eq!(cancel["type"], "cancelByCloid");
    assert!(cancel.get("byCloid").is_none());
    assert_eq!(cancel["cancels"], json!([{"asset": 0, "cloid": hl_cloid("ob2").unwrap()}]));
}

#[tokio::test]
async fn cancel_by_order_id() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /exchange" => ok(r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}"#),
        _ => None,
    });
    c.cancel(&Order { symbol: "BTCUSDT".into(), id: "632362782158".into(), ..Default::default() }).await.unwrap();
    assert_eq!(writes(&log)[0]["action"], json!({"type": "cancel", "cancels": [{"a": 0, "o": 632362782158i64}]}));
    let e = c.cancel(&Order { symbol: "BTCUSDT".into(), id: "x".into(), ..Default::default() }).await.unwrap_err();
    assert_eq!(e.to_string(), "Hyperliquid order ID is invalid");
    assert_eq!(writes(&log).len(), 1);
}

// The book being unavailable must not drop an exit: mid price with 1% slippage.
#[tokio::test]
async fn market_order_falls_back_to_the_mid_price() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /info type=allMids" => ok(r#"{"BTC":"60000"}"#),
        "POST /exchange" => ok(OK_RESTING),
        _ => None,
    });
    c.place(request("BTCUSDT", "buy", "market", "0.01", "", "a")).await.unwrap();
    c.place(request("BTCUSDT", "sell", "market", "0.01", "", "b")).await.unwrap();
    let prices: Vec<Value> = writes(&log).iter().map(|b| b["action"]["orders"][0]["p"].clone()).collect();
    assert_eq!(prices, ["60600", "59400"]);
}

#[tokio::test]
async fn an_unanswered_write_stays_unknown_and_is_sent_once() {
    for answer in [None, ok("<html>"), Some((502, "bad gateway".to_owned()))] {
        let (c, log) = client(Market::Perpetual, ADDR, move |key, _| match key {
            "POST /info type=meta" => ok(BTC_META),
            "POST /exchange" => answer.clone(),
            _ => None,
        });
        let e = c.place(request("BTCUSDT", "buy", "limit", "0.001", "23000", "lost1")).await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap().client_id, "lost1");
        assert_eq!(writes(&log).len(), 1);
    }
    let (c, _) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /exchange" => ok(r#"{"status":"err","response":"User or API Wallet does not exist."}"#),
        _ => None,
    });
    let e = c.place(request("BTCUSDT", "buy", "limit", "0.001", "23000", "no1")).await.unwrap_err();
    assert_eq!(api_error(&e).unwrap().message, "User or API Wallet does not exist.");
    assert!(unknown_outcome(&e).is_none());
}

#[test]
fn frontend_open_order_is_protection() {
    let o = hl_order_from_info(
        &row(json!({"oid": 9, "coin": "BTC", "side": "S", "sz": "0.01", "limitPx": "55000",
            "orderType": "Stop Market", "isTrigger": true, "triggerPx": "56000", "reduceOnly": true})),
        false,
    );
    assert!(o.algo, "trigger order read back with algo=false");
    assert!(is_protection_type(&o.kind), "{}", o.kind);
    assert_eq!((o.trigger_price.as_str(), o.stop_loss.as_str()), ("56000", "56000"));
}

#[test]
fn frontend_open_order_take_profit() {
    let o = hl_order_from_info(
        &row(json!({"oid": 10, "coin": "BTC", "side": "S", "sz": "0.01", "limitPx": "70000",
            "orderType": "Take Profit Market", "isTrigger": true, "triggerPx": "70000", "reduceOnly": true})),
        false,
    );
    assert!(o.algo && o.kind == "take_profit" && o.take_profit == "70000" && o.stop_loss.is_empty(), "{o:?}");
}

#[test]
fn frontend_open_order_plain_is_not_protection() {
    // Every ordinary resting limit carries triggerPx:"0.0" and isTrigger:false.
    let o = hl_order_from_info(
        &row(json!({"oid": 8, "coin": "BTC", "side": "B", "sz": "0.01", "limitPx": "59000",
            "orderType": "limit", "isTrigger": false, "triggerPx": "0.0"})),
        false,
    );
    assert!(!o.algo && !is_protection_type(&o.kind), "{o:?}");
}

/// A definitive refusal is an error, never an ambiguous write or a success.
fn require_venue_rejection(e: &anyhow::Error, want: &str) {
    assert!(unknown_outcome(e).is_none(), "definitive rejection reported as unknown: {e}");
    assert!(e.to_string().contains(want), "{e}");
}

#[tokio::test]
async fn rejected_order_and_failed_close() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /info type=clearinghouseState" => ok(POSITIONS),
        "POST /info type=l2Book" => ok(BOOK),
        "POST /exchange" => ok(r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Insufficient margin"}]}}}"#),
        _ => None,
    });
    let e = c.place(request("BTCUSDT", "buy", "limit", "0.001", "23000", "rejhl1")).await.unwrap_err();
    require_venue_rejection(&e, "Insufficient margin");
    let positions = c.positions("BTCUSDT").await.unwrap();
    assert_eq!(positions.len(), 1);
    let e = c.close(&positions[0]).await.unwrap_err();
    require_venue_rejection(&e, "Insufficient margin");
    let wire = writes(&log)[1]["action"]["orders"][0].clone();
    assert_eq!((&wire["r"], &wire["b"]), (&json!(true), &json!(false)), "close was not a reduce-only sell");
}

#[test]
fn order_status_parses_rejections() {
    let cases = [
        (r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":9,"status":"new"}}]}}}"#, false),
        (r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"filled":{"oid":9,"totalSz":"0.01"}}]}}}"#, false),
        (r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Order price cannot be more than 95% away from the reference price"}]}}}"#, true),
        (r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Insufficient margin"}]}}}"#, true),
        (r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}"#, false),
        (r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["waiting"]}}}"#, false),
        (r#"{"status":"ok","response":{"type":"order","data":{"statuses":["waitingForTrigger"]}}}"#, false),
        (r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["Order not found"]}}}"#, true),
        (r#"{"status":"ok","response":{"type":"default"}}"#, false),
    ];
    for (body, rejected) in cases {
        let v = decode_json(body.as_bytes()).unwrap();
        assert_eq!(hl_order_status(obj(&v)).is_err(), rejected, "{body}");
    }
}

#[tokio::test]
async fn place_rejected_order_returns_error() {
    let (c, _) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /exchange" => ok(r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Insufficient margin"}]}}}"#),
        _ => None,
    });
    let e = c.place(request("BTCUSDT", "buy", "limit", "0.001", "23000", "rejecttest123")).await.unwrap_err();
    assert_eq!(api_error(&e).unwrap().code, "order_rejected");
    assert!(e.to_string().contains("Insufficient margin"), "{e}");
}

// An API wallet signs actions but the venue keeps the account under its master
// address. A unified account keeps its spendable USDC in the spot state, with
// clearinghouseState's withdrawable at 0.
#[tokio::test]
async fn account_resolution_and_unified_balance() {
    const MASTER: &str = "0x0000000000000000000000000000000000000002";
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=userRole" => ok(&format!(r#"{{"role":"agent","data":{{"user":"{MASTER}"}}}}"#)),
        "POST /info type=userAbstraction" => ok(r#""unifiedAccount""#),
        "POST /info type=spotClearinghouseState" => ok(r#"{"balances":[{"coin":"USDC","token":0,"total":"11.74","hold":"2.78"}],"tokenToAvailableAfterMaintenance":[[0,"11.394094"]]}"#),
        "POST /info type=userFills" => ok(r#"[{"oid":7,"coin":"BTC","side":"A","sz":"0.0003","px":"46383","time":1796976691280}]"#),
        "POST /info type=clearinghouseState" => ok(r#"{"marginSummary":{"accountValue":"2.77"},"withdrawable":"0","assetPositions":[{"position":{"coin":"BTC","szi":"0.0003","entryPx":"46383.5","leverage":{"type":"cross","value":"20"}}}]}"#),
        "POST /info type=allMids" => ok(r#"{"BTC":"46390"}"#),
        _ => None,
    });
    let b = c.balances().await.unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(
        (b[0].asset.as_str(), b[0].free.as_str(), b[0].locked.as_str(), b[0].total.as_str()),
        ("USDC", "11.394094", "2.78", "11.74")
    );
    assert_eq!(*c.hl_account.lock(), MASTER);
    let fills = c.orders("BTCUSDT", true).await.unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(
        (fills[0].side.as_str(), fills[0].time.as_str(), fills[0].status.as_str()),
        ("sell", "1796976691280", "filled")
    );
    let positions = c.positions("BTCUSDT").await.unwrap();
    assert_eq!((positions.len(), positions[0].mark_price.as_str()), (1, "46390"));
    let log = log.lock();
    assert_eq!(log[0].0, "POST /info type=userRole");
    assert_eq!(log.iter().filter(|(k, _)| k.ends_with("userRole")).count(), 1, "the account is resolved once");
    for (key, body) in log.iter().skip(1).filter(|(k, _)| !k.ends_with("allMids")) {
        assert_eq!(body["user"], MASTER, "{key} queried the wrong user");
    }
}

#[test]
fn wire_price_tick() {
    for (input, want) in [
        ("46246.462", "46246"),
        ("59840.1", "59840"),
        ("1430.37", "1430.4"),
        ("56.7082", "56.708"),
        ("0.0467234", "0.046723"),
    ] {
        assert_eq!(hl_wire_price(input, 0).unwrap(), want, "{input}");
    }
    assert!(hl_wire_price("0", 0).is_err());
    assert!(hl_wire_price("NaN", 0).is_err());
}

#[test]
fn wire_price_respects_sz_decimals() {
    for (input, want) in [("0.012345", "0.01235"), ("0.099999", "0.1"), ("0.0123456", "0.01235")] {
        assert_eq!(hl_wire_price(input, 1).unwrap(), want, "{input}");
    }
    assert_eq!(hl_wire_price("0.00123456", 0).unwrap(), "0.001235");
}

#[tokio::test]
async fn perp_size_follows_sz_decimals() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /info type=userRole" => ok(&format!(r#"{{"role":"agent","user":"{ADDR}"}}"#)),
        "POST /exchange" => ok(r#"{"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":9,"status":"new"}}]}}}"#),
        _ => None,
    });
    c.place(request("BTCUSDT", "buy", "limit", "0.0012399", "60000", "c1")).await.unwrap();
    assert_eq!(writes(&log)[0]["action"]["orders"][0]["s"], "0.00123");
}

#[test]
fn wire_float_keeps_integers() {
    for (input, want) in [
        ("100", "100"),
        ("10", "10"),
        ("1000", "1000"),
        ("0.0015", "0.0015"),
        ("1.500", "1.5"),
        ("250.000", "250"),
        ("0", "0"),
        ("0.123456789", "0.12345678"),
    ] {
        assert_eq!(hl_wire_float(input).unwrap(), want, "{input}");
    }
}

#[tokio::test]
async fn protect_wire_limit_price() {
    let (c, log) = client(Market::Perpetual, ADDR, |key, _| match key {
        "POST /info type=meta" => ok(BTC_META),
        "POST /info type=userRole" => ok(&format!(r#"{{"role":"agent","user":"{ADDR}"}}"#)),
        "POST /info type=clearinghouseState" => ok(r#"{"marginSummary":{"accountValue":"120"},"withdrawable":"100","assetPositions":[{"position":{"coin":"BTC","szi":"0.0001","entryPx":"59000","markPx":"60000","unrealizedPnl":"1","leverage":{"value":"5","type":"cross"}}}]}"#),
        "POST /info type=allMids" => ok(r#"{"BTC":"60000"}"#),
        "POST /exchange" => ok(r#"{"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":9,"status":"new"}}]}}}"#),
        _ => None,
    });
    let p = Position {
        symbol: "BTCUSDT".into(),
        side: "long".into(),
        amount: "0.0001".into(),
        mark_price: "60000".into(),
        margin_mode: "cross".into(),
        position_side: "net".into(),
        ..Default::default()
    };
    c.protect_with_client_ids(&p, "23200", "", "sl1", "").await.unwrap();
    assert_eq!(writes(&log)[0]["action"]["orders"][0]["p"], "23200");
}

#[test]
fn open_order_fields() {
    let untouched = json!({"coin": "BTC", "side": "B", "limitPx": "46000.0", "sz": "0.0003", "origSz": "0.0003",
        "oid": 632362782158i64, "cloid": "0x2eea", "timestamp": 1796991101358i64});
    let partial = json!({"coin": "BTC", "side": "B", "limitPx": "36888.0", "sz": "0.0004", "origSz": "0.001",
        "oid": 632347099630i64});
    for (v, filled, amount, price) in
        [(untouched, "0", "0.0003", "46000.0"), (partial, "0.0006", "0.0004", "36888.0")]
    {
        let o = hl_order_from_info(&row(v), false);
        assert_eq!(
            (o.kind.as_str(), o.status.as_str(), o.filled.as_str(), o.amount.as_str()),
            ("limit", "open", filled, amount)
        );
        assert_eq!((o.side.as_str(), o.price.as_str()), ("buy", price));
    }
}

const SPOT_META: &str = r#"{"tokens":[{"name":"USDC","index":0,"szDecimals":8},{"name":"PURR","index":1,"szDecimals":0}],"universe":[{"name":"PURR/USDC","index":0,"tokens":[1,0],"isCanonical":true}]}"#;

fn spot_client(exchange: &'static str) -> (Client, Log) {
    client(Market::Spot, ADDR, move |key, _| match key {
        "POST /info type=spotMeta" => ok(SPOT_META),
        "POST /info type=userRole" => ok(r#"{"role":"user"}"#),
        "POST /info type=spotClearinghouseState" => ok(r#"{"balances":[{"coin":"USDC","token":0,"total":"6.94","hold":"0"},{"coin":"PURR","token":1,"total":"20","hold":"2"}],"tokenToAvailableAfterMaintenance":[[0,"6.94"],[1,"18"]]}"#),
        "POST /info type=frontendOpenOrders" => ok(r#"[{"oid":1,"coin":"PURR/USDC","side":"B","sz":"10","origSz":"10","limitPx":"0.0546","timestamp":1700000000000}]"#),
        "POST /info type=userFills" => ok(r#"[{"oid":2,"coin":"PURR/USDC","side":"B","sz":"10","px":"0.0546","time":1700000001000}]"#),
        "POST /info type=l2Book" => ok(r#"{"levels":[[],[{"px":"0.0546"}]]}"#),
        "POST /exchange" => ok(exchange),
        _ => None,
    })
}

#[tokio::test]
async fn spot_full_flow() {
    let (c, log) = spot_client(OK_RESTING);
    c.validate_symbol("PURRUSDC").unwrap();
    let b = c.balances().await.unwrap();
    assert_eq!((b.len(), b[0].asset.as_str(), b[0].free.as_str()), (2, "USDC", "6.94"));
    assert_eq!(b[1].free, "18");
    for history in [false, true] {
        let orders = c.orders("PURRUSDC", history).await.unwrap();
        assert_eq!(orders.len(), 1, "history={history}");
        let o = &orders[0];
        assert_eq!((o.symbol.as_str(), o.side.as_str(), o.amount.as_str()), ("PURRUSDC", "buy", "10"));
    }
    c.place(request("PURRUSDC", "buy", "limit", "10", "0.054558", "spotlimit1")).await.unwrap();
    // Spot asset = 10000 + spotMeta index; size is base coins at szDecimals=0.
    let wire = writes(&log)[0]["action"]["orders"][0].clone();
    assert_eq!((&wire["a"], &wire["p"], &wire["s"]), (&json!(10000), &json!("0.054558"), &json!("10")));
    // Quote-unit spot buys are converted to base coins before lot rounding.
    let mut quote = request("PURRUSDC", "buy", "limit", "0.6", "0.05", "spotquote1");
    quote.quantity_unit = "quote".into();
    c.place(quote).await.unwrap();
    assert_eq!(writes(&log)[1]["action"]["orders"][0]["s"], "12");
    c.cancel(&Order { symbol: "PURRUSDC".into(), client_id: "spotlimit1".into(), ..Default::default() })
        .await
        .unwrap();
    let cancel = writes(&log)[2]["action"].clone();
    assert_eq!(cancel["type"], "cancelByCloid");
    assert_eq!(cancel["cancels"].as_array().unwrap().len(), 1);
    assert_eq!(cancel["cancels"][0]["asset"], 10000);
    let p = Position { symbol: "PURRUSDC".into(), side: "long".into(), amount: "10".into(), ..Default::default() };
    assert!(c.protect(&p, "0.04", "").await.is_err());
    assert!(c.hl_protect(&p, "0.04", "stop_loss", "x").await.is_err(), "spot must not place a position protection");
    assert_eq!(writes(&log).len(), 3);
    let metas = log.lock().iter().filter(|(k, _)| k.ends_with("spotMeta")).count();
    assert_eq!(metas, 1, "spotMeta is cached");
}

#[tokio::test]
async fn spot_free_balance_excludes_collateral_hold() {
    let (c, _) = client(Market::Spot, ADDR, |key, _| match key {
        "POST /info type=userRole" => ok(r#"{"role":"user"}"#),
        "POST /info type=spotClearinghouseState" => ok(r#"{"balances":[{"coin":"USDC","token":0,"total":"14.377292","hold":"14.377292"}],"tokenToAvailableAfterMaintenance":[[0,"11.375359"]]}"#),
        _ => None,
    });
    let b = c.balances().await.unwrap();
    assert_eq!((b.len(), b[0].free.as_str()), (1, "0"));
}

#[tokio::test]
async fn spot_rejection_is_an_error() {
    let (c, _) = spot_client(
        r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Insufficient spot balance"}]}}}"#,
    );
    let e = c.place(request("PURRUSDC", "buy", "limit", "10", "0.05", "spotreject1")).await.unwrap_err();
    require_venue_rejection(&e, "Insufficient spot balance");
}

#[test]
fn spot_wire_rounding() {
    assert_eq!(hl_spot_wire_price("0.054558", 0).unwrap(), "0.054558");
    // 9 decimals would exceed spot's 8 - szDecimals limit.
    let got = hl_spot_wire_price("0.00004659", 1).unwrap();
    assert!(got.trim_start_matches("0.").len() <= 7, "{got}");
    assert_eq!(hl_wire_size("10.4", 0).unwrap(), "10");
    assert_eq!(hl_wire_size("0.4", 0).unwrap_err().to_string(), "Hyperliquid amount is below the size step");
}

// Most spot pairs are named by token index in spotMeta.universe ("@107/USDC"),
// while the tokens array carries the real symbol (HYPE).
#[tokio::test]
async fn spot_at_index_symbol() {
    let (c, _) = client(Market::Spot, ADDR, |key, _| match key {
        "POST /info type=spotMeta" => ok(r#"{"tokens":[{"name":"USDC","index":0,"szDecimals":8},{"name":"HYPE","index":107,"szDecimals":2},{"name":"PURR","index":1,"szDecimals":0}],"universe":[{"name":"PURR/USDC","index":0,"tokens":[1,0]},{"name":"@107/USDC","index":1,"tokens":[107,0]}]}"#),
        _ => None,
    });
    let pairs = c.hl_spot_meta().await.unwrap();
    let p = pairs.get("HYPEUSDC").unwrap_or_else(|| panic!("HYPEUSDC not resolvable: {:?}", pairs.keys()));
    assert_eq!((p.name.as_str(), p.asset, p.sz_decimals), ("@107/USDC", 10001, 2));
    assert_eq!(c.hl_wire_coin("HYPEUSDC").await, "@107/USDC");
}

#[test]
fn config_validates_new_exchanges() {
    for exchange in [Exchange::Bybit, Exchange::Gate] {
        let c = Config {
            exchange,
            market: Market::Perpetual,
            api_key: "k".into(),
            secret: "s".into(),
            ..Default::default()
        };
        c.validate().unwrap();
    }
    let c = Config {
        exchange: Exchange::Hyperliquid,
        market: Market::Perpetual,
        api_key: ADDR.into(),
        secret: "a".repeat(64),
        ..Default::default()
    };
    c.validate().unwrap();
}

/// Not Go's: Go calls the first two rejected and the last two placed.
#[tokio::test]
async fn an_answer_that_says_nothing_leaves_the_order_in_doubt() {
    for (status, answer, doubt) in [
        (502, r#"{"message":"bad gateway"}"#, true),
        (500, r#"{"status":"err","response":"internal"}"#, true),
        (200, "{}", true),
        (200, "null", true),
        (200, r#"{"status":"err","response":"no"}"#, false),
        (422, r#"{"message":"bad"}"#, false),
    ] {
        let (c, log) = client(Market::Perpetual, ADDR, move |_, _| Some((status, answer.into())));
        let e = c.hl_exchange(&json!({"type": "cancel"}), 1, "id1").await.unwrap_err();
        assert_eq!(unknown_outcome(&e).map(|u| u.client_id.as_str()), doubt.then_some("id1"), "{status} {answer}: {e}");
        assert_eq!(writes(&log).len(), 1);
    }
}
