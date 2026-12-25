//! Bitget's spot pairs and USDT perpetuals, from two v2 APIs: /api/v2/spot and
//! /api/v2/mix/market (bitget.go). From mainland China it takes a proxy (the
//! system's). Its candles take endTime/startTime in milliseconds and return
//! the oldest first, like Binance's. /candles keeps the bars that opened by
//! endTime, /history-candles only those that closed by it.

use std::{any::Any, collections::HashSet};

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker, ohlcv, ticker},
    exchange::code,
    feed::*,
    interval::{grouping_of, parse_interval},
    market::{Bar, get, null_default, query},
    mexc::pow10,
    perp::Funding,
    ws::subscribe,
};

pub const BITGET_PREFIX: &str = "BITGET:";
const BITGET_REST: &str = "https://api.bitget.com/api/v2";
const BITGET_WS: &str = "wss://ws.bitget.com/v2/ws/public";

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// How far /candles reaches back. Older bars live on /history-candles; without
/// it scrolling left stops about a month early.
const RECENT_CANDLES: i64 = 30 * DAY;

/// The largest limit Bitget's /history-candles accepts. Asking for more is
/// rejected: spot answers 40020, perpetuals 40053 with "limit should be
/// between 1~200". The chart asks for 1000, so history pages must be fetched a
/// page at a time.
const HISTORY_PAGE: usize = 200;

/// The widest startTime..endTime span Bitget's /history-candles accepts. A
/// span over about 90 days is rejected with 40017 "Parameter verification
/// failed startTime || endTime". Short intervals fit (n+2) bars in this window,
/// but daily/weekly bars would span 200+ days, so the window is capped here and
/// the loop pages back with a fresh window.
const HISTORY_WINDOW: i64 = 89 * DAY;

/// The intervals OpenBar names that the feed serves natively; the rest, like
/// 2h, are grouped from them. Both APIs have the same set; only the names they
/// use for them differ ([`granularity`]).
const BITGET_LENGTHS: [&str; 12] = ["1m", "3m", "5m", "15m", "30m", "1h", "4h", "6h", "12h", "1d", "1w", "1M"];

/// Bitget's public stream wants a plain-text ping, not a JSON object: a JSON
/// {"op":"ping"} gets 30002 Unrecognized request and the stream closes.
const BITGET_PING: &str = "ping";

/// Bitget names the same bars differently on its spot and its futures APIs:
/// spot uses 1min and 1day, the futures use 1m and 1D. The non-utc sizes open
/// at 16:00 UTC (Beijing midnight), so the daily, weekly, monthly and longer
/// hours use the utc variants to open at 00:00 UTC on both APIs.
fn granularity(interval: &str, perp: bool) -> &'static str {
    match interval {
        "1m" => if perp { "1m" } else { "1min" },
        "3m" => if perp { "3m" } else { "3min" },
        "5m" => if perp { "5m" } else { "5min" },
        "15m" => if perp { "15m" } else { "15min" },
        "30m" => if perp { "30m" } else { "30min" },
        "1h" => if perp { "1H" } else { "1h" },
        "4h" => if perp { "4H" } else { "4h" },
        "6h" => "6Hutc",
        "12h" => "12Hutc",
        "1d" => "1Dutc",
        "1w" => "1Wutc",
        "1M" => "1Mutc",
        _ => "",
    }
}

/// Bitget's channel name for a bar size. The stream spells the size the
/// futures' way even for spot, e.g. candle1H, candle1m.
fn candle_channel(interval: &str) -> String {
    format!("candle{}", granularity(interval, true))
}

/// The "data" of an answer. Bitget answers 200 with its own code:
/// {"code":"00000", "data": ...}.
fn parse_bitget<T: DeserializeOwned>(body: &[u8]) -> anyhow::Result<T> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Answer {
        #[serde(deserialize_with = "null_default")]
        code: String,
        #[serde(deserialize_with = "null_default")]
        msg: String,
        data: Value,
    }
    let r: Answer = serde_json::from_slice(body)?;
    anyhow::ensure!(r.code == "00000", "{} {}", r.code, r.msg);
    Ok(serde_json::from_value(r.data)?)
}

/// Each row is ["open time", "open", "high", "low", "close", "volume", ...],
/// the oldest first; the spot's eighth field is the quote volume.
fn parse_bitget_klines(rows: &[Vec<String>]) -> anyhow::Result<Vec<Bar>> {
    rows.iter()
        .map(|r| {
            anyhow::ensure!(r.len() >= 6, "kline row has {} fields", r.len());
            let t: i64 = r[0].parse().with_context(|| format!("parsing {}", rb_lang::go::quote(&r[0])))?;
            ohlcv(t, [&r[1], &r[2], &r[3], &r[4], &r[5]]).with_context(|| format!("kline {t}"))
        })
        .collect()
}

/// Every row of a push, oldest first, with their open times: a multi-row frame
/// must not break the stream.
fn parse_bitget_candles(data: &Value) -> anyhow::Result<Vec<Bar>> {
    let rows = Option::<Vec<Vec<String>>>::deserialize(data)?.unwrap_or_default();
    rows.iter()
        .map(|r| {
            anyhow::ensure!(r.len() >= 6, "candle row has {} fields", r.len());
            let t: i64 = r[0].parse().with_context(|| format!("parsing {}", rb_lang::go::quote(&r[0])))?;
            ohlcv(t, [&r[1], &r[2], &r[3], &r[4], &r[5]])
        })
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Listing {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(deserialize_with = "null_default")]
    base_coin: String,
    #[serde(deserialize_with = "null_default")]
    quote_coin: String,
    #[serde(deserialize_with = "null_default")]
    status: String, // the spot's: "online"
    #[serde(deserialize_with = "null_default")]
    symbol_status: String, // the futures': "normal"
    #[serde(deserialize_with = "null_default")]
    symbol_type: String, // the futures': "perpetual"
    #[serde(deserialize_with = "null_default")]
    price_precision: String, // the spot's decimals
    #[serde(deserialize_with = "null_default")]
    price_place: String, // the futures' decimals
    #[serde(deserialize_with = "null_default")]
    price_end_step: String, // the futures' tick, in units of the last decimal
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DayTicker {
    #[serde(deserialize_with = "null_default")]
    symbol: String,
    #[serde(deserialize_with = "null_default")]
    open: String,
    #[serde(rename = "open24h", deserialize_with = "null_default")]
    open_24h: String, // the futures' tickers have no "open"
    #[serde(rename = "lastPr", deserialize_with = "null_default")]
    last: String,
    #[serde(deserialize_with = "null_default")]
    quote_volume: String,
    #[serde(rename = "markPrice", deserialize_with = "null_default")]
    mark: String,
    #[serde(rename = "fundingRate", deserialize_with = "null_default")]
    rate: String,
    #[serde(rename = "nextUpdate", deserialize_with = "null_default")]
    next: String, // the current-fund-rate endpoint's
}

impl DayTicker {
    /// The day's opening price, from either API's field.
    fn day_open(&self) -> &str {
        if self.open.is_empty() { &self.open_24h } else { &self.open }
    }
}

/// Keeps a `null` apart from a field that is not there, as Go's RawMessage
/// does.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Arg {
    #[serde(deserialize_with = "null_default")]
    channel: String,
    #[serde(rename = "instId", deserialize_with = "null_default")]
    inst_id: String,
}

/// A public stream's frame: a channel's data in "data", or an answer to a
/// subscription or a ping in "event".
#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    #[serde(deserialize_with = "null_default")]
    action: String,
    #[serde(deserialize_with = "present")]
    code: Option<Value>,
    #[serde(deserialize_with = "null_default")]
    msg: String,
    #[serde(deserialize_with = "null_default")]
    arg: Arg,
    data: Value,
}

fn parse_bitget_message(data: &[u8]) -> anyhow::Result<Message> {
    // The answer to a text ping is a text pong, not JSON, and carries no data.
    if String::from_utf8_lossy(data).trim().eq_ignore_ascii_case("pong") {
        return Ok(Message::default());
    }
    let m: Message = serde_json::from_slice(data)?;
    // Bitget's ack answers use a numeric 0, its push errors a string code.
    let code = m.code.as_ref().map(Value::to_string).unwrap_or_default();
    let code = code.trim_matches('"');
    anyhow::ensure!(matches!(code, "" | "0" | "00000"), "bitget stream: {code} {}", m.msg);
    Ok(m)
}

/// The subscriptions to `args`, which Bitget takes at most ten at a time.
fn bitget_topics(args: &[Value]) -> Vec<Value> {
    args.chunks(10).map(|c| json!({"op": "subscribe", "args": c})).collect()
}

/// Bitget's spot pairs, market "spot", or its USDT perpetuals, "USDT-FUTURES",
/// by OpenBar's names: "BITGET:BTCUSDT", "BITGET:BTCUSDT.P".
#[derive(Debug, Clone, Default)]
pub struct Bitget {
    pub http: Http,
    /// "spot" or "USDT-FUTURES"
    pub market: String,
}

impl Bitget {
    fn perp(&self) -> bool {
        self.market == "USDT-FUTURES"
    }

    /// OpenBar's name for Bitget's symbol.
    fn id(&self, symbol: &str) -> String {
        let suffix = if self.perp() { ".P" } else { "" };
        format!("{BITGET_PREFIX}{symbol}{suffix}")
    }

    /// Each argument of a subscription names its product line, channel and
    /// instrument.
    fn arg(&self, channel: &str, inst_id: &str) -> Value {
        let inst_type = if self.perp() { "USDT-FUTURES" } else { "SPOT" };
        json!({"instType": inst_type, "channel": channel, "instId": inst_id})
    }

    /// Asks Bitget's `path` with `q` and reads the "data" it answers.
    async fn call<T: DeserializeOwned>(&self, path: &str, q: &[(&str, &str)]) -> anyhow::Result<T> {
        let mut url = format!("{BITGET_REST}{path}");
        if !q.is_empty() {
            url = format!("{url}?{}", query(q));
        }
        parse_bitget(&get(&self.http, &url).await?)
    }

    /// Pages the /history-candles endpoint until it has `limit` bars opening at
    /// or before `end`, oldest first. Each request asks for at most
    /// [`HISTORY_PAGE`] bars and moves end to just before the page's oldest
    /// bar. The endpoint keeps only bars that have closed by endTime, so it is
    /// asked for a bar's length past end; asked for end itself it drops the bar
    /// opening at end, one bar at every page's seam. A start bounds the window
    /// so the endpoint is not asked for all time.
    async fn history_klines(&self, symbol: &str, interval: &str, mut end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let path = if self.perp() { "/mix/market/history-candles" } else { "/spot/market/history-candles" };
        let (mut ivms, mut reach) = (0, 0);
        if let Some(iv) = parse_interval(interval) {
            (ivms, reach) = (iv.ms(), iv.ms());
            if iv.unit == 'M' {
                reach = i64::from(iv.n) * 31 * DAY;
            }
        }
        let mut out: Vec<Bar> = Vec::new();
        while end > 0 && out.len() < limit {
            let n = HISTORY_PAGE.min(limit - out.len());
            let stop = end + reach;
            let (count, stop_ms) = (n.to_string(), stop.to_string());
            let start;
            let mut q = vec![
                ("symbol", code(symbol)),
                ("granularity", granularity(interval, self.perp())),
                ("limit", &count),
                ("endTime", &stop_ms),
            ];
            if self.perp() {
                q.push(("productType", &self.market));
            }
            if ivms > 0 {
                // Bitget rejects spans over ~90 days (40017): daily and longer
                // bars get fewer per page, and the loop pages on.
                let window = ((n as i64 + 2) * ivms).min(HISTORY_WINDOW);
                start = (stop - window).max(0).to_string();
                q.push(("startTime", &start));
            }
            let rows: Option<Vec<Vec<String>>> = self.call(path, &q).await.context("bitget history klines")?;
            let mut got = parse_bitget_klines(&rows.unwrap_or_default())?;
            // Only bars opening by end count: a month is 28 to 31 days, so one
            // opening after end may have closed. Each page thus ends before the
            // last one began, even from an endpoint that ignored endTime.
            got.retain(|bar| bar.t <= end);
            let Some(first) = got.first() else { break };
            end = first.t - 1;
            got.append(&mut out);
            out = got;
        }
        Ok(out)
    }

    /// Keeps the markets trading, and of the futures the USDT perpetuals.
    fn listed(&self, list: Vec<Listing>) -> Vec<Symbol> {
        list.into_iter()
            .filter(|s| {
                if self.perp() {
                    s.symbol_status == "normal" && s.symbol_type == "perpetual" && s.quote_coin == "USDT"
                } else {
                    s.status == "online"
                }
            })
            .map(|s| {
                let tick = if self.perp() {
                    match (s.price_place.parse::<i32>(), s.price_end_step.parse::<f64>()) {
                        (Ok(n), Ok(step)) => step * pow10(n.saturating_neg()),
                        _ => 0.0,
                    }
                } else {
                    s.price_precision.parse::<i32>().map_or(0.0, |n| pow10(n.saturating_neg()))
                };
                Symbol { name: self.id(&s.symbol), base: s.base_coin, quote: s.quote_coin, tick, desc: String::new() }
            })
            .collect()
    }

    /// One ticker from a push; the ticker's own symbol may be absent, so the
    /// subscribed instId names it. The symbol is mapped with `id` so a
    /// perpetual keeps its ".P": otherwise the quote would land under
    /// BITGET:BTCUSDT while the watchlist and tabs look up BITGET:BTCUSDT.P,
    /// leaving their prices blank and frozen.
    fn parse_ticker_event(&self, data: &Value, inst_id: &str) -> anyhow::Result<Ticker> {
        let rows = Option::<Vec<DayTicker>>::deserialize(data)?.unwrap_or_default();
        let [x] = rows.as_slice() else { anyhow::bail!("ticker event has {} rows", rows.len()) };
        let symbol = if x.symbol.is_empty() { inst_id } else { &x.symbol };
        ticker(&self.id(symbol), x.day_open(), &x.last, &x.quote_volume)
    }
}

#[async_trait]
impl Feed for Bitget {
    /// Up to `limit` (at most 1000) bars opening at or before `end`, oldest
    /// first. Bitget's spot and its perpetuals take different names for the
    /// same sizes, so each asks for its own and the rest are grouped.
    async fn klines(&self, symbol: &str, interval: &str, mut end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &BITGET_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        // /candles only reaches back about 30 days. Older ends must use the
        // history endpoint, whose limit caps at 200 and so needs paging.
        if end > 0 && end < chrono::Utc::now().timestamp_millis() - RECENT_CANDLES {
            return self.history_klines(symbol, interval, end, limit).await;
        }
        let (count, end_ms) = (limit.to_string(), end.to_string());
        let mut q = vec![("symbol", code(symbol)), ("granularity", granularity(interval, self.perp())), ("limit", &count)];
        if end > 0 {
            q.push(("endTime", &end_ms));
        }
        let mut path = "/spot/market/candles";
        if self.perp() {
            path = "/mix/market/candles";
            q.push(("productType", &self.market));
        }
        let rows: Option<Vec<Vec<String>>> = self.call(path, &q).await.context("bitget klines")?;
        let mut bars = parse_bitget_klines(&rows.unwrap_or_default())?;
        if bars.len() >= limit {
            return Ok(bars);
        }
        // /candles holds only so many bars (the perpetuals' 1d just 90): the
        // history endpoint has the rest. Should it fail, the next older page
        // asks again and reports it.
        if let Some(first) = bars.first() {
            end = first.t - 1;
        }
        if end <= 0 {
            return Ok(bars);
        }
        let Ok(mut older) = self.history_klines(symbol, interval, end, limit - bars.len()).await else {
            return Ok(bars);
        };
        older.append(&mut bars);
        Ok(older)
    }

    /// Follows the current bar as Binance's does, its updates about once a
    /// second. A frame may hold several rows; each is a bar update.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &BITGET_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let (ch, inst_id) = (candle_channel(interval), code(symbol));
        let subs = bitget_topics(&[self.arg(&ch, inst_id)]);
        subscribe(&self.http, BITGET_WS, &subs, Some(&Value::from(BITGET_PING)), |data| {
            let m = parse_bitget_message(data)?;
            if m.action.is_empty() || m.arg.channel != ch || m.arg.inst_id != inst_id {
                return Ok(());
            }
            for bar in parse_bitget_candles(&m.data)? {
                f(bar, false, bar.t);
            }
            Ok(())
        })
        .await
        .context("bitget stream")
    }

    /// Looks markets up by name, or lists them all for no names. One unknown
    /// name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let all: Option<Vec<Listing>> = if self.perp() {
            self.call("/mix/market/contracts", &[("productType", &self.market)]).await
        } else {
            self.call("/spot/public/symbols", &[]).await
        }
        .context("bitget symbols")?;
        let syms = self.listed(all.unwrap_or_default());
        if names.is_empty() {
            return Ok(syms);
        }
        names.iter().map(|n| syms.iter().find(|s| &s.name == n).cloned().with_context(|| format!("bitget: no {n}"))).collect()
    }

    /// Follows the markets' last 24 hours as Binance's does.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let codes: HashSet<&str> = symbols.iter().map(|s| code(s)).collect();
        let args: Vec<Value> = symbols.iter().map(|s| self.arg("ticker", code(s))).collect();
        subscribe(&self.http, BITGET_WS, &bitget_topics(&args), Some(&Value::from(BITGET_PING)), |data| {
            let m = parse_bitget_message(data)?;
            if m.action.is_empty() || m.arg.channel != "ticker" || !codes.contains(m.arg.inst_id.as_str()) {
                return Ok(());
            }
            f(self.parse_ticker_event(&m.data, &m.arg.inst_id)?);
            Ok(())
        })
        .await
        .context("bitget watch")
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
impl Crypto for Bitget {
    /// Every market traded in the last day. The futures' list holds their mark
    /// price and funding too, which `funding` reads from its own.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let list: Option<Vec<DayTicker>> = if self.perp() {
            self.call("/mix/market/tickers", &[("productType", &self.market)]).await
        } else {
            self.call("/spot/market/tickers", &[]).await
        }
        .context("bitget tickers")?;
        let mut out = Vec::new();
        for x in list.unwrap_or_default() {
            if self.perp() && (x.symbol.contains('_') || !x.symbol.ends_with("USDT")) {
                continue;
            }
            let t = ticker(&self.id(&x.symbol), x.day_open(), &x.last, &x.quote_volume)?;
            if t.quote_volume > 0.0 {
                out.push(t);
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl Funder for Bitget {
    /// A perpetual's mark price and funding. Bitget splits the two across the
    /// tickers' and the current-fund-rate's endpoints.
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        anyhow::ensure!(self.perp(), "bitget: {symbol} is no perpetual");
        let inst = code(symbol);
        // The tickers endpoint ignores symbol and answers with them all: find
        // ours here rather than trusting the query.
        let ticks: Option<Vec<DayTicker>> =
            self.call("/mix/market/tickers", &[("productType", &self.market)]).await.context("bitget funding")?;
        let ticks = ticks.unwrap_or_default();
        let tick = ticks.iter().find(|x| x.symbol == inst).with_context(|| format!("bitget funding: no {symbol}"))?;
        let rates: Option<Vec<DayTicker>> = self
            .call("/mix/market/current-fund-rate", &[("productType", &self.market), ("symbol", inst)])
            .await
            .context("bitget funding rate")?;
        let rates = rates.unwrap_or_default();
        let [rate] = rates.as_slice() else { anyhow::bail!("bitget funding rate: {} for {symbol}", rates.len()) };
        let quote = rb_lang::go::quote;
        Ok(Funding {
            mark: tick.mark.parse().map_err(|_| anyhow::anyhow!("bitget mark price {}", quote(&tick.mark)))?,
            rate: rate.rate.parse().map_err(|_| anyhow::anyhow!("bitget funding rate {}", quote(&rate.rate)))?,
            next: rate.next.parse().map_err(|_| anyhow::anyhow!("bitget funding time {}", quote(&rate.next)))?,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bybit::tests::{frames_ws, live_feed, sent},
        exchange::exchange_of,
        testutil::answers,
    };
    use rb_net::{Request, Response, Stub};

    const FUTURES: &str = "USDT-FUTURES";

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).into()).collect()
    }

    fn spot(http: Http) -> Bitget {
        Bitget { http, market: "spot".into() }
    }

    fn perp(http: Http) -> Bitget {
        Bitget { http, market: FUTURES.into() }
    }

    fn bar(t: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { t, o, h, l, c, v, buy: 0.0 }
    }

    #[test]
    fn exchange_of_bitget() {
        for (id, symbol) in [("BITGET:BTCUSDT", "BTCUSDT"), ("BITGET:BTCUSDT.P", "BTCUSDT"), ("BITGET:1000PEPEUSDT", "1000PEPEUSDT")] {
            let ex = exchange_of(id).unwrap();
            let f = ex.feed(Http::default(), id);
            let b = (*f).as_any().downcast_ref::<Bitget>().expect(id);
            assert_eq!((ex.name, code(id), b.perp()), ("Bitget", symbol, id.ends_with(".P")), "{id}");
        }
    }

    const SIZES: [&str; 12] = ["1m", "3m", "5m", "15m", "30m", "1h", "4h", "6h", "12h", "1d", "1w", "1M"];

    #[test]
    fn granularities() {
        // The utc variants open at 00:00 UTC, unlike 1day/1D which open at
        // 16:00 UTC (Beijing midnight).
        let spot = ["1min", "3min", "5min", "15min", "30min", "1h", "4h", "6Hutc", "12Hutc", "1Dutc", "1Wutc", "1Mutc"];
        let perp = ["1m", "3m", "5m", "15m", "30m", "1H", "4H", "6Hutc", "12Hutc", "1Dutc", "1Wutc", "1Mutc"];
        for (i, iv) in SIZES.iter().enumerate() {
            assert_eq!((granularity(iv, false), granularity(iv, true)), (spot[i], perp[i]), "{iv}");
        }
        // The supported sizes cover every interval OpenBar's chart offers: the
        // rest are grouped from them.
        for iv in ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "1w", "1M"] {
            grouping_of(iv, &BITGET_LENGTHS, chrono_tz::UTC).unwrap();
        }
    }

    #[tokio::test]
    async fn klines_spot() {
        // The v2 candles endpoint returns rows oldest first; the times are the
        // bar opens in milliseconds, as in Binance's answer.
        let body = r#"{"code":"00000","msg":"success","data":[
            ["1796648400000","1","2","0.5","1.5","30","45","45"],
            ["1796652000000","2","3","1","2.5","20","50","50"],
            ["1796655600000","3","4","2","3.5","10","35","35"]
        ]}"#;
        let (c, asked) = answers(&[("market/candles", body)]);
        let got = spot(c).klines("BITGET:BTCUSDT", "1h", 1796655600000, 3).await.unwrap();
        let want = [
            bar(1796648400000, 1.0, 2.0, 0.5, 1.5, 30.0),
            bar(1796652000000, 2.0, 3.0, 1.0, 2.5, 20.0),
            bar(1796655600000, 3.0, 4.0, 2.0, 3.5, 10.0),
        ];
        assert_eq!(got, want);
        let u = asked.lock()[0].clone();
        for part in ["granularity=1h", "endTime=1796655600000", "symbol=BTCUSDT", "limit=3"] {
            assert!(u.contains(part), "klines URL {u} missing {part}");
        }
    }

    #[tokio::test]
    async fn klines_perp() {
        let (c, asked) = answers(&[("candles", r#"{"code":"00000","data":[["1796655600000","3","4","2","3.5","10","35"]]}"#)]);
        perp(c).klines("BITGET:BTCUSDT.P", "1h", 0, 1).await.unwrap();
        let u = asked.lock()[0].clone();
        for part in ["granularity=1H", "productType=USDT-FUTURES"] {
            assert!(u.contains(part), "perp klines URL {u} missing {part}");
        }
    }

    /// Answers like Bitget: /candles keeps the bars that opened by endTime but
    /// holds only the newest `recent` of them; /history-candles keeps the bars
    /// that closed by endTime, at most 200 a page and 90 days a window. The
    /// market lists bars every `iv` from `listed` to `newest`.
    fn fake(is_perp: bool, gran: &'static str, iv: i64, listed: i64, newest: i64, recent: i64) -> Http {
        Stub::http(move |r: &Request| {
            let u = url::Url::parse(&r.url).unwrap();
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned());
            let num = |k: &str, def: i64| q(k).and_then(|s| s.parse().ok()).unwrap_or(def);
            let (end, start, limit) = (num("endTime", newest), num("startTime", 0), num("limit", 100) as usize);
            let mut want = "/api/v2/spot/";
            if is_perp {
                want = "/api/v2/mix/";
                assert_eq!(q("productType").as_deref(), Some(FUTURES), "no productType: {}", r.url);
            }
            assert!(u.path().starts_with(want), "asked {}, want {want}", r.url);
            assert_eq!(q("granularity").as_deref(), Some(gran));
            let history = u.path().ends_with("/history-candles");
            if history {
                assert!(limit <= 200, "history limit {limit} over 200");
                assert!(end - start <= 90 * DAY, "history window over 90 days");
            }
            let keep = |bar: i64| if history { bar + iv <= end && bar >= start } else { bar <= end && bar > newest - recent * iv };
            let mut rows: Vec<String> = Vec::new();
            let mut t = newest;
            while t >= listed && rows.len() < limit {
                if keep(t) {
                    rows.push(format!(r#"["{t}","1","2","0.5","1.5","10"]"#));
                }
                t -= iv;
            }
            rows.reverse();
            Ok(Response::ok(format!(r#"{{"code":"00000","data":[{}]}}"#, rows.join(","))))
        })
    }

    // Scrolling back page by page, as the chart does, must reach the listing
    // with every bar once: across /candles' end, the history endpoint's 200-bar
    // pages and its 90-day windows. Asking history for the old end dropped one
    // bar at every seam (it keeps closed bars), and the perpetuals' daily chart
    // opened with /candles' 90 bars only.
    #[tokio::test]
    async fn klines_page_without_gaps() {
        for (name, interval, gran, symbol, is_perp, iv, recent) in [
            ("spot 1h", "1h", "1h", "BITGET:BTCUSDT", false, HOUR, 720),
            ("perp 1h", "1h", "1H", "BITGET:BTCUSDT.P", true, HOUR, 720),
            ("perp 1d", "1d", "1Dutc", "BITGET:BTCUSDT.P", true, DAY, 90),
            ("spot 1w", "1w", "1Wutc", "BITGET:BTCUSDT", false, 7 * DAY, 100),
        ] {
            let newest = chrono::Utc::now().timestamp_millis() / iv * iv;
            let listed = newest - 2500 * iv;
            let http = fake(is_perp, gran, iv, listed, newest, recent);
            let b = if is_perp { perp(http) } else { spot(http) };
            let mut all: Vec<Bar> = Vec::new();
            let mut end = 0;
            for page in 0.. {
                let mut bars = b.klines(symbol, interval, end, 1000).await.unwrap_or_else(|e| panic!("{name} page {page}: {e:#}"));
                if page == 0 {
                    assert_eq!(bars.len(), 1000, "{name}: first page");
                }
                let Some(first) = bars.first() else { break };
                end = first.t - 1;
                bars.append(&mut all);
                all = bars;
            }
            assert_eq!((all.len(), all[0].t, all[all.len() - 1].t), (2501, listed, newest), "{name}");
            for w in all.windows(2) {
                assert_eq!(w[1].t, w[0].t + iv, "{name}: a gap");
            }
        }
    }

    // A page that ignores endTime (repeats its oldest bar) must end paging
    // instead of prepending the same bars forever.
    #[tokio::test]
    async fn history_klines_repeated_page() {
        let iv = HOUR;
        let oldest: i64 = 1_767_225_600_000; // 2026-01-01
        // Always answer the same 200 bars, oldest first, regardless of endTime.
        let rows: Vec<String> = (0..200).map(|i| format!(r#"["{}","1","2","0.5","1.5","10"]"#, oldest + i * iv)).collect();
        let (c, asked) = answers(&[("candles", &format!(r#"{{"code":"00000","data":[{}]}}"#, rows.join(",")))]);
        let got = spot(c).klines("BITGET:BTCUSDT", "1h", oldest + 1000 * iv, 1000).await.unwrap();
        assert_eq!(got.len(), 200, "a repeated page");
        assert_eq!(asked.lock().len(), 2);
    }

    #[tokio::test]
    async fn symbols_spot() {
        let body = r#"{"code":"00000","data":[
            {"symbol":"BTCUSDT","baseCoin":"BTC","quoteCoin":"USDT","status":"online","pricePrecision":"2"},
            {"symbol":"BONUSUSDT","baseCoin":"BONUS","quoteCoin":"USDT","status":"offline","pricePrecision":"2"}
        ]}"#;
        let (c, _) = answers(&[("spot/public/symbols", body)]);
        let b = spot(c);
        let got = b.symbols(&names(&["BITGET:BTCUSDT"])).await.unwrap();
        assert_eq!(got, [Symbol { name: "BITGET:BTCUSDT".into(), base: "BTC".into(), quote: "USDT".into(), tick: 0.01, desc: String::new() }]);
        assert!(b.symbols(&names(&["BITGET:NOPEUSDT"])).await.is_err(), "unknown symbol was accepted");
        assert_eq!(b.symbols(&[]).await.unwrap(), got);
    }

    #[tokio::test]
    async fn perp_symbols_and_funding() {
        let symbols = r#"{"code":"00000","data":[
            {"symbol":"BTCUSDT","baseCoin":"BTC","quoteCoin":"USDT","symbolStatus":"normal","symbolType":"perpetual","pricePlace":"1","priceEndStep":"1"},
            {"symbol":"DOGEUSDT","baseCoin":"DOGE","quoteCoin":"USDT","symbolStatus":"normal","symbolType":"perpetual","pricePlace":"5","priceEndStep":"1"},
            {"symbol":"BTCUSD_250326","baseCoin":"BTC","quoteCoin":"USD","symbolStatus":"normal","symbolType":"futures","priceEndStep":"1"}
        ]}"#;
        let tickers = r#"{"code":"00000","data":[{"symbol":"BTCUSDT","open":"100","lastPr":"110","quoteVolume":"1000","markPrice":"109","fundingRate":"-0.0001"}]}"#;
        let rates = r#"{"code":"00000","data":[{"symbol":"BTCUSDT","fundingRate":"0.0001","nextUpdate":"1796659200000"}]}"#;
        let (c, _) = answers(&[("market/contracts", symbols), ("market/tickers", tickers), ("current-fund-rate", rates)]);
        let b = perp(c);
        let syms = b.symbols(&names(&["BITGET:BTCUSDT.P", "BITGET:DOGEUSDT.P"])).await.unwrap();
        let sym = |name: &str, base: &str, tick| Symbol { name: name.into(), base: base.into(), quote: "USDT".into(), tick, desc: String::new() };
        assert_eq!(syms, [sym("BITGET:BTCUSDT.P", "BTC", 0.1), sym("BITGET:DOGEUSDT.P", "DOGE", 0.00001)]);
        let f = b.funding("BITGET:BTCUSDT.P").await.unwrap();
        assert_eq!(f, Funding { mark: 109.0, rate: 0.0001, next: 1796659200000, ..Default::default() });
    }

    #[tokio::test]
    async fn tickers() {
        let body = r#"{"code":"00000","data":[
            {"symbol":"BTCUSDT","open":"100","lastPr":"110","quoteVolume":"1000"},
            {"symbol":"ZEROUSDT","open":"1","lastPr":"2","quoteVolume":"0"}
        ]}"#;
        let (c, _) = answers(&[("spot/market/tickers", body)]);
        let got = spot(c).tickers().await.unwrap();
        assert_eq!(got, [Ticker { symbol: "BITGET:BTCUSDT".into(), open: 100.0, last: 110.0, quote_volume: 1000.0 }]);
    }

    #[tokio::test]
    async fn error_answer() {
        let (c, _) = answers(&[("spot/market/tickers", r#"{"code":"400172","msg":"bad parameter","data":null}"#)]);
        let err = spot(c).tickers().await.unwrap_err();
        assert_eq!(format!("{err:#}"), "bitget tickers: 400172 bad parameter");
    }

    #[test]
    fn candle_channels() {
        for (iv, want) in [("1m", "candle1m"), ("1h", "candle1H"), ("4h", "candle4H"), ("6h", "candle6Hutc"), ("12h", "candle12Hutc"), ("1d", "candle1Dutc"), ("1w", "candle1Wutc"), ("1M", "candle1Mutc")] {
            assert_eq!(candle_channel(iv), want);
        }
    }

    #[test]
    fn ping_is_text() {
        assert_eq!(BITGET_PING, "ping", "plain text");
    }

    const CANDLES: &str = r#"{"action":"update","arg":{"channel":"candle1m","instId":"BTCUSDT"},"data":[["1796655600000","3","4","2","3.5","10","35"],["1796655660000","3.5","4.5","3","4","12","37"]],"ts":1796656356693}"#;
    const TICKER: &str = r#"{"action":"snapshot","arg":{"channel":"ticker","instId":"BTCUSDT"},"data":[{"lastPr":"110","open24h":"100","quoteVolume":"1000"}]}"#;
    const ERROR: &str = r#"{"event":"error","code":30016,"msg":"Param error"}"#;

    #[test]
    fn parse_messages() {
        // A subscription ack: no data, must not be treated as a bar.
        let m = parse_bitget_message(br#"{"event":"subscribe","arg":{"instType":"SPOT","channel":"candle1H","instId":"BTCUSDT"}}"#).unwrap();
        assert_eq!(m.action, "");
        // A text pong answers the text ping; it must not reach the JSON parser.
        assert_eq!(parse_bitget_message(b"pong").unwrap().action, "");
        // A candle push may carry two rows; every row is a bar update.
        let m = parse_bitget_message(CANDLES.as_bytes()).unwrap();
        let bars = parse_bitget_candles(&m.data).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!((bars[1].t, bars[0].c, bars[1].c), (1796655660000, 3.5, 4.0));
        // An error frame is surfaced.
        assert!(parse_bitget_message(ERROR.as_bytes()).is_err(), "an error frame was accepted");
        // A ticker push may omit the symbol; the subscribed instId names it.
        let m = parse_bitget_message(TICKER.as_bytes()).unwrap();
        let tk = spot(Http::default()).parse_ticker_event(&m.data, &m.arg.inst_id).unwrap();
        assert_eq!((tk.symbol.as_str(), tk.open, tk.last), ("BITGET:BTCUSDT", 100.0, 110.0));
        // A perpetual's pushed ticker must keep its .P so it matches the name
        // the watchlist and top tabs quote by; otherwise prices stay blank.
        let tk = perp(Http::default()).parse_ticker_event(&m.data, &m.arg.inst_id).unwrap();
        assert_eq!((tk.symbol.as_str(), tk.last), ("BITGET:BTCUSDT.P", 110.0));
    }

    #[tokio::test]
    async fn stream_and_watch_subscribe() {
        let (http, _, peers) = frames_ws(&["pong", CANDLES, TICKER, ERROR]);
        let b = perp(http);
        let mut bars = Vec::new();
        let err = b.stream("BITGET:BTCUSDT.P", "1m", &mut |bar, closed, at| bars.push((bar.c, closed, at))).await.unwrap_err();
        assert_eq!(format!("{err:#}"), "bitget stream: bitget stream: 30016 Param error");
        assert_eq!(bars, [(3.5, false, 1796655600000), (4.0, false, 1796655660000)]);
        assert_eq!(
            serde_json::from_str::<Value>(&sent(&peers)[0]).unwrap(),
            json!({"op": "subscribe", "args": [{"instType": FUTURES, "channel": "candle1m", "instId": "BTCUSDT"}]})
        );
        peers.lock().clear();
        // Ten markets a subscription; a push for one not asked for is left out.
        let ids: Vec<String> = std::iter::once("BITGET:BTCUSDT.P".to_owned()).chain((0..10).map(|i| format!("BITGET:C{i}USDT.P"))).collect();
        let mut got = Vec::new();
        assert!(b.watch(&ids, &mut |t| got.push(t.symbol)).await.is_err());
        assert_eq!(got, ["BITGET:BTCUSDT.P"]);
        assert_eq!(sent(&peers).len(), 2);
    }

    #[tokio::test]
    #[ignore = "asks Bitget itself"]
    async fn live_bitget() {
        for id in ["BITGET:BTCUSDT", "BITGET:BTCUSDT.P"] {
            live_feed(exchange_of(id).unwrap().feed(Http::default(), id), id).await;
        }
    }
}
