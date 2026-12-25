//! Hyperliquid's perpetuals (hyperliquid.go).
//!
//! Its public data all comes from POST /info, whose body names the dataset in
//! "type"; candles are a nested candleSnapshot request. Its stream is
//! wss://api.hyperliquid.xyz/ws: a subscription is
//! {"method":"subscribe","subscription":{...}} and each push is
//! {"channel":...,"data":...}. A perpetual's coin is the bare asset, e.g.
//! "BTC"; its margin is USDC, so OpenBar names it "HYPERLIQUID:BTCUSDC.P" as
//! TradingView does.

use std::any::Any;

use anyhow::Context;
use async_trait::async_trait;
use futures_util::future::join_all;
use rb_net::{Http, Request};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker, ohlcv, ticker},
    feed::*,
    interval::{grouping_of, parse_interval},
    market::{Bar, null_default, status_line},
    perp::Funding,
    rest::{StatusError, retry_after},
    ws::subscribe,
};

pub const HYPERLIQUID_PREFIX: &str = "HYPERLIQUID:";
const HYPERLIQUID_REST: &str = "https://api.hyperliquid.xyz";
const HYPERLIQUID_WS: &str = "wss://api.hyperliquid.xyz/ws";

/// The bar sizes /info serves natively. 6h is grouped from 2h, like an
/// exchange without that exact size.
const HYPERLIQUID_LENGTHS: [&str; 13] = ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "8h", "12h", "1d", "1w", "1M"];

const MAX_ANSWER: usize = 16 << 20;
const HOUR_MS: i64 = 3_600_000;

/// Hyperliquid's perpetuals.
#[derive(Debug, Clone, Default)]
pub struct Hyperliquid {
    pub http: Http,
    /// The hosts, "" for Hyperliquid's; tests set them.
    pub rest: String,
    pub ws: String,
}

/// One row of a candleSnapshot answer and of a candle push. Prices and volume
/// are strings; "t" is the open time in milliseconds ("T" its close time).
#[derive(Deserialize, Default)]
#[serde(default)]
struct Candle {
    #[serde(rename = "t", deserialize_with = "null_default")]
    open: i64,
    #[serde(deserialize_with = "null_default")]
    o: String,
    #[serde(deserialize_with = "null_default")]
    h: String,
    #[serde(deserialize_with = "null_default")]
    l: String,
    #[serde(deserialize_with = "null_default")]
    c: String,
    #[serde(deserialize_with = "null_default")]
    v: String,
}

impl Candle {
    fn bar(&self) -> anyhow::Result<Bar> {
        ohlcv(self.open, [&self.o, &self.h, &self.l, &self.c, &self.v])
    }
}

/// One asset from /info's meta. Delisted coins stay in the answer but must not
/// be offered in the search.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Asset {
    #[serde(deserialize_with = "null_default")]
    name: String,
    #[serde(rename = "szDecimals", deserialize_with = "null_default")]
    decimals: i32,
    #[serde(rename = "isDelisted", deserialize_with = "null_default")]
    delisted: bool,
}

/// The current day's context for one asset, in the same order as meta's
/// universe. Its prices are strings and may be empty.
#[derive(Deserialize, Default)]
#[serde(default)]
struct AssetCtx {
    #[serde(deserialize_with = "null_default")]
    funding: String,
    #[serde(rename = "prevDayPx", deserialize_with = "null_default")]
    prev_day_px: String,
    #[serde(rename = "markPx", deserialize_with = "null_default")]
    mark_px: String,
    #[serde(rename = "midPx", deserialize_with = "null_default")]
    mid_px: String,
    #[serde(rename = "dayNtlVlm", deserialize_with = "null_default")]
    quote_vol: String,
}

/// One perp dex's universe and its contexts. HIP-3 builders such as xyz have
/// their own dex, and their wire coins are prefixed ("xyz:XYZ100") so they
/// stay distinct from first-dex symbols.
struct MetaSet {
    dex: String,
    universe: Vec<Asset>,
    contexts: Vec<AssetCtx>,
}

/// An inbound stream message. The subscribe ack and the pong have channels of
/// their own and carry no market data.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Frame {
    #[serde(deserialize_with = "null_default")]
    channel: String,
    data: Value,
}

/// A HIP-3 dex prefix and the asset name; first-dex coins have no prefix.
fn split_coin(coin: &str) -> (&str, &str) {
    coin.split_once(':').unwrap_or(("", coin))
}

/// An asset prefixed with its dex unless the venue already returned the full
/// coin.
fn full_coin(dex: &str, name: &str) -> String {
    if dex.is_empty() || name.contains(':') { name.to_owned() } else { format!("{dex}:{name}") }
}

fn first_of<'a>(values: &[&'a str]) -> &'a str {
    values.iter().find(|v| !v.is_empty()).copied().unwrap_or("")
}

/// A perpetual's price step by Hyperliquid's rule: five significant figures, at
/// most 6-szDecimals decimals, and a whole number always allowed (BTC 1, ETH
/// 0.1, ATOM at 0.99 with szDecimals 2 0.0001).
fn hyperliquid_tick(px: f64, sz_decimals: i32) -> f64 {
    if !px.is_finite() || px <= 0.0 {
        return 0.0;
    }
    // Parsed, so that each power of ten is the nearest float, as Go's is.
    let pow10 = |e: i32| format!("1e{e}").parse::<f64>().unwrap_or(0.0);
    let sig = pow10(px.log10().floor() as i32 - 4);
    sig.max(pow10(sz_decimals - 6)).min(1.0)
}

/// OpenBar's name for a Hyperliquid coin.
fn id(coin: &str) -> String {
    format!("{HYPERLIQUID_PREFIX}{coin}USDC.P")
}

/// Hyperliquid's coin for an OpenBar market id. Coins are case-sensitive: kPEPE
/// is not KPEPE.
fn coin_of(id: &str) -> &str {
    let c = id.strip_prefix(HYPERLIQUID_PREFIX).unwrap_or(id);
    let c = c.strip_suffix(".P").unwrap_or(c);
    c.strip_suffix("USDC").unwrap_or(c)
}

/// Keeps a stream open: the server drops a connection that has sent nothing for
/// a minute.
fn ping() -> Value {
    json!({"method": "ping"})
}

fn subscription(s: Value) -> Value {
    json!({"method": "subscribe", "subscription": s})
}

impl Hyperliquid {
    fn ws_url(&self) -> &str {
        if self.ws.is_empty() { HYPERLIQUID_WS } else { &self.ws }
    }

    /// Posts an /info request and reads its JSON answer.
    async fn call<T: DeserializeOwned>(&self, req: Value) -> anyhow::Result<T> {
        let host = if self.rest.is_empty() { HYPERLIQUID_REST } else { &self.rest };
        let req = Request::post(format!("{host}/info"), req.to_string())
            .header("Content-Type", "application/json")
            .header("User-Agent", "Mozilla/5.0");
        let res = self.http.send(req).await?;
        let body = &res.body[..res.body.len().min(MAX_ANSWER)];
        if res.status != 200 {
            let text: String = String::from_utf8_lossy(body).chars().take(300).collect();
            return Err(StatusError {
                code: res.status,
                text: format!("{}: {text}", status_line(res.status)),
                retry_after: retry_after(res.header("Retry-After")),
            }
            .into());
        }
        Ok(serde_json::from_slice(body)?)
    }

    /// The first perp dex ("") and every builder-deployed dex.
    async fn perp_dexs(&self) -> anyhow::Result<Vec<String>> {
        let rows: Vec<Value> = self.call(json!({"type": "perpDexs"})).await?;
        let mut dexs = vec![String::new()];
        for row in rows {
            let name = row.get("name").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() && !dexs.iter().any(|d| d == name) {
                dexs.push(name.to_owned());
            }
        }
        Ok(dexs)
    }

    /// Every perp dex, all at once: one after another, the ten builder dexes
    /// took six seconds where the first dex alone takes one. A failed builder
    /// dex must not hide the first dex's markets, so only the first dex is
    /// fatal.
    async fn perp_metas(&self) -> anyhow::Result<Vec<MetaSet>> {
        let dexs = self.perp_dexs().await?;
        let answers = join_all(dexs.iter().map(|dex| self.meta_and_asset_ctxs(dex))).await;
        let mut out = Vec::with_capacity(dexs.len());
        for (i, (dex, answer)) in dexs.into_iter().zip(answers).enumerate() {
            match answer {
                Ok((universe, contexts)) => out.push(MetaSet { dex, universe, contexts }),
                Err(e) if i == 0 => return Err(e),
                Err(_) => {}
            }
        }
        Ok(out)
    }

    /// One dex's universe and contexts together. The two arrays are
    /// index-aligned, as Hyperliquid documents.
    async fn meta_and_asset_ctxs(&self, dex: &str) -> anyhow::Result<(Vec<Asset>, Vec<AssetCtx>)> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Meta {
            #[serde(deserialize_with = "null_default")]
            universe: Vec<Asset>,
        }
        let mut req = json!({"type": "metaAndAssetCtxs"});
        if !dex.is_empty() {
            req["dex"] = dex.into();
        }
        let pair: Vec<Value> = self.call(req).await?;
        let [meta, ctxs] = <[Value; 2]>::try_from(pair).map_err(|p| anyhow::anyhow!("hyperliquid meta: {} parts", p.len()))?;
        let meta: Meta = serde_json::from_value(meta)?;
        Ok((meta.universe, serde_json::from_value(ctxs)?))
    }
}

#[async_trait]
impl Feed for Hyperliquid {
    /// Up to `limit` bars opening at or before `end`, oldest first. Hyperliquid
    /// keeps the last few thousand bars of each size; one request since a
    /// window wide enough for `limit` is all that is needed.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &HYPERLIQUID_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        let step = parse_interval(interval).with_context(|| format!("no bars of {}", rb_lang::go::quote(interval)))?.ms();
        // +1 keeps the bar opening exactly at end: the server drops rows whose
        // open is after endTime.
        let stop = if end > 0 { end + 1 } else { chrono::Utc::now().timestamp_millis() + step };
        let start = (stop - (limit as i64 + 2) * step).max(0);
        let req = json!({"type": "candleSnapshot", "req": {
            "coin": coin_of(symbol),
            "interval": interval,
            "startTime": start,
            "endTime": stop,
        }});
        let rows: Option<Vec<Candle>> = self.call(req).await.context("hyperliquid klines")?;
        let mut bars = Vec::new();
        for row in rows.unwrap_or_default() {
            let b = row.bar().with_context(|| format!("hyperliquid kline {}", row.open))?;
            if end > 0 && b.t > end {
                continue;
            }
            bars.push(b);
        }
        let extra = bars.len().saturating_sub(limit);
        bars.drain(..extra);
        Ok(bars)
    }

    /// Follows a candle. A push is the bar so far, with no closed flag.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &HYPERLIQUID_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let sub = subscription(json!({"type": "candle", "coin": coin_of(symbol), "interval": interval}));
        subscribe(&self.http, self.ws_url(), &[sub], Some(&ping()), |data| {
            let m: Frame = serde_json::from_slice(data)?;
            if m.channel != "candle" {
                return Ok(());
            }
            let c: Candle = serde_json::from_value(m.data)?;
            f(c.bar()?, false, c.open);
            Ok(())
        })
        .await
        .context("hyperliquid stream")
    }

    /// The live perpetuals. With names, each is looked up and one unknown name
    /// fails the whole batch, as the other feeds do.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let metas = self.perp_metas().await.context("hyperliquid symbols")?;
        let mut syms = Vec::new();
        for meta in &metas {
            for (i, a) in meta.universe.iter().enumerate() {
                if a.delisted || a.name.starts_with('@') {
                    continue;
                }
                let coin = full_coin(&meta.dex, &a.name);
                let px = meta.contexts.get(i).map_or(0.0, |c| first_of(&[&c.mid_px, &c.mark_px, &c.prev_day_px]).parse().unwrap_or(0.0));
                syms.push(Symbol {
                    name: id(&coin),
                    base: split_coin(&coin).1.to_owned(),
                    quote: "USDC".into(),
                    tick: hyperliquid_tick(px, a.decimals),
                    desc: String::new(),
                });
            }
        }
        if names.is_empty() {
            return Ok(syms);
        }
        names
            .iter()
            .map(|n| {
                let full = id(coin_of(n));
                syms.iter().find(|s| s.name == full || &s.name == n).cloned().with_context(|| format!("hyperliquid: no {n}"))
            })
            .collect()
    }

    /// Follows the last prices of `symbols`. Each coin's activeAssetCtx push
    /// carries the day's open and volume with the mid, as /info's contexts do.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Pushed {
            #[serde(deserialize_with = "null_default")]
            coin: String,
            #[serde(deserialize_with = "null_default")]
            ctx: AssetCtx,
        }
        let subs: Vec<Value> =
            symbols.iter().map(|s| subscription(json!({"type": "activeAssetCtx", "coin": coin_of(s)}))).collect();
        subscribe(&self.http, self.ws_url(), &subs, Some(&ping()), |data| {
            let m: Frame = serde_json::from_slice(data)?;
            if m.channel != "activeAssetCtx" {
                return Ok(());
            }
            let p: Pushed = serde_json::from_value(m.data)?;
            let c = p.ctx;
            let last = first_of(&[&c.mid_px, &c.mark_px]);
            if last.is_empty() || c.prev_day_px.is_empty() || c.quote_vol.is_empty() {
                return Ok(());
            }
            f(ticker(&id(&p.coin), &c.prev_day_px, last, &c.quote_vol)?);
            Ok(())
        })
        .await
        .context("hyperliquid watch")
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
impl Crypto for Hyperliquid {
    /// The perpetuals traded in the last day, with their day's open, last price
    /// and USDC quote volume from the asset contexts.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let metas = self.perp_metas().await.context("hyperliquid tickers")?;
        let mut out = Vec::new();
        for meta in &metas {
            // A coin without a context has no price.
            for (a, c) in meta.universe.iter().zip(&meta.contexts) {
                if a.delisted || a.name.starts_with('@') {
                    continue;
                }
                let last = first_of(&[&c.mid_px, &c.mark_px, &c.prev_day_px]);
                if last.is_empty() || c.prev_day_px.is_empty() || c.quote_vol.is_empty() {
                    continue;
                }
                let t = ticker(&id(&full_coin(&meta.dex, &a.name)), &c.prev_day_px, last, &c.quote_vol)?;
                if t.quote_volume > 0.0 {
                    out.push(t);
                }
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl Funder for Hyperliquid {
    /// The current rate and mark price from the asset contexts. Hyperliquid
    /// settles funding every hour on the hour.
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        let coin = coin_of(symbol);
        let (dex, name) = split_coin(coin);
        let (universe, ctxs) = self.meta_and_asset_ctxs(dex).await.context("hyperliquid funding")?;
        let c = universe
            .iter()
            .position(|a| a.name == coin || a.name == name)
            .and_then(|i| ctxs.get(i))
            .with_context(|| format!("hyperliquid funding: no {symbol}"))?;
        let mark = first_of(&[&c.mark_px, &c.mid_px])
            .parse()
            .map_err(|_| anyhow::anyhow!("hyperliquid mark price {}", rb_lang::go::quote(&c.mark_px)))?;
        let rate =
            c.funding.parse().map_err(|_| anyhow::anyhow!("hyperliquid funding rate {}", rb_lang::go::quote(&c.funding)))?;
        let next = (chrono::Utc::now().timestamp_millis() / HOUR_MS + 1) * HOUR_MS;
        Ok(Funding { mark, rate, next, index: 0.0, hours: 1.0 })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        exchange::{code, exchange_of},
        perp::is_perp,
    };
    use parking_lot::Mutex;
    use rb_net::{Response, Stub, WsMsg, ws_pair};
    use std::{sync::Arc, time::Duration};
    use tokio::sync::mpsc;

    /// What a live test asks of an exchange's feed (the Go tests' `liveFeed`).
    pub(crate) async fn live_feed(f: &dyn Crypto, id: &str) {
        for iv in ["1h", "1w"] {
            let bars = f.klines(id, iv, 0, 1000).await.unwrap();
            assert!(bars.len() >= 200 && bars.is_sorted_by_key(|b| b.t), "klines {iv}: {}", bars.len());
            println!("klines {iv}: {} from {}, last {:?}", bars.len(), bars[0].t, bars[bars.len() - 1]);
            if iv == "1h" {
                let end = bars[0].t - 1;
                let older = f.klines(id, iv, end, 1000).await.unwrap();
                assert!(older.last().is_some_and(|b| b.t <= end), "older: {}", older.len());
                // The day's open, as the watchlist asks for it: the bar opening at end.
                let at = bars[bars.len() - 3].t;
                let one = f.klines(id, iv, at, 1).await.unwrap();
                assert!(one.len() == 1 && one[0].t == at, "the bar opening at {at}: {one:?}");
            }
        }
        let syms = f.symbols(&[id.to_owned()]).await.unwrap();
        assert!(syms.len() == 1 && syms[0].name == id && syms[0].tick > 0.0 && syms[0].base == "BTC", "{syms:?}");
        println!("symbols: {:?}", syms[0]);
        let tk = f.tickers().await.unwrap();
        let t = tk.iter().find(|t| t.symbol == id).unwrap_or_else(|| panic!("{id} not among {} tickers", tk.len()));
        println!("tickers: {}, {t:?}", tk.len());
        if let Some(fu) = f.funder()
            && is_perp(id)
        {
            let got = fu.funding(id).await.unwrap();
            assert!(got.mark > 0.0 && got.next >= chrono::Utc::now().timestamp_millis(), "funding: {got:?}");
            println!("funding: {got:?}");
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut on = |b: Bar, closed: bool, at: i64| {
            let _ = tx.send((b, closed, at));
        };
        let updates = async {
            for _ in 0..2 {
                println!("stream 1m: {:?}", rx.recv().await);
            }
        };
        tokio::select! {
            e = f.stream(id, "1m", &mut on) => panic!("stream ended: {e:?}"),
            r = tokio::time::timeout(Duration::from_secs(30), updates) => r.expect("no updates of the stream"),
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut on = |t: Ticker| {
            let _ = tx.send(t);
        };
        let ids = [id.to_owned()];
        tokio::select! {
            e = f.watch(&ids, &mut on) => panic!("watch ended: {e:?}"),
            t = tokio::time::timeout(Duration::from_secs(30), rx.recv()) => println!("watch: {:?}", t.expect("no quote")),
        }
    }

    /// Answers /info by the request's "type": each reply is the JSON the public
    /// venue actually sends, shortened to two assets.
    fn fake(asked: Arc<Mutex<Vec<String>>>) -> Hyperliquid {
        let http = Stub::http(move |r| {
            asked.lock().push(String::from_utf8_lossy(&r.body).into_owned());
            let req: Value = serde_json::from_slice(&r.body).unwrap();
            let reply = match req["type"].as_str() {
                Some("candleSnapshot") => {
                    r#"[{"t":1796961600000,"T":1796965199999,"s":"BTC","i":"1h","o":"10","c":"12","h":"14","l":"9","v":"30","n":5},
                        {"t":1796965200000,"T":1796968799999,"s":"BTC","i":"1h","o":"12","c":"11","h":"13","l":"10","v":"20","n":4},
                        {"t":1796968800000,"T":1796972399999,"s":"BTC","i":"1h","o":"11","c":"15","h":"16","l":"10","v":"10","n":6}]"#
                }
                Some("perpDexs") => r#"[null,{"name":"xyz","fullName":"xyz dex","deployer":"0x0000000000000000000000000000000000000001"}]"#,
                Some("metaAndAssetCtxs") if req["dex"] == "xyz" => {
                    r#"[{"universe":[{"szDecimals":0,"name":"xyz:XYZ100","maxLeverage":20},{"szDecimals":3,"name":"xyz:NVDA","maxLeverage":10}]},
                        [{"funding":"0.0005","prevDayPx":"26000","markPx":"26336","midPx":"26333","dayNtlVlm":"582548165"},
                         {"funding":"0.0001","prevDayPx":"120","markPx":"128","midPx":"127","dayNtlVlm":"24420940"}]]"#
                }
                Some("metaAndAssetCtxs") => {
                    r#"[{"universe":[{"szDecimals":5,"name":"BTC","maxLeverage":40},{"szDecimals":2,"name":"SOL","maxLeverage":20},{"szDecimals":0,"name":"kPEPE","maxLeverage":10},{"szDecimals":0,"name":"DEAD","isDelisted":true}]},
                        [{"funding":"0.00001","prevDayPx":"46000","markPx":"47000","midPx":"46500","dayNtlVlm":"1000000"},
                         {"funding":"-0.00002","prevDayPx":"50","markPx":"55","midPx":"54","dayNtlVlm":"200000"},
                         {"funding":"-0.00004","prevDayPx":"0.003573","markPx":"0.003593","midPx":"0.003594","dayNtlVlm":"4549353"},
                         {"funding":"0","prevDayPx":"1","markPx":"1","midPx":"1","dayNtlVlm":"1"}]]"#
                }
                _ => panic!("unexpected info type {}", req["type"]),
            };
            Ok(Response::ok(reply))
        });
        Hyperliquid { http, ..Default::default() }
    }

    // Perpetuals are named as TradingView names them, and a name without .P
    // still reaches the perpetual feed: there is no spot one.
    #[test]
    fn exchange() {
        for name in ["HYPERLIQUID:BTCUSDC.P", "HYPERLIQUID:BTCUSDC"] {
            let ex = exchange_of(name).unwrap();
            assert_eq!(ex.name, "Hyperliquid", "{name}");
            assert!(ex.feed(Stub::offline(), name).as_any().is::<Hyperliquid>(), "{name}");
        }
        assert_eq!(code("HYPERLIQUID:BTCUSDC.P"), "BTCUSDC");
        for coin in ["BTC", "kPEPE", "xyz:XYZ100"] {
            assert_eq!(coin_of(&id(coin)), coin);
        }
    }

    #[tokio::test]
    async fn klines() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let h = fake(asked.clone());
        let got = h.klines("HYPERLIQUID:BTCUSDC.P", "1h", 1796965200000, 2).await.unwrap();
        let want = [
            Bar { t: 1796961600000, o: 10.0, h: 14.0, l: 9.0, c: 12.0, v: 30.0, buy: 0.0 },
            Bar { t: 1796965200000, o: 12.0, h: 13.0, l: 10.0, c: 11.0, v: 20.0, buy: 0.0 },
        ];
        assert_eq!(got, want);
        let req: Value = serde_json::from_str(&asked.lock()[0]).unwrap();
        assert_eq!(req["type"], "candleSnapshot");
        assert_eq!((&req["req"]["coin"], &req["req"]["interval"]), (&json!("BTC"), &json!("1h")));
        assert_eq!(req["req"]["endTime"], 1796965200001i64);
        assert!(req["req"]["startTime"].as_i64() < req["req"]["endTime"].as_i64());
        h.klines("HYPERLIQUID:xyz:XYZ100USDC.P", "1h", 1796965200000, 2).await.unwrap();
        let req: Value = serde_json::from_str(&asked.lock()[1]).unwrap();
        assert_eq!(req["req"]["coin"], "xyz:XYZ100");
        // Every chart interval has either a native size or a finer one it can
        // be grouped from (6h from 2h).
        for iv in ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "1w", "1M"] {
            grouping_of(iv, &HYPERLIQUID_LENGTHS, chrono_tz::UTC).unwrap();
        }
    }

    #[tokio::test]
    async fn symbols_tickers_funding() {
        let h = fake(Default::default());
        let syms = h.symbols(&[]).await.unwrap();
        let want: Vec<Symbol> = [
            ("BTCUSDC", "BTC", 1.0),
            ("SOLUSDC", "SOL", 0.001),
            ("kPEPEUSDC", "kPEPE", 0.000001),
            ("xyz:XYZ100USDC", "XYZ100", 1.0),
            ("xyz:NVDAUSDC", "NVDA", 0.01),
        ]
        .into_iter()
        .map(|(n, base, tick)| Symbol {
            name: format!("HYPERLIQUID:{n}.P"),
            base: base.into(),
            quote: "USDC".into(),
            tick,
            desc: String::new(),
        })
        .collect();
        assert_eq!(syms, want);
        for (name, base) in [("HYPERLIQUID:kPEPEUSDC.P", "kPEPE"), ("HYPERLIQUID:xyz:XYZ100USDC.P", "XYZ100")] {
            let one = h.symbols(&[name.into()]).await.unwrap();
            assert!(one.len() == 1 && one[0].base == base, "{one:?}");
        }
        assert!(h.symbols(&["HYPERLIQUID:NOPEUSDC.P".into()]).await.is_err(), "unknown symbol accepted");

        let ticks = h.tickers().await.unwrap();
        assert_eq!(ticks.len(), 5, "{ticks:?}");
        let t = &ticks[0];
        assert_eq!((t.symbol.as_str(), t.open, t.last, t.quote_volume), ("HYPERLIQUID:BTCUSDC.P", 46000.0, 46500.0, 1e6));
        let t = &ticks[3];
        assert_eq!((t.symbol.as_str(), t.last, t.quote_volume), ("HYPERLIQUID:xyz:XYZ100USDC.P", 26333.0, 582548165.0));
        assert!((ticks[0].change() - (46500.0 / 46000.0 - 1.0)).abs() < 1e-9);

        let f = h.funding("HYPERLIQUID:kPEPEUSDC.P").await.unwrap();
        let wait = f.next - chrono::Utc::now().timestamp_millis();
        assert!(f.mark == 0.003593 && (f.rate + 0.00004).abs() < 1e-12 && f.hours == 1.0, "{f:?}");
        assert!(f.next % HOUR_MS == 0 && wait > 0 && wait <= HOUR_MS, "{f:?}");
        let f = h.funding("HYPERLIQUID:xyz:XYZ100USDC.P").await.unwrap();
        assert!(f.mark == 26336.0 && (f.rate - 0.0005).abs() < 1e-12, "{f:?}");
    }

    #[tokio::test]
    async fn refusal_is_a_status_error() {
        let http = Stub::http(|_| {
            let mut res = Response::status(429, "slow down");
            res.headers.push(("Retry-After".into(), "7".into()));
            Ok(res)
        });
        let h = Hyperliquid { http, ..Default::default() };
        let err = h.funding("HYPERLIQUID:BTCUSDC.P").await.unwrap_err();
        let se = crate::rest::status_error(&err).unwrap();
        assert_eq!((se.code, se.retry_after), (429, Duration::from_secs(7)));
        assert_eq!(format!("{err:#}"), "hyperliquid funding: 429 Too Many Requests: slow down");
    }

    // The watchlist's prices come from each coin's activeAssetCtx push, with
    // the day's open and volume, under OpenBar's name for the coin.
    #[tokio::test]
    async fn watch() {
        let (sent, mut subs) = mpsc::unbounded_channel();
        let stub = Stub::new(|_| Ok(Response::status(404, ""))).with_ws(move |_| {
            let (ws, mut peer) = ws_pair();
            let sent = sent.clone();
            tokio::spawn(async move {
                let Some(WsMsg::Text(sub)) = peer.rx.recv().await else { return };
                let _ = sent.send(sub);
                for s in [
                    r#"{"channel":"subscriptionResponse","data":{}}"#,
                    r#"{"channel":"activeAssetCtx","data":{"coin":"kPEPE","ctx":{"funding":"-0.00004","prevDayPx":"0.003573","dayNtlVlm":"4549353.5","markPx":"0.003593","midPx":"0.003594"}}}"#,
                ] {
                    let _ = peer.tx.send(WsMsg::Text(s.into()));
                }
                // Holds the socket open until the client leaves.
                while peer.rx.recv().await.is_some() {}
            });
            Ok(ws)
        });
        let h = Hyperliquid { http: Http::new(stub), ..Default::default() };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut on = |t: Ticker| {
            let _ = tx.send(t);
        };
        let ids = ["HYPERLIQUID:kPEPEUSDC.P".to_owned()];
        let got = tokio::select! {
            e = h.watch(&ids, &mut on) => panic!("watch ended: {e:?}"),
            t = rx.recv() => t.unwrap(),
        };
        assert_eq!(
            (got.symbol.as_str(), got.open, got.last, got.quote_volume),
            ("HYPERLIQUID:kPEPEUSDC.P", 0.003573, 0.003594, 4549353.5)
        );
        let sub = subs.recv().await.unwrap();
        assert!(sub.contains(r#""type":"activeAssetCtx""#) && sub.contains(r#""coin":"kPEPE""#), "subscribed {sub}");
    }

    #[test]
    fn tick() {
        // Five significant figures, at most 6-szDecimals decimals, whole numbers
        // always: the meta and books on 2026-12-11.
        for (px, sz, want) in [
            (146229.0, 5, 1.0),
            (46229.0, 5, 1.0),
            (1430.5, 4, 0.1),
            (56.708, 2, 0.001),
            (0.046722, 0, 0.000001),
            (0.9941, 2, 0.0001),
            (0.05204, 1, 0.00001),
            (0.000341, 0, 0.000001),
        ] {
            let got = hyperliquid_tick(px, sz);
            assert!((got - want as f64).abs() <= 1e-12, "tick({px}, {sz}) = {got}, want {want}");
        }
    }

    #[tokio::test]
    #[ignore = "asks Hyperliquid itself"]
    async fn live_hyperliquid() {
        live_feed(&Hyperliquid::default(), "HYPERLIQUID:BTCUSDC.P").await;
    }
}
