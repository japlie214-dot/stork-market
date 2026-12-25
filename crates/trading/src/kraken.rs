//! Kraken Pro spot adapter. Private requests are POST form calls signed with
//! HMAC-SHA512 over path + SHA256(nonce + body), using the base64-decoded API
//! secret. Kraken's futures API has a different credential and position model,
//! so perpetual accounts are rejected in `Config::validate`.

use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use num_bigint::BigUint;
use rb_net::Request;
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256, Sha512};

use crate::{
    client::{Client, Row, Values, decode_json, field, first_text, obj, query_rows, str_of, values},
    entry::complete_order,
    leverage::LeverageSetting,
    types::{APIError, Balance, Exchange, Order, OrderRequest, Position, UnknownOutcome, number},
};

const LIMIT: usize = 8 * 1024 * 1024;

/// Go's `json.Decoder.Decode`: the first document, whatever follows it.
pub(crate) fn decode_first(body: &[u8]) -> Option<Value> {
    let raw: Box<RawValue> = serde_json::Deserializer::from_slice(body).into_iter().next()?.ok()?;
    decode_json(raw.get().as_bytes())
}

/// Go's `base64.StdEncoding.DecodeString` of a trimmed secret: line breaks and
/// stray padding bits are ignored.
pub(crate) fn go_base64(s: &str) -> Option<Vec<u8>> {
    let text: String = s.trim().chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    engine.decode(text).ok()
}

pub(crate) fn hmac_sha512(secret: &[u8], data: &[u8]) -> Vec<u8> {
    let mut h = Hmac::<Sha512>::new_from_slice(secret).expect("HMAC takes any key length");
    h.update(data);
    h.finalize().into_bytes().to_vec()
}

// Kraken only accepts cl_ord_id as a UUID, 32 hex chars, or free ASCII text up
// to 18 chars. OpenBar's own IDs ("ob" + 24 hex) are 26 chars and Kraken
// answers EGeneral:Invalid arguments, which reads as an unknown write
// outcome. Encode the hex tail in base62 with a marker prefix: 17 base62
// digits hold 96 bits, so the original ID survives a round trip and order
// reconciliation can still match query rows by client ID.
pub(crate) const KRAKEN_ID_ALPHABET: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

pub(crate) fn kraken_base62(n: &BigUint, digits: usize) -> String {
    let base = BigUint::from(62u32);
    let mut n = n.clone();
    let mut b = vec![0u8; digits];
    for slot in b.iter_mut().rev() {
        let rem = &n % &base;
        *slot = KRAKEN_ID_ALPHABET.as_bytes()[rem.iter_u32_digits().next().unwrap_or(0) as usize];
        n /= &base;
    }
    b.into_iter().map(char::from).collect()
}

pub(crate) fn kraken_wire_client_id(id: &str) -> String {
    if id.len() <= 18 {
        return id.to_owned();
    }
    if id.len() == 26
        && let Some(tail) = id.strip_prefix("ob")
        && tail.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(n) = BigUint::parse_bytes(tail.as_bytes(), 16)
    {
        return format!("z{}", kraken_base62(&n, 17));
    }
    let sum = Sha256::digest(id.as_bytes());
    format!("y{}", kraken_base62(&BigUint::from_bytes_be(&sum[..13]), 17))
}

pub(crate) fn kraken_original_client_id(id: &str) -> String {
    if id.len() != 18 || !id.starts_with('z') {
        return id.to_owned();
    }
    let mut n = BigUint::from(0u32);
    for ch in id.bytes().skip(1) {
        let Some(i) = KRAKEN_ID_ALPHABET.bytes().position(|a| a == ch) else { return id.to_owned() };
        n = n * 62u32 + i as u32;
    }
    format!("ob{:0>24}", n.to_str_radix(16))
}

pub(crate) fn kraken_free(v: &Value) -> String {
    match v {
        Value::Object(m) => first_text(m, &["value", "free"]),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Converts Kraken's epoch-second timestamps (often fractional, e.g.
/// 1797004421.123456) into the epoch milliseconds the order table uses. Values
/// already in milliseconds pass through unchanged.
pub(crate) fn kraken_millis(raw: &str) -> String {
    match raw.parse::<f64>() {
        Ok(f) if f.is_finite() && f > 0.0 => ((if f < 1e12 { f * 1000.0 } else { f }) as i64).to_string(),
        _ => raw.to_owned(),
    }
}

pub(crate) fn kraken_order(r: &Row) -> Order {
    let mut status = str_of(r, "status");
    if status.is_empty() {
        status = str_of(r, "state");
    }
    // OpenOrders/ClosedOrders put the pair, side, order type and limit price
    // inside "descr"; only volumes, costs and times are top level. Reading
    // them from the top level alone made every closed order look symbol-less
    // and the history query silently returned no rows.
    let d = obj(field(r, "descr"));
    let first = |keys: &[&str]| {
        let v = first_text(r, keys);
        if !v.is_empty() {
            return v;
        }
        keys.iter().map(|k| str_of(d, k)).find(|v| !v.is_empty()).unwrap_or_default()
    };
    let mut o = Order {
        id: first_text(r, &["id", "txid"]),
        client_id: kraken_original_client_id(&str_of(r, "cl_ord_id")),
        symbol: first(&["pair", "symbol"]),
        side: first(&["side", "type"]).to_lowercase(),
        kind: first(&["ordertype"]).to_lowercase(),
        amount: first_text(r, &["vol", "amount"]),
        filled: str_of(r, "vol_exec"),
        status,
        time: kraken_millis(&first_text(r, &["opentm", "opentime"])),
        ..Default::default()
    };
    if o.amount.is_empty() {
        o.amount = str_of(obj(field(r, "amount")), "value");
    }
    // descr.price is the limit (0 for a market order); the top-level price
    // is the average fill. Keep them in their own fields.
    o.price = str_of(d, "price");
    if o.price.is_empty() || o.price == "0" {
        o.price = first_text(r, &["price"]);
    }
    if o.price.is_empty() {
        o.price = str_of(obj(field(r, "price")), "value");
    }
    o.avg_price = first_text(r, &["avgprice"]);
    if o.avg_price.is_empty() {
        o.avg_price = str_of(r, "price"); // Kraken's filled average
    }
    o
}

pub(crate) fn kraken_same_pair(a: &str, b: &str) -> bool {
    let fold = |s: &str| {
        let mut s = s.to_uppercase();
        for (from, to) in [("XXBTZ", "XBT"), ("XETHZ", "ETH"), ("XBT", "BTC"), ("ZUSD", "USD")] {
            s = s.replace(from, to);
        }
        s
    };
    fold(a) == fold(b)
}

impl Client {
    pub(crate) async fn kraken_request(&self, path: &str, mut q: Values, write: bool) -> Result<Value> {
        let nonce = self.now().timestamp_nanos_opt().unwrap_or_default().to_string();
        q.set("nonce", nonce.clone());
        let body = q.encode();
        let Some(secret) = go_base64(&self.cfg.secret) else { bail!("Kraken API secret must be base64") };
        // Kraken signs SHA256(nonce + POST body); the URI path is only prepended
        // at the HMAC-SHA512 stage. Including path in the SHA256 preimage
        // produces a signature Kraken rejects for every private call.
        let mut preimage = path.as_bytes().to_vec();
        preimage.extend_from_slice(&Sha256::digest(format!("{nonce}{body}").as_bytes()));
        let sign = STANDARD.encode(hmac_sha512(&secret, &preimage));
        // As in client.rs: once the request has left, a write without a
        // readable answer or with a server error may still have reached Kraken.
        // Its outcome is unknown, so the user checks the orders before sending
        // it again. A readable rejection (EGeneral:Invalid arguments, ...) is
        // definite.
        let unknown = || UnknownOutcome { client_id: kraken_original_client_id(q.get("cl_ord_id")) };
        let req = Request::post(format!("{}{path}", self.host), body)
            .header("API-Key", self.cfg.api_key.clone())
            .header("API-Sign", sign)
            .header("Content-Type", "application/x-www-form-urlencoded");
        let resp = match self.send(req).await {
            Ok(resp) => resp,
            Err(_) if write => return Err(unknown().into()),
            Err(e) => bail!("Kraken request failed: {e}"),
        };
        let out = if resp.body.len() <= LIMIT { decode_first(&resp.body) } else { None };
        let Some(Value::Object(mut out)) = out else {
            if write {
                return Err(unknown().into());
            }
            bail!("Kraken returned HTTP {} with an invalid response", resp.status);
        };
        let errs = out.get("error").and_then(Value::as_array).cloned().unwrap_or_default();
        if errs.is_empty() && (200..300).contains(&resp.status) {
            return Ok(out.remove("result").unwrap_or(Value::Null));
        }
        if write && resp.status >= 500 {
            return Err(unknown().into());
        }
        let msg = if errs.is_empty() {
            String::from_utf8_lossy(&resp.body).into_owned()
        } else {
            errs.iter().filter_map(Value::as_str).map(|s| format!("{s}; ")).collect()
        };
        Err(APIError { exchange: Exchange::Kraken, code: resp.status.to_string(), message: self.redact(&msg) }.into())
    }

    pub(crate) async fn kraken_balances(&self) -> Result<Vec<Balance>> {
        let v = self.kraken_request("/0/private/Balance", Values::default(), false).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Kraken balance response"))?;
        let mut out = Vec::with_capacity(m.len());
        for (asset, raw) in m {
            let free = kraken_free(raw);
            if !number(&free) {
                continue;
            }
            out.push(Balance { asset: asset.clone(), free: free.clone(), locked: "0".into(), total: free });
        }
        Ok(out)
    }

    pub(crate) async fn kraken_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        let (path, key) = if history {
            ("/0/private/ClosedOrders", "closed")
        } else {
            ("/0/private/OpenOrders", "open")
        };
        let v = self.kraken_request(path, Values::default(), false).await?;
        let m = v.as_object().ok_or_else(|| anyhow!("Invalid Kraken order response"))?;
        let orders: Vec<Row> = match query_rows(field(m, key)) {
            Ok(rows) => rows.into_iter().cloned().collect(),
            // Kraken returns open/closed orders as an object keyed by order ID.
            Err(e) => {
                let Some(by_id) = field(m, key).as_object() else { return Err(e) };
                by_id
                    .iter()
                    .filter_map(|(id, raw)| {
                        let mut row = raw.as_object()?.clone();
                        if str_of(&row, "id").is_empty() {
                            row.insert("id".into(), Value::String(id.clone()));
                        }
                        Some(row)
                    })
                    .collect()
            }
        };
        // Kraken's closed orders name the pair in descr, and its trade history
        // uses another alias (XXBTZUSD for XBTUSD). Compare them after folding
        // both onto the same name.
        Ok(orders
            .iter()
            .map(kraken_order)
            .filter(|o| !o.id.is_empty() && (symbol.is_empty() || kraken_same_pair(&o.symbol, symbol)))
            .collect())
    }

    pub(crate) async fn kraken_place(&self, r: OrderRequest) -> Result<Order> {
        let mut q = values(&[("pair", &r.symbol), ("type", &r.side), ("ordertype", &r.kind), ("volume", &r.amount)]);
        let id = kraken_wire_client_id(&r.client_id);
        if !id.is_empty() {
            q.set("cl_ord_id", id);
        }
        if r.kind == "limit" {
            q.set("price", r.price.clone());
        }
        if r.quantity_unit == "quote" {
            bail!("Kraken does not support quote-denominated market buys in this adapter");
        }
        let v = self.kraken_request("/0/private/AddOrder", q, true).await?;
        let id = v.get("txid").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("");
        if id.is_empty() {
            return Err(UnknownOutcome { client_id: r.client_id.clone() }.into());
        }
        Ok(complete_order(Order { id: id.into(), client_id: r.client_id.clone(), ..Default::default() }, &r))
    }

    pub(crate) async fn kraken_cancel(&self, o: &Order) -> Result<()> {
        if o.id.is_empty() {
            bail!("Kraken cancel requires an order ID");
        }
        self.kraken_request("/0/private/CancelOrder", values(&[("txid", &o.id)]), true).await?;
        Ok(())
    }

    pub(crate) async fn kraken_positions(&self, _symbol: &str) -> Result<Vec<Position>> {
        Ok(Vec::new())
    }

    pub(crate) async fn kraken_leverages(&self, _symbol: &str) -> Result<Vec<LeverageSetting>> {
        Ok(Vec::new())
    }

    pub(crate) async fn kraken_protect(&self, _p: &Position, _stop_loss: &str, _take_profit: &str, _id: &str) -> Result<Order> {
        bail!("Kraken exchange-hosted stop loss and take profit are not available in this adapter")
    }
}

/// Helpers for this module's tests and those of the four other venues ported
/// with it. Every route is stubbed.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering::SeqCst}};

    use chrono::{TimeZone, Utc};
    use rb_net::{NetError, Request, Stub};

    use crate::{Client, types::*};

    /// A locally generated P-256 EC key used only by Coinbase mock tests.
    pub const TEST_PEM_KEY: &str = "-----BEGIN EC PRIVATE KEY-----\n\
        MHcCAQEEIOMkIjVZNTn5hM4+QcUGpnbKVK8VbZZjIwpnN1OzH19AoAoGCCqGSM49\n\
        AwEHoUQDQgAEC0ZzJmedh4rzNggTAb2cNYRQgSMOWSPA0tK3ftDlqCJyaKAkX48c\n\
        XVvnNEe7IickP0SvLRYjnohG7VYmNCg3fg==\n\
        -----END EC PRIVATE KEY-----\n";

    pub fn config(exchange: Exchange, market: Market, api_key: &str, secret: &str) -> Config {
        Config { exchange, market, api_key: api_key.into(), secret: secret.into(), ..Default::default() }
    }

    /// `route` sees "METHOD /path"; `None` fails as a transport error.
    pub fn routed(cfg: Config, route: impl Fn(&str, &Request) -> Option<(u16, String)> + Send + Sync + 'static) -> Client {
        let http = Stub::http(move |r| {
            let url = url::Url::parse(&r.url).unwrap();
            let key = format!("{} {}", r.method, url.path());
            match route(&key, r) {
                Some((status, body)) => Ok(rb_net::Response::status(status, body)),
                None => Err(NetError::Io(format!("route not found: {key}"))),
            }
        });
        Client::new(cfg, http).unwrap()
    }

    /// The same answer to every request, counting them.
    pub fn answering(cfg: Config, status: u16, body: &'static str) -> (Client, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let client = routed(cfg, move |_, _| {
            seen.fetch_add(1, SeqCst);
            Some((status, body.to_owned()))
        });
        (client, calls)
    }

    pub fn fix_now(c: &mut Client, unix: i64) {
        c.now = Arc::new(move || Utc.timestamp_opt(unix, 0).unwrap());
    }

    pub fn ok(body: impl Into<String>) -> Option<(u16, String)> {
        Some((200, body.into()))
    }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use std::sync::Arc;

    use super::{testing::*, *};
    use crate::{
        order_time_compact,
        types::{Config, Market, api_error, unknown_outcome},
    };

    fn cfg(secret: &str) -> Config {
        config(Exchange::Kraken, Market::Spot, "key", &STANDARD.encode(secret))
    }

    fn request(side: &str, kind: &str, price: &str, amount: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "XBTUSD".into(),
            side: side.into(),
            kind: kind.into(),
            price: price.into(),
            amount: amount.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn market_buy() -> OrderRequest {
        request("buy", "market", "", "0.01", "ob1234567890abcdef12345678")
    }

    #[tokio::test]
    async fn write_transport_error_is_unknown() {
        let c = routed(cfg("secret"), |_, _| None);
        let e = c.place(market_buy()).await.unwrap_err();
        // The original ID, not the encoded one that went on the wire.
        assert_eq!(unknown_outcome(&e).expect("unknown").client_id, "ob1234567890abcdef12345678");
    }

    #[tokio::test]
    async fn explicit_reject_is_not_unknown() {
        let (c, calls) = answering(cfg("secret"), 200, r#"{"error":["EGeneral:Invalid arguments"],"result":null}"#);
        let e = c.place(market_buy()).await.unwrap_err();
        assert!(unknown_outcome(&e).is_none(), "{e}");
        assert!(api_error(&e).unwrap().message.contains("Invalid arguments"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "a write is sent once");
    }

    #[tokio::test]
    async fn write_gateway_page_is_unknown() {
        for (status, body) in [
            (502, "<html><head><title>502 Bad Gateway</title></head></html>"),
            (500, r#"{"error":["EGeneral:Internal error"]}"#),
            (200, r#"{"error":[],"result":{}}"#),
            (200, r#"{"error":[],"result":{"txid":[]}}"#),
        ] {
            let (c, _) = answering(cfg("secret"), status, body);
            let e = c.place(market_buy()).await.unwrap_err();
            assert!(unknown_outcome(&e).is_some(), "{status} {body}: {e}");
        }
    }

    #[test]
    fn client_id_round_trip() {
        for id in ["ob3bbb8a47790e884af8b62641", "ob000000000000000000000001", "obffffffffffffffffffffffff"] {
            let wire = kraken_wire_client_id(id);
            assert!(wire.len() == 18 && KRAKEN_ID_ALPHABET.contains(&wire[..1]), "{wire}");
            assert_eq!(kraken_original_client_id(&wire), id);
        }
        assert_eq!(kraken_original_client_id("someone-elses-id"), "someone-elses-id");
        assert!(!kraken_wire_client_id("ob3bbb8a47790e884af8b62641").contains("ob"));
        assert_eq!(kraken_wire_client_id(""), "");
        assert_eq!(kraken_wire_client_id("ob2"), "ob2");
        let other = kraken_wire_client_id("abcdefghijklmnopqrstuvwxyz012345");
        assert!(other.len() == 18 && other.starts_with('y'));
    }

    #[tokio::test]
    async fn full_flow() {
        let c = routed(cfg("secret"), |key, r| match key {
            "POST /0/private/Balance" => {
                assert!(!r.get_header("API-Sign").unwrap_or_default().is_empty(), "missing Kraken signature");
                ok(r#"{"error":[],"result":{"XXBT":"1.5","ZUSD":"1000.0"}}"#)
            }
            "POST /0/private/OpenOrders" => ok(
                r#"{"error":[],"result":{"open":{"OID1":{"id":"OID1","pair":"XBTUSD","side":"buy","ordertype":"limit","vol":"0.01","price":"60000","status":"open","cl_ord_id":"ob1"}}}}"#,
            ),
            "POST /0/private/AddOrder" => ok(r#"{"error":[],"result":{"txid":["OID2"]}}"#),
            "POST /0/private/CancelOrder" => ok(r#"{"error":[],"result":{"count":1}}"#),
            _ => None,
        });
        assert_eq!(c.balances().await.unwrap().len(), 2);
        let orders = c.orders("XBTUSD", false).await.unwrap();
        assert!(orders.len() == 1 && orders[0].id == "OID1", "{orders:?}");
        let o = c.place(request("buy", "market", "", "0.01", "ob2")).await.unwrap();
        assert_eq!(o.id, "OID2");
        c.cancel(&o).await.unwrap();
        assert!(c.positions("").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn spot_buy_and_exit_rejections() {
        let (c, _) = answering(cfg("test-secret"), 200, r#"{"error":["EOrder:Insufficient funds"],"result":{}}"#);
        for side in ["buy", "sell"] {
            let e = c.place(request(side, "limit", "20000", "0.0001", &format!("rejkr{side}"))).await.unwrap_err();
            assert!(unknown_outcome(&e).is_none() && e.to_string().contains("Insufficient funds"), "{e}");
        }
    }

    #[tokio::test]
    async fn quote_amounts_are_refused_before_sending() {
        let (c, calls) = answering(cfg("secret"), 200, "{}");
        let mut r = request("buy", "market", "", "100", "q1");
        r.quantity_unit = "quote".into();
        assert!(c.place(r).await.unwrap_err().to_string().contains("quote-denominated"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn signature_preimage() {
        let captured = Arc::new(Mutex::new((String::new(), Vec::new())));
        let seen = captured.clone();
        let mut c = routed(config(Exchange::Kraken, Market::Spot, "k", &STANDARD.encode("secret")), move |_, r| {
            *seen.lock() = (r.get_header("API-Sign").unwrap_or_default().to_owned(), r.body.clone());
            ok(r#"{"error":[],"result":{}}"#)
        });
        fix_now(&mut c, 1_700_000_000);
        c.balances().await.unwrap();
        let nonce = "1700000000000000000";
        let body = format!("nonce={nonce}");
        let mut preimage = b"/0/private/Balance".to_vec();
        preimage.extend_from_slice(&Sha256::digest(format!("{nonce}{body}").as_bytes()));
        let (sign, sent) = captured.lock().clone();
        assert_eq!(sent, body.as_bytes());
        assert_eq!(sign, STANDARD.encode(hmac_sha512(b"secret", &preimage)), "path is added only at the HMAC stage");
    }

    #[tokio::test]
    async fn history_orders() {
        let (c, _) = answering(
            cfg("secret"),
            200,
            r#"{"error":[],"result":{"closed":{"OIDH":{"id":"OIDH","pair":"XBTUSD","side":"sell","ordertype":"limit","vol":"0.01","price":"61000","status":"closed","cl_ord_id":"ob1"}}}}"#,
        );
        let orders = c.orders("XBTUSD", true).await.unwrap();
        assert!(orders.len() == 1 && orders[0].id == "OIDH" && orders[0].status == "closed", "{orders:?}");
    }

    // Kraken's real ClosedOrders puts the pair, side and type inside "descr".
    #[tokio::test]
    async fn history_orders_nested_descr() {
        let (c, _) = answering(
            cfg("secret"),
            200,
            r#"{"error":[],"result":{"closed":{"OIDX":{"cl_ord_id":"ob2","status":"closed","opentm":1796974552.405653,"descr":{"pair":"XBTUSD","type":"buy","ordertype":"market","price":"0"},"vol":"0.0002","vol_exec":"0.0002","price":"46602.7","cost":"9.32"}},"count":1}}"#,
        );
        let orders = c.orders("XBTUSD", true).await.unwrap();
        assert_eq!(orders.len(), 1, "{orders:?}");
        let o = &orders[0];
        assert_eq!(
            (o.id.as_str(), o.symbol.as_str(), o.side.as_str(), o.kind.as_str(), o.filled.as_str(), o.avg_price.as_str()),
            ("OIDX", "XBTUSD", "buy", "market", "0.0002", "46602.7")
        );
        assert_eq!(o.time, "1796974552405");
        assert_ne!(order_time_compact(&o.time), o.time);
        assert!(kraken_same_pair("XXBTZUSD", "XBTUSD"));
    }
}
