//! Twelve Data, with the user's key (twelvedata.go).
//!
//! Twelve Data is read through its REST API with the user's own API key (#136):
//! the currency pairs, with deeper history than Yahoo's, and the markets Yahoo
//! has late, as the key's plan has them: Europe's exchanges, Tokyo's, Seoul's
//! and B3's. Without a key nothing asks it. https://twelvedata.com/docs

use std::{any::Any, collections::HashMap, time::Duration};

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use rb_net::{Http, Request};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    binance::{Symbol, Ticker},
    europe::{EU_EXCHANGES, eu_by_prefix},
    feed::*,
    instrument::{Instrument, instrument_of},
    interval::{Grouping, grouping_of},
    market::{Bar, query, status_line, null_default},
};

/// Reads Twelve Data.
#[derive(Debug, Clone, Default)]
pub struct TwelveData {
    pub http: Http,
    /// "" for Twelve Data's own.
    pub base: String,
    /// The user's API key.
    pub key: String,
    /// How often Stream asks; 0 for 15 seconds.
    pub every: Duration,
}

const TWELVE_BASE: &str = "https://api.twelvedata.com";

/// Twelve Data's refusals, which Go's `ErrTwelveKey`, `ErrTwelveCredits` and
/// `ErrTwelvePlan` stand for; a caller tells them apart with `downcast_ref`.
/// `NoData` is an answer of no bars, which the series reads as none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TwelveError {
    #[error("Twelve Data 不认这个 API Key，到「设置 › 数据源」里检查一下")]
    Key,
    #[error("Twelve Data 的 API 额度用完了，等一会儿再看，或换更高的套餐")]
    Credits,
    #[error("你的 Twelve Data 套餐没有这个品种，换更高的套餐或关掉「优先用于外汇与延迟市场」")]
    Plan,
    #[error("twelve data: no data")]
    NoData,
}

/// The exchanges beyond Europe's whose markets Twelve Data has, by OpenBar's
/// prefix.
const TWELVE_MICS: [(&str, &str); 3] = [("TSE", "XJPX"), ("KRX", "XKRX"), ("BMFBOVESPA", "BVMF")];

/// Twelve Data's bar sizes, by OpenBar's keys.
const TWELVE_INTERVALS: [(&str, &str); 12] = [
    ("1m", "1min"),
    ("5m", "5min"),
    ("15m", "15min"),
    ("30m", "30min"),
    ("45m", "45min"),
    ("1h", "1h"),
    ("2h", "2h"),
    ("4h", "4h"),
    ("8h", "8h"),
    ("1d", "1day"),
    ("1w", "1week"),
    ("1M", "1month"),
];

fn twelve_interval(key: &str) -> Option<&'static str> {
    TWELVE_INTERVALS.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Twelve Data's symbol and MIC for `id`: a share's symbol with its exchange's
/// MIC (SAP, XETR; BT.A, XLON), a currency pair alone (EUR/USD). `None` for a
/// market it is not asked for: the CME's futures, the indices, and the US,
/// Indian and Chinese markets, which come as they trade already.
pub fn twelve_symbol(id: &str) -> Option<(String, String)> {
    let in_ = instrument_of(id)?;
    if in_.future || in_.index {
        return None;
    }
    if in_.fx {
        let pair = id.strip_prefix("FX:").unwrap_or(id);
        return Some((format!("{}/{}", pair.get(..3)?, pair.get(3..)?), String::new()));
    }
    let (prefix, code) = id.split_once(':').unwrap_or((id, ""));
    if let Some(e) = eu_by_prefix(prefix) {
        return Some((code.replace('-', "."), e.mic.to_owned()));
    }
    let mic = TWELVE_MICS.iter().find(|(p, _)| *p == prefix).map(|(_, m)| *m)?;
    Some((code.to_owned(), mic.to_owned()))
}

/// Whether Twelve Data, with a key, is asked for id's bars and prices: the
/// currency pairs and the markets Yahoo has late.
pub fn twelve_serves(id: &str) -> bool {
    twelve_symbol(id).is_some()
}

/// OpenBar's prefixes by the MICs Twelve Data's search gives, the US
/// exchanges' among them.
fn twelve_prefix(mic: &str) -> Option<&'static str> {
    const US: [&str; 8] = ["XNGS", "XNAS", "XNMS", "XNCM", "XNYS", "ARCX", "BATS", "XASE"];
    if US.contains(&mic) {
        return Some("US");
    }
    if let Some(e) = EU_EXCHANGES.iter().find(|e| e.mic == mic) {
        return Some(e.prefix);
    }
    TWELVE_MICS.iter().find(|(_, m)| *m == mic).map(|(p, _)| *p)
}

fn pair(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_owned(), v.into())
}

/// Sets `k` to `v`, replacing what it held, as Go's `url.Values.Set` does.
fn set(q: &mut Vec<(String, String)>, k: &str, v: impl Into<String>) {
    q.retain(|(a, _)| a != k);
    q.push(pair(k, v));
}

fn ticker_of(id: &str, q: &TwelveQuote) -> Option<Ticker> {
    let last = q.close.parse::<f64>().ok()?;
    let open = q.previous_close.parse::<f64>().ok()?;
    Some(Ticker { symbol: id.to_owned(), last, open, ..Default::default() })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TwelveQuote {
    #[serde(deserialize_with = "null_default")]
    close: String,
    #[serde(deserialize_with = "null_default")]
    previous_close: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TwelveValue {
    #[serde(deserialize_with = "null_default")]
    datetime: String,
    #[serde(deserialize_with = "null_default")]
    open: String,
    #[serde(deserialize_with = "null_default")]
    high: String,
    #[serde(deserialize_with = "null_default")]
    low: String,
    #[serde(deserialize_with = "null_default")]
    close: String,
    #[serde(deserialize_with = "null_default")]
    volume: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TwelveSeries {
    #[serde(deserialize_with = "null_default")]
    values: Vec<TwelveValue>,
}

/// Twelve Data's error body, and the code a 200 may carry.
#[derive(Deserialize, Default)]
#[serde(default)]
struct TwelveStatus {
    #[serde(deserialize_with = "null_default")]
    status: String,
    #[serde(deserialize_with = "null_default")]
    code: i64,
    #[serde(deserialize_with = "null_default")]
    message: String,
}

/// What `/api_usage` says of a key: its plan, and the credits used of it this
/// minute and today.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TwelveUsage {
    #[serde(rename = "plan_category", deserialize_with = "null_default")]
    pub plan: String,
    #[serde(rename = "current_usage", deserialize_with = "null_default")]
    pub used: i64,
    #[serde(rename = "plan_limit", deserialize_with = "null_default")]
    pub limit: i64,
    #[serde(rename = "daily_usage", deserialize_with = "null_default")]
    pub used_today: i64,
    #[serde(rename = "plan_daily_limit", deserialize_with = "null_default")]
    pub day_limit: i64,
}

/// Reads a number as Go's `strconv.ParseFloat` does for a bar, an empty field
/// as 0.
fn bar_num(s: &str) -> f64 {
    if s.is_empty() { 0.0 } else { s.parse().unwrap_or(0.0) }
}

impl TwelveData {
    fn base(&self) -> &str {
        if self.base.is_empty() { TWELVE_BASE } else { &self.base }
    }

    /// Asks Twelve Data for `path` with `q` and the key, and reads its answer.
    /// Its errors come in the body, with the HTTP status 200 or their own: 401
    /// a key it does not know, 403 a plan without the market, 429 the credits
    /// run out; 400 "No data is available" is no bars, not a failure.
    async fn call<T: DeserializeOwned>(&self, path: &str, mut q: Vec<(String, String)>) -> anyhow::Result<T> {
        let key = self.key.trim();
        if key.is_empty() {
            return Err(TwelveError::Key.into());
        }
        set(&mut q, "apikey", key);
        let pairs: Vec<(&str, &str)> = q.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let url = format!("{}{path}?{}", self.base(), query(&pairs));
        let res = self.http.send(Request::get(url)).await.map_err(|e| anyhow!("twelve data: {e}"))?;
        let mut body = res.body;
        body.truncate(32 << 20);
        let st: TwelveStatus = serde_json::from_slice(&body).unwrap_or_default();
        let mut code = st.code;
        if res.status != 200 && code == 0 {
            code = i64::from(res.status);
        }
        if st.status == "error" || code != 0 {
            return Err(match code {
                401 => TwelveError::Key.into(),
                403 => TwelveError::Plan.into(),
                404 if st.message.contains("plan") => TwelveError::Plan.into(),
                429 => TwelveError::Credits.into(),
                400 if st.message.contains("No data") => TwelveError::NoData.into(),
                _ => {
                    let text = if st.message.is_empty() { status_line(res.status) } else { st.message };
                    anyhow!("twelve data {code}: {text}")
                }
            });
        }
        Ok(serde_json::from_slice(&body)?)
    }

    /// Asks /time_series for up to `size` bars of `iv` opening at or before
    /// `end` (Unix ms, 0 for now), oldest first.
    async fn series(&self, in_: &Instrument, iv: &str, end: i64, size: usize) -> anyhow::Result<Vec<Bar>> {
        let (sym, mic) = twelve_symbol(&in_.id).ok_or_else(|| anyhow!("twelve data: no market {}", rb_lang::go::quote(&in_.id)))?;
        let mut q = vec![
            pair("symbol", sym),
            pair("interval", twelve_interval(iv).unwrap_or_default()),
            pair("outputsize", size.clamp(1, 5000).to_string()),
            pair("timezone", "UTC"),
        ];
        if !mic.is_empty() {
            q.push(pair("mic_code", mic));
        }
        if end > 0 {
            // A second on, whether Twelve Data's end is inclusive or not.
            let at = DateTime::<Utc>::from_timestamp_millis(end + 1000).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string());
            q.push(pair("end_date", at.unwrap_or_default()));
        }
        let r: TwelveSeries = match self.call("/time_series", q).await {
            Ok(r) => r,
            Err(e) => {
                if matches!(e.downcast_ref::<TwelveError>(), Some(TwelveError::NoData)) {
                    return Ok(Vec::new());
                }
                if e.downcast_ref::<TwelveError>().is_some() {
                    return Err(e);
                }
                return Err(anyhow!("{e} ({})", in_.code));
            }
        };
        let mut bars = Vec::with_capacity(r.values.len());
        for v in r.values {
            let t = in_.twelve_time(&v.datetime).with_context(|| format!("twelve data {}", in_.code))?;
            let b = Bar { t, o: bar_num(&v.open), h: bar_num(&v.high), l: bar_num(&v.low), c: bar_num(&v.close), v: bar_num(&v.volume), buy: 0.0 };
            if end > 0 && b.t > end {
                continue;
            }
            bars.push(b);
        }
        bars.sort_by_key(|b| b.t);
        bars.dedup_by_key(|b| b.t);
        Ok(bars)
    }

    /// The bars Twelve Data has no size of are made of the longest of its sizes
    /// dividing them, from midnight on the market's clock. `None` where it has
    /// the size itself.
    fn grouping(&self, in_: &Instrument, interval: &str) -> anyhow::Result<Option<Grouping>> {
        if twelve_interval(interval).is_some() {
            return Ok(None);
        }
        let keys: Vec<&str> = TWELVE_INTERVALS.iter().map(|(k, _)| *k).collect();
        let (g, ok) = grouping_of(interval, &keys, in_.clock()).map_err(|e| anyhow!("twelve data: {e}"))?;
        Ok(ok.then_some(g))
    }

    /// The instrument for `symbol` if Twelve Data is asked for it.
    fn served(symbol: &str) -> anyhow::Result<Instrument> {
        match instrument_of(symbol) {
            Some(i) if twelve_serves(symbol) => Ok(i),
            _ => bail!("twelve data: no market {}", rb_lang::go::quote(symbol)),
        }
    }

    /// The usage of the key, which spends no credits: the settings' test of a key.
    pub async fn usage(&self) -> anyhow::Result<TwelveUsage> {
        self.call("/api_usage", Vec::new()).await
    }
}

impl Instrument {
    /// The time a bar of Twelve Data's day opens: its exchange's open on its
    /// clock, as Yahoo's days do (a pair's at midnight in London).
    fn twelve_time(&self, s: &str) -> anyhow::Result<i64> {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
            return Ok(t.and_utc().timestamp_millis());
        }
        let d = NaiveDate::parse_from_str(s, "%Y-%m-%d")?;
        let midnight = d.and_hms_opt(0, 0, 0).context("twelve data: no midnight")?;
        let at = self.clock().from_local_datetime(&midnight).earliest().context("twelve data: no midnight")?;
        Ok(at.timestamp_millis() + self.opens.as_millis() as i64)
    }
}

#[async_trait]
impl Feed for TwelveData {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let in_ = Self::served(symbol)?;
        if let Some(g) = self.grouping(&in_, interval)? {
            return g.klines(self, symbol, end, limit, 5000).await;
        }
        self.series(&in_, interval, end, limit).await
    }

    /// Asks for the two newest bars every `every`, as Twelve Data has no stream
    /// for a REST key, until an answer fails.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let in_ = Self::served(symbol)?;
        if let Some(g) = self.grouping(&in_, interval)? {
            return g.stream(self, symbol, f).await;
        }
        let every = if self.every.is_zero() { Duration::from_secs(15) } else { self.every };
        loop {
            let got = self.series(&in_, interval, 0, 2).await?;
            let now = Utc::now().timestamp_millis();
            for b in got {
                f(b, false, now);
            }
            tokio::time::sleep(every).await;
        }
    }

    /// The markets of `names` as OpenBar lists them, asking nothing.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        names
            .iter()
            .map(|n| {
                let in_ = Self::served(n)?;
                Ok(Symbol { name: in_.id, base: in_.code, tick: in_.tick, desc: in_.name, ..Default::default() })
            })
            .collect()
    }

    /// Passes on the prices of `symbols` once every four `every` (a minute by
    /// default), sparing the key's credits, until an answer fails.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let every = if self.every.is_zero() { Duration::from_secs(60) } else { self.every * 4 };
        loop {
            for t in self.quotes(symbols).await? {
                f(t);
            }
            tokio::time::sleep(every).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
    fn searcher(&self) -> Option<&dyn Searcher> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for TwelveData {
    /// The last prices of `ids` from /quote, each moving from the close before:
    /// the currency pairs in one request, a share a request, as each names its
    /// exchange.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut out = Vec::new();
        let mut failed: Option<anyhow::Error> = None;
        let mut pairs: Vec<String> = Vec::new();
        let mut by_pair: HashMap<String, String> = HashMap::new();
        for id in ids {
            let Some((sym, mic)) = twelve_symbol(id) else { continue };
            if mic.is_empty() {
                by_pair.insert(sym.clone(), id.clone());
                pairs.push(sym);
                continue;
            }
            match self.call::<TwelveQuote>("/quote", vec![pair("symbol", sym), pair("mic_code", mic)]).await {
                Ok(q) => out.extend(ticker_of(id, &q)),
                Err(e) => failed = Some(e),
            }
        }
        match pairs.len() {
            0 => {}
            1 => match self.call::<TwelveQuote>("/quote", vec![pair("symbol", &pairs[0])]).await {
                Ok(q) => out.extend(ticker_of(&by_pair[&pairs[0]], &q)),
                Err(e) => failed = Some(e),
            },
            _ => match self.call::<HashMap<String, TwelveQuote>>("/quote", vec![pair("symbol", pairs.join(","))]).await {
                Ok(qs) => {
                    for (sym, q) in qs {
                        let id = by_pair.get(&sym).cloned().unwrap_or_default();
                        if !id.is_empty()
                            && let Some(t) = ticker_of(&id, &q)
                        {
                            out.push(t);
                        }
                    }
                }
                Err(e) => failed = Some(e),
            },
        }
        if out.is_empty()
            && let Some(e) = failed
        {
            return Err(e);
        }
        out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        Ok(out)
    }
}

#[async_trait]
impl Searcher for TwelveData {
    /// The shares and funds `q` names among those Twelve Data has, on the
    /// exchanges OpenBar knows, by OpenBar's names.
    async fn search(&self, q: &str) -> anyhow::Result<Vec<Instrument>> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Hit {
            #[serde(deserialize_with = "null_default")]
            symbol: String,
            #[serde(rename = "instrument_name", deserialize_with = "null_default")]
            name: String,
            #[serde(deserialize_with = "null_default")]
            mic_code: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Hits {
            #[serde(deserialize_with = "null_default")]
            data: Vec<Hit>,
        }
        let r: Hits = self.call("/symbol_search", vec![pair("symbol", q), pair("outputsize", "30")]).await?;
        let mut out: Vec<Instrument> = Vec::new();
        for d in r.data {
            let Some(prefix) = twelve_prefix(&d.mic_code) else { continue };
            let mut code = d.symbol;
            if prefix != "US" {
                code = code.replace('.', "-"); // BT.A is Yahoo's BT-A
            }
            let Some(mut in_) = instrument_of(&format!("{prefix}:{code}")) else { continue };
            if out.iter().any(|o| o.id == in_.id) {
                continue;
            }
            if in_.name.is_empty() {
                in_.name = d.name;
            }
            out.push(in_);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{TimeZone, Utc};
    use chrono_tz::Europe::Berlin;
    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};

    use super::*;

    /// A fake of Twelve Data's REST API: its time series, newest first, up to
    /// end_date and outputsize; its quotes, search and usage; its errors in the
    /// body, as Twelve Data sends them.
    fn fake(series: Vec<(&'static str, Vec<Bar>)>) -> (TwelveData, Arc<Mutex<Vec<Request>>>) {
        let stub = Stub::new(move |r: &Request| Ok(answer(&series, r)));
        let seen = stub.seen();
        let td = TwelveData { http: Http::new(stub), base: "https://twelve.test".into(), key: "good".into(), every: Duration::ZERO };
        (td, seen)
    }

    fn answer(series: &[(&str, Vec<Bar>)], r: &Request) -> Response {
        let url = url::Url::parse(&r.url).unwrap();
        let path = url.path().to_owned();
        let q: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
        match get("apikey").as_str() {
            "good" => {}
            "spent" => return Response::ok(r#"{"code":429,"message":"You have run out of API credits for the current minute.","status":"error"}"#),
            "basic" => return Response::status(403, r#"{"code":403,"message":"This symbol is available starting with Pro plan","status":"error"}"#),
            _ => return Response::status(401, r#"{"code":401,"message":"**apikey** parameter is incorrect or not specified.","status":"error"}"#),
        }
        match path.as_str() {
            "/time_series" => time_series(series, &get),
            "/quote" => {
                let quote = |sym: &str| {
                    let (close, prev) = match sym {
                        "EUR/USD" => ("1.0850", "1.0800"),
                        "GBP/USD" => ("1.2700", "1.2750"),
                        "SAP" => ("242.5", "240"),
                        _ => ("", ""),
                    };
                    serde_json::json!({"symbol": sym, "close": close, "previous_close": prev})
                };
                let syms: Vec<String> = get("symbol").split(',').map(str::to_owned).collect();
                if syms.len() == 1 {
                    return Response::ok(quote(&syms[0]).to_string());
                }
                let all: serde_json::Map<String, serde_json::Value> = syms.iter().map(|s| (s.clone(), quote(s))).collect();
                Response::ok(serde_json::Value::Object(all).to_string())
            }
            "/symbol_search" => Response::ok(
                r#"{"data":[
                {"symbol":"SAP","instrument_name":"SAP SE","mic_code":"XETR"},
                {"symbol":"SAP","instrument_name":"SAP SE ADR","mic_code":"XNYS"},
                {"symbol":"BT.A","instrument_name":"BT Group plc","mic_code":"XLON"},
                {"symbol":"SAP","instrument_name":"SAP SE","mic_code":"XWBO"},
                {"symbol":"7203","instrument_name":"Toyota Motor Corp","mic_code":"XJPX"}],"status":"ok"}"#,
            ),
            "/api_usage" => Response::ok(
                r#"{"timestamp":"2026-12-19 09:00:00","current_usage":2,"plan_limit":8,"daily_usage":12,"plan_daily_limit":800,"plan_category":"basic"}"#,
            ),
            _ => Response::status(404, ""),
        }
    }

    fn time_series(series: &[(&str, Vec<Bar>)], get: &dyn Fn(&str) -> String) -> Response {
        let key = format!("{}/{}/{}", get("symbol"), get("mic_code"), get("interval"));
        let mut bars = series.iter().find(|(k, _)| *k == key).map(|(_, b)| b.clone()).unwrap_or_default();
        if get("timezone") != "UTC" {
            return Response::status(400, "times in UTC only");
        }
        let end = get("end_date");
        if !end.is_empty() {
            let end = NaiveDateTime::parse_from_str(&end, "%Y-%m-%d %H:%M:%S").unwrap().and_utc().timestamp_millis();
            bars.retain(|b| b.t <= end);
        }
        let size: usize = get("outputsize").parse().unwrap_or(0);
        let bars = &bars[bars.len().saturating_sub(size)..];
        if bars.is_empty() {
            return Response::status(400, r#"{"code":400,"message":"No data is available on the specified dates. Try setting different start/end dates.","status":"error"}"#);
        }
        let daily = get("interval").ends_with("day");
        let values: Vec<serde_json::Value> = bars
            .iter()
            .rev()
            .map(|b| {
                let at = DateTime::<Utc>::from_timestamp_millis(b.t).unwrap();
                let at = if daily { at.format("%Y-%m-%d").to_string() } else { at.format("%Y-%m-%d %H:%M:%S").to_string() };
                let mut v = serde_json::json!({"datetime": at, "open": b.o.to_string(), "high": b.h.to_string(), "low": b.l.to_string(), "close": b.c.to_string()});
                if b.v > 0.0 {
                    v["volume"] = b.v.to_string().into();
                }
                v
            })
            .collect();
        Response::ok(serde_json::json!({"meta": {"symbol": get("symbol")}, "values": values, "status": "ok"}).to_string())
    }

    /// Takes what the fake was asked so far, as (path, query).
    fn took(seen: &Arc<Mutex<Vec<Request>>>) -> Vec<(String, Vec<(String, String)>)> {
        seen.lock()
            .drain(..)
            .map(|r| {
                let u = url::Url::parse(&r.url).unwrap();
                (u.path().to_owned(), u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
            })
            .collect()
    }

    fn arg<'a>(q: &'a [(String, String)], k: &str) -> Option<&'a str> {
        q.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }

    fn hourly(n: usize) -> Vec<Bar> {
        let start = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap().timestamp_millis();
        (0..n)
            .map(|i| {
                let p = 1.08 + i as f64 / 1e4;
                Bar { t: start + i as i64 * 3_600_000, o: p, h: p + 0.001, l: p - 0.001, c: p + 0.0005, ..Default::default() }
            })
            .collect()
    }

    fn ms(y: i32, mo: u32, d: u32) -> i64 {
        Utc.with_ymd_and_hms(y, mo, d, 0, 0, 0).unwrap().timestamp_millis()
    }

    /// Twelve Data is asked for the currency pairs and the markets Yahoo has
    /// late, by its own names: EUR/USD; SAP on XETR, BT.A on XLON (#136).
    #[test]
    fn twelve_symbol_names() {
        let cases = [
            ("FX:EURUSD", "EUR/USD", ""),
            ("FX:USDJPY", "USD/JPY", ""),
            ("XETR:SAP", "SAP", "XETR"),
            ("EURONEXT:MC", "MC", "XPAR"),
            ("LSE:BT-A", "BT.A", "XLON"),
            ("SIX:NESN", "NESN", "XSWX"),
            ("MIL:RACE", "RACE", "XMIL"),
            ("BME:SAN", "SAN", "XMAD"),
            ("XAMS:ASML", "ASML", "XAMS"),
            ("BVB:TLV", "TLV", "XBSE"),
            ("TSE:7203", "7203", "XJPX"),
            ("KRX:000660", "000660", "XKRX"),
            ("BMFBOVESPA:PETR4", "PETR4", "BVMF"),
        ];
        for (id, sym, mic) in cases {
            assert_eq!(twelve_symbol(id), Some((sym.to_owned(), mic.to_owned())), "{id}");
        }
        for id in ["CME:NQ", "US:AAPL", "TVC:SPX", "CBOE:VIX", "SSE:600795", "NSE:RELIANCE", "SHFE:au", "BTCUSDT", "BTCUSDT.P"] {
            assert!(!twelve_serves(id), "Twelve Data asked for {id}");
        }
    }

    /// The newest bars, the page before a time, none before the first; bars of
    /// a size Twelve Data has not made of its own; a day opening at its
    /// exchange's open.
    #[tokio::test]
    async fn twelve_data_klines() {
        let hours = hourly(300);
        let mut minutes = hourly(9);
        for (i, b) in minutes.iter_mut().enumerate() {
            b.t = hours[0].t + i as i64 * 60_000;
        }
        let days = vec![
            Bar { t: ms(2026, 1, 13), o: 240.0, h: 243.0, l: 239.0, c: 242.0, v: 1e6, ..Default::default() },
            Bar { t: ms(2026, 1, 14), o: 242.0, h: 244.0, l: 241.0, c: 243.0, v: 2e6, ..Default::default() },
        ];
        let (td, seen) = fake(vec![("EUR/USD//1h", hours.clone()), ("EUR/USD//1min", minutes.clone()), ("SAP/XETR/1day", days)]);

        let got = td.klines("FX:EURUSD", "1h", 0, 10).await.unwrap();
        assert!(got.len() == 10 && got[9] == hours[299] && got[0] == hours[290], "newest: {got:?}");
        let (path, q) = took(&seen).remove(0);
        assert!(
            path == "/time_series" && arg(&q, "symbol") == Some("EUR/USD") && arg(&q, "interval") == Some("1h") && arg(&q, "outputsize") == Some("10") && arg(&q, "apikey") == Some("good") && arg(&q, "mic_code").is_none(),
            "asked {q:?}"
        );
        let got = td.klines("FX:EURUSD", "1h", hours[20].t, 5).await.unwrap();
        assert!(got.len() == 5 && got[4] == hours[20] && got[0] == hours[16], "up to bar 20: {got:?}");
        let got = td.klines("FX:EURUSD", "1h", hours[0].t - 1, 5).await.unwrap();
        assert!(got.is_empty(), "before the first: {got:?}");

        let threes = td.klines("FX:EURUSD", "3m", 0, 3).await.unwrap();
        assert!(threes.len() == 3 && threes[0].t == minutes[0].t && threes[0].c == minutes[2].c && threes[2].t == minutes[6].t, "3 minutes of 1: {threes:?}");

        seen.lock().clear();
        let sap = td.klines("XETR:SAP", "1d", 0, 5).await.unwrap();
        let open = Berlin.with_ymd_and_hms(2026, 1, 14, 9, 0, 0).unwrap().timestamp_millis();
        assert!(sap.len() == 2 && sap[1].t == open && sap[1].c == 243.0 && sap[1].v == 2e6, "SAP's days: {sap:?}");
        let (_, q) = took(&seen).remove(0);
        assert!(arg(&q, "symbol") == Some("SAP") && arg(&q, "mic_code") == Some("XETR") && arg(&q, "interval") == Some("1day"), "asked {q:?}");
    }

    /// A key Twelve Data does not know, one out of credits, one whose plan lacks
    /// the market: each says so; no key asks nothing.
    #[tokio::test]
    async fn twelve_data_errors() {
        let (mut td, seen) = fake(Vec::new());
        for (key, want) in [("wrong", TwelveError::Key), ("spent", TwelveError::Credits), ("basic", TwelveError::Plan)] {
            td.key = key.into();
            let err = td.klines("XETR:SAP", "1h", 0, 10).await.unwrap_err();
            assert_eq!(err.downcast_ref::<TwelveError>(), Some(&want), "key {key:?}: {err}");
        }
        seen.lock().clear();
        td.key = " ".into();
        let err = td.klines("FX:EURUSD", "1h", 0, 10).await.unwrap_err();
        assert_eq!(err.downcast_ref::<TwelveError>(), Some(&TwelveError::Key));
        assert!(took(&seen).is_empty());
        td.key = "good".into();
        assert!(td.klines("CME:NQ", "1h", 0, 10).await.is_err(), "bars of a market Twelve Data is not asked for");
    }

    /// Prices from /quote, moving from the close before: the pairs in one
    /// request, a share in its own with its MIC; the search's finds by OpenBar's
    /// names; a key's usage; the newest bar polled.
    #[tokio::test]
    async fn twelve_data_quotes_search_usage_stream() {
        let (td, seen) = fake(vec![("EUR/USD//1h", hourly(5))]);
        let got = td.quotes(&["FX:EURUSD".into(), "FX:GBPUSD".into(), "XETR:SAP".into(), "CME:NQ".into()]).await.unwrap();
        let want = vec![
            Ticker { symbol: "FX:EURUSD".into(), last: 1.085, open: 1.08, ..Default::default() },
            Ticker { symbol: "FX:GBPUSD".into(), last: 1.27, open: 1.275, ..Default::default() },
            Ticker { symbol: "XETR:SAP".into(), last: 242.5, open: 240.0, ..Default::default() },
        ];
        assert_eq!(got, want);
        let asked = took(&seen);
        assert!(asked.len() == 2 && arg(&asked[0].1, "mic_code") == Some("XETR") && arg(&asked[1].1, "symbol") == Some("EUR/USD,GBP/USD"), "asked {asked:?}");

        let found = td.search("sap").await.unwrap();
        let ids: Vec<&str> = found.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["XETR:SAP", "US:SAP", "LSE:BT-A", "TSE:7203"], "found {found:?}");
        assert!(found[2].name == "BT Group plc" && found[0].name == "思爱普");

        let u = td.usage().await.unwrap();
        assert_eq!(u, TwelveUsage { plan: "basic".into(), used: 2, limit: 8, used_today: 12, day_limit: 800 });
    }

    #[tokio::test]
    async fn twelve_data_stream_polls_newest() {
        let (mut td, _seen) = fake(vec![("EUR/USD//1h", hourly(5))]);
        td.every = Duration::from_millis(10);
        let newest = hourly(5)[4];
        let mut got: Vec<Bar> = Vec::new();
        let mut f = |b: Bar, _: bool, _: i64| got.push(b);
        // Stream never ends on its own: the timeout is what stops it.
        let _ = tokio::time::timeout(Duration::from_secs(5), td.stream("FX:EURUSD", "1h", &mut f)).await;
        assert!(got.contains(&newest), "the newest bar never streamed: {} bars", got.len());
    }

    #[test]
    fn nulls_read_as_zero() {
        let s: TwelveSeries = serde_json::from_str(r#"{"values":[{"datetime":"2026-12-01","volume":null}]}"#).unwrap();
        assert_eq!(s.values[0].volume, "");
        let u: TwelveUsage = serde_json::from_str(r#"{"plan_category":"basic","plan_daily_limit":null}"#).unwrap();
        assert_eq!((u.plan.as_str(), u.day_limit), ("basic", 0));
    }
}
