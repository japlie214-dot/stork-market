//! Stubbed venues for this crate's tests. Nothing here reaches a network.

use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{TimeZone, Utc};
use rb_net::{Request, Response, Stub};
use serde_json::Value;

use crate::{
    Client,
    client::{Values, mac},
    types::*,
};

pub fn reply(body: impl Into<Vec<u8>>) -> rb_net::Result<Response> {
    Ok(Response::ok(body))
}

pub fn envelope(ex: Exchange, data: &str) -> String {
    match ex {
        Exchange::Binance => data.into(),
        Exchange::Bitget => format!(r#"{{"code":"00000","data":{data}}}"#),
        _ => format!(r#"{{"code":"0","data":{data}}}"#),
    }
}

pub fn path_of(r: &Request) -> String {
    url::Url::parse(&r.url).unwrap().path().to_owned()
}

/// The first value of a query parameter, or "".
pub fn query(r: &Request, key: &str) -> String {
    let url = url::Url::parse(&r.url).unwrap();
    url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).unwrap_or_default()
}

pub fn has_query(r: &Request, key: &str) -> bool {
    url::Url::parse(&r.url).unwrap().query_pairs().any(|(k, _)| k == key)
}

pub fn body(r: &Request) -> Value {
    serde_json::from_slice(&r.body).unwrap()
}

/// A demo account with the clock fixed. The venue clock reads are answered
/// here, so call counters only see the endpoint under test.
pub fn wire_client(
    ex: Exchange,
    market: Market,
    answer: impl Fn(&Request) -> rb_net::Result<Response> + Send + Sync + 'static,
) -> Client {
    let http = Stub::http(move |r| match path_of(r).as_str() {
        "/api/v3/time" | "/fapi/v1/time" => reply(r#"{"serverTime":1796518923456}"#),
        "/v5/market/time" => reply(r#"{"retCode":0,"result":{"time":"1796518923456"}}"#),
        _ => answer(r),
    });
    let cfg = Config {
        exchange: ex,
        market,
        api_key: "key-private".into(),
        secret: "secret-private".into(),
        passphrase: "pass-private".into(),
        demo: true,
        ..Default::default()
    };
    let mut c = Client::new(cfg, http).unwrap();
    c.now = Arc::new(|| Utc.timestamp_millis_opt(1_796_518_923_456).unwrap());
    c
}

/// Panics unless `r` is signed for what it actually sends.
pub fn signed(ex: Exchange, r: &Request) {
    let header = |n: &str| r.get_header(n).unwrap_or_default().to_owned();
    let url = url::Url::parse(&r.url).unwrap();
    if ex == Exchange::Binance {
        let mut q = Values::default();
        for (k, v) in url.query_pairs() {
            q.add(&k, v.into_owned());
        }
        let signature = q.get("signature").to_owned();
        q.remove("signature");
        assert_eq!(signature, hex::encode(mac("secret-private", &q.encode())), "signature differs from query");
        assert_eq!(header("X-MBX-APIKEY"), "key-private");
        return;
    }
    let (ts, signature) = if ex == Exchange::Bitget {
        assert_eq!(header("paptrading"), "1", "missing Bitget demo header");
        (header("ACCESS-TIMESTAMP"), header("ACCESS-SIGN"))
    } else {
        assert_eq!(header("x-simulated-trading"), "1", "missing OKX demo header");
        (header("OK-ACCESS-TIMESTAMP"), header("OK-ACCESS-SIGN"))
    };
    let uri = &url[url::Position::BeforePath..];
    let payload = format!("{ts}{}{uri}{}", r.method, String::from_utf8_lossy(&r.body));
    assert_eq!(signature, STANDARD.encode(mac("secret-private", &payload)), "signature differs from path/body");
}
