//! Signs requests to Exness's Trader API 1.0.2 and finds the account's Access
//! Point, for the market data (`rb-market`) and the trading (`rb-trading`)
//! that both read the one account.
//!
//! Every request carries six headers: EXN-API-KEY, EXN-IDEMPOTENCY-KEY,
//! EXN-TIMESTAMP, EXN-SIGN-VERSION (1), EXN-DATA, a base64url JSON payload of
//! the key, the idempotency key, the time, the version, the method, the path
//! with its query and the body's SHA-256, and EXN-SIGN, the payload's Ed25519
//! signature. Reads send an empty idempotency key; writes a fresh one.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::pkcs8::PrivateKeyInfoRef;
use ed25519_dalek::{Signer, SigningKey};
use parking_lot::Mutex;
use rb_lang::t;
use rb_net::{Http, NetError, Request, Ws, WsConn, WsMsg};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(any(test, feature = "test-util"))]
pub mod exnesstest;

/// An Exness trading account's: the Gateway host Key Management shows, the
/// account's number, the API key and its signing key (Exness's 128 hex
/// digits, or a PKCS#8 PEM Ed25519 key).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    pub gateway: String,
    pub account_id: String,
    pub api_key: String,
    pub secret: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("gateway", &self.gateway)
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

/// An http or https URL with a host, spelled out: the URL standard would
/// otherwise repair "https:host" and "https:///host".
fn is_web_address(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !host.is_empty()
        && !host.contains([' ', '\\'])
        && url::Url::parse(s).is_ok()
}

impl Credentials {
    /// Whether every field is filled in.
    pub fn ready(&self) -> bool {
        [&self.gateway, &self.account_id, &self.api_key, &self.secret].iter().all(|f| !f.trim().is_empty())
    }

    /// Tells what is wrong with the credentials, as the user can fix it.
    pub fn validate(&self) -> Result<()> {
        if !self.ready() {
            return Err(anyhow!(t("Exness 需要 Gateway 地址、账户 ID、API Key 和签名私钥")));
        }
        let account = self.account_id.trim();
        if !account.bytes().all(|b| b.is_ascii_digit()) || account.parse::<u64>().is_err() {
            return Err(anyhow!(t("Exness 账户 ID 应为纯数字")));
        }
        if !is_web_address(self.gateway.trim()) {
            return Err(anyhow!(t("Exness Gateway 地址应为 https:// 开头的网址")));
        }
        parse_key(&self.secret)?;
        Ok(())
    }
}

/// Reads the signing key: the 128 hex digits Exness generates (the Ed25519
/// seed, then the public key), or an unencrypted PKCS#8 PEM.
pub fn parse_key(secret: &str) -> Result<SigningKey> {
    let s = secret.trim();
    if s.contains("-----BEGIN") {
        return parse_pem(s);
    }
    let raw: [u8; 64] = hex::decode(s)
        .ok()
        .and_then(|raw| raw.try_into().ok())
        .ok_or_else(|| anyhow!(t("Exness 私钥应为 128 位十六进制或 PKCS#8 PEM")))?;
    let mut seed = [0; 32];
    seed.copy_from_slice(&raw[..32]);
    let key = SigningKey::from_bytes(&seed);
    if key.verifying_key().as_bytes()[..] != raw[32..] {
        return Err(anyhow!(t("Exness 私钥的后 32 字节与公钥不符")));
    }
    Ok(key)
}

fn parse_pem(s: &str) -> Result<SigningKey> {
    let invalid = || anyhow!(t("Exness 私钥不是有效的 PEM"));
    let block = pem::parse(s).map_err(|_| invalid())?;
    let info = PrivateKeyInfoRef::try_from(block.contents()).map_err(|_| invalid())?;
    match info.algorithm.oid.to_string().as_str() {
        "1.3.101.112" => {}
        // The other kinds of key Go's x509 reads: RSA, ECDSA and X25519.
        "1.2.840.113549.1.1.1" | "1.2.840.10045.2.1" | "1.3.101.110" => {
            return Err(anyhow!(t("Exness 私钥必须是 Ed25519 密钥")));
        }
        _ => return Err(invalid()),
    }
    match info.private_key.as_bytes() {
        [0x04, 0x20, seed @ ..] => {
            Ok(SigningKey::from_bytes(seed.try_into().map_err(|_| invalid())?))
        }
        _ => Err(invalid()),
    }
}

/// JSON as Go's json.Marshal writes it, which escapes `<`, `>`, `&`, U+2028
/// and U+2029: the signature is over these very bytes. Those characters only
/// occur inside strings, so replacing them in the text is safe.
pub fn go_json<T: Serialize + ?Sized>(v: &T) -> serde_json::Result<Vec<u8>> {
    let mut s = serde_json::to_string(v)?;
    for (c, escaped) in
        [('<', "\\u003c"), ('>', "\\u003e"), ('&', "\\u0026"), ('\u{2028}', "\\u2028"), ('\u{2029}', "\\u2029")]
    {
        if s.contains(c) {
            s = s.replace(c, escaped);
        }
    }
    Ok(s.into_bytes())
}

/// What EXN-DATA carries, its fields in the order Exness documents.
#[derive(Serialize)]
struct Payload<'a> {
    api_key: &'a str,
    idempotency_key: &'a str,
    timestamp: i64,
    sign_version: i32,
    method: &'a str,
    path: &'a str,
    body_hash: &'a str,
}

/// The six signing headers of a request: `path` is its path and query exactly
/// as sent, `body` its bytes, `idem` "" for a read. EXN-IDEMPOTENCY-KEY is
/// sent even when empty, as reads must.
pub fn sign(
    key: &SigningKey,
    api_key: &str,
    idem: &str,
    method: &str,
    path: &str,
    body: &[u8],
    ts: i64,
) -> Vec<(String, String)> {
    let method = method.to_uppercase();
    let body_hash = B64.encode(Sha256::digest(body));
    let data = go_json(&Payload {
        api_key,
        idempotency_key: idem,
        timestamp: ts,
        sign_version: 1,
        method: &method,
        path,
        body_hash: &body_hash,
    })
    .expect("strings and integers serialize");
    [
        ("EXN-API-KEY", api_key.to_owned()),
        ("EXN-IDEMPOTENCY-KEY", idem.to_owned()),
        ("EXN-TIMESTAMP", ts.to_string()),
        ("EXN-SIGN-VERSION", "1".to_owned()),
        ("EXN-DATA", B64.encode(&data)),
        ("EXN-SIGN", B64.encode(key.sign(&data).to_bytes())),
    ]
    .map(|(n, v)| (n.to_owned(), v))
    .into()
}

/// A fresh key for a write: "ob-" and 24 hex digits, within the 5 to 128
/// characters of [A-Za-z0-9._~-] Exness takes.
pub fn idempotency_key() -> String {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).expect("the system's random source");
    format!("ob-{}", hex::encode(b))
}

const USER_AGENT: &str = "OpenBar";

/// The accounts' Access Points by Gateway, account and key: discovery is rate
/// limited, so each is asked for once a run.
static ACCESS_POINTS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// Unix milliseconds.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Makes signed requests for one account.
#[derive(Clone, Default)]
pub struct Client {
    pub http: Http,
    pub creds: Credentials,
    /// `None`: the system's clock.
    pub now: Option<Clock>,
}

impl Client {
    pub fn new(http: Http, creds: Credentials) -> Self {
        Self { http, creds, now: None }
    }

    fn now(&self) -> i64 {
        match &self.now {
            Some(now) => now(),
            None => SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64),
        }
    }

    fn key(&self) -> Result<SigningKey> {
        self.creds.validate()?;
        parse_key(&self.creds.secret)
    }

    /// The account's REST base URL, found through the Gateway the first time
    /// and kept.
    pub async fn access_point(&self) -> Result<String> {
        let gateway = self.creds.gateway.trim().trim_end_matches('/');
        let account = self.creds.account_id.trim();
        let cache_key = format!("{gateway}|{account}|{}", self.creds.api_key);
        if let Some(ap) = ACCESS_POINTS.lock().get(&cache_key) {
            return Ok(ap.clone());
        }
        let account: String = url::form_urlencoded::byte_serialize(account.as_bytes()).collect();
        let path = format!("/v1/trading/access-point?account_id={account}");
        let body = self.send(gateway, "GET", &path, None, "").await?;
        #[derive(Deserialize)]
        struct Got {
            #[serde(default)]
            access_point: Option<String>,
        }
        let ap = serde_json::from_slice::<Got>(&body)
            .ok()
            .and_then(|g| g.access_point)
            .filter(|ap| !ap.is_empty())
            .ok_or_else(|| anyhow!(t("Exness Gateway 没有返回 Access Point")))?;
        let ap = ap.trim_end_matches('/').to_owned();
        ACCESS_POINTS.lock().insert(cache_key, ap.clone());
        Ok(ap)
    }

    /// Sends a signed request to the account's Access Point (Go's `Do`):
    /// `path` holds the query, `body` is marshaled to JSON when given, `idem`
    /// is "" for a read. It answers the body of a 2xx reply, or an [`Error`].
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
        idem: &str,
    ) -> Result<Vec<u8>> {
        let ap = self.access_point().await?;
        let raw = body.map(go_json).transpose()?;
        self.send(&ap, method, path, raw, idem).await
    }

    /// The path of the account's own resource under `prefix`, as
    /// "/v1/trading/accounts/123/" + `rest`.
    pub fn account(&self, prefix: &str, rest: &str) -> String {
        format!("{prefix}/accounts/{}{rest}", path_escape(self.creds.account_id.trim()))
    }

    async fn send(
        &self,
        base: &str,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        idem: &str,
    ) -> Result<Vec<u8>> {
        let key = self.key()?;
        let mut req = Request::new(method, format!("{base}{path}"));
        let bytes = body.as_deref().unwrap_or_default();
        req.headers = sign(&key, &self.creds.api_key, idem, method, path, bytes, self.now());
        req = req.header("User-Agent", USER_AGENT);
        if let Some(body) = body {
            req = req.header("Content-Type", "application/json");
            req.body = body;
        }
        let res = self.http.send(req).await?;
        let mut data = res.body;
        data.truncate(8 << 20);
        if res.status / 100 != 2 {
            return Err(parse_error(res.status, &data).into());
        }
        Ok(data)
    }

    /// Opens a signed WebSocket to the account's Access Point at `path`.
    pub async fn dial(&self, path: &str) -> Result<Ws> {
        let key = self.key()?;
        let ap = self.access_point().await?;
        let base = match ap.strip_prefix("http://") {
            Some(rest) => format!("ws://{rest}"), // a test server
            None => {
                let rest = ap.strip_prefix("https").unwrap_or(&ap);
                format!("wss{}", rest.strip_prefix("http").unwrap_or(rest))
            }
        };
        let mut req = Request::get(format!("{base}{path}"));
        req.headers = sign(&key, &self.creds.api_key, "", "GET", path, &[], self.now());
        req = req.header("User-Agent", USER_AGENT);
        match self.http.ws(req).await {
            Ok(ws) => Ok(Box::new(Limited(ws))),
            Err(e) => Err(refusal(&e).map_or_else(|| e.into(), Into::into)),
        }
    }
}

/// The largest message a dialed socket takes.
const READ_LIMIT: usize = 1 << 20;

struct Limited(Ws);

#[async_trait]
impl WsConn for Limited {
    async fn send(&mut self, msg: WsMsg) -> rb_net::Result<()> {
        self.0.send(msg).await
    }
    async fn ping(&mut self) -> rb_net::Result<()> {
        self.0.ping().await
    }
    async fn recv(&mut self) -> rb_net::Result<WsMsg> {
        let msg = self.0.recv().await?;
        let len = match &msg {
            WsMsg::Text(s) => s.len(),
            WsMsg::Binary(b) => b.len(),
        };
        if len > READ_LIMIT {
            return Err(NetError::Io(format!("read limited at {} bytes", READ_LIMIT + 1)));
        }
        Ok(msg)
    }
}

/// The API's error in a refused handshake, which rb-net words as
/// "WebSocket refused: <status> <reason>: <body>".
fn refusal(e: &NetError) -> Option<Error> {
    let NetError::Bad(text) = e else { return None };
    let (status, body) = text.strip_prefix("WebSocket refused: ")?.split_once(": ")?;
    let status = status.split(' ').next()?.parse().ok()?;
    Some(parse_error(status, body.as_bytes()))
}

/// Go's url.PathEscape.
fn path_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~$&+=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// An Exness API error: its public code and name, and the HTTP status it came
/// with (0 for an asynchronous result or a WebSocket reply).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub code: i64,
    pub name: String,
    pub description: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut text = message(&self.name);
        if text.is_empty() {
            text = self.description.clone();
        }
        if text.is_empty() && self.status != 0 {
            text = status_text(self.status).to_owned();
        }
        if self.name.is_empty() {
            write!(f, "Exness HTTP {}: {text}", self.status)
        } else {
            write!(f, "Exness {} ({}): {text}", self.name, self.code)
        }
    }
}

impl std::error::Error for Error {}

/// Reads an error reply: {code, error_message, description}, or a page from
/// the network in front of the API.
fn parse_error(status: u16, data: &[u8]) -> Error {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Got {
        code: Option<i64>,
        error_code: Option<i64>,
        error_message: Option<String>,
        description: Option<String>,
    }
    // A JSON array would fill a struct by position here, as it must not.
    let object = data.trim_ascii_start().first() != Some(&b'[');
    match serde_json::from_slice::<Option<Got>>(data) {
        Ok(got) if object => {
            let got = got.unwrap_or_default();
            Error {
                status,
                code: got.code.unwrap_or(0).max(got.error_code.unwrap_or(0)),
                name: got.error_message.unwrap_or_default(),
                description: got.description.unwrap_or_default(),
            }
        }
        _ => {
            let text = String::from_utf8_lossy(data);
            let text = text.trim().as_bytes();
            let cut = &text[..text.len().min(200)];
            Error { status, description: String::from_utf8_lossy(cut).into_owned(), ..Error::default() }
        }
    }
}

/// Go's http.StatusText, for the statuses an API or the network in front of it
/// answers with.
fn status_text(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Request Entity Too Large",
        414 => "Request URI Too Long",
        415 => "Unsupported Media Type",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Entity",
        423 => "Locked",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        511 => "Network Authentication Required",
        _ => "",
    }
}

/// What a public error name means, in the language shown; "" for a name this
/// build does not know.
pub fn message(name: &str) -> String {
    MESSAGES.iter().find(|(n, _)| *n == name).map_or_else(String::new, |(_, m)| t(m))
}

/// The public error codes of exness-trading.yaml's PublicApiErrorCode, by name.
const MESSAGES: &[(&str, &str)] = &[
    ("SYSTEM_RATE_LIMIT", "交易平台限流，请稍后再试"),
    ("SYSTEM_TEMPORARY_UNAVAILABLE", "Exness 服务暂时不可用，请稍后再试"),
    ("SYSTEM_INTERNAL_ERROR", "Exness 内部错误，请稍后再试或联系 Exness 支持"),
    ("AUTH_INVALID_API_KEY", "API Key 无效、已过期或与账户不匹配"),
    ("AUTH_INVALID_SIGNATURE", "签名无效：请检查私钥是否与 API Key 对应、本机时间是否准确"),
    ("AUTH_PERMISSION_DENIED", "API Key 没有这个账户、来源 IP 或操作的权限"),
    ("ACCOUNT_NOT_FOUND", "找不到这个交易账户，请检查账户 ID"),
    ("ACCOUNT_DISABLED", "账户已停用交易"),
    ("ACCOUNT_CLOSE_ONLY", "账户处于只能平仓状态"),
    ("REQUEST_INVALID", "请求无效"),
    ("REQUEST_INVALID_PARAMETERS", "请求参数无效"),
    ("REQUEST_INVALID_PRICE", "价格无效或小数位超出品种精度"),
    ("REQUEST_INVALID_TIMEFRAME", "不支持的 K 线周期"),
    ("REQUEST_INVALID_TIME_RANGE", "K 线时间范围无效"),
    ("REQUEST_INVALID_COUNT", "K 线数量超出限制"),
    ("REQUEST_INVALID_LIMIT", "数量限制参数无效"),
    ("REQUEST_INVALID_CURSOR", "分页游标无效"),
    ("REQUEST_INVALID_PRICE_TYPE", "价格类型无效"),
    ("REQUEST_INVALID_FILTER_COMBINATION", "筛选条件不能这样组合"),
    ("REQUEST_UNSUPPORTED_MEDIA_TYPE", "请求格式不受支持"),
    ("REQUEST_METHOD_NOT_ALLOWED", "不允许的请求方法"),
    ("REQUEST_ORDER_NOT_FOUND", "订单不存在或已不能操作"),
    ("REQUEST_POSITION_NOT_FOUND", "持仓不存在或已平仓"),
    ("REQUEST_OPERATION_NOT_FOUND", "找不到这笔操作（操作状态只保留 24 小时）"),
    ("REQUEST_RATE_LIMIT", "请求太频繁，已超出 API 配额"),
    ("MARKET_INSTRUMENT_NOT_FOUND", "账户没有这个品种"),
    ("MARKET_TRADE_DISABLED", "这个品种暂停交易"),
    ("MARKET_CLOSE_ONLY", "这个品种只能平仓"),
    ("MARKET_SESSION_CLOSED", "品种不在交易时段"),
    ("MARKET_NO_QUOTES", "品种暂无报价"),
    ("TRADING_RULE_INVALID_VOLUME", "手数无效"),
    ("TRADING_RULE_VOLUME_TOO_SMALL", "手数低于品种最小手数"),
    ("TRADING_RULE_VOLUME_TOO_LARGE", "手数超过品种最大手数"),
    ("TRADING_RULE_INVALID_VOLUME_STEP", "手数不符合品种的手数步长"),
    ("TRADING_RULE_INVALID_REMAINING_VOLUME", "平仓后剩余手数无效"),
    ("TRADING_RULE_INVALID_PRICE_LEVELS", "价格、止损或止盈离现价太近或方向不对"),
    ("TRADING_RULE_INSUFFICIENT_MARGIN", "保证金不足"),
    ("TRADING_RULE_MARGIN_LEVEL_TOO_LOW", "保证金水平过低"),
    ("TRADING_RULE_OPERATION_RESTRICTED", "账户或品种限制了这项操作"),
    ("TRADING_RULE_TOO_MANY_PENDING_ORDERS", "挂单数量已达上限"),
    ("TRADING_RULE_TOO_MANY_OPEN_POSITIONS", "持仓数量已达上限"),
    ("EXECUTION_REQUOTE", "价格已变动（重新报价），请重试"),
    ("EXECUTION_REJECTED", "成交被拒绝"),
];
