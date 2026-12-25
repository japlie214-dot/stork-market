//! biquote.io's CFDs and pairs (biquote.go).
//!
//! biquote.io's REST API, and its SignalR hub in `biquote_signalr`: an MT5
//! broker feed's mid prices of forex pairs, gold and the other metals, index,
//! energy and stock CFDs, and coins; OpenBar takes the forex pairs, the indices
//! and the commodities that quote, about 180 of them. No key, free, CORS open.
//!
//! A bar's volume is the ticks it took, its volume field being 0 on this feed.

use std::{any::Any, collections::HashMap, time::Duration};

use anyhow::{anyhow, bail};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use rb_net::Http;
use serde::Deserialize;

use crate::{
    binance::{Symbol, Ticker},
    feed::*,
    instrument::Instrument,
    interval::{Grouping, grouping_of},
    market::{Bar, get, path_escape, query, null_default},
    spot::spot_day,
};

/// Reads biquote.io's REST API and follows its SignalR hub.
#[derive(Debug, Clone, Default)]
pub struct Biquote {
    pub http: Http,
    /// The API's host, "" for biquote's; for the tests.
    pub base: String,
    /// How often Stream and Watch ask while the hub is down, 0 for five seconds.
    pub every: Duration,
}

pub(crate) const BIQUOTE_PREFIX: &str = "Biquote:";
/// What earlier builds wrote; still read, never written.
pub(crate) const BIQUOTE_OLD_PREFIX: &str = "BQ:";
const BIQUOTE_BASE: &str = "https://biquote.io";
/// Bars a request is asked for, more than its windows hold.
pub(crate) const BIQUOTE_PAGE: usize = 500;
/// How often the REST API is asked while the hub is down: a floor under a
/// dropped socket, not the feed. biquote asks not to be polled while its ticks
/// come, so nothing is asked then.
pub(crate) const BIQUOTE_REST: Duration = Duration::from_secs(5);

/// The kinds of market OpenBar offers from biquote: the forex pairs, the indices
/// and the commodities. Its coins and single stocks are left to the venues that
/// trade them proper.
const BIQUOTE_TYPES: [&str; 3] = ["Forex", "Index", "Commodity"];

/// The Turkish feeds that quote the same contracts again, with _HRM or _HKN on
/// the name: the same EURUSD twice is no use in a search.
const BIQUOTE_REPEATS: [&str; 2] = ["haremaltin", "hakandoviz"];

/// The bars biquote has; the others are made of these.
pub(crate) const BIQUOTE_LENGTHS: [&str; 7] = ["1m", "5m", "15m", "30m", "1h", "4h", "1d"];

/// Whether `name` is a multiple of the contract before it, as USTEC_X100 and
/// US30_X10 are: one index again at ten or a hundred times its move, no use in
/// a search beside the plain one.
fn biquote_levered(name: &str) -> bool {
    let Some(i) = name.rfind("_X") else { return false };
    if i == 0 || i + 2 == name.len() {
        return false;
    }
    name[i + 2..].bytes().all(|b| b.is_ascii_digit())
}

/// Whether OpenBar's name for a market is one of biquote's: "Biquote:XAUUSD", or
/// "BQ:XAUUSD" as earlier builds wrote it.
pub fn is_biquote(id: &str) -> bool {
    id.starts_with(BIQUOTE_PREFIX) || id.starts_with(BIQUOTE_OLD_PREFIX)
}

/// biquote's name for the market: "XAUUSD" for "Biquote:XAUUSD".
pub(crate) fn biquote_code(id: &str) -> anyhow::Result<String> {
    id.strip_prefix(BIQUOTE_PREFIX)
        .or_else(|| id.strip_prefix(BIQUOTE_OLD_PREFIX))
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("biquote: no market {}", rb_lang::go::quote(id)))
}

impl Biquote {
    pub(crate) fn base(&self) -> &str {
        if self.base.is_empty() { BIQUOTE_BASE } else { &self.base }
    }

    pub(crate) fn every_or(&self, defaults: Duration) -> Duration {
        if self.every.is_zero() { defaults } else { self.every }
    }

    /// Up to `limit` of `code`'s bars of `interval` opening at or before `end`
    /// (the newest when 0), oldest first.
    pub(crate) async fn ohlc(&self, code: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let limit = limit.to_string();
        let mut q = vec![("interval", interval), ("limit", limit.as_str())];
        let to = DateTime::<Utc>::from_timestamp_millis(end + 1).map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true)).unwrap_or_default();
        if end > 0 {
            q.push(("to", to.as_str()));
        }
        let url = format!("{}/api/{}/ohlc?{}", self.base(), path_escape(code), query(&q));
        let body = get(&self.http, &url).await.map_err(|e| anyhow!("biquote {code}: {e}"))?;
        parse_biquote_ohlc(&body).map_err(|e| anyhow!("biquote {code}: {e}"))
    }

    /// A metal's or an index CFD's days: biquote's own open at midnight UTC and
    /// it aligns no other way, so the days its hours still hold are cut at 18:00
    /// in New York, where its market opens, and the older ones stay as biquote
    /// has them, its hours not reaching back that far.
    async fn spot_days(&self, symbol: &str, g: &Grouping, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let recent = g.klines(self, symbol, end, limit, BIQUOTE_PAGE).await?;
        if recent.len() >= limit {
            return Ok(recent[recent.len() - limit..].to_vec());
        }
        let code = biquote_code(symbol)?;
        let mut old = self.ohlc(&code, "1d", end, limit + recent.len() + 1).await?;
        if let Some(first) = recent.first() {
            // biquote's own day bars open at midnight UTC and cover the calendar
            // day; a day of them is dropped once most of it lies in the first day
            // cut from the hours. Gold's first session from 23:00Z overlaps the
            // calendar day before it by one hour only, and that day is a trading
            // day of its own.
            let cut = first.t - 12 * 3_600_000;
            old.retain(|x| x.t <= cut);
        }
        let need = limit - recent.len();
        if old.len() > need {
            old = old[old.len() - need..].to_vec();
        }
        old.extend(recent);
        Ok(old)
    }
}

/// Reads the bars of an ohlc answer, oldest first. The newest is the one open,
/// and comes first in the answer.
fn parse_biquote_ohlc(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Candle {
        #[serde(deserialize_with = "null_default")]
        open_time: String,
        #[serde(deserialize_with = "null_default")]
        open: f64,
        #[serde(deserialize_with = "null_default")]
        high: f64,
        #[serde(deserialize_with = "null_default")]
        low: f64,
        #[serde(deserialize_with = "null_default")]
        close: f64,
        #[serde(deserialize_with = "null_default")]
        volume: f64,
        #[serde(deserialize_with = "null_default")]
        tick_volume: f64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Answer {
        #[serde(deserialize_with = "null_default")]
        bars: Vec<Candle>,
        #[serde(deserialize_with = "null_default")]
        message: String,
    }
    let r: Answer = serde_json::from_slice(body)?;
    if !r.message.is_empty() {
        bail!("{}", r.message);
    }
    let mut out = Vec::with_capacity(r.bars.len());
    for c in r.bars {
        let t = DateTime::parse_from_rfc3339(&c.open_time).map_err(|e| anyhow!("openTime {}: {e}", rb_lang::go::quote(&c.open_time)))?;
        // FX and CFD bars trade no size, only ticks.
        let v = if c.volume == 0.0 { c.tick_volume } else { c.volume };
        out.push(Bar { t: t.timestamp_millis(), o: c.open, h: c.high, l: c.low, c: c.close, v, buy: 0.0 });
    }
    out.sort_by_key(|b| b.t);
    Ok(out)
}

/// A market's latest tick: its mid price, the day so far and whether that day's
/// change is from the day's open.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct BiquoteTick {
    #[serde(deserialize_with = "null_default")]
    pub symbol: String,
    #[serde(deserialize_with = "null_default")]
    pub description: String,
    #[serde(deserialize_with = "null_default")]
    pub bid: f64,
    #[serde(deserialize_with = "null_default")]
    pub ask: f64,
    #[serde(deserialize_with = "null_default")]
    pub mid: f64,
    #[serde(deserialize_with = "null_default")]
    pub high: f64,
    #[serde(deserialize_with = "null_default")]
    pub low: f64,
    #[serde(deserialize_with = "null_default")]
    pub day_diff_percent: f64,
    #[serde(deserialize_with = "null_default")]
    pub market_state: String,
    #[serde(deserialize_with = "null_default")]
    pub timestamp: String,
}

impl BiquoteTick {
    pub(crate) fn price(&self) -> f64 {
        if self.mid > 0.0 { self.mid } else { (self.bid + self.ask) / 2.0 }
    }

    /// The market's state as OpenBar reads it: the mid price, and where the day
    /// began, from the change.
    pub(crate) fn ticker(&self) -> Ticker {
        let price = self.price();
        let mut out = Ticker { symbol: format!("{BIQUOTE_PREFIX}{}", self.symbol), last: price, ..Default::default() };
        if self.day_diff_percent != 0.0 {
            out.open = price / (1.0 + self.day_diff_percent / 100.0);
        }
        out
    }

    /// The tick's time in Unix ms, 0 when it came without one.
    pub(crate) fn at(&self) -> i64 {
        DateTime::parse_from_rfc3339(&self.timestamp).map_or(0, |t| t.timestamp_millis())
    }
}

/// What biquote tells of one market.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BiquoteSymbol {
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub description: String,
    #[serde(rename = "type", deserialize_with = "null_default")]
    pub kind: String,
    #[serde(deserialize_with = "null_default")]
    pub exchange: String,
    #[serde(deserialize_with = "null_default")]
    pub source: String,
    #[serde(deserialize_with = "null_default")]
    pub tick_size: f64,
}

fn parse_biquote_symbol(body: &[u8]) -> anyhow::Result<BiquoteSymbol> {
    let s: BiquoteSymbol = serde_json::from_slice(body)?;
    if s.name.is_empty() {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Message {
            message: String,
        }
        let m: Message = serde_json::from_slice(body).unwrap_or_default();
        let text = if m.message.is_empty() { String::from_utf8_lossy(body).into_owned() } else { m.message };
        bail!("no market: {}", text.chars().take(100).collect::<String>());
    }
    Ok(s)
}

/// Reads an /api/latest answer, which is the ticks by their name, into the
/// markets' day. An answer that does not parse is no ticks.
pub(crate) fn parse_biquote_latest(body: &[u8]) -> Vec<Ticker> {
    let Ok(r) = serde_json::from_slice::<HashMap<String, BiquoteTick>>(body) else { return Vec::new() };
    let mut out: Vec<Ticker> = r.values().filter(|t| !t.symbol.is_empty()).map(BiquoteTick::ticker).collect();
    out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    out
}

/// Asks for every market biquote has quoted in the last week, as JSON: about 730
/// of the 1,700 it lists, a name, a description and a step each.
pub async fn biquote_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    get(http, &format!("{BIQUOTE_BASE}/api/symbols?quotedWithinDays=7")).await
}

/// Reads biquote's markets as OpenBar's: "Biquote:XAUUSD", gold. Only the kinds
/// OpenBar offers (forex, indices, commodities) are kept, and neither the
/// Turkish feeds' repeats of the same contract nor the levered contracts that
/// quote an index again. The kinds are the venue's own words, by market.
pub fn parse_biquote_list(data: &[u8]) -> anyhow::Result<(Vec<Instrument>, HashMap<String, String>)> {
    let list: Vec<BiquoteSymbol> = serde_json::from_slice(data)?;
    let mut out = Vec::with_capacity(list.len());
    let mut kinds = HashMap::with_capacity(list.len());
    for s in list {
        if s.name.is_empty() || !BIQUOTE_TYPES.contains(&s.kind.as_str()) || BIQUOTE_REPEATS.contains(&s.source.as_str()) || biquote_levered(&s.name) {
            continue;
        }
        let id = format!("{BIQUOTE_PREFIX}{}", s.name);
        if !s.kind.is_empty() {
            kinds.insert(id.clone(), s.kind.clone());
        }
        out.push(Instrument { id, code: s.name, name: s.description, tick: s.tick_size, ..Default::default() });
    }
    Ok((out, kinds))
}

#[async_trait]
impl Feed for Biquote {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        if let Some(g) = spot_day(symbol)
            && interval == "1d"
        {
            return self.spot_days(symbol, &g, end, limit).await;
        }
        let (g, ok) = grouping_of(interval, &BIQUOTE_LENGTHS, chrono_tz::UTC)?;
        if ok {
            return g.klines(self, symbol, end, limit, BIQUOTE_PAGE).await;
        }
        let code = biquote_code(symbol)?;
        let bars = self.ohlc(&code, interval, end, limit).await?;
        Ok(bars[bars.len().saturating_sub(limit)..].to_vec())
    }

    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        crate::biquote_signalr::stream(self, symbol, interval, f).await
    }

    /// The markets' description and the step of their prices. One unknown name
    /// fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let code = biquote_code(n)?;
            let body = get(&self.http, &format!("{}/api/symbols/{}", self.base(), path_escape(&code))).await.map_err(|e| anyhow!("biquote symbols: {e}"))?;
            let s = parse_biquote_symbol(&body).map_err(|e| anyhow!("biquote {code}: {e}"))?;
            out.push(Symbol { name: format!("{BIQUOTE_PREFIX}{code}"), base: code, tick: s.tick_size, desc: s.description, ..Default::default() });
        }
        Ok(out)
    }

    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        crate::biquote_signalr::watch(self, symbols, f).await
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for Biquote {
    /// The markets' latest ticks in one request, the REST floor under the hub.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let codes = ids.iter().map(|s| biquote_code(s)).collect::<anyhow::Result<Vec<_>>>()?;
        let pairs: Vec<(&str, &str)> = codes.iter().map(|c| ("symbols", c.as_str())).collect();
        let body = get(&self.http, &format!("{}/api/latest?{}", self.base(), query(&pairs))).await.map_err(|e| anyhow!("biquote watch: {e}"))?;
        Ok(parse_biquote_latest(&body))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::TimeZone;
    use chrono_tz::America::New_York;
    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};
    use serde_json::{Value, json};

    use super::*;

    /// biquote's REST API as `f` answers it, by the URL's path and query.
    fn rest_api(f: impl Fn(&url::Url) -> Response + Send + Sync + 'static) -> Biquote {
        let stub = Stub::new(move |r: &Request| Ok(f(&url::Url::parse(&r.url).unwrap())));
        Biquote { http: Http::new(stub), base: "https://biquote.test".into(), every: Duration::ZERO }
    }

    fn arg(u: &url::Url, k: &str) -> String {
        u.query_pairs().find(|(a, _)| a == k).map(|(_, v)| v.into_owned()).unwrap_or_default()
    }

    fn rfc(ms: i64) -> String {
        DateTime::<Utc>::from_timestamp_millis(ms).unwrap().to_rfc3339_opts(SecondsFormat::Secs, true)
    }

    /// Serves bars of a fixed run, newest first as biquote does, so many every
    /// `ms`. Any interval asked for is answered with them.
    fn ohlc_answer(u: &url::Url, ms: i64, run: usize) -> Response {
        let limit: usize = arg(u, "limit").parse().unwrap_or(0);
        let mut to = Utc::now().timestamp_millis() + 60_000;
        let s = arg(u, "to");
        if !s.is_empty() {
            to = DateTime::parse_from_rfc3339(&s).unwrap().timestamp_millis();
        }
        let base = to - to.rem_euclid(ms);
        let bars: Vec<Value> = (0..run.min(limit))
            .map(|i| {
                let open = base - i as i64 * ms;
                let i = i as f64;
                json!({"openTime": rfc(open), "open": 100.0 + i, "high": 101.0 + i, "low": 99.0 + i, "close": 100.0 + i, "volume": 0, "tickVolume": 5.0 + i, "isOpen": i == 0.0})
            })
            .collect();
        Response::ok(json!({"symbol": "XAUUSD", "interval": arg(u, "interval"), "bars": bars}).to_string())
    }

    #[tokio::test]
    async fn biquote_bars() {
        let b = rest_api(|u| match u.path() {
            "/api/XAUUSD/ohlc" => ohlc_answer(u, 300_000, 20),
            _ => Response::status(404, ""),
        });
        let bars = b.klines("Biquote:XAUUSD", "5m", 0, 10).await.unwrap();
        assert!(bars.len() == 10 && bars[0].t < bars[9].t, "{} bars", bars.len());
        assert!(bars[9].h > bars[9].o && bars[9].v != 0.0, "the newest bar: {:?}", bars[9]);
        assert!(b.klines("XAUUSD", "5m", 0, 10).await.is_err(), "a market without the prefix was read");
    }

    #[tokio::test]
    async fn biquote_grouped_bars() {
        let b = rest_api(|u| match u.path() {
            "/api/XAUUSD/ohlc" => ohlc_answer(u, 60_000, 60),
            _ => Response::status(404, ""),
        });
        let bars = b.klines("Biquote:XAUUSD", "3m", 0, 6).await.unwrap();
        assert_eq!(bars.len(), 6);
        for (i, bar) in bars.iter().enumerate() {
            assert!(bar.t % 180_000 == 0 && (i >= 5 || bar.t < bars[i + 1].t), "bar {i}: {bar:?}");
        }
    }

    #[tokio::test]
    async fn biquote_symbols() {
        let b = rest_api(|u| match u.path() {
            "/api/symbols/XAUUSD" => Response::ok(r#"{"name":"XAUUSD","description":"Gold vs US Dollar","exchange":"OTC","type":"Commodity","digits":2,"tickSize":0.01}"#),
            "/api/symbols/UNKNOWN" => Response::status(404, r#"{"message":"No market 'UNKNOWN'"}"#),
            _ => Response::status(404, ""),
        });
        let syms = b.symbols(&["Biquote:XAUUSD".into()]).await.unwrap();
        assert!(syms.len() == 1 && syms[0].name == "Biquote:XAUUSD" && syms[0].tick == 0.01 && syms[0].desc == "Gold vs US Dollar", "{syms:?}");
        assert!(b.symbols(&["Biquote:UNKNOWN".into()]).await.is_err(), "an unknown market was found");
    }

    fn latest_board(u: &url::Url) -> Response {
        match u.path() {
            "/api/latest" => {
                let syms: Vec<String> = u.query_pairs().filter(|(k, _)| k == "symbols").map(|(_, v)| v.into_owned()).collect();
                assert_eq!(syms, ["EURUSD", "XAUUSD"], "symbols");
                Response::ok(
                    r#"{"EURUSD":{"symbol":"EURUSD","bid":1.08209,"ask":1.08215,"mid":1.08212,"dayDiffPercent":-0.3343},
                    "XAUUSD":{"symbol":"XAUUSD","bid":3658.755,"ask":3658.895,"mid":3658.825,"dayDiffPercent":1.7661}}"#,
                )
            }
            _ => Response::status(404, ""),
        }
    }

    #[tokio::test]
    async fn biquote_watch() {
        let mut b = rest_api(latest_board);
        b.every = Duration::from_millis(1);
        let got: Mutex<Vec<Ticker>> = Mutex::new(Vec::new());
        // Watch never ends on its own: the timeout stops it once the first ticks are in.
        let _ = tokio::time::timeout(Duration::from_secs(2), b.watch(&["Biquote:EURUSD".into(), "Biquote:XAUUSD".into()], &mut |t| got.lock().push(t))).await;
        let got = got.into_inner();
        assert!(got.len() >= 2, "{} ticks", got.len());
        let (eur, xau) = (&got[0], &got[1]);
        assert!(eur.symbol == "Biquote:EURUSD" && xau.symbol == "Biquote:XAUUSD", "{got:?}");
        assert!(eur.last == 1.08212 && eur.open != eur.last, "the euro: {eur:?}");
        let want = 3658.825 / (1.0 + 1.7661 / 100.0);
        assert!(xau.open == want && xau.last == 3658.825, "gold: {xau:?}, want the open {want}");
    }

    #[test]
    fn biquote_list_keeps_what_it_offers() {
        let data = br#"[{"name":"XAUUSD","description":"Gold vs US Dollar","type":"Commodity","tickSize":0.01,"hasData":true},
            {"name":"EURUSD","description":"Euro vs US Dollar","type":"Forex","tickSize":0.00001,"hasData":true},
            {"name":"USDHNL","description":"USD / HNL","type":"Forex","tickSize":0.0001,"hasData":false},
            {"name":"AAPLUSDT","description":"Apple","type":"Stock","tickSize":0.01,"hasData":true},
            {"name":"USDTRY_HRM","description":"USD / TRY","type":"Forex","tickSize":0.0001,"source":"haremaltin","hasData":true},
            {"name":"US30","description":"US Wall Street 30 Index","type":"Index","tickSize":0.01},
            {"name":"US30_X10","description":"US Wall Street 30 Index x10","type":"Index","tickSize":0.01},
            {"name":"USTEC_X100","description":"US Tech 100 x100","type":"Index","tickSize":0.01}]"#;
        let (list, kinds) = parse_biquote_list(data).unwrap();
        assert!(list.len() == 4, "{list:?}");
        assert!(list[0].id == "Biquote:XAUUSD" && list[0].code == "XAUUSD" && list[0].tick == 0.01 && is_biquote(&list[0].id), "{:?}", list[0]);
        assert!(kinds["Biquote:XAUUSD"] == "Commodity" && kinds["Biquote:EURUSD"] == "Forex", "kinds {kinds:?}");
        // USDHNL is kept although the venue streams no price for it this minute: a
        // weekend leaves every currency and index unflagged, and their bars still
        // come. A stock, a Turkish feed's repeat and a levered contract are left out.
        assert!(list.iter().all(|i| i.id != "Biquote:AAPLUSDT" && i.id != "Biquote:USDTRY_HRM"), "a stock or a repeat was kept: {list:?}");
        assert!(list.iter().all(|i| i.id != "Biquote:US30_X10" && i.id != "Biquote:USTEC_X100"), "a levered contract was kept: {list:?}");
        assert!(list[2].id == "Biquote:USDHNL" && list[3].id == "Biquote:US30", "currencies and indices without a price this minute were left out: {list:?}");
    }

    #[test]
    fn biquote_json_shape() {
        let tk: BiquoteTick = serde_json::from_str(r#"{"symbol":"XAUUSD","bid":1,"ask":2,"mid":1.5,"dayDiffPercent":0}"#).unwrap();
        assert_eq!(tk.price(), 1.5);
    }

    /// The old prefix still names a market: earlier builds wrote "BQ:".
    #[test]
    fn biquote_old_prefix() {
        assert!(is_biquote("BQ:XAUUSD"), "not biquote's");
        assert_eq!(biquote_code("BQ:XAUUSD").unwrap(), "XAUUSD");
    }

    /// A metal's days from biquote: the days its hours hold are cut at 18:00 in
    /// New York, where its market opens, and older days stay as biquote's own
    /// daily bars have them, at midnight UTC.
    #[tokio::test]
    async fn biquote_spot_days() {
        let mut hourly: Vec<Bar> = Vec::new();
        for i in 0..3 {
            let s = New_York.with_ymd_and_hms(2026, 12, 15 + i, 18, 0, 0).unwrap().timestamp_millis();
            let n = if i == 2 { 3 } else { 23 }; // a day still on
            for k in 0..n {
                hourly.push(Bar { t: s + k * 3_600_000, o: 10.0, h: 11.0, l: 9.0, c: 10.0, v: 1.0, ..Default::default() });
            }
        }
        let daily: Vec<Bar> = (8..=17)
            .map(|d| {
                let t = Utc.with_ymd_and_hms(2026, 12, d, 0, 0, 0).unwrap().timestamp_millis();
                let p = 100.0 + f64::from(d);
                Bar { t, o: p, h: p + 1.0, l: p - 1.0, c: p, v: 5.0, ..Default::default() }
            })
            .collect();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        let b = rest_api(move |u| {
            let is_hourly = arg(u, "interval") == "1h";
            log.lock().push(arg(u, "interval"));
            let src = if is_hourly { &hourly } else { &daily };
            let limit: usize = arg(u, "limit").parse().unwrap_or(0);
            let to = match arg(u, "to") {
                s if s.is_empty() => 0,
                s => DateTime::parse_from_rfc3339(&s).unwrap().timestamp_millis(),
            };
            let mut out: Vec<Value> = Vec::new();
            for bar in src.iter().rev() {
                if out.len() >= limit {
                    break;
                }
                if to > 0 && bar.t > to {
                    continue;
                }
                out.push(json!({"openTime": rfc(bar.t), "open": bar.o, "high": bar.h, "low": bar.l, "close": bar.c, "volume": 0, "tickVolume": bar.v}));
            }
            Response::ok(json!({"symbol": "XAUUSD", "bars": out}).to_string())
        });

        let bars = b.klines("Biquote:XAUUSD", "1d", 0, 10).await.unwrap();
        assert_eq!(bars.len(), 10, "days: {bars:?}");
        let ny = |d: u32| New_York.with_ymd_and_hms(2026, 12, d, 18, 0, 0).unwrap().timestamp_millis();
        let utc = |d: u32| Utc.with_ymd_and_hms(2026, 12, d, 0, 0, 0).unwrap().timestamp_millis();
        // The day before the hours stays: the session from 23:00Z on the 15th
        // overlaps it by one hour only.
        for (j, want) in [(0, utc(9)), (6, utc(15)), (7, ny(15)), (8, ny(16)), (9, ny(17))] {
            assert_eq!(bars[j].t, want, "day {j} opens at {}", bars[j].t);
        }
        assert!(bars[6].v == 5.0 && bars[7].v == 23.0 && bars[8].v == 23.0 && bars[9].v == 3.0 && bars[9].h == 11.0, "the days' bars: {:?}", &bars[6..]);

        // Paging back past the hours biquote keeps: its own days, untouched.
        let old = b.klines("Biquote:XAUUSD", "1d", utc(12), 3).await.unwrap();
        assert!(old.len() == 3 && old[2].t == utc(12) && old[2].v == 5.0, "paged back: {old:?}");

        // A currency pair's days are biquote's own, at midnight UTC.
        asked.lock().clear();
        let fx = b.klines("Biquote:EURUSD", "1d", 0, 5).await.unwrap();
        assert!(fx.len() == 5 && fx[4].t == utc(17) && *asked.lock() == ["1d"], "EURUSD days: {fx:?}, asked {:?}", asked.lock());
    }

    // Go reads a null as the zero value: one must not lose the whole answer.
    #[test]
    fn nulls_read_as_zero() {
        let list = br#"[{"name":"EURUSD","description":null,"type":"Forex","exchange":null,"source":null,"tickSize":null}]"#;
        assert_eq!(parse_biquote_list(list).unwrap().0.len(), 1);
        let latest = br#"{"EURUSD":{"symbol":"EURUSD","mid":1.1,"dayDiffPercent":null,"marketState":null,"high":null}}"#;
        assert_eq!(parse_biquote_latest(latest).len(), 1);
    }
}
