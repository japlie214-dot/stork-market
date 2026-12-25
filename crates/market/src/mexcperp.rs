//! MEXC's perpetuals (mexcperp.go). They have an API of their own, its streams
//! in JSON. Its symbols part the coin from the money, BTC_USDT; OpenBar names
//! that one "MEXC:BTCUSDT.P". From mainland China it takes a proxy (the
//! system's).

use std::{any::Any, collections::HashMap, sync::LazyLock};

use anyhow::Context;
use async_trait::async_trait;
use parking_lot::Mutex;
use rb_net::Http;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker},
    exchange::{MEXC_LENGTHS, bar_length_of, code},
    feed::*,
    interval::grouping_of,
    market::{Bar, get, null_default, query, query_escape},
    mexc::MEXC_PREFIX,
    perp::Funding,
    ws::subscribe,
};

const MEXC_PERP_REST: &str = "https://contract.mexc.com/api/v1/contract";
const MEXC_PERP_WS: &str = "wss://contract.mexc.com/edge";

/// MEXC's USDT perpetuals.
#[derive(Debug, Clone, Default)]
pub struct MexcPerp {
    pub http: Http,
}

/// MEXC's symbol for a perpetual OpenBar names `id`.
pub(crate) fn mexc_contract(id: &str) -> String {
    let s = code(id);
    format!("{}_USDT", s.strip_suffix("USDT").unwrap_or(s))
}

pub(crate) fn mexc_perp_id(contract: &str) -> String {
    format!("{MEXC_PREFIX}{}.P", contract.replace('_', ""))
}

/// MEXC answers 200 with its own word: {"success": true, "data": ...}.
fn parse_mexc_perp<T: DeserializeOwned>(body: &[u8]) -> anyhow::Result<T> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Answer {
        success: bool,
        code: i64,
        #[serde(deserialize_with = "null_default")]
        message: String,
        data: Value,
    }
    let r: Answer = serde_json::from_slice(body)?;
    anyhow::ensure!(r.success, "{} {}", r.code, r.message);
    Ok(serde_json::from_value(r.data)?)
}

// A perpetual's volume counts contracts, each a fixed amount of the coin
// (0.0001 BTC): bars read it in the coin, as Binance's do. The amounts, once
// asked for, are kept for every MexcPerp.
static SIZES: LazyLock<Mutex<HashMap<String, f64>>> = LazyLock::new(Default::default);

#[derive(Deserialize, Default)]
#[serde(default)]
struct Detail {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(rename = "baseCoin", deserialize_with = "null_default")]
    base: String,
    #[serde(rename = "quoteCoin", deserialize_with = "null_default")]
    quote: String,
    #[serde(rename = "priceUnit", deserialize_with = "null_default")]
    tick: f64,
    #[serde(rename = "contractSize", deserialize_with = "null_default")]
    size: f64,
    #[serde(deserialize_with = "null_default")]
    state: i64,
}

/// Bars in columns, their times in seconds, the oldest first.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Columns {
    time: Vec<i64>,
    open: Vec<f64>,
    close: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    vol: Vec<f64>, // in contracts
}

impl Columns {
    fn bars(&self, size: f64) -> anyhow::Result<Vec<Bar>> {
        let n = self.time.len();
        anyhow::ensure!(
            [&self.open, &self.close, &self.high, &self.low, &self.vol].iter().all(|c| c.len() == n),
            "kline columns of unlike lengths"
        );
        Ok((0..n)
            .map(|i| Bar {
                t: self.time[i].wrapping_mul(1000),
                o: self.open[i],
                h: self.high[i],
                l: self.low[i],
                c: self.close[i],
                v: self.vol[i] * size,
                buy: 0.0,
            })
            .collect())
    }
}

/// Keeps the USDT perpetuals trading (state 0), noting their contracts' sizes.
fn mexc_symbols(all: Vec<Detail>) -> Vec<Symbol> {
    let mut sizes = SIZES.lock();
    all.into_iter()
        .filter(|d| d.state == 0 && d.quote == "USDT")
        .map(|d| {
            sizes.insert(d.symbol.clone(), d.size);
            Symbol { name: mexc_perp_id(&d.symbol), base: d.base, quote: d.quote, tick: d.tick, desc: String::new() }
        })
        .collect()
}

/// A perpetual's day, as both the REST API and the stream tell it.
#[derive(Deserialize, Default)]
#[serde(default)]
struct DayTicker {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(rename = "lastPrice", deserialize_with = "null_default")]
    last: f64,
    #[serde(rename = "amount24", deserialize_with = "null_default")]
    amount: f64, // in USDT
    // The move since the day began in UTC+8, and over the last 24 hours,
    // first among those by time zone.
    #[serde(rename = "riseFallRate", deserialize_with = "null_default")]
    rate: f64,
    #[serde(rename = "riseFallRatesOfTimezone", deserialize_with = "null_default")]
    by_zone: Vec<f64>,
}

impl DayTicker {
    fn ticker(&self) -> Ticker {
        let r = self.by_zone.first().copied().unwrap_or(self.rate);
        Ticker { symbol: mexc_perp_id(&self.symbol), open: self.last / (1.0 + r), last: self.last, quote_volume: self.amount }
    }
}

fn mexc_tickers(all: Vec<DayTicker>) -> Vec<Ticker> {
    all.iter().filter(|x| x.symbol.ends_with("_USDT") && x.amount > 0.0).map(DayTicker::ticker).collect()
}

fn mexc_perp_ping() -> Value {
    json!({"method": "ping"})
}

/// What MEXC's perpetuals' stream sends: data on a channel, push.kline or
/// push.ticker, or rs.error.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    #[serde(deserialize_with = "null_default")]
    channel: String,
    data: Value,
    #[serde(rename = "ts", deserialize_with = "null_default")]
    at: i64,
}

fn parse_mexc_perp_message(data: &[u8]) -> anyhow::Result<Message> {
    let m: Message = serde_json::from_slice(data)?;
    anyhow::ensure!(m.channel != "rs.error", "mexc perp: {}", m.data);
    Ok(m)
}

/// A bar on the stream: `t` its open in seconds, `q` its volume in contracts.
fn parse_mexc_perp_kline(data: &Value, size: f64) -> anyhow::Result<Bar> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct K {
        t: i64,
        o: f64,
        h: f64,
        l: f64,
        c: f64,
        q: f64,
    }
    let k = Option::<K>::deserialize(data)?.unwrap_or_default();
    Ok(Bar { t: k.t.wrapping_mul(1000), o: k.o, h: k.h, l: k.l, c: k.c, v: k.q * size, buy: 0.0 })
}

impl MexcPerp {
    /// Asks MEXC's `path` and reads what it answers.
    async fn call<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        parse_mexc_perp(&get(&self.http, &format!("{MEXC_PERP_REST}{path}")).await?)
    }

    async fn size(&self, contract: &str) -> anyhow::Result<f64> {
        if let Some(&s) = SIZES.lock().get(contract) {
            return Ok(s);
        }
        let d: Detail = self.call(&format!("/detail?symbol={}", query_escape(contract))).await?;
        SIZES.lock().insert(contract.to_owned(), d.size);
        Ok(d.size)
    }
}

#[async_trait]
impl Feed for MexcPerp {
    /// Up to `limit` (at most 2000) bars opening at or before `end`.
    async fn klines(&self, symbol: &str, interval: &str, mut end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &MEXC_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 2000).await;
        }
        let iv = bar_length_of(interval)?;
        let c = mexc_contract(symbol);
        let size = self.size(&c).await.context("mexc perp klines")?;
        if end <= 0 {
            end = chrono::Utc::now().timestamp_millis();
        }
        let (start, stop) = (((end - limit as i64 * iv.ms) / 1000 + 1).to_string(), (end / 1000).to_string());
        let q = query(&[("interval", iv.mexc_full), ("start", &start), ("end", &stop)]);
        let k: Columns = self.call(&format!("/kline/{c}?{q}")).await.context("mexc perp klines")?;
        let mut bars = k.bars(size).context("mexc perp klines")?;
        bars.drain(..bars.len().saturating_sub(limit));
        Ok(bars)
    }

    /// Follows the current bar as Binance's does. MEXC does not say when a bar
    /// closes: closed is always false.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &MEXC_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let iv = bar_length_of(interval)?;
        let c = mexc_contract(symbol);
        let size = self.size(&c).await.context("mexc perp stream")?;
        let subs = [json!({"method": "sub.kline", "param": {"symbol": c, "interval": iv.mexc_full}})];
        subscribe(&self.http, MEXC_PERP_WS, &subs, Some(&mexc_perp_ping()), |data| {
            let m = parse_mexc_perp_message(data)?;
            if m.channel == "push.kline" {
                f(parse_mexc_perp_kline(&m.data, size)?, false, m.at);
            }
            Ok(())
        })
        .await
        .context("mexc perp stream")
    }

    /// Looks perpetuals up. MEXC answers with all of them at once; one unknown
    /// name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let all: Vec<Detail> = self.call("/detail").await.context("mexc perp symbols")?;
        let syms = mexc_symbols(all);
        names.iter().map(|n| syms.iter().find(|s| &s.name == n).cloned().with_context(|| format!("mexc perp: no {n}"))).collect()
    }

    /// Follows the perpetuals' last 24 hours as Binance's does.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let subs: Vec<Value> = symbols.iter().map(|s| json!({"method": "sub.ticker", "param": {"symbol": mexc_contract(s)}})).collect();
        subscribe(&self.http, MEXC_PERP_WS, &subs, Some(&mexc_perp_ping()), |data| {
            let m = parse_mexc_perp_message(data)?;
            if m.channel == "push.ticker" {
                f(Option::<DayTicker>::deserialize(&m.data)?.unwrap_or_default().ticker());
            }
            Ok(())
        })
        .await
        .context("mexc perp watch")
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn crypto(&self) -> Option<&dyn Crypto> {
        Some(self)
    }
    fn funder(&self) -> Option<&dyn Funder> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for MexcPerp {
    /// Every USDT perpetual traded in the last day.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let all: Vec<DayTicker> = self.call("/ticker").await.context("mexc perp tickers")?;
        Ok(mexc_tickers(all))
    }
}

#[async_trait]
impl Funder for MexcPerp {
    /// A perpetual's fair price, MEXC's mark, and funding.
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Rate {
            funding_rate: f64,
            next_settle_time: i64,
            fair_price: f64,
        }
        let r: Rate = self.call(&format!("/funding_rate/{}", mexc_contract(symbol))).await.context("mexc funding")?;
        Ok(Funding { mark: r.fair_price, rate: r.funding_rate, next: r.next_settle_time, ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bybit::tests::{frames_ws, live_feed, sent},
        testutil::answers,
    };

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).into()).collect()
    }

    const DETAIL: &str = r#"{"success":true,"code":0,"data":{"symbol":"BTC_USDT","displayName":"BTC_USDT永续","displayNameEn":"BTC_USDT PERPETUAL","baseCoin":"BTC","quoteCoin":"USDT","settleCoin":"USDT","contractSize":0.0001,"priceScale":1,"priceUnit":0.1,"state":0}}"#;

    #[test]
    fn contract_names() {
        let c = mexc_contract("MEXC:1000PEPEUSDT.P");
        assert_eq!((c.as_str(), mexc_perp_id(&c).as_str()), ("1000PEPE_USDT", "MEXC:1000PEPEUSDT.P"));
    }

    // MEXC's perpetuals' answers, as it gave them: bars in columns, in seconds
    // and contracts; days of USDT's and USDC's perpetuals.
    #[tokio::test]
    async fn rest() {
        let (c, asked) = answers(&[
            ("/detail?symbol=", DETAIL),
            ("/detail", r#"{"success":true,"code":0,"data":[{"symbol":"BTC_USDT","baseCoin":"BTC","quoteCoin":"USDT","contractSize":0.0001,"priceUnit":0.1,"state":0,"futureType":1},{"symbol":"BTC_USDC","baseCoin":"BTC","quoteCoin":"USDC","contractSize":0.0001,"priceUnit":0.1,"state":0,"futureType":1}]}"#),
            ("/kline/", r#"{"success":true,"code":0,"data":{"time":[1795665600,1795669200,1795672800],"open":[60756.9,60950.8,60790.4],"close":[60950.8,60790.4,60628.8],"high":[61115.6,61045.9,60795.3],"low":[60742.0,60749.0,60590.8],"vol":[1.7780261E7,1.1968525E7,2031623.0],"amount":[1.0838084453397E8,7.289345465565E7,1.232564825269E7],"realOpen":[60756.8,60950.9,60792.5],"realClose":[60950.8,60790.4,60628.8],"realHigh":[61115.6,61045.9,60795.3],"realLow":[60742.0,60749.0,60590.8]}}"#),
            ("/ticker", r#"{"success":true,"code":0,"data":[{"contractId":11,"symbol":"ETH_USDT","lastPrice":1687.85,"bid1":1687.85,"ask1":1687.86,"volume24":97639376,"amount24":1617853989.5281,"holdVol":40709736,"lower24Price":1608.21,"high24Price":1729.41,"riseFallRate":0.0241,"riseFallValue":39.85,"indexPrice":1688.75,"fairPrice":1687.95,"fundingRate":3.6e-05,"timestamp":1795673314950,"riseFallRates":{"zone":"UTC+8","r":0.0241,"v":39.85},"riseFallRatesOfTimezone":[0.0188,-0.0023,0.0241]},{"contractId":1104,"symbol":"BTC_USDC","lastPrice":60539.7,"amount24":72858322.35434,"riseFallRate":0.039,"riseFallRatesOfTimezone":[0.025,0.003,0.039]}]}"#),
            ("/funding_rate/", r#"{"success":true,"code":0,"data":{"symbol":"BTC_USDT","fundingRate":0.000081,"maxFundingRate":0.0018,"minFundingRate":-0.0018,"collectCycle":8,"nextSettleTime":1795680000000,"timestamp":1795673047807,"idxPrice":60664,"fairPrice":60635,"fundingType":0}}"#),
        ]);
        let m = MexcPerp { http: c };
        SIZES.lock().remove("BTC_USDT");
        let bars = m.klines("MEXC:BTCUSDT.P", "1h", 1795672800000, 2).await.unwrap();
        assert_eq!(bars.len(), 2);
        let b = bars[1];
        assert_eq!((b.t, b.o, b.h, b.l, b.c), (1795672800000, 60790.4, 60795.3, 60590.8, 60628.8));
        assert!((b.v - 203.1623).abs() <= 1e-9, "{b:?}");
        let k = asked.lock().last().unwrap().clone();
        assert!(k.contains("/kline/BTC_USDT?") && k.contains("interval=Min60") && k.contains("end=1795672800&"), "asked {k}");
        let syms = m.symbols(&names(&["MEXC:BTCUSDT.P"])).await.unwrap();
        assert_eq!(syms, [Symbol { name: "MEXC:BTCUSDT.P".into(), base: "BTC".into(), quote: "USDT".into(), tick: 0.1, desc: String::new() }]);
        assert!(m.symbols(&names(&["MEXC:BTCUSDC.P"])).await.is_err(), "a USDC perpetual found");
        let tk = m.tickers().await.unwrap();
        assert_eq!(tk.len(), 1, "{tk:?}");
        assert_eq!((tk[0].symbol.as_str(), tk[0].last), ("MEXC:ETHUSDT.P", 1687.85));
        assert!((tk[0].change() - 0.0188).abs() <= 1e-9);
        let f = m.funding("MEXC:BTCUSDT.P").await.unwrap();
        assert_eq!(f, Funding { mark: 60635.0, rate: 0.000081, next: 1795680000000, ..Default::default() });
        assert!(parse_mexc_perp::<Value>(br#"{"success":false,"code":1001,"message":"contract not exists"}"#).is_err());
    }

    // MEXC's perpetuals' 2 hours are their hours two to one.
    #[tokio::test]
    async fn groups_what_it_lacks() {
        let t0: i64 = 1_795_672_800_000; // on a 2 hours' boundary
        let s = t0 / 1000;
        let kline = format!(
            r#"{{"success":true,"code":0,"data":{{"time":[{},{s},{},{}],"open":[1,2,3,4],"close":[1.5,2.5,3.5,4.5],"high":[2,3,4,5],"low":[0.5,1.5,2.5,3.5],"vol":[10000,10000,10000,10000]}}}}"#,
            s - 3600,
            s + 3600,
            s + 7200
        );
        let (c, asked) = answers(&[("/detail?symbol=", DETAIL), ("/kline/", &kline)]);
        SIZES.lock().remove("BTC_USDT");
        let bars = MexcPerp { http: c }.klines("MEXC:BTCUSDT.P", "2h", t0 + 7_200_000, 1000).await.unwrap();
        let bar = |t, o, h, l, c, v| Bar { t, o, h, l, c, v, buy: 0.0 };
        assert_eq!(bars, [bar(t0, 2.0, 4.0, 1.5, 3.5, 2.0), bar(t0 + 7_200_000, 4.0, 5.0, 3.5, 4.5, 1.0)]);
        let k = asked.lock().last().unwrap().clone();
        let start = (t0 + 7_200_000 - 2000 * 3_600_000) / 1000 + 1;
        assert!(k.contains("interval=Min60") && k.contains(&format!("start={start}")), "asked {k}: at most 2000 hours");
    }

    const KLINE_PUSH: &str = r#"{"symbol":"BTC_USDT","data":{"symbol":"BTC_USDT","interval":"Min60","t":1795672800,"o":60790.4,"c":60620.2,"h":60795.3,"l":60590.8,"a":12544197.0373,"q":2067666,"ro":60792.5,"rc":60620.2,"rh":60795.3,"rl":60590.8},"channel":"push.kline","ts":1795673063120}"#;
    const TICKER_PUSH: &str = r#"{"symbol":"BTC_USDT","data":{"symbol":"BTC_USDT","lastPrice":60610.3,"riseFallRate":0.0393,"fairPrice":60612.5,"indexPrice":60640.5,"volume24":746096067,"amount24":4427985773.72953,"maxBidPrice":66704.5,"minAskPrice":54576.4,"lower24Price":57261.7,"high24Price":61600,"timestamp":1795673077146,"bid1":60610.2,"ask1":60610.3,"holdVol":480014262,"riseFallValue":2296.2,"fundingRate":0.000081,"zone":"UTC+8","riseFallRates":[0.0393,-0.0393,-0.2461,-0.2449,-0.1784,-0.3028],"riseFallRatesOfTimezone":[0.0249,0.0029,0.0393]},"channel":"push.ticker","ts":1795673077146}"#;

    // MEXC's perpetuals' stream, as it came.
    #[test]
    fn messages() {
        let msg = parse_mexc_perp_message(KLINE_PUSH.as_bytes()).unwrap();
        assert_eq!((msg.channel.as_str(), msg.at), ("push.kline", 1795673063120));
        let bar = parse_mexc_perp_kline(&msg.data, 0.0001).unwrap();
        assert_eq!((bar.t, bar.o, bar.h, bar.l, bar.c), (1795672800000, 60790.4, 60795.3, 60590.8, 60620.2));
        assert!((bar.v - 206.7666).abs() <= 1e-9);
        assert!(parse_mexc_perp_message(br#"{"channel":"rs.error","data":"no such symbol","ts":1}"#).is_err(), "an error taken");
        // The move over 24 hours is the first by time zone; riseFallRate is
        // UTC+8's day.
        let msg = parse_mexc_perp_message(TICKER_PUSH.as_bytes()).unwrap();
        let got = DayTicker::deserialize(&msg.data).unwrap().ticker();
        assert_eq!((got.symbol.as_str(), got.last, got.quote_volume), ("MEXC:BTCUSDT.P", 60610.3, 4427985773.72953));
        assert!((got.change() - 0.0249).abs() <= 1e-9);
    }

    #[tokio::test]
    async fn stream_and_watch_subscribe() {
        let (http, asked, peers) = frames_ws(&[KLINE_PUSH, TICKER_PUSH, r#"{"channel":"rs.error","data":"over"}"#]);
        SIZES.lock().insert("BTC_USDT".into(), 0.0001);
        let m = MexcPerp { http };
        let mut bars = Vec::new();
        let err = m.stream("MEXC:BTCUSDT.P", "1h", &mut |b, closed, at| bars.push((b.c, closed, at))).await.unwrap_err();
        assert_eq!(format!("{err:#}"), "mexc perp stream: mexc perp: \"over\"");
        assert_eq!(bars, [(60620.2, false, 1795673063120)]);
        assert_eq!(asked.lock()[0], MEXC_PERP_WS);
        assert_eq!(
            serde_json::from_str::<Value>(&sent(&peers)[0]).unwrap(),
            json!({"method": "sub.kline", "param": {"symbol": "BTC_USDT", "interval": "Min60"}})
        );
        peers.lock().clear();
        let mut got = Vec::new();
        assert!(m.watch(&names(&["MEXC:BTCUSDT.P", "MEXC:ETHUSDT.P"]), &mut |t| got.push(t.symbol)).await.is_err());
        assert_eq!(got, ["MEXC:BTCUSDT.P"]);
        assert_eq!(sent(&peers).len(), 2);
    }

    #[tokio::test]
    #[ignore = "asks MEXC itself"]
    async fn live_mexc_perp() {
        let id = "MEXC:BTCUSDT.P";
        live_feed(crate::exchange::exchange_of(id).unwrap().feed(Http::default(), id), id).await;
    }
}
