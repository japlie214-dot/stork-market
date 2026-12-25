use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signature, SigningKey, Verifier};
use rb_exness::exnesstest::{self, Server};
use rb_exness::{Client, Credentials, Error, idempotency_key, message, parse_key, sign};
use rb_net::{WsMsg, Response, Stub};
use serde_json::{Value, json};

fn header<'a>(h: &'a [(String, String)], name: &str) -> &'a str {
    &h.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}")).1
}

// The signed POST of exness-trading.yaml: its body hashes to the vector the
// spec prints, EXN-DATA carries the documented payload, and EXN-SIGN is its
// Ed25519 signature. A read sends an empty idempotency key and the spec's
// empty-body hash.
#[test]
fn sign_vector() {
    let key = SigningKey::from_bytes(&[0; 32]);
    let body = br#"{"instrument":"EURUSD","side":"buy","type":"limit","volume":"0.10","price":"1.07500"}"#;
    let h = sign(&key, "exnsk-live-example", "order-20260316-0001", "post", "/v1/trading/accounts/123456/orders", body, 1773656070123);
    let data = B64.decode(header(&h, "EXN-DATA")).unwrap();
    let want = r#"{"api_key":"exnsk-live-example","idempotency_key":"order-20260316-0001","timestamp":1773656070123,"sign_version":1,"method":"POST","path":"/v1/trading/accounts/123456/orders","body_hash":"LJ2GwCbTBUhiaZ50AipLEHBxbwSZQMNDYbJ_CHBLrpg"}"#;
    assert_eq!(String::from_utf8(data.clone()).unwrap(), want);
    // Computed apart from this code, with Python's cryptography library.
    assert_eq!(
        header(&h, "EXN-SIGN"),
        "9EOmYAjg6lopZaTCyCbBz2iXaxxoDLjti3TEn2n4YtmONfhIF8OLMN0JXoM-gR-T-yo-OdNZ9OMKzKZ_phj0AQ"
    );
    let sig = Signature::from_slice(&B64.decode(header(&h, "EXN-SIGN")).unwrap()).unwrap();
    key.verifying_key().verify(&data, &sig).unwrap();
    assert_eq!(header(&h, "EXN-API-KEY"), "exnsk-live-example");
    assert_eq!(header(&h, "EXN-TIMESTAMP"), "1773656070123");
    assert_eq!(header(&h, "EXN-SIGN-VERSION"), "1");
    assert_eq!(header(&h, "EXN-IDEMPOTENCY-KEY"), "order-20260316-0001");

    let read = sign(&key, "k", "", "GET", "/v1/configuration/accounts/123456/account", &[], 1);
    let p: Value = serde_json::from_slice(&B64.decode(header(&read, "EXN-DATA")).unwrap()).unwrap();
    assert_eq!(header(&read, "EXN-IDEMPOTENCY-KEY"), "");
    assert_eq!(p["idempotency_key"], "");
    assert_eq!(p["body_hash"], "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU");
}

// Go's json.Marshal escapes these, and the signature covers the bytes.
#[test]
fn payload_is_escaped_as_go_does() {
    let key = SigningKey::from_bytes(&[0; 32]);
    let h = sign(&key, "k", "", "GET", "/p?a=<1>&b=\u{2028}", &[], 1);
    let data = String::from_utf8(B64.decode(header(&h, "EXN-DATA")).unwrap()).unwrap();
    assert!(data.contains(r#""path":"/p?a=\u003c1\u003e\u0026b=\u2028""#), "{data}");
}

// Both key forms Exness documents load; a hex key whose public half does not
// match its seed does not.
#[test]
fn parses_keys() {
    let key = SigningKey::from_bytes(&[b's'; 32]);
    let hexed = hex::encode(key.to_keypair_bytes());
    assert_eq!(parse_key(&format!(" {}\n", hexed.to_uppercase())).unwrap().to_bytes(), key.to_bytes());
    let pem = |body: &str| format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n");
    let ed = pem("MC4CAQAwBQYDK2VwBCIEIHNzc3Nzc3Nzc3Nzc3Nzc3Nzc3Nzc3Nzc3Nzc3Nzc3Nz");
    assert_eq!(parse_key(&ed).unwrap().to_bytes(), key.to_bytes());
    let bad = format!("{}{}", &hexed[..64], "0".repeat(64));
    assert!(parse_key(&bad).unwrap_err().to_string().contains("公钥不符"));
    assert!(parse_key("abcd").unwrap_err().to_string().contains("128 位"));
    assert!(parse_key(&pem("AAAA")).unwrap_err().to_string().contains("有效的 PEM"));
    let x25519 = pem("MC4CAQAwBQYDK2VuBCIEIHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4");
    assert!(parse_key(&x25519).unwrap_err().to_string().contains("Ed25519"));
}

#[test]
fn validates_credentials() {
    let good = Server::new().creds();
    good.validate().unwrap();
    let with = |f: &dyn Fn(&mut Credentials)| {
        let mut c = good.clone();
        f(&mut c);
        c.validate().unwrap_err().to_string()
    };
    assert!(with(&|c| c.api_key = "  ".into()).contains("需要"));
    for id in ["+5", "-1", "12a", "18446744073709551616"] {
        assert!(with(&|c| c.account_id = id.into()).contains("纯数字"), "{id}");
    }
    for gateway in ["example.com", "ftp://example.com", "https:example.com", "https:///path", "https://"] {
        assert!(with(&|c| c.gateway = gateway.into()).contains("https://"), "{gateway}");
    }
    assert!(!format!("{good:?}").contains(&good.secret));
}

#[test]
fn idempotency_keys_are_fresh() {
    let (a, b) = (idempotency_key(), idempotency_key());
    assert!(a.len() == 27 && a.starts_with("ob-") && a != b, "{a} {b}");
}

// The Access Point is found once per account through the Gateway, then every
// request goes to it signed.
#[tokio::test]
async fn access_point_is_discovered_once() {
    let srv = Server::new();
    srv.route("GET /v1/configuration/accounts/123456/account", exnesstest::json(200, json!({"account_id": "123456"})));
    let c = Client::new(srv.http(), srv.creds());
    for _ in 0..3 {
        c.request("GET", &c.account("/v1/configuration", "/account"), None, "").await.unwrap();
    }
    let other = Client::new(srv.http(), srv.creds());
    assert_eq!(other.access_point().await.unwrap(), srv.url);
    assert_eq!(srv.discoveries(), 1);
    assert_eq!(srv.requests().len(), 3);
}

// A write's body is signed as sent, and its key and query reach the server.
#[tokio::test]
async fn writes_are_signed_with_their_body() {
    let srv = Server::new();
    srv.route("POST /v1/trading/accounts/123456/orders", |r| {
        assert_eq!(r.get_header("Content-Type"), Some("application/json"));
        assert_eq!(r.get_header("User-Agent"), Some("OpenBar"));
        Response::status(202, r.body.clone())
    });
    let c = Client { now: Some(Arc::new(|| 42)), ..Client::new(srv.http(), srv.creds()) };
    let path = c.account("/v1/trading", "/orders?a=1&b=2");
    let body = json!({"volume": "0.10", "comment": "<a&b>"});
    let got = c.request("POST", &path, Some(&body), "order-1").await.unwrap();
    assert_eq!(got, br#"{"volume":"0.10","comment":"\u003ca\u0026b\u003e"}"#);
    let taken = &srv.requests()[0];
    assert_eq!((taken.query.as_str(), taken.idem.as_str()), ("a=1&b=2", "order-1"));
    // A write without a key is refused, as by Exness.
    let err = c.request("POST", &path, Some(&body), "").await.unwrap_err();
    assert_eq!(err.downcast_ref::<Error>().unwrap().name, "AUTH_INVALID_SIGNATURE");
}

// An error reply is its public code with what it means, in either language.
#[tokio::test]
async fn errors_say_what_they_mean() {
    let srv = Server::new();
    srv.set_account("777"); // not this key's account: discovery refuses
    let c = Client::new(srv.http(), Credentials { account_id: "999".into(), ..srv.creds() });
    let chinese = rb_lang::scoped("");
    let err = c.access_point().await.unwrap_err();
    let e = err.downcast_ref::<Error>().unwrap();
    assert_eq!((e.code, e.status), (2000, 404));
    assert!(err.to_string().contains("找不到这个交易账户"), "{err}");
    drop(chinese);
    let _en = rb_lang::scoped("en");
    assert!(err.to_string().contains("Trading account not found"), "{err}");
    for name in [
        "SYSTEM_RATE_LIMIT",
        "AUTH_INVALID_SIGNATURE",
        "TRADING_RULE_INSUFFICIENT_MARGIN",
        "EXECUTION_REJECTED",
        "TRADING_RULE_TOO_MANY_OPEN_POSITIONS",
    ] {
        let m = message(name);
        assert!(!m.is_empty() && !m.chars().any(|r| ('\u{4e00}'..='\u{9fff}').contains(&r)), "{name}: {m}");
    }
}

#[tokio::test]
async fn pages_in_front_of_the_api_are_errors_too() {
    let creds = Credentials { gateway: "https://page.test/".into(), ..Server::new().creds() };
    for (status, body, want) in [
        (502, format!("  <html>{}", "x".repeat(300)), format!("Exness HTTP 502: <html>{}", "x".repeat(194))),
        (503, String::new(), "Exness HTTP 503: Service Unavailable".into()),
        (429, r#"{"error_code":3015,"error_message":"NEW_ONE","description":"slow"}"#.into(), "Exness NEW_ONE (3015): slow".into()),
    ] {
        let http = Stub::http(move |_| Ok(Response::status(status, body.clone())));
        let err = Client::new(http, creds.clone()).access_point().await.unwrap_err();
        assert_eq!(err.to_string(), want);
    }
    let http = Stub::http(|_| Ok(Response::ok("{}")));
    let err = Client::new(http, creds).access_point().await.unwrap_err();
    assert!(err.to_string().contains("Access Point"), "{err}");
}

#[tokio::test]
async fn dials_a_signed_socket() {
    let srv = Server::new();
    let c = Client::new(srv.http(), srv.creds());
    let path = c.account("/v1/market-data", "/ws/ticks");
    // No ticks: the handshake is refused with the API's error.
    let err = c.dial(&path).await.err().unwrap();
    assert_eq!(err.downcast_ref::<Error>().map(|e| (e.status, e.code)), Some((404, 3011)));
    srv.ticks(|mut peer, sub| async move {
        peer.tx.send(WsMsg::Text(sub.to_string())).unwrap();
        peer.tx.send(WsMsg::Text("x".repeat((1 << 20) + 1))).unwrap();
        peer.rx.recv().await;
    });
    let mut ws = c.dial(&path).await.unwrap();
    ws.send(WsMsg::Text(r#"{"instruments":["XAUUSD"]}"#.into())).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), WsMsg::Text(r#"{"instruments":["XAUUSD"]}"#.into()));
    assert!(ws.recv().await.is_err(), "over the read limit");
}
