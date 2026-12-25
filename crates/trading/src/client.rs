use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Local, TimeZone, Utc};
use hmac::{Hmac, KeyInit, Mac};
use parking_lot::Mutex;
use rb_net::{Http, NetError, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value, value::RawValue};
use sha2::{Digest, Sha256, Sha512};

use crate::{hyperliquid::HlSpotPair, types::*};

pub(crate) type Row = Map<String, Value>;
pub(crate) type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

const TIMEOUT: Duration = Duration::from_secs(20);
const LIMIT: usize = 4 * 1024 * 1024;

/// A venue account. Shared by reference between tasks.
pub struct Client {
    pub(crate) cfg: Config,
    pub(crate) http: Http,
    pub(crate) host: String,
    pub(crate) now: Clock,

    /// Coinbase International exchanges an ES256 JWT for a short-lived gateway
    /// bearer token, cached with its expiry and refreshed before it.
    pub(crate) cb_int_token: Mutex<Option<(String, DateTime<Utc>)>>,
    /// Hyperliquid account queries must name the master account, not the API
    /// wallet that signs. Resolved once from userRole; empty until then.
    pub(crate) hl_account: Mutex<String>,
    /// Hyperliquid spot pairs, cached to avoid an /info call for every order
    /// and cancel.
    pub(crate) hl_spot_pairs: Mutex<Option<Arc<HashMap<String, HlSpotPair>>>>,
    /// Bybit and Binance reject a signed request when the local clock drifts
    /// outside recvWindow. The offset (server - local, ms) comes from the
    /// public time endpoint and is reused until it goes stale.
    pub(crate) clock_offset: AtomicI64,
    pub(crate) clock_synced: AtomicI64,
}

/// Go's `url.Values`: encodes with sorted keys, as the signatures expect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Values(BTreeMap<String, Vec<String>>);

impl Values {
    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.0.insert(key.into(), vec![value.into()]);
    }
    #[cfg(test)]
    pub fn add(&mut self, key: &str, value: impl Into<String>) {
        self.0.entry(key.into()).or_default().push(value.into());
    }
    #[cfg(test)]
    pub fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }
    /// The first value, or "".
    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).and_then(|v| v.first()).map_or("", String::as_str)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn encode(&self) -> String {
        let pairs = self.0.iter().flat_map(|(k, vs)| vs.iter().map(move |v| (k, v)));
        pairs.map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v))).collect::<Vec<_>>().join("&")
    }
}

fn escape(s: &str, keep: &[u8], space: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str(space);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Go's `url.QueryEscape`.
pub(crate) fn query_escape(s: &str) -> String {
    escape(s, b"", "+")
}

/// Go's `url.PathEscape`.
pub(crate) fn path_escape(s: &str) -> String {
    escape(s, b"$&+=:@", "%20")
}

/// The non-empty pairs, as a query.
pub(crate) fn values(kv: &[(&str, &str)]) -> Values {
    let mut v = Values::default();
    for (k, value) in kv {
        if !value.is_empty() {
            v.set(k, *value);
        }
    }
    v
}

/// Reads one JSON document. A number keeps the venue's own spelling, as a
/// string: going through f64 would rewrite "0.00001000" and lose digits of
/// prices and sizes. `str_of` reads both alike.
pub(crate) fn decode_json(body: &[u8]) -> Option<Value> {
    fn convert(raw: &RawValue) -> Option<Value> {
        let text = raw.get().trim();
        Some(match text.as_bytes().first()? {
            b'{' => {
                let fields = Fields::deserialize(&mut serde_json::Deserializer::from_str(text)).ok()?;
                let mut out = Map::new();
                for (k, v) in fields.0 {
                    out.insert(k, convert(v)?);
                }
                Value::Object(out)
            }
            b'[' => {
                let items: Vec<&RawValue> = serde_json::from_str(text).ok()?;
                Value::Array(items.into_iter().map(convert).collect::<Option<_>>()?)
            }
            b'"' | b't' | b'f' | b'n' => serde_json::from_str(text).ok()?,
            _ => Value::String(text.to_owned()),
        })
    }
    convert(serde_json::from_slice(body).ok()?)
}

/// An object's members in the order sent.
struct Fields<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> serde::de::Visitor<'de> for V<'a> {
            type Value = Fields<'a>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> std::result::Result<Fields<'a>, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = m.next_entry::<String, &'de RawValue>()? {
                    out.push(entry);
                }
                Ok(Fields(out))
            }
        }
        d.deserialize_map(V(std::marker::PhantomData))
    }
}

pub(crate) fn str_of(m: &Row, k: &str) -> String {
    match m.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// The first non-empty, non-"0" field among `keys`. Exchanges name the order
/// creation time differently, so history parsing tries them in order.
pub(crate) fn first_text(m: &Row, keys: &[&str]) -> String {
    keys.iter().map(|k| str_of(m, k)).find(|v| !v.is_empty() && v != "0").unwrap_or_default()
}

/// The member `k`, or null: Go's `m[k]`.
pub(crate) fn field<'a>(m: &'a Row, k: &str) -> &'a Value {
    m.get(k).unwrap_or(&Value::Null)
}

/// `v` as an object, empty when it is not one.
pub(crate) fn obj(v: &Value) -> &Row {
    static EMPTY: std::sync::LazyLock<Row> = std::sync::LazyLock::new(Row::new);
    v.as_object().unwrap_or(&EMPTY)
}

pub(crate) fn rows(v: &Value) -> Vec<&Row> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_object).collect()).unwrap_or_default()
}

pub(crate) fn first(v: &Value) -> &Row {
    rows(v).first().copied().unwrap_or_else(|| obj(v))
}

pub(crate) fn close_side(p: &Position) -> &'static str {
    if p.side == "short" { "buy" } else { "sell" }
}

pub(crate) fn query_rows(v: &Value) -> Result<Vec<&Row>> {
    let a = v.as_array().ok_or_else(|| anyhow!("Expected an exchange response list"))?;
    a.iter().map(|r| r.as_object().ok_or_else(|| anyhow!("Invalid exchange response row"))).collect()
}

pub(crate) fn object_rows<'a>(v: &'a Value, key: &str) -> Result<Vec<&'a Row>> {
    let m = v.as_object().ok_or_else(|| anyhow!("Expected an exchange response object"))?;
    query_rows(field(m, key))
}

pub(crate) fn mac(secret: &str, payload: &str) -> Vec<u8> {
    let mut h = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    h.update(payload.as_bytes());
    h.finalize().into_bytes().to_vec()
}

fn unknown(id: &str) -> anyhow::Error {
    UnknownOutcome { client_id: id.to_owned() }.into()
}

/// Whether an order with an unknown outcome stands. Only `Absent` lets a run go
/// on by itself; `CannotTell` is for the user to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderFate {
    Found,
    Absent,
    CannotTell,
}

impl Client {
    pub fn new(cfg: Config, http: Http) -> Result<Self> {
        use Exchange as E;
        cfg.validate()?;
        let spot = cfg.market == Market::Spot;
        let demo = cfg.demo;
        let pick = |live: &'static str, test: &'static str| if demo { test } else { live };
        let host = match cfg.exchange {
            E::Binance if spot => pick("https://api.binance.com", "https://demo-api.binance.com"),
            E::Binance => pick("https://fapi.binance.com", "https://demo-fapi.binance.com"),
            E::OKX => "https://www.okx.com",
            E::Bitget => "https://api.bitget.com",
            E::Bybit => pick("https://api.bybit.com", "https://api-testnet.bybit.com"),
            E::Gate => pick("https://api.gateio.ws", "https://api-testnet.gateapi.io"),
            E::Hyperliquid => pick("https://api.hyperliquid.xyz", "https://api.hyperliquid-testnet.xyz"),
            E::Coinbase => "https://api.coinbase.com",
            E::Kraken => "https://api.kraken.com",
            // Coinbase International Exchange uses a Deribit gateway.
            E::CoinbaseInt => "https://drb.coinbase.com/api/v2",
            E::KrakenFutures => {
                pick("https://futures.kraken.com/derivatives/api", "https://demo-futures.kraken.com/derivatives/api")
            }
            E::Exness | E::None => "https://api.binance.com",
        };
        Ok(Self {
            host: host.to_owned(),
            cfg,
            http,
            now: Arc::new(Utc::now),
            cb_int_token: Mutex::default(),
            hl_account: Mutex::default(),
            hl_spot_pairs: Mutex::default(),
            clock_offset: AtomicI64::new(0),
            clock_synced: AtomicI64::new(0),
        })
    }

    pub(crate) fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }

    /// Every venue's HTTP goes through here: 20 seconds, and a redirect is a
    /// failed exchange, never something to follow with signed headers.
    pub(crate) async fn send(&self, mut req: Request) -> rb_net::Result<Response> {
        req.timeout.get_or_insert(TIMEOUT);
        req.no_redirect = true;
        let resp = self.http.send(req).await?;
        if (300..400).contains(&resp.status) {
            return Err(NetError::Io("Exchange redirects are disabled".into()));
        }
        Ok(resp)
    }

    pub(crate) async fn sync_venue_clock(&self, force: bool) {
        let (path, binance) = match self.cfg.exchange {
            Exchange::Bybit => ("/v5/market/time", false),
            Exchange::Binance if self.cfg.market == Market::Perpetual => ("/fapi/v1/time", true),
            Exchange::Binance => ("/api/v3/time", true),
            _ => return,
        };
        let local = self.now().timestamp_millis();
        if !force {
            let synced = self.clock_synced.load(Ordering::SeqCst);
            if synced > 0 && local - synced < 5 * 60 * 1000 {
                return;
            }
        }
        // Remember the attempt even when the public endpoint is unreachable so
        // a missing time route cannot add latency to every signed request.
        self.clock_synced.store(local, Ordering::SeqCst);
        let req = Request::get(format!("{}{path}", self.host)).timeout(Duration::from_secs(3));
        let Ok(resp) = self.send(req).await else { return };
        if resp.body.len() > 1 << 20 {
            return;
        }
        let Some(v) = decode_json(&resp.body) else { return };
        let m = obj(&v);
        let server = if binance {
            str_of(m, "serverTime")
        } else if str_of(m, "retCode") == "0" {
            str_of(obj(field(m, "result")), "time")
        } else {
            String::new()
        };
        let Ok(ms) = server.parse::<i64>() else { return };
        let now = self.now().timestamp_millis();
        self.clock_offset.store(ms - now, Ordering::SeqCst);
        self.clock_synced.store(now, Ordering::SeqCst);
    }

    pub(crate) fn redact(&self, s: &str) -> String {
        let mut s = s.to_owned();
        for secret in [&self.cfg.api_key, &self.cfg.secret, &self.cfg.passphrase] {
            if !secret.is_empty() {
                s = s.replace(secret.as_str(), "[redacted]");
            }
        }
        let mut s: String = s.chars().map(|c| if c < ' ' && c != '\t' { ' ' } else { c }).collect();
        if s.len() > 500 {
            let mut end = 500;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
        }
        s
    }

    fn headers(&self, req: &mut Request, stamp: DateTime<Utc>, path: &str, q: &Values, request_path: &str, raw: &str) {
        let mut set = |name: &str, value: String| req.headers.push((name.to_owned(), value));
        let cfg = &self.cfg;
        let method = req.method.clone();
        let sign = |payload: String| STANDARD.encode(mac(&cfg.secret, &payload));
        set("Content-Type", "application/json".into());
        match cfg.exchange {
            Exchange::Binance => set("X-MBX-APIKEY", cfg.api_key.clone()),
            Exchange::OKX => {
                let ts = stamp.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
                set("OK-ACCESS-KEY", cfg.api_key.clone());
                set("OK-ACCESS-PASSPHRASE", cfg.passphrase.clone());
                set("OK-ACCESS-TIMESTAMP", ts.clone());
                set("OK-ACCESS-SIGN", sign(format!("{ts}{method}{request_path}{raw}")));
                if cfg.demo {
                    set("x-simulated-trading", "1".into());
                }
            }
            Exchange::Bitget => {
                let ts = stamp.timestamp_millis().to_string();
                set("ACCESS-KEY", cfg.api_key.clone());
                set("ACCESS-PASSPHRASE", cfg.passphrase.clone());
                set("ACCESS-TIMESTAMP", ts.clone());
                set("ACCESS-SIGN", sign(format!("{ts}{method}{request_path}{raw}")));
                set("locale", "en-US".into());
                if cfg.demo {
                    set("paptrading", "1".into());
                }
            }
            Exchange::Bybit => {
                // Bybit V5 signs timestamp + apiKey + recvWindow + (the raw
                // query string alone for GET / the JSON body for POST).
                let ts = (stamp.timestamp_millis() + self.clock_offset.load(Ordering::SeqCst)).to_string();
                let recv = "5000";
                let body = if method == "GET" { q.encode() } else { raw.to_owned() };
                set("X-BAPI-API-KEY", cfg.api_key.clone());
                set("X-BAPI-TIMESTAMP", ts.clone());
                set("X-BAPI-RECV-WINDOW", recv.into());
                set("X-BAPI-SIGN", hex::encode(mac(&cfg.secret, &format!("{ts}{}{recv}{body}", cfg.api_key))));
            }
            Exchange::Gate => {
                // Gate V4 signs method + path + query + hex(SHA512(body)) +
                // timestamp with HMAC-SHA512. The Timestamp header is in
                // SECONDS; a millisecond value is rejected as a >60s skew.
                let ts = stamp.timestamp().to_string();
                let payload =
                    format!("{method}\n{path}\n{}\n{}\n{ts}", q.encode(), hex::encode(Sha512::digest(raw.as_bytes())));
                let mut h = Hmac::<Sha512>::new_from_slice(cfg.secret.as_bytes()).expect("HMAC takes any key length");
                h.update(payload.as_bytes());
                set("KEY", cfg.api_key.clone());
                set("Timestamp", ts);
                set("SIGN", hex::encode(h.finalize().into_bytes()));
                set("Accept", "application/json".into());
            }
            _ => {}
        }
    }

    /// A signed call of Binance, OKX, Bitget, Bybit or Gate. `id` names a
    /// write in the [`UnknownOutcome`] it fails with when the venue may have
    /// taken it.
    pub(crate) async fn request(
        &self,
        method: &str,
        path: &str,
        query: Values,
        body: Option<Value>,
        id: &str,
    ) -> Result<Value> {
        let exchange = self.cfg.exchange;
        let raw = match &body {
            Some(b) => serde_json::to_string(b)?,
            None => String::new(),
        };
        let write = method != "GET";
        // Balance/order/position pages are read-only. A brief proxy or socket
        // failure should not blank the whole page; retry with a fresh
        // signature. A write is sent once.
        let attempts: u32 = if write { 1 } else { 3 };
        let mut network_error = None;
        let mut timestamp_retries = 0;
        let mut attempt = 0;
        while attempt < attempts {
            let mut q = query.clone();
            let stamp = self.now();
            if exchange == Exchange::Binance {
                self.sync_venue_clock(false).await;
                q.set("timestamp", (stamp.timestamp_millis() + self.clock_offset.load(Ordering::SeqCst)).to_string());
                q.set("recvWindow", "5000");
                let signature = hex::encode(mac(&self.cfg.secret, &q.encode()));
                q.set("signature", signature);
            }
            let mut request_path = path.to_owned();
            if !q.is_empty() {
                request_path.push('?');
                request_path.push_str(&q.encode());
            }
            if exchange == Exchange::Bybit {
                self.sync_venue_clock(false).await;
            }
            let mut req = Request::new(method, format!("{}{request_path}", self.host));
            req.body = raw.clone().into_bytes();
            self.headers(&mut req, stamp, path, &q, &request_path, &raw);
            let resp = match self.send(req).await {
                Ok(resp) => resp,
                Err(e) => {
                    if write {
                        return Err(unknown(id));
                    }
                    network_error = Some(e);
                    attempt += 1;
                    if attempt < attempts {
                        tokio::time::sleep(Duration::from_millis(u64::from(attempt) * 150)).await;
                    }
                    continue;
                }
            };
            if resp.body.len() > LIMIT {
                return Err(if write { unknown(id) } else { anyhow!("Invalid exchange response") });
            }
            let Some(result) = decode_json(&resp.body) else {
                if write {
                    return Err(unknown(id));
                }
                bail!("Exchange returned HTTP {} with an invalid JSON response", resp.status);
            };
            if !result.is_array() && result.as_object().is_none_or(Map::is_empty) {
                return Err(if write { unknown(id) } else { anyhow!("Invalid exchange response shape") });
            }
            let m = obj(&result);
            let mut code = str_of(m, "code");
            let mut failed = !(200..300).contains(&resp.status);
            match exchange {
                Exchange::Binance => failed |= code.starts_with('-'),
                Exchange::Bitget => failed |= code != "00000",
                Exchange::Bybit => {
                    // Bybit returns retCode inside every response.
                    let rc = str_of(m, "retCode");
                    if !rc.is_empty() && rc != "0" {
                        code = rc;
                        failed = true;
                    }
                }
                // Gate errors carry a label/message instead of a numeric code.
                Exchange::Gate => {
                    if !failed {
                        code = str_of(m, "label");
                        failed = !code.is_empty();
                    }
                }
                _ => failed |= code != "0",
            }
            if failed {
                let stale_clock = (exchange == Exchange::Bybit && code == "10002")
                    || (exchange == Exchange::Binance && code == "-1021");
                if stale_clock && timestamp_retries < 2 {
                    // A timestamp rejection means the venue never accepted
                    // the order, so it is safe to re-sign with the corrected
                    // clock: the only case in which a write is sent again.
                    timestamp_retries += 1;
                    self.sync_venue_clock(true).await;
                    attempt = 0;
                    continue;
                }
                if write
                    && (resp.status >= 500 || matches!(code.as_str(), "-1007" | "40010" | "40725" | "45001" | "50004"))
                {
                    return Err(unknown(id));
                }
                if code.is_empty() {
                    code = resp.status.to_string();
                }
                let mut message = first_text(m, &["msg", "retMsg", "message"]);
                if message.is_empty() {
                    message = "Exchange rejected request".into();
                }
                return Err(APIError { exchange, code: self.redact(&code), message: self.redact(&message) }.into());
            }
            if matches!(exchange, Exchange::Binance | Exchange::Gate) {
                return Ok(result);
            }
            let key = if exchange == Exchange::Bybit { "result" } else { "data" };
            let data = match result {
                Value::Object(mut m) => m.remove(key).unwrap_or(Value::Null),
                _ => Value::Null,
            };
            if data.is_null() {
                if exchange == Exchange::Bitget
                    && method == "POST"
                    && path.starts_with("/api/v3/trade/cancel-strategy-order")
                {
                    return Ok(Value::Null);
                }
                return Err(if write { unknown(id) } else { anyhow!("Exchange response is missing data") });
            }
            if exchange == Exchange::OKX {
                for row in rows(&data) {
                    let s = str_of(row, "sCode");
                    if !s.is_empty() && s != "0" {
                        if write && s == "50004" {
                            return Err(unknown(id));
                        }
                        let message = self.redact(&str_of(row, "sMsg"));
                        return Err(APIError { exchange, code: self.redact(&s), message }.into());
                    }
                }
            }
            return Ok(data);
        }
        let cause = network_error.map_or("unknown network error".to_owned(), |e| self.redact(&e.to_string()));
        bail!("Exchange request failed on {method} {path}: {cause}; check connection, proxy and API permissions")
    }

    pub(crate) fn validate_symbol(&self, symbol: &str) -> Result<()> {
        use Exchange as E;
        let cfg = &self.cfg;
        if cfg.exchange == E::Exness {
            // the account's own codes: XAUUSD, XAUUSDm
            if !crate::exness::exness_symbol(symbol) {
                bail!("Enter an Exness instrument such as XAUUSD");
            }
            return Ok(());
        }
        if symbol.len() > 50 || !is_symbol(symbol) {
            bail!("Enter an exchange-native symbol");
        }
        let perpetual = cfg.market == Market::Perpetual;
        let spot = cfg.market == Market::Spot;
        let dashes = symbol.matches('-').count();
        match cfg.exchange {
            E::OKX => {
                if perpetual && !symbol.ends_with("-USDT-SWAP") {
                    bail!("Only USDT perpetual symbols are supported");
                }
                if spot && dashes != 1 {
                    bail!("Use an OKX spot symbol such as BTC-USDT");
                }
            }
            // Advanced Trade quotes most pairs in USDC; legacy USD and USDT
            // pairs remain valid where the venue still lists them.
            E::Coinbase => {
                if dashes != 1 || !["-USDC", "-USD", "-USDT"].iter().any(|s| symbol.ends_with(s)) {
                    bail!("Use a Coinbase symbol such as BTC-USDC");
                }
            }
            // BTC-PERPETUAL, or the old BTC-USD-PERP spelling of saved profiles.
            E::CoinbaseInt => {
                if !((dashes == 1 && symbol.ends_with("-PERPETUAL")) || (dashes == 2 && symbol.ends_with("-PERP"))) {
                    bail!("Use a Coinbase International instrument such as BTC-PERPETUAL");
                }
            }
            E::Kraken => {
                if symbol.contains(['-', '_']) || symbol.len() < 6 {
                    bail!("Use a Kraken pair such as XBTUSD");
                }
            }
            // PF_XBTUSD (linear) or PI_XBTUSD (inverse).
            E::KrakenFutures => {
                if !symbol.contains('_') || !(symbol.starts_with("PF_") || symbol.starts_with("PI_")) {
                    bail!("Use a Kraken Futures symbol such as PF_XBTUSD");
                }
            }
            // Gate native symbols use BTC_USDT / ETH_BTC; normalized ones
            // BTCUSDT. Perpetuals settle in USDT only.
            E::Gate => {
                let native = symbol.replacen('_', "", 1);
                if perpetual || !symbol.contains('_') {
                    if !native.ends_with("USDT") || native.matches("USDT").count() != 1 {
                        bail!("Use a Gate symbol such as BTC_USDT; perpetuals must settle in USDT");
                    }
                    return Ok(());
                }
                let ok = symbol
                    .split_once('_')
                    .is_some_and(|(base, quote)| !base.is_empty() && !quote.is_empty() && !quote.contains('_'));
                if !ok {
                    bail!("Use a Gate symbol such as BTC_USDT or ETH_BTC");
                }
            }
            E::Hyperliquid => {
                if spot {
                    if !symbol.ends_with("USDC") || symbol.len() <= "USDC".len() {
                        bail!("Use a Hyperliquid spot symbol such as PURRUSDC");
                    }
                } else if !symbol.ends_with("USDT") || symbol.len() <= "USDT".len() {
                    bail!("Use a Hyperliquid perpetual symbol such as BTCUSDT");
                }
            }
            _ => {
                if symbol.contains('-') || (perpetual && !symbol.ends_with("USDT")) {
                    bail!("Use a native symbol such as BTCUSDT; perpetuals must settle in USDT");
                }
            }
        }
        Ok(())
    }

    pub(crate) fn validate_order(&self, r: &OrderRequest) -> Result<()> {
        use Exchange as E;
        let (exchange, market) = (self.cfg.exchange, self.cfg.market);
        self.validate_symbol(&r.symbol)?;
        if r.side != "buy" && r.side != "sell" {
            bail!("Side must be buy or sell");
        }
        if r.kind != "market" && r.kind != "limit" && !(exchange == E::Exness && r.kind == "stop") {
            bail!("Order type must be market or limit");
        }
        if !positive(&r.amount) {
            bail!("Amount must be a positive decimal");
        }
        if r.kind != "market" && !positive(&r.price) {
            bail!("Limit price must be a positive decimal");
        }
        if r.kind == "market" && !r.price.is_empty() {
            bail!("Market orders must not include a limit price");
        }
        if !r.client_id.is_empty() && !is_client_id(&r.client_id) {
            bail!("Client ID must be 1 to 32 alphanumeric characters");
        }
        if !matches!(r.quantity_unit.as_str(), "" | "base" | "quote") {
            bail!("Quantity unit must be base or quote");
        }
        let quote_spot_buy =
            market == Market::Spot && r.side == "buy" && (r.kind == "market" || exchange == E::Hyperliquid);
        if r.quantity_unit == "quote" && exchange != E::CoinbaseInt && !quote_spot_buy {
            bail!("Quote quantity is only supported for spot buys");
        }
        if exchange == E::Bitget
            && market == Market::Spot
            && r.kind == "market"
            && r.side == "buy"
            && r.quantity_unit != "quote"
        {
            bail!("Bitget spot market buys require an explicit quote amount");
        }
        if market == Market::Spot {
            if r.reduce_only || !r.position_side.is_empty() || !r.margin_mode.is_empty() {
                bail!("Spot orders cannot set position side, margin mode or reduce-only");
            }
        } else {
            if !matches!(r.margin_mode.as_str(), "" | "cross" | "isolated") {
                bail!("Margin mode must be cross or isolated");
            }
            if !matches!(r.position_side.as_str(), "" | "net" | "long" | "short") {
                bail!("Position side must be net, long or short");
            }
        }
        Ok(())
    }

    fn unified(&self) -> bool {
        self.cfg.account_mode == "unified"
    }

    pub async fn place(&self, mut r: OrderRequest) -> Result<Order> {
        use Exchange as E;
        self.validate_order(&r)?;
        if r.client_id.is_empty() {
            r.client_id = client_id()?;
        }
        match self.cfg.exchange {
            E::Binance => self.binance_place(r).await,
            E::OKX => self.okx_place(r).await,
            E::Bybit => self.bybit_place(r).await,
            E::Gate => self.gate_place(r).await,
            E::Hyperliquid => self.hl_place(r).await,
            E::Coinbase => self.coinbase_place(r).await,
            E::Kraken => self.kraken_place(r).await,
            E::CoinbaseInt => self.coinbase_int_place(r).await,
            E::KrakenFutures => self.kraken_futures_place(r).await,
            E::Exness => self.exness_place(r).await,
            E::Bitget | E::None if self.unified() => self.uta_place(r).await,
            E::Bitget | E::None => self.bitget_place(r).await,
        }
    }

    pub(crate) async fn current_position(&self, p: &Position) -> Result<Position> {
        if self.cfg.market != Market::Perpetual {
            bail!("Positions require a perpetual account");
        }
        self.validate_symbol(&p.symbol)?;
        if p.side != "long" && p.side != "short" {
            bail!("Position side must be long or short");
        }
        if !positive(&p.amount) {
            bail!("Reviewed position amount must be a positive decimal");
        }
        for mut v in self.positions(&p.symbol).await? {
            if v.symbol == p.symbol
                && v.side == p.side
                && v.position_side == p.position_side
                && v.margin_mode == p.margin_mode
                && positive(&v.amount)
            {
                if compare(&v.amount, &p.amount) > 0 {
                    v.amount = p.amount.clone();
                }
                return Ok(v);
            }
        }
        bail!("Position is no longer open; refresh the account")
    }

    pub async fn close(&self, p: &Position) -> Result<Order> {
        if self.cfg.exchange == Exchange::Exness {
            return self.exness_close(p).await; // by the position's own ID
        }
        let p = self.current_position(p).await?;
        let side = close_side(&p).to_owned();
        self.place(OrderRequest {
            symbol: p.symbol,
            side,
            kind: "market".into(),
            amount: p.amount,
            position_side: p.position_side,
            margin_mode: p.margin_mode,
            reduce_only: true,
            ..Default::default()
        })
        .await
    }

    /// Creates independent exchange-hosted exits. A [`PartialError`] carries
    /// the orders accepted before another failed.
    pub async fn protect(&self, p: &Position, stop_loss: &str, take_profit: &str) -> Result<Vec<Order>> {
        self.protect_with_client_ids(p, stop_loss, take_profit, "", "").await
    }

    /// Lets a persisted fill guardian reconcile an ambiguous write before
    /// continuing.
    pub async fn protect_with_client_ids(
        &self,
        p: &Position,
        stop_loss: &str,
        take_profit: &str,
        stop_loss_id: &str,
        take_profit_id: &str,
    ) -> Result<Vec<Order>> {
        use Exchange as E;
        for id in [stop_loss_id, take_profit_id] {
            if !id.is_empty() && !is_client_id(id) {
                bail!("Protection client ID must be 1 to 32 alphanumeric characters");
            }
        }
        if !stop_loss.is_empty()
            && !take_profit.is_empty()
            && !stop_loss_id.is_empty()
            && stop_loss_id == take_profit_id
        {
            bail!("Stop loss and take profit must use distinct client IDs");
        }
        if self.cfg.exchange == E::Exness {
            return self.exness_protect(p, stop_loss, take_profit).await; // one sltp order per position
        }
        if stop_loss.is_empty() && take_profit.is_empty() {
            bail!("Enter a stop loss or take profit");
        }
        for v in [stop_loss, take_profit] {
            if !v.is_empty() && !positive(v) {
                bail!("Trigger prices must be positive decimals");
            }
        }
        let p = self.current_position(p).await?;
        if !positive(&p.mark_price) {
            bail!("A current mark price is required to set protection");
        }
        let mark = p.mark_price.as_str();
        let set = |v: &str| !v.is_empty();
        if (p.side == "long"
            && (set(stop_loss) && compare(stop_loss, mark) >= 0 || set(take_profit) && compare(take_profit, mark) <= 0))
            || (p.side == "short"
                && (set(stop_loss) && compare(stop_loss, mark) <= 0
                    || set(take_profit) && compare(take_profit, mark) >= 0))
        {
            bail!("Stop loss and take profit must be on the correct side of the current mark price");
        }
        let mut orders = Vec::new();
        for (price, kind, id) in [(stop_loss, "stop_loss", stop_loss_id), (take_profit, "take_profit", take_profit_id)]
        {
            if price.is_empty() {
                continue;
            }
            let result = async {
                let id = if id.is_empty() { client_id()? } else { id.to_owned() };
                match self.cfg.exchange {
                    E::Binance => self.binance_protect(&p, price, kind, &id).await,
                    E::OKX => self.okx_protect(&p, price, kind, &id).await,
                    E::Bybit => self.bybit_protect(&p, price, kind, &id).await,
                    E::Gate => self.gate_protect(&p, price, kind, &id).await,
                    E::Hyperliquid => self.hl_protect(&p, price, kind, &id).await,
                    E::Coinbase => self.coinbase_protect(&p, price, kind, &id).await,
                    E::Kraken => self.kraken_protect(&p, price, kind, &id).await,
                    E::CoinbaseInt => self.coinbase_int_protect(&p, price, kind, &id).await,
                    E::KrakenFutures => self.kraken_futures_protect(&p, price, kind, &id).await,
                    _ if self.unified() => self.uta_protect(&p, price, kind, &id).await,
                    _ => self.bitget_protect(&p, price, kind, &id).await,
                }
            }
            .await;
            match result {
                Ok(o) => orders.push(o),
                Err(e) if orders.is_empty() => return Err(e),
                Err(e) => return Err(PartialError { succeeded: orders, cause: e }.into()),
            }
        }
        Ok(orders)
    }

    /// The venue's acknowledgement of a write, which must name the order: any
    /// other answer leaves the outcome unknown.
    pub(crate) fn acknowledged<'a>(
        &self,
        v: &'a Value,
        id_key: &str,
        client_key: &str,
        id: &str,
        client_only: bool,
    ) -> Result<&'a Row> {
        let r = first(v);
        if str_of(r, id_key).is_empty() && (!client_only || str_of(r, client_key) != id) {
            return Err(unknown(id));
        }
        let got = str_of(r, client_key);
        if !got.is_empty() && got != id {
            return Err(unknown(id));
        }
        Ok(r)
    }

    pub async fn balances(&self) -> Result<Vec<Balance>> {
        use Exchange as E;
        match self.cfg.exchange {
            E::Binance => self.binance_balances().await,
            E::OKX => self.okx_balances().await,
            E::Bybit => self.bybit_balances().await,
            E::Gate => self.gate_balances().await,
            E::Hyperliquid => self.hl_balances().await,
            E::Coinbase => self.coinbase_balances().await,
            E::Kraken => self.kraken_balances().await,
            E::CoinbaseInt => self.coinbase_int_balances().await,
            E::KrakenFutures => self.kraken_futures_balances().await,
            E::Exness => self.exness_balances().await,
            E::Bitget | E::None if self.unified() => self.uta_balances().await,
            E::Bitget | E::None => self.bitget_balances().await,
        }
    }

    /// What `orders` (open ones and history together) tell of the order sent as
    /// `client_id` whose answer never came. Not Go's: it compares the ids as
    /// they are, finds nothing on Hyperliquid and Exness, and sends again.
    pub fn fate_of(&self, client_id: &str, orders: &[Order]) -> OrderFate {
        // Hyperliquid's rows carry the id it was given, derived from ours.
        let cloid = (self.cfg.exchange == Exchange::Hyperliquid).then(|| crate::hyperliquid::hl_cloid(client_id)).flatten();
        let ours = |o: &Order| {
            !o.client_id.is_empty()
                && (o.client_id == client_id || cloid.as_ref().is_some_and(|c| c.eq_ignore_ascii_case(&o.client_id)))
        };
        if client_id.is_empty() {
            OrderFate::CannotTell
        } else if orders.iter().any(ours) {
            OrderFate::Found
        } else if self.cfg.exchange == Exchange::Exness {
            OrderFate::CannotTell // its rows name no client id
        } else {
            OrderFate::Absent
        }
    }

    /// A blank symbol means every instrument the venue will return.
    pub async fn orders(&self, symbol: &str, history: bool) -> Result<Vec<Order>> {
        use Exchange as E;
        if !symbol.is_empty() {
            self.validate_symbol(symbol)?;
        }
        match self.cfg.exchange {
            E::Binance => self.binance_orders(symbol, history).await,
            E::OKX => self.okx_orders(symbol, history).await,
            E::Bybit => self.bybit_orders(symbol, history).await,
            E::Gate => self.gate_orders(symbol, history).await,
            E::Hyperliquid => self.hl_orders(symbol, history).await,
            E::Coinbase => self.coinbase_orders(symbol, history).await,
            E::Kraken => self.kraken_orders(symbol, history).await,
            E::CoinbaseInt => self.coinbase_int_orders(symbol, history).await,
            E::KrakenFutures => self.kraken_futures_orders(symbol, history).await,
            E::Exness => self.exness_orders(symbol, history).await,
            E::Bitget | E::None if self.unified() => self.uta_orders(symbol, history).await,
            E::Bitget | E::None => self.bitget_orders(symbol, history).await,
        }
    }

    pub async fn positions(&self, symbol: &str) -> Result<Vec<Position>> {
        use Exchange as E;
        if self.cfg.market == Market::Spot {
            return Ok(Vec::new());
        }
        if !symbol.is_empty() {
            self.validate_symbol(symbol)?;
        }
        match self.cfg.exchange {
            E::Binance => self.binance_positions(symbol).await,
            E::OKX => self.okx_positions(symbol).await,
            E::Bybit => self.bybit_positions(symbol).await,
            E::Gate => self.gate_positions(symbol).await,
            E::Hyperliquid => self.hl_positions(symbol).await,
            E::Coinbase => self.coinbase_positions(symbol).await,
            E::Kraken => self.kraken_positions(symbol).await,
            E::CoinbaseInt => self.coinbase_int_positions(symbol).await,
            E::KrakenFutures => self.kraken_futures_positions(symbol).await,
            E::Exness => self.exness_positions(symbol).await,
            E::Bitget | E::None if self.unified() => self.uta_positions(symbol).await,
            E::Bitget | E::None => self.bitget_positions(symbol).await,
        }
    }

    pub async fn cancel(&self, o: &Order) -> Result<()> {
        use Exchange as E;
        self.validate_symbol(&o.symbol)?;
        if o.id.is_empty() && o.client_id.is_empty() {
            bail!("Order ID or client ID is required");
        }
        if o.id.len() > 100 || o.client_id.len() > 100 {
            bail!("Invalid order ID");
        }
        match self.cfg.exchange {
            E::Binance => self.binance_cancel(o).await,
            E::OKX => self.okx_cancel(o).await,
            E::Bybit => self.bybit_cancel(o).await,
            E::Gate => self.gate_cancel(o).await,
            E::Hyperliquid => self.hl_cancel(o).await,
            E::Coinbase => self.coinbase_cancel(o).await,
            E::Kraken => self.kraken_cancel(o).await,
            E::CoinbaseInt => self.coinbase_int_cancel(o).await,
            E::KrakenFutures => self.kraken_futures_cancel(o).await,
            E::Exness => self.exness_cancel(o).await,
            E::Bitget | E::None if self.unified() => self.uta_cancel(o).await,
            E::Bitget | E::None => self.bitget_cancel(o).await,
        }
    }
}

/// The timestamp shapes the adapters use: integer or fractional epoch seconds
/// (Gate), epoch milliseconds, and RFC3339. Values below 1e11 are seconds;
/// current millisecond timestamps are above 1e12.
pub fn parse_order_time(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(ms) = s.parse::<i64>()
        && ms > 0
    {
        return if ms < 100_000_000_000 {
            Utc.timestamp_opt(ms, 0).single()
        } else {
            Utc.timestamp_millis_opt(ms).single()
        };
    }
    if let Ok(f) = s.parse::<f64>()
        && f > 0.0
    {
        return if f < 1e11 {
            let sec = f as i64;
            let ns = (((f - sec as f64) * 1e9) as i64).clamp(0, 999_999_999);
            Utc.timestamp_opt(sec, ns as u32).single()
        } else {
            Utc.timestamp_millis_opt(f as i64).single()
        };
    }
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

fn local_text(raw: &str, layout: &str) -> String {
    if raw.is_empty() {
        return "—".into();
    }
    match parse_order_time(raw) {
        Some(t) => t.with_timezone(&Local).format(layout).to_string(),
        None => raw.into(),
    }
}

/// An exchange timestamp as a local date-time; "—" when absent, so the history
/// table stays aligned.
pub fn order_time_text(raw: &str) -> String {
    local_text(raw, "%Y-%m-%d %H:%M:%S")
}

/// Month-day and time without the year, for tight table columns.
pub fn order_time_compact(raw: &str) -> String {
    local_text(raw, "%m-%d %H:%M:%S")
}

/// Epoch milliseconds to sort fills by; unparseable or missing timestamps are 0.
pub fn order_time_value(raw: &str) -> i64 {
    parse_order_time(raw).map_or(0, |t| t.timestamp_millis())
}

/// The price shown in the order tables. Market orders carry no limit price on
/// the wire; the number a reader wants is the actual average fill, which every
/// adapter keeps in `avg_price`.
pub fn display_price(o: &Order) -> String {
    if positive(&o.price) {
        o.price.clone()
    } else if positive(&o.avg_price) {
        o.avg_price.clone()
    } else {
        String::new()
    }
}

/// Every exchange future must be able to run on a tokio worker.
#[allow(dead_code)]
fn futures_are_send(c: &Client, p: &Position, o: &Order) {
    fn send<T: Send>(_: T) {}
    send(c.place(OrderRequest::default()));
    send(c.close(p));
    send(c.protect(p, "", ""));
    send(c.balances());
    send(c.orders("", false));
    send(c.positions(""));
    send(c.cancel(o));
    send(c.place_entry(OrderRequest::default(), "", ""));
    send(c.replace_protection(p, &[], "", ""));
    send(c.account_leverages(""));
    send(c.position_mode());
    send(c.mark_price(""));
}
