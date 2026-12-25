//! Coinbase Advanced Trade adapter (spot). Authentication is a JWT built from
//! the API key name (the config's key) and either a PEM EC key (ES256) or a
//! base64 Ed25519 CDP key (EdDSA). Coinbase Advanced does not offer the
//! exchange-hosted hedge/perpetual semantics OpenBar uses for futures, so
//! perpetual accounts are rejected in `Config::validate` rather than silently
//! downgraded.

use std::{collections::BTreeMap, time::Duration};

use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use rb_net::Request;
use serde_json::{Value, json};

use crate::{
    client::{Client, Row, Values, field, first_text, obj, query_rows, str_of, values},
    coinbase_key::{CoinbaseKey, parse_coinbase_key},
    entry::complete_order,
    kraken::decode_first,
    leverage::LeverageSetting,
    types::{APIError, Balance, Config, Exchange, Order, OrderRequest, Position, UnknownOutcome, add, number},
};

const LIMIT: usize = 8 * 1024 * 1024;

// Advanced Trade returns order amounts as plain strings inside
// order_configuration, not as {"value": ...} objects.
#[derive(Debug, Clone, Default)]
pub(crate) struct CoinbaseConfig {
    pub base_size: String,
    pub quote_size: String,
    pub limit_price: String,
    pub stop_price: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CoinbaseOrder {
    pub order_id: String,
    pub client_order_id: String,
    pub product_id: String,
    pub side: String,
    pub order_type: String,
    pub status: String,
    pub created_time: String,
    pub filled_size: String,
    pub filled_value: String,
    pub average_filled_price: String,
    pub order_configuration: BTreeMap<String, CoinbaseConfig>,
}

impl CoinbaseOrder {
    fn from_row(r: &Row) -> Self {
        let configs = obj(field(r, "order_configuration")).iter().map(|(name, v)| {
            let c = obj(v);
            let config = CoinbaseConfig {
                base_size: str_of(c, "base_size"),
                quote_size: str_of(c, "quote_size"),
                limit_price: str_of(c, "limit_price"),
                stop_price: str_of(c, "stop_price"),
            };
            (name.clone(), config)
        });
        Self {
            order_id: str_of(r, "order_id"),
            client_order_id: str_of(r, "client_order_id"),
            product_id: str_of(r, "product_id"),
            side: str_of(r, "side"),
            order_type: str_of(r, "order_type"),
            status: str_of(r, "status"),
            created_time: str_of(r, "created_time"),
            filled_size: str_of(r, "filled_size"),
            filled_value: str_of(r, "filled_value"),
            average_filled_price: str_of(r, "average_filled_price"),
            order_configuration: configs.collect(),
        }
    }
}

pub(crate) fn cb_b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

/// An Ed25519 CDP token: a random nonce in the header, then `claims`.
pub(crate) fn eddsa_jwt(kid: &str, claims: &Value, key: &ed25519_dalek::SigningKey) -> Result<String> {
    use ed25519_dalek::Signer as _;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|e| anyhow!("{e}"))?;
    let header = json!({"alg": "EdDSA", "kid": kid, "nonce": cb_b64(&nonce), "typ": "JWT"});
    let unsigned = format!("{}.{}", cb_b64(header.to_string().as_bytes()), cb_b64(claims.to_string().as_bytes()));
    let signature = cb_b64(&key.sign(unsigned.as_bytes()).to_bytes());
    Ok(format!("{unsigned}.{signature}"))
}

pub(crate) fn es256_jwt(kid: &str, claims: &Value, key: &SigningKey) -> Result<String> {
    let header = json!({"alg": "ES256", "kid": kid, "typ": "JWT"});
    let unsigned = format!("{}.{}", cb_b64(header.to_string().as_bytes()), cb_b64(claims.to_string().as_bytes()));
    jwt_sign(&unsigned, key)
}

pub(crate) fn coinbase_jwt(cfg: &Config, method: &str, host: &str, path: &str, now: DateTime<Utc>) -> Result<String> {
    let key = parse_coinbase_key(&cfg.secret)?;
    // Coinbase's uri claim is "<METHOD> <host+path>" with no scheme and no
    // query string. Both the "https://" prefix and a trailing "?..." make the
    // token fail verification on every Advanced Trade request.
    let uri = format!("{method} {}{path}", host.strip_prefix("https://").unwrap_or(host));
    let id = &cfg.api_key;
    let exp = (now + Duration::from_secs(120)).timestamp();
    match key {
        // New CDP keys use the cdp/cdp_service JWT audience.
        CoinbaseKey::Ed(key) => {
            let claims = json!({
                "aud": ["cdp_service"], "exp": exp, "iss": "cdp", "nbf": now.timestamp(), "sub": id, "uri": uri,
            });
            eddsa_jwt(id, &claims, &key)
        }
        // Legacy/Advanced EC keys keep the original claims.
        CoinbaseKey::Ec(key) => {
            let claims = json!({
                "aud": "retail_rest_api_proxy", "exp": exp, "iat": now.timestamp(), "iss": "coinbase-cloud",
                "nbf": (now - Duration::from_secs(30)).timestamp(), "sub": id, "uri": uri,
            });
            es256_jwt(id, &claims, &key)
        }
    }
}

/// Signs a pre-built ES256 JWT with a P-256 key, producing a 64-byte raw R||S
/// signature. Both Coinbase adapters share it.
pub(crate) fn jwt_sign(unsigned: &str, key: &SigningKey) -> Result<String> {
    let signature: Signature = key.try_sign(unsigned.as_bytes()).map_err(|e| anyhow!("{e}"))?;
    Ok(format!("{unsigned}.{}", cb_b64(&signature.to_bytes())))
}

pub(crate) fn cb_order(o: &CoinbaseOrder) -> Order {
    let (mut amount, mut price, mut trigger) = (String::new(), String::new(), String::new());
    for cfg in o.order_configuration.values() {
        if !cfg.base_size.is_empty() {
            amount = cfg.base_size.clone();
        } else if !cfg.quote_size.is_empty() && amount.is_empty() {
            amount = cfg.quote_size.clone();
        }
        if !cfg.limit_price.is_empty() {
            price = cfg.limit_price.clone();
        }
        if !cfg.stop_price.is_empty() {
            trigger = cfg.stop_price.clone();
        }
    }
    let filled = if o.filled_size.is_empty() { &o.filled_value } else { &o.filled_size };
    Order {
        id: o.order_id.clone(),
        client_id: o.client_order_id.clone(),
        symbol: o.product_id.clone(),
        side: o.side.to_lowercase(),
        kind: o.order_type.to_lowercase(),
        amount,
        price,
        filled: filled.clone(),
        status: o.status.to_lowercase(),
        avg_price: o.average_filled_price.clone(),
        time: o.created_time.clone(),
        trigger_price: trigger,
        ..Default::default()
    }
}

pub(crate) fn success_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => s == "true",
        _ => false,
    }
}

impl Client {
    pub(crate) async fn coinbase_request(&self, method: &str, path: &str, q: Values, body: Option<Value>) -> Result<Value> {
        let mut url = format!("{}{path}", self.host);
        if !q.is_empty() {
            url.push('?');
            url.push_str(&q.encode());
        }
        let token = coinbase_jwt(&self.cfg, method, &self.host, path, self.now())?;
        let mut req = Request::new(method, url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json");
        if let Some(body) = body {
            req.body = serde_json::to_vec(&body)?;
        }
        let resp = match self.send(req).await {
            Ok(resp) => resp,
            Err(_) if method != "GET" => return Err(UnknownOutcome { client_id: String::new() }.into()),
            Err(e) => bail!("Coinbase request failed: {e}"),
        };
        // Not Go's: a failing gateway or an unreadable answer says nothing of
        // the order, which may stand. Calling it rejected invites a second one.
        let write = method != "GET";
        if write && resp.status >= 500 {
            return Err(UnknownOutcome { client_id: String::new() }.into());
        }
        if resp.body.len() > LIMIT {
            if write {
                return Err(UnknownOutcome { client_id: String::new() }.into());
            }
            bail!("Invalid Coinbase response");
        }
        let rejected = |message: &str| APIError {
            exchange: Exchange::Coinbase,
            code: resp.status.to_string(),
            message: self.redact(message),
        };
        let out = match decode_first(&resp.body) {
            Some(out @ (Value::Object(_) | Value::Null)) => out,
            _ if write && (200..300).contains(&resp.status) => return Err(UnknownOutcome { client_id: String::new() }.into()),
            _ => return Err(rejected(&String::from_utf8_lossy(&resp.body)).into()),
        };
        let m = obj(&out);
        if !(200..300).contains(&resp.status) || !str_of(m, "message").is_empty() && field(m, "data").is_null() {
            return Err(rejected(&first_text(m, &["message", "error"])).into());
        }
        Ok(out)
    }

    pub(crate) async fn coinbase_balances(&self) -> Result<Vec<Balance>> {
        let v = self.coinbase_request("GET", "/api/v3/brokerage/accounts", Values::default(), None).await?;
        let mut out = Vec::new();
        for r in query_rows(field(obj(&v), "accounts"))? {
            let free = str_of(obj(field(r, "available_balance")), "value");
            let locked = str_of(obj(field(r, "hold")), "value");
            let asset = str_of(r, "currency");
            if asset.is_empty() || !number(&free) || !number(&locked) {
                bail!("Invalid Coinbase balance row");
            }
            let total = add(&free, &locked);
            out.push(Balance { asset, free, locked, total });
        }
        Ok(out)
    }

    pub(crate) async fn coinbase_orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        // Coinbase's documented list-orders endpoint serves both open and
        // closed orders. The parameter is product_ids (plural) per the Advanced
        // Trade docs; product_id is ignored. Filter the response as well, since
        // the venue may return other products in the batch.
        let mut q = values(&[("limit", "100")]);
        if !symbol.is_empty() {
            q.set("product_ids", symbol);
        }
        if !history {
            q.set("order_status", "OPEN");
        }
        let v = self.coinbase_request("GET", "/api/v3/brokerage/orders/historical/batch", q, None).await?;
        Ok(query_rows(field(obj(&v), "orders"))?
            .into_iter()
            .filter(|r| !str_of(r, "order_id").is_empty())
            .map(|r| cb_order(&CoinbaseOrder::from_row(r)))
            .filter(|o| symbol.is_empty() || o.symbol.eq_ignore_ascii_case(symbol))
            .collect())
    }

    pub(crate) async fn coinbase_place(&self, r: OrderRequest) -> Result<Order> {
        let configuration = if r.kind == "market" {
            if r.quantity_unit == "quote" {
                json!({"market_market_ioc": {"quote_size": r.amount}})
            } else {
                json!({"market_market_ioc": {"base_size": r.amount}})
            }
        } else {
            json!({"limit_limit_gtc": {"base_size": r.amount, "limit_price": r.price, "post_only": false}})
        };
        let body = json!({
            "client_order_id": r.client_id,
            "order_configuration": configuration,
            "product_id": r.symbol,
            "side": r.side.to_uppercase(),
        });
        let v = self.coinbase_request("POST", "/api/v3/brokerage/orders", Values::default(), Some(body)).await?;
        let m = obj(&v);
        if !success_bool(field(m, "success")) {
            // A structured error_response is a definitive venue rejection, not
            // an unknown write outcome. Surface it so callers can tell
            // account/API problems apart from ambiguous transport failures.
            let er = obj(field(m, "error_response"));
            let mut code = first_text(er, &["code", "error_code"]);
            let mut message = first_text(er, &["msg", "message", "error"]);
            if message.is_empty() {
                message = first_text(m, &["message", "error"]);
            }
            if code.is_empty() {
                code = "ORDER_REJECTED".into();
            }
            if message.is_empty() {
                return Err(UnknownOutcome { client_id: r.client_id.clone() }.into());
            }
            return Err(APIError { exchange: Exchange::Coinbase, code, message }.into());
        }
        // Different Advanced Trade releases return the acknowledged order
        // either nested under "order" or with ids at the top level. Accept both
        // so the caller always gets a cancellable order id.
        let mut ack = obj(field(m, "order"));
        if ack.is_empty() {
            ack = obj(field(m, "success_response"));
        }
        let either = |key: &str| {
            let v = first_text(ack, &[key]);
            if v.is_empty() { first_text(m, &[key]) } else { v }
        };
        let id = either("order_id");
        let mut client_id = either("client_order_id");
        if client_id.is_empty() {
            client_id = r.client_id.clone();
        }
        Ok(complete_order(Order { id, client_id, ..Default::default() }, &r))
    }

    pub(crate) async fn coinbase_cancel(&self, o: &Order) -> Result<()> {
        if o.id.is_empty() {
            bail!("Coinbase cancel requires an order ID");
        }
        let body = json!({"order_ids": [o.id]});
        let path = "/api/v3/brokerage/orders/batch_cancel";
        let v = self.coinbase_request("POST", path, Values::default(), Some(body)).await?;
        // batch_cancel answers 200 even when an individual order_id is rejected.
        // Older responses may omit results; the HTTP status already passed.
        let Ok(results) = query_rows(field(obj(&v), "results")) else { return Ok(()) };
        for r in results {
            if field(r, "success").as_bool() != Some(true) {
                return Err(APIError {
                    exchange: Exchange::Coinbase,
                    code: str_of(r, "order_id"),
                    message: self.redact(&first_text(r, &["failure_reason", "message"])),
                }
                .into());
            }
        }
        Ok(())
    }

    pub(crate) async fn coinbase_positions(&self, _symbol: &str) -> Result<Vec<Position>> {
        Ok(Vec::new())
    }

    pub(crate) async fn coinbase_leverages(&self, _symbol: &str) -> Result<Vec<LeverageSetting>> {
        Ok(Vec::new())
    }

    pub(crate) async fn coinbase_protect(&self, _p: &Position, _stop_loss: &str, _take_profit: &str, _id: &str) -> Result<Order> {
        bail!("Coinbase exchange-hosted stop loss and take profit are not available in this adapter")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use base64::engine::general_purpose::STANDARD;
    use p256::ecdsa::{VerifyingKey, signature::Verifier as _};
    use parking_lot::Mutex;

    use super::*;
    use crate::{
        coinbase_key::{parse_ec_key, pem_decode_block},
        kraken::testing::*,
        types::{Market, api_error, unknown_outcome},
    };

    fn cfg() -> Config {
        config(Exchange::Coinbase, Market::Spot, "key", TEST_PEM_KEY)
    }

    fn request(side: &str, kind: &str, price: &str, amount: &str, id: &str) -> OrderRequest {
        OrderRequest {
            symbol: "BTC-USDC".into(),
            side: side.into(),
            kind: kind.into(),
            price: price.into(),
            amount: amount.into(),
            client_id: id.into(),
            ..Default::default()
        }
    }

    fn query(r: &Request, key: &str) -> String {
        crate::testutil::query(r, key)
    }

    #[tokio::test]
    async fn full_flow() {
        let c = routed(cfg(), |key, r| match key {
            "GET /api/v3/brokerage/accounts" => {
                assert!(r.get_header("Authorization").unwrap_or_default().starts_with("Bearer "), "missing JWT");
                ok(r#"{"accounts":[{"uuid":"1","currency":"USDT","available_balance":{"value":"100"},"hold":{"value":"20"}}]}"#)
            }
            "GET /api/v3/brokerage/orders/historical/batch" => {
                assert_eq!(query(r, "product_ids"), "BTC-USDC");
                assert_eq!(query(r, "order_status"), "OPEN");
                ok(r#"{"orders":[{"order_id":"1","client_order_id":"ob1","product_id":"BTC-USDC","side":"BUY","order_type":"LIMIT","status":"OPEN","created_time":"2023-11-14T22:13:20Z","filled_size":"0","filled_value":"0","average_filled_price":"0","order_configuration":{"limit_limit_gtc":{"base_size":"0.01","limit_price":"60000","post_only":false}}}]}"#)
            }
            "POST /api/v3/brokerage/orders" => ok(r#"{"success":true,"order":{"order_id":"2"}}"#),
            "POST /api/v3/brokerage/orders/batch_cancel" => ok(r#"{"results":[{"order_id":"2","success":true}]}"#),
            _ => None,
        });
        let b = c.balances().await.unwrap();
        assert!(b.len() == 1 && b[0].free == "100" && b[0].total == "120", "{b:?}");
        let orders = c.orders("BTC-USDC", false).await.unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!((orders[0].id.as_str(), orders[0].amount.as_str(), orders[0].price.as_str()), ("1", "0.01", "60000"));
        let mut r = request("buy", "market", "", "0.01", "ob2");
        r.quantity_unit = "base".into();
        let o = c.place(r).await.unwrap();
        assert_eq!(o.id, "2");
        c.cancel(&o).await.unwrap();
    }

    #[tokio::test]
    async fn order_bodies_keep_the_amount_text() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        let c = routed(cfg(), move |_, r| {
            seen.lock().push(crate::testutil::body(r));
            ok(r#"{"success":true,"order_id":"1"}"#)
        });
        let mut quote = request("buy", "market", "", "25.50", "a1");
        quote.quantity_unit = "quote".into();
        c.place(quote).await.unwrap();
        c.place(request("sell", "market", "", "0.00010000", "a2")).await.unwrap();
        c.place(request("sell", "limit", "61000.10", "0.5", "a3")).await.unwrap();
        let sent = sent.lock();
        assert_eq!(sent[0]["order_configuration"], json!({"market_market_ioc": {"quote_size": "25.50"}}));
        assert_eq!(sent[1]["order_configuration"], json!({"market_market_ioc": {"base_size": "0.00010000"}}));
        assert_eq!(
            sent[2],
            json!({"client_order_id": "a3", "product_id": "BTC-USDC", "side": "SELL", "order_configuration":
                {"limit_limit_gtc": {"base_size": "0.5", "limit_price": "61000.10", "post_only": false}}})
        );
    }

    #[tokio::test]
    async fn rejections_are_definitive() {
        let (c, _) = answering(cfg(), 200, r#"{"success":false,"error_response":{"code":"UNKNOWN","msg":"account is not available"}}"#);
        for side in ["buy", "sell"] {
            let e = c.place(request(side, "limit", "20000", "0.0001", &format!("rejcb{side}"))).await.unwrap_err();
            assert!(e.to_string().contains("account is not available"), "{e}");
            assert!(unknown_outcome(&e).is_none() && api_error(&e).is_some());
        }
    }

    #[tokio::test]
    async fn a_silent_or_lost_answer_is_unknown() {
        let (c, _) = answering(cfg(), 200, r#"{"success":false}"#);
        let e = c.place(request("buy", "market", "", "1", "u1")).await.unwrap_err();
        assert_eq!(unknown_outcome(&e).unwrap().client_id, "u1");
        let c = routed(cfg(), |_, _| None);
        let e = c.place(request("buy", "market", "", "1", "u2")).await.unwrap_err();
        assert!(unknown_outcome(&e).is_some(), "{e}");
        let o = Order { id: "2".into(), symbol: "BTC-USDC".into(), ..Default::default() };
        assert!(unknown_outcome(&c.cancel(&o).await.unwrap_err()).is_some());
    }

    #[tokio::test]
    async fn a_refused_cancel_is_an_error() {
        let (c, _) = answering(cfg(), 200, r#"{"results":[{"order_id":"2","success":false,"failure_reason":"UNKNOWN_CANCEL_ORDER"}]}"#);
        let o = Order { id: "2".into(), symbol: "BTC-USDC".into(), ..Default::default() };
        let e = c.cancel(&o).await.unwrap_err();
        assert!(e.to_string().contains("UNKNOWN_CANCEL_ORDER"), "{e}");
    }

    #[tokio::test]
    async fn accepts_either_place_of_the_order_id() {
        for (body, want) in [
            (r#"{"success":true,"order_id":"top-1","client_order_id":"cid1"}"#, "top-1"),
            (r#"{"success":true,"success_response":{"order_id":"sr-1","client_order_id":"cid1","product_id":"BTC-USDC","side":"BUY"}}"#, "sr-1"),
        ] {
            let (c, _) = answering(cfg(), 200, body);
            let o = c.place(request("buy", "limit", "20000", "0.0001", "cid1")).await.unwrap();
            assert_eq!(o.id, want);
        }
    }

    #[tokio::test]
    async fn history_orders() {
        let c = routed(cfg(), |_, r| {
            assert_eq!(query(r, "product_ids"), "BTC-USDC");
            assert_eq!(query(r, "order_status"), "");
            ok(r#"{"orders":[{"order_id":"h1","client_order_id":"ob1","product_id":"BTC-USDC","side":"BUY","order_type":"LIMIT","status":"FILLED","created_time":"2023-11-14T22:13:20Z","filled_size":"0.01","filled_value":"600","average_filled_price":"60000","order_configuration":{"limit_limit_gtc":{"base_size":"0.01","limit_price":"59000"}}}]}"#)
        });
        let orders = c.orders("BTC-USDC", true).await.unwrap();
        assert_eq!(orders.len(), 1);
        let o = &orders[0];
        assert_eq!(
            (o.id.as_str(), o.amount.as_str(), o.price.as_str(), o.filled.as_str(), o.avg_price.as_str()),
            ("h1", "0.01", "59000", "0.01", "60000")
        );
        assert!(!o.time.is_empty());
    }

    // The batch endpoint can return orders for products other than the one
    // requested.
    #[tokio::test]
    async fn orders_filter_by_product() {
        let c = routed(cfg(), |_, r| {
            assert_eq!(query(r, "product_ids"), "BTC-USDC");
            assert_eq!(query(r, "product_id"), "");
            ok(r#"{"orders":[
                {"order_id":"b1","client_order_id":"ob1","product_id":"BTC-USDC","side":"BUY","order_type":"LIMIT","status":"OPEN","order_configuration":{"limit_limit_gtc":{"base_size":"0.01","limit_price":"60000"}}},
                {"order_id":"e1","client_order_id":"ob2","product_id":"ETH-USDC","side":"BUY","order_type":"LIMIT","status":"OPEN","order_configuration":{"limit_limit_gtc":{"base_size":"0.5","limit_price":"3000"}}}
            ]}"#)
        });
        let orders = c.orders("BTC-USDC", false).await.unwrap();
        assert!(orders.len() == 1 && orders[0].symbol == "BTC-USDC", "{orders:?}");
    }

    /// The JWT the accounts read sends, at a fixed time.
    async fn sent_jwt(cfg: Config) -> (Vec<String>, Value, Value) {
        let captured = Arc::new(Mutex::new(String::new()));
        let seen = captured.clone();
        let mut c = routed(cfg, move |_, r| {
            *seen.lock() = r.get_header("Authorization").unwrap_or_default().trim_start_matches("Bearer ").to_owned();
            ok(r#"{"accounts":[]}"#)
        });
        fix_now(&mut c, 1_700_000_000);
        c.balances().await.unwrap();
        let parts: Vec<String> = captured.lock().split('.').map(str::to_owned).collect();
        assert_eq!(parts.len(), 3);
        let decode = |s: &str| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap();
        let (header, claims) = (decode(&parts[0]), decode(&parts[1]));
        (parts, header, claims)
    }

    #[tokio::test]
    async fn jwt_claims() {
        let (parts, header, claims) = sent_jwt(cfg()).await;
        assert_eq!(header["alg"], "ES256");
        assert_eq!(claims["uri"], "GET api.coinbase.com/api/v3/brokerage/accounts");
        assert_eq!(claims["iss"], "coinbase-cloud");
        assert_eq!(claims["aud"], "retail_rest_api_proxy");
        assert_eq!(claims["nbf"], 1_699_999_970);
        assert_eq!(claims["iat"], 1_700_000_000);
        assert_eq!(claims["exp"], 1_700_000_120);
        let (der, _) = pem_decode_block(TEST_PEM_KEY.as_bytes());
        let key = parse_ec_key(&der.unwrap()).unwrap();
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(&parts[2]).unwrap()).unwrap();
        let signed = format!("{}.{}", parts[0], parts[1]);
        VerifyingKey::from(&key).verify(signed.as_bytes(), &signature).expect("ES256 signature does not verify");
    }

    #[tokio::test]
    async fn cdp_ed25519_jwt_claims() {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let secret = STANDARD.encode([[7u8; 32], key.verifying_key().to_bytes()].concat());
        let cfg = config(Exchange::Coinbase, Market::Spot, "organizations/o/apiKeys/k", &secret);
        let (parts, header, claims) = sent_jwt(cfg).await;
        assert_eq!(header["alg"], "EdDSA");
        assert_eq!(header["kid"], "organizations/o/apiKeys/k");
        assert!(!header["nonce"].as_str().unwrap().is_empty());
        assert_eq!(claims["iss"], "cdp");
        assert_eq!(claims["sub"], "organizations/o/apiKeys/k");
        assert_eq!(claims["aud"], json!(["cdp_service"]));
        assert_eq!(claims["uri"], "GET api.coinbase.com/api/v3/brokerage/accounts");
        let bytes = URL_SAFE_NO_PAD.decode(&parts[2]).unwrap();
        let signature = ed25519_dalek::Signature::from_slice(&bytes).unwrap();
        let signed = format!("{}.{}", parts[0], parts[1]);
        key.verifying_key().verify_strict(signed.as_bytes(), &signature).expect("Ed25519 signature");
    }

    /// Not Go's: Go calls these rejected, though the order may stand.
    #[tokio::test]
    async fn a_failing_gateway_leaves_the_order_in_doubt() {
        for (status, answer, doubt) in [
            (502, "<html>bad gateway</html>", true),
            (500, r#"{"error":"INTERNAL","message":"oops"}"#, true),
            (200, "not json", true),
            (400, r#"{"error":"INVALID_ARGUMENT","message":"bad"}"#, false),
        ] {
            let (c, calls) = answering(cfg(), status, answer);
            let e = c.coinbase_request("POST", "/api/v3/brokerage/orders", Values::default(), Some(json!({}))).await.unwrap_err();
            assert_eq!(unknown_outcome(&e).is_some(), doubt, "{status} {answer}: {e}");
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        }
        let (c, _) = answering(cfg(), 502, "<html></html>");
        let e = c.coinbase_request("GET", "/x", Values::default(), None).await.unwrap_err();
        assert!(unknown_outcome(&e).is_none());
    }
}
