//! Bybit's spot pairs and linear perpetuals (bybit.go). Its v5 API serves both
//! alike, a category apart. From mainland China it takes a proxy (the
//! system's).

use std::{any::Any, collections::HashMap, time::Duration};

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker, ohlcv, ticker},
    exchange::{BYBIT_LENGTHS, bar_length_of, code},
    feed::*,
    interval::grouping_of,
    market::{Bar, get, null_default, query},
    perp::Funding,
    rest::{StatusError, note_throttle_err},
    ws::subscribe,
};

pub const BYBIT_PREFIX: &str = "BYBIT:";
pub(crate) const BYBIT_HOST: &str = "api.bybit.com";
pub(crate) const BYBIT_REST: &str = "https://api.bybit.com";
const BYBIT_WS: &str = "wss://stream.bybit.com/v5/public/";

/// Reads Bybit's spot pairs, category "spot", or its USDT perpetuals,
/// "linear", by OpenBar's names for them: "BYBIT:BTCUSDT", "BYBIT:BTCUSDT.P".
#[derive(Debug, Clone, Default)]
pub struct Bybit {
    pub http: Http,
    /// "spot" or "linear"
    pub category: String,
}

/// The `result` of an answer of Bybit's, or what it refused with. Bybit
/// answers 200 with its own code: {"retCode": 0, "result": ...}. 10006 and
/// 10018 are its throttles, by account and by address: a 429 as they count.
pub(crate) fn parse_bybit<T: DeserializeOwned>(body: &[u8]) -> anyhow::Result<T> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Answer {
        ret_code: i64,
        ret_msg: String,
        result: serde_json::Value,
    }
    let r: Answer = serde_json::from_slice(body)?;
    let text = format!("{} {}", r.ret_code, r.ret_msg);
    match r.ret_code {
        0 => Ok(serde_json::from_value(r.result)?),
        10006 | 10018 => Err(StatusError { code: 429, text, retry_after: Duration::ZERO }.into()),
        _ => Err(anyhow::anyhow!(text)),
    }
}

/// Each row is ["start", "open", "high", "low", "close", "volume",
/// "turnover"], the newest first.
fn parse_bybit_klines(rows: &[Vec<String>]) -> anyhow::Result<Vec<Bar>> {
    rows.iter()
        .rev()
        .map(|r| {
            anyhow::ensure!(r.len() >= 6, "kline row has {} fields", r.len());
            let t: i64 = r[0].parse().with_context(|| format!("parsing {}", rb_lang::go::quote(&r[0])))?;
            ohlcv(t, [&r[1], &r[2], &r[3], &r[4], &r[5]]).with_context(|| format!("kline {t}"))
        })
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PriceFilter {
    #[serde(rename = "tickSize", deserialize_with = "null_default")]
    tick: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Listing {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(rename = "baseCoin", deserialize_with = "null_default")]
    base: String,
    #[serde(rename = "quoteCoin", deserialize_with = "null_default")]
    quote: String,
    #[serde(deserialize_with = "null_default")]
    status: String,
    #[serde(rename = "contractType", deserialize_with = "null_default")]
    contract: String,
    #[serde(rename = "priceFilter", deserialize_with = "null_default")]
    price: PriceFilter,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct DayTicker {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(rename = "lastPrice", deserialize_with = "null_default")]
    last: String,
    #[serde(rename = "prevPrice24h", deserialize_with = "null_default")]
    prev: String,
    #[serde(rename = "turnover24h", deserialize_with = "null_default")]
    turnover: String,
    // The perpetuals'.
    #[serde(rename = "markPrice", deserialize_with = "null_default")]
    mark: String,
    #[serde(rename = "fundingRate", deserialize_with = "null_default")]
    rate: String,
    #[serde(rename = "nextFundingTime", deserialize_with = "null_default")]
    next: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Listed<T: Default> {
    #[serde(deserialize_with = "null_default_vec")]
    list: Vec<T>,
    #[serde(rename = "nextPageCursor", deserialize_with = "null_default")]
    cursor: String,
}

fn null_default_vec<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// What Bybit's streams send: a topic's data, or an answer to a subscription
/// or a ping.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    #[serde(deserialize_with = "null_default")]
    topic: String,
    data: Value,
    #[serde(deserialize_with = "null_default")]
    op: String,
    success: Option<bool>,
    #[serde(rename = "ret_msg", deserialize_with = "null_default")]
    msg: String,
}

fn parse_bybit_message(data: &[u8]) -> anyhow::Result<Message> {
    let m: Message = serde_json::from_slice(data)?;
    anyhow::ensure!(!(m.op == "subscribe" && m.success == Some(false)), "bybit subscribe: {}", m.msg);
    Ok(m)
}

/// The bars of a kline topic's data: each, whether it has closed, and when.
fn parse_bybit_kline(data: &Value) -> anyhow::Result<Vec<(Bar, bool, i64)>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Row {
        start: i64,
        open: String,
        high: String,
        low: String,
        close: String,
        volume: String,
        confirm: bool,
        timestamp: i64,
    }
    let rows = Option::<Vec<Row>>::deserialize(data)?.unwrap_or_default();
    rows.into_iter().map(|r| Ok((ohlcv(r.start, [&r.open, &r.high, &r.low, &r.close, &r.volume])?, r.confirm, r.timestamp))).collect()
}

/// The subscriptions to `topics`: Bybit takes ten at a time on a spot stream.
fn bybit_topics(topics: &[String]) -> Vec<Value> {
    topics.chunks(10).map(|c| json!({"op": "subscribe", "args": c})).collect()
}

fn bybit_ping() -> Value {
    json!({"op": "ping"})
}

impl Bybit {
    fn perp(&self) -> bool {
        self.category == "linear"
    }

    /// OpenBar's name for Bybit's symbol.
    fn id(&self, symbol: &str) -> String {
        let suffix = if self.perp() { ".P" } else { "" };
        format!("{BYBIT_PREFIX}{symbol}{suffix}")
    }

    /// Asks Bybit's `path` with `q` and reads what it answers.
    async fn call<T: DeserializeOwned>(&self, path: &str, q: &[(&str, &str)]) -> anyhow::Result<T> {
        let mut q = q.to_vec();
        q.push(("category", &self.category));
        let body = get(&self.http, &format!("{BYBIT_REST}{path}?{}", query(&q))).await?;
        parse_bybit(&body).inspect_err(|e| note_throttle_err(&self.http, BYBIT_HOST, e))
    }

    /// Keeps the markets trading, and of the linear contracts the USDT
    /// perpetuals, not the futures that expire nor the USDC perpetuals.
    fn listed(&self, list: Vec<Listing>) -> impl Iterator<Item = Symbol> {
        list.into_iter()
            .filter(|s| s.status == "Trading" && !(self.perp() && (s.contract != "LinearPerpetual" || s.quote != "USDT")))
            .map(|s| Symbol {
                name: self.id(&s.symbol),
                tick: s.price.tick.parse().unwrap_or(0.0),
                base: s.base,
                quote: s.quote,
                desc: String::new(),
            })
    }

    fn day_tickers(&self, list: &[DayTicker]) -> anyhow::Result<Vec<Ticker>> {
        let mut out = Vec::with_capacity(list.len());
        for x in list {
            // The linear contracts' others: BTCUSDT-26DEC25, BTCPERP (in USDC).
            if self.perp() && (x.symbol.contains('-') || !x.symbol.ends_with("USDT")) {
                continue;
            }
            let t = ticker(&self.id(&x.symbol), &x.prev, &x.last, &x.turnover)?;
            if t.quote_volume > 0.0 {
                out.push(t);
            }
        }
        Ok(out)
    }

    /// Puts what a ticker message has over what `known` has of its market, and
    /// reads the market's day once it is whole.
    fn merge_ticker(&self, known: &mut HashMap<String, DayTicker>, data: &Value) -> anyhow::Result<Option<Ticker>> {
        let x = Option::<DayTicker>::deserialize(data)?.unwrap_or_default();
        let k = known.entry(x.symbol.clone()).or_default();
        k.symbol = x.symbol;
        for (have, new) in [(&mut k.last, x.last), (&mut k.prev, x.prev), (&mut k.turnover, x.turnover)] {
            if !new.is_empty() {
                *have = new;
            }
        }
        if k.last.is_empty() || k.prev.is_empty() || k.turnover.is_empty() {
            return Ok(None);
        }
        ticker(&self.id(&k.symbol), &k.prev, &k.last, &k.turnover).map(Some)
    }
}

#[async_trait]
impl Feed for Bybit {
    /// Up to `limit` (at most 1000) bars opening at or before `end`.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &BYBIT_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        let iv = bar_length_of(interval)?;
        let (limit, end_ms) = (limit.to_string(), end.to_string());
        let mut q = vec![("symbol", code(symbol)), ("interval", iv.bybit), ("limit", &limit)];
        if end > 0 {
            q.push(("end", &end_ms));
        }
        let r: Listed<Vec<String>> = self.call("/v5/market/kline", &q).await.context("bybit klines")?;
        parse_bybit_klines(&r.list).context("bybit klines")
    }

    /// Follows the current bar as Binance's does, its updates about every
    /// second.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &BYBIT_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let iv = bar_length_of(interval)?;
        let subs = bybit_topics(&[format!("kline.{}.{}", iv.bybit, code(symbol))]);
        let url = format!("{BYBIT_WS}{}", self.category);
        subscribe(&self.http, &url, &subs, Some(&bybit_ping()), |data| {
            let m = parse_bybit_message(data)?;
            if m.topic.starts_with("kline.") {
                for (bar, closed, at) in parse_bybit_kline(&m.data)? {
                    f(bar, closed, at);
                }
            }
            Ok(())
        })
        .await
        .context("bybit stream")
    }

    /// Looks markets up by name: one by itself, more among them all. One
    /// unknown name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut q: Vec<(&str, &str)> = Vec::new();
        if let [one] = names {
            q.push(("symbol", code(one)));
        }
        if self.perp() {
            q.push(("limit", "1000"));
        }
        let mut all = Vec::new();
        let mut cursor = String::new();
        loop {
            let mut page = q.clone();
            if !cursor.is_empty() {
                page.push(("cursor", &cursor));
            }
            let r: Listed<Listing> = self.call("/v5/market/instruments-info", &page).await.context("bybit symbols")?;
            all.extend(self.listed(r.list));
            if r.cursor.is_empty() || names.len() == 1 {
                break;
            }
            cursor = r.cursor;
        }
        names.iter().map(|n| all.iter().find(|s| &s.name == n).cloned().with_context(|| format!("bybit: no {n}"))).collect()
    }

    /// Follows the markets' last 24 hours as Binance's does. The perpetuals'
    /// stream sends what changed only, so what came before is kept to fill in
    /// the rest.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let topics: Vec<String> = symbols.iter().map(|s| format!("tickers.{}", code(s))).collect();
        let mut known = HashMap::new();
        let url = format!("{BYBIT_WS}{}", self.category);
        subscribe(&self.http, &url, &bybit_topics(&topics), Some(&bybit_ping()), |data| {
            let m = parse_bybit_message(data)?;
            if m.topic.starts_with("tickers.")
                && let Some(t) = self.merge_ticker(&mut known, &m.data)?
            {
                f(t);
            }
            Ok(())
        })
        .await
        .context("bybit watch")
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
impl Crypto for Bybit {
    /// Every market of the category traded in the last day: of the linear
    /// contracts, the USDT perpetuals.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let r: Listed<DayTicker> = self.call("/v5/market/tickers", &[]).await.context("bybit tickers")?;
        self.day_tickers(&r.list)
    }
}

#[async_trait]
impl Funder for Bybit {
    /// A perpetual's mark price and funding.
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        anyhow::ensure!(self.perp(), "bybit: {symbol} is no perpetual");
        let r: Listed<DayTicker> = self.call("/v5/market/tickers", &[("symbol", code(symbol))]).await.context("bybit funding")?;
        let [x] = r.list.as_slice() else { anyhow::bail!("bybit funding: {} tickers for {symbol}", r.list.len()) };
        let quote = rb_lang::go::quote;
        Ok(Funding {
            mark: x.mark.parse().map_err(|_| anyhow::anyhow!("bybit mark price {}", quote(&x.mark)))?,
            rate: x.rate.parse().map_err(|_| anyhow::anyhow!("bybit funding rate {}", quote(&x.rate)))?,
            next: x.next.parse().map_err(|_| anyhow::anyhow!("bybit funding time {}", quote(&x.next)))?,
            ..Default::default()
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        binance::Binance,
        mexc::Mexc,
        rest::is_throttled,
        testutil::{Asked, answers},
    };
    use rb_net::{Response, Stub, WsMsg, WsPeer, ws_pair};
    use std::sync::Arc;

    /// A network whose sockets send `frames` and stay open: the URLs asked and
    /// the server's ends, to read what was sent.
    pub(crate) fn frames_ws(frames: &[&str]) -> (Http, Asked, Arc<parking_lot::Mutex<Vec<WsPeer>>>) {
        let frames: Vec<WsMsg> = frames.iter().map(|f| WsMsg::Text((*f).into())).collect();
        bytes_ws(frames)
    }

    pub(crate) fn bytes_ws(frames: Vec<WsMsg>) -> (Http, Asked, Arc<parking_lot::Mutex<Vec<WsPeer>>>) {
        let asked = Asked::default();
        let peers: Arc<parking_lot::Mutex<Vec<WsPeer>>> = Arc::default();
        let (log, kept) = (asked.clone(), peers.clone());
        let stub = Stub::new(|_| Ok(Response::status(404, ""))).with_ws(move |r| {
            log.lock().push(r.url.clone());
            let (ws, peer) = ws_pair();
            for f in &frames {
                let _ = peer.tx.send(f.clone());
            }
            kept.lock().push(peer);
            Ok(ws)
        });
        (Http::new(stub), asked, peers)
    }

    pub(crate) fn sent(peers: &parking_lot::Mutex<Vec<WsPeer>>) -> Vec<String> {
        let mut out = Vec::new();
        for p in peers.lock().iter_mut() {
            while let Ok(WsMsg::Text(s)) = p.rx.try_recv() {
                out.push(s);
            }
        }
        out
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).into()).collect()
    }

    // Bybit's answers, as it gave them: bars the newest first, the linear
    // contracts' others (in USDC, expiring) among the perpetuals.
    #[tokio::test]
    async fn rest() {
        let (c, asked) = answers(&[
            ("/kline", r#"{"retCode":0,"retMsg":"OK","result":{"category":"spot","symbol":"BTCUSDT","list":[["1795672800000","60812.6","60812.8","60643.8","60667.5","62.135949","3774249.8860962"],["1795669200000","60975.9","61074","60776","60812.6","563.985932","34359982.3903443"]]},"retExtInfo":{},"time":1795672945688}"#),
            ("/instruments-info", r#"{"retCode":0,"retMsg":"OK","result":{"category":"linear","list":[{"symbol":"BTCPERP","contractType":"LinearPerpetual","status":"Trading","baseCoin":"BTC","quoteCoin":"USDC","priceFilter":{"minPrice":"0.10","maxPrice":"1999999.80","tickSize":"0.10"}},{"symbol":"BTCUSDT","contractType":"LinearPerpetual","status":"Trading","baseCoin":"BTC","quoteCoin":"USDT","priceFilter":{"minPrice":"0.10","maxPrice":"1999999.80","tickSize":"0.10"}},{"symbol":"BTCUSDT-04DEC26","contractType":"LinearFutures","status":"Trading","baseCoin":"BTC","quoteCoin":"USDT","priceFilter":{"minPrice":"0.1","maxPrice":"1999999.8","tickSize":"0.1"}}],"nextPageCursor":""}}"#),
            ("symbol=BTCUSDT", r#"{"retCode":0,"retMsg":"OK","result":{"category":"linear","list":[{"symbol":"BTCUSDT","lastPrice":"60635.30","indexPrice":"60665.64","markPrice":"60635.70","prevPrice24h":"59170.00","price24hPcnt":"0.024764","turnover24h":"7362646172.3431","volume24h":"124419.2440","fundingRate":"0.0001","nextFundingTime":"1795680000000"}]}}"#),
            ("/tickers", r#"{"retCode":0,"retMsg":"OK","result":{"category":"linear","list":[{"symbol":"BTCPERP","lastPrice":"60461.10","prevPrice24h":"59194.50","turnover24h":"65636420.2475","markPrice":"60461.10","fundingRate":"0.0001","nextFundingTime":"1795680000000"},{"symbol":"ETHUSDT","lastPrice":"1685.55","prevPrice24h":"1660.73","turnover24h":"2428979944.9672","markPrice":"1685.55","fundingRate":"0.0001","nextFundingTime":"1795680000000"},{"symbol":"BTCUSDT-04DEC26","lastPrice":"60826.1","prevPrice24h":"59173.7","turnover24h":"202814.0417","markPrice":"60603.2","fundingRate":"","nextFundingTime":"0"}]}}"#),
        ]);
        let spot = Bybit { http: c.clone(), category: "spot".into() };
        let perp = Bybit { http: c, category: "linear".into() };
        let bars = spot.klines("BYBIT:BTCUSDT", "1h", 1795672800000, 2).await.unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0], Bar { t: 1795669200000, o: 60975.9, h: 61074.0, l: 60776.0, c: 60812.6, v: 563.985932, buy: 0.0 });
        assert_eq!(bars[1].t, 1795672800000);
        let u = asked.lock()[0].clone();
        for part in ["category=spot", "interval=60&", "end=1795672800000", "symbol=BTCUSDT"] {
            assert!(u.contains(part), "asked {u}");
        }
        spot.klines("BYBIT:BTCUSDT", "1w", 0, 2).await.unwrap();
        assert!(asked.lock()[1].contains("interval=W"), "weekly: {}", asked.lock()[1]);
        let syms = perp.symbols(&names(&["BYBIT:BTCUSDT.P", "BYBIT:BTCUSDT.P"])).await.unwrap();
        assert_eq!(syms.len(), 2);
        assert_eq!(syms[0], Symbol { name: "BYBIT:BTCUSDT.P".into(), base: "BTC".into(), quote: "USDT".into(), tick: 0.1, desc: String::new() });
        assert!(perp.symbols(&names(&["BYBIT:BTCPERP.P", "BYBIT:BTCUSDT.P"])).await.is_err(), "a USDC perpetual found");
        let tk = perp.tickers().await.unwrap();
        assert_eq!(tk, [Ticker { symbol: "BYBIT:ETHUSDT.P".into(), open: 1660.73, last: 1685.55, quote_volume: 2428979944.9672 }]);
        let f = perp.funding("BYBIT:BTCUSDT.P").await.unwrap();
        assert_eq!(f, Funding { mark: 60635.7, rate: 0.0001, next: 1795680000000, ..Default::default() });
        assert!(spot.funding("BYBIT:BTCUSDT").await.is_err(), "a spot pair's funding");
        assert!(parse_bybit::<Value>(br#"{"retCode":10001,"retMsg":"params error: symbol invalid","result":{},"retExtInfo":{},"time":1}"#).is_err());
    }

    // Bybit's throttles are in its body, and rest the host (#82).
    #[tokio::test]
    async fn throttled_in_the_body() {
        let (http, asked) = answers(&[("", r#"{"retCode":10006,"retMsg":"Too many visits!","result":{}}"#)]);
        let b = Bybit { http, category: "linear".into() };
        for _ in 0..3 {
            let err = b.klines("BTCUSDT", "1h", 0, 10).await.unwrap_err();
            assert!(is_throttled(&err), "Bybit 10006: {err:#}");
        }
        assert_eq!(asked.lock().len(), 1);
    }

    // Bybit's streams, as they came: a bar, and the perpetuals' tickers, whole
    // once and then only what changed.
    #[test]
    fn streams() {
        let m = parse_bybit_message(br#"{"topic":"kline.60.BTCUSDT","data":[{"start":1795672800000,"end":1795676399999,"interval":"60","open":"60790","close":"60636.8","high":"60795","low":"60580","volume":"439.748","turnover":"26671003.3669","confirm":false,"timestamp":1795673060200}],"ts":1795673060200,"type":"snapshot"}"#).unwrap();
        let k = parse_bybit_kline(&m.data).unwrap();
        assert_eq!(k, [(Bar { t: 1795672800000, o: 60790.0, h: 60795.0, l: 60580.0, c: 60636.8, v: 439.748, buy: 0.0 }, false, 1795673060200)]);
        assert!(parse_bybit_message(br#"{"success":false,"ret_msg":"Invalid symbol :[kline.60.NOPE]","conn_id":"x","op":"subscribe"}"#).is_err());
        let b = Bybit { category: "linear".into(), ..Default::default() };
        let mut known = HashMap::new();
        let msgs = [
            (r#"{"symbol":"BTCUSDT","tickDirection":"ZeroMinusTick","price24hPcnt":"0.024789","lastPrice":"60636.80","prevPrice24h":"59170.00","highPrice24h":"61630.80","lowPrice24h":"57257.00","prevPrice1h":"60910.00","markPrice":"60639.08","indexPrice":"60668.12","turnover24h":"7374849821.4910","volume24h":"124620.5510","nextFundingTime":"1795680000000","fundingRate":"0.0001"}"#, 60636.8, 7374849821.491),
            (r#"{"symbol":"BTCUSDT","bid1Price":"60636.80","bid1Size":"0.582"}"#, 60636.8, 7374849821.491),
            (r#"{"symbol":"BTCUSDT","tickDirection":"PlusTick","price24hPcnt":"0.024791","lastPrice":"60636.90","turnover24h":"7374850306.5862","volume24h":"124620.5590","ask1Price":"60636.90","ask1Size":"6.807"}"#, 60636.9, 7374850306.5862),
        ];
        for (msg, last, quote_volume) in msgs {
            let got = b.merge_ticker(&mut known, &serde_json::from_str(msg).unwrap()).unwrap().unwrap();
            assert_eq!(got, Ticker { symbol: "BYBIT:BTCUSDT.P".into(), open: 59170.0, last, quote_volume });
        }
        let none = b.merge_ticker(&mut known, &json!({"symbol": "ETHUSDT", "bid1Price": "1"})).unwrap();
        assert!(none.is_none(), "a ticker with no price");
    }

    #[tokio::test]
    async fn stream_and_watch_subscribe() {
        let (http, asked, peers) = frames_ws(&[
            r#"{"op":"subscribe","success":true}"#,
            r#"{"topic":"kline.60.BTCUSDT","data":[{"start":1,"open":"1","high":"2","low":"0.5","close":"1.5","volume":"3","confirm":true,"timestamp":2}]}"#,
            r#"{"op":"subscribe","success":false,"ret_msg":"over"}"#,
        ]);
        let b = Bybit { http, category: "spot".into() };
        let mut got = Vec::new();
        let err = b.stream("BYBIT:BTCUSDT", "1h", &mut |bar, closed, at| got.push((bar.c, closed, at))).await.unwrap_err();
        assert_eq!(format!("{err:#}"), "bybit stream: bybit subscribe: over");
        assert_eq!(got, [(1.5, true, 2)]);
        assert_eq!(asked.lock()[0], "wss://stream.bybit.com/v5/public/spot");
        let s = sent(&peers);
        assert_eq!(serde_json::from_str::<Value>(&s[0]).unwrap(), json!({"op": "subscribe", "args": ["kline.60.BTCUSDT"]}));
        peers.lock().clear();

        // Ten topics a subscription.
        let ids: Vec<String> = (0..11).map(|i| format!("BYBIT:C{i}USDT")).collect();
        let err = b.watch(&ids, &mut |_| {}).await.unwrap_err();
        assert_eq!(format!("{err:#}"), "bybit watch: bybit subscribe: over");
        assert_eq!(sent(&peers).len(), 2);
    }

    const KLINE: &str = r#"[[1795672800000,"1","2","0.5","1.5","10",1795676400000,"15"]]"#;
    const NO_KLINES: &str = r#"{"retCode":0,"retMsg":"OK","result":{"list":[]}}"#;

    // Every exchange asks for every size by its own name for it: Binance's are
    // OpenBar's, Bybit's minutes and letters, MEXC's own; MEXC's 3 minutes, 2
    // hours and 12 hours, which it lacks, of its 1 minute, hours and 4 hours.
    #[tokio::test]
    async fn exchanges_ask_for_every_size() {
        for (iv, bybit, mexc) in [
            ("1m", "1", "1m"),
            ("3m", "3", "1m"),
            ("5m", "5", "5m"),
            ("15m", "15", "15m"),
            ("30m", "30", "30m"),
            ("1h", "60", "60m"),
            ("2h", "120", "60m"),
            ("4h", "240", "4h"),
            ("12h", "720", "4h"),
            ("1d", "D", "1d"),
            ("1w", "W", "1W"),
            ("1M", "M", "1M"),
        ] {
            let (c, asked) = answers(&[("/klines", KLINE), ("/kline", NO_KLINES)]);
            let has = |v: &str| asked.lock()[0].contains(&format!("interval={v}&"));
            Binance::new(c.clone()).klines("BTCUSDT", iv, 0, 10).await.unwrap();
            assert!(has(iv), "binance {iv}: {:?}", asked.lock());
            asked.lock().clear();
            Bybit { http: c, category: "spot".into() }.klines("BYBIT:BTCUSDT", iv, 0, 10).await.unwrap();
            assert!(has(bybit), "bybit {iv}: {:?}", asked.lock());
            let (c, asked) = answers(&[("endTime=1795672800000&", "[]"), ("/klines", KLINE)]);
            Mexc { http: c }.klines("MEXC:BTCUSDT", iv, 0, 10).await.unwrap();
            assert!(asked.lock()[0].contains(&format!("interval={mexc}&")), "mexc {iv}: {:?}", asked.lock());
        }
    }

    // Days, weeks and months more than one are made of each exchange's own.
    #[tokio::test]
    async fn long_bars_of_your_own() {
        for (iv, base) in [("2d", ["1d", "D", "1d"]), ("15d", ["1d", "D", "1d"]), ("2w", ["1w", "W", "1W"]), ("3M", ["1M", "M", "1M"])] {
            let (c, asked) = answers(&[("/klines", KLINE), ("/kline", NO_KLINES)]);
            let feeds: [(Box<dyn Feed>, &str); 3] = [
                (Box::new(Binance::new(c.clone())), "BTCUSDT"),
                (Box::new(Bybit { http: c.clone(), category: "spot".into() }), "BYBIT:BTCUSDT"),
                (Box::new(Mexc { http: c.clone() }), "MEXC:BTCUSDT"),
            ];
            for ((f, sym), base) in feeds.iter().zip(base) {
                asked.lock().clear();
                f.klines(sym, iv, 0, 10).await.unwrap();
                assert!(asked.lock()[0].contains(&format!("interval={base}&")), "{sym} {iv}: {:?}", asked.lock());
            }
        }
    }

    /// One exchange's market, through the system proxy: a few requests and a
    /// few seconds of its streams.
    pub(crate) async fn live_feed(f: Box<dyn Crypto>, id: &str) {
        for iv in ["1h", "1w"] {
            let bars = f.klines(id, iv, 0, 1000).await.unwrap_or_else(|e| panic!("klines {iv}: {e:#}"));
            assert!(bars.len() >= 200 && bars.is_sorted_by_key(|b| b.t), "klines {iv}: {}", bars.len());
            println!("{id} klines {iv}: {}, from {}, last {:?}", bars.len(), bars[0].t, bars[bars.len() - 1]);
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
        let syms = f.symbols(&[id.to_owned()]).await.unwrap_or_else(|e| panic!("symbols: {e:#}"));
        assert!(syms.len() == 1 && syms[0].name == id && syms[0].tick > 0.0 && syms[0].base == "BTC", "{syms:?}");
        println!("{id} symbols: {:?}", syms[0]);
        let tk = f.tickers().await.unwrap_or_else(|e| panic!("tickers: {e:#}"));
        let x = tk.iter().find(|x| x.symbol == id).expect("no ticker");
        println!("{id} tickers: {}, {x:?}", tk.len());
        if let Some(fu) = f.funder().filter(|_| crate::perp::is_perp(id)) {
            let got = fu.funding(id).await.unwrap_or_else(|e| panic!("funding: {e:#}"));
            assert!(got.mark > 0.0 && got.next >= chrono::Utc::now().timestamp_millis(), "{got:?}");
            println!("{id} funding: {got:?}");
        }
        let mut n = 0;
        let done = tokio::sync::Notify::new();
        let mut on_bar = |b: Bar, closed: bool, at: i64| {
            n += 1;
            if n <= 2 {
                println!("{id} stream 1m: {b:?} closed={closed} at={at}");
            }
            if n == 2 {
                done.notify_one();
            }
        };
        tokio::select! {
            r = f.stream(id, "1m", &mut on_bar) => panic!("stream ended: {r:?}"),
            () = done.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(20)) => panic!("stream: {n} updates"),
        }
        let eth = id.replacen("BTC", "ETH", 1);
        let mut got: HashMap<String, Ticker> = HashMap::new();
        let mut on_ticker = |x: Ticker| {
            if !got.contains_key(&x.symbol) {
                println!("{id} watch: {x:?}");
            }
            got.insert(x.symbol.clone(), x);
            if got.len() == 2 {
                done.notify_one();
            }
        };
        let ids = [id.to_owned(), eth];
        tokio::select! {
            r = f.watch(&ids, &mut on_ticker) => panic!("watch ended: {r:?}"),
            () = done.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(20)) => panic!("watch timed out"),
        }
        for s in &ids {
            let x = &got[s];
            assert!(x.last > 0.0 && x.open > 0.0 && x.quote_volume > 0.0, "watch: {got:?}");
        }
    }

    #[tokio::test]
    #[ignore = "asks Bybit itself"]
    async fn live_bybit() {
        for id in ["BYBIT:BTCUSDT", "BYBIT:BTCUSDT.P"] {
            live_feed(crate::exchange::exchange_of(id).unwrap().feed(Http::default(), id), id).await;
        }
    }
}
