//! Gate's spot pairs and USDT perpetuals (gate.go).
//!
//! Gate's v4 API serves its spot pairs and its USDT perpetuals, each on its
//! own host. From mainland China it takes a proxy (the system's).

use std::{
    any::Any,
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::Context;
use async_trait::async_trait;
use parking_lot::Mutex;
use rb_net::Http;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    binance::{Symbol, Ticker, ohlcv},
    book::{Book, Levels, Price},
    depth::{DepthLevel, OrderBook},
    exchange::code,
    feed::*,
    interval::{Grouping, grouping_of, parse_interval},
    market::{Bar, get, null_default, path_escape, query, query_escape},
    perp::{Funding, is_perp},
    ws::subscribe,
};

pub const GATE_PREFIX: &str = "GATE:";
pub(crate) const GATE_REST: &str = "https://api.gateio.ws/api/v4";
const GATE_WS: &str = "wss://api.gateio.ws/ws/v4/";
const GATE_FUT_WS: &str = "wss://fx-ws.gateio.ws/v4/ws/usdt";

/// The bar lengths Gate has, as OpenBar names them; the rest (3m, 2h, 6h,
/// 12h) are made of them by grouping.
const GATE_LENGTHS: [&str; 10] = ["1m", "5m", "15m", "30m", "1h", "4h", "8h", "1d", "1w", "1M"];

/// How many bars of a length Gate goes back, a few short of its 10000: it
/// answers 400 to a page that begins before them, and the clock moves on
/// while one is asked for.
const GATE_REACH: i64 = 9990;

/// Gate's error for a subscription to a market it has not.
const GATE_BAD_ARGUMENT: i64 = 2;

/// How often the order book is read afresh.
const GATE_BOOK_EVERY: Duration = Duration::from_millis(400);

/// Reads Gate's spot pairs, `perp` false, or its USDT perpetuals, `perp`
/// true, by OpenBar's names for them: "GATE:BTC_USDT", "GATE:BTC_USDT.P".
#[derive(Debug, Clone, Default)]
pub struct Gate {
    pub http: Http,
    pub perp: bool,
    /// Overrides the websocket host in tests.
    pub ws: String,
}

fn num(s: &str) -> anyhow::Result<f64> {
    s.parse().with_context(|| format!("parsing {}", rb_lang::go::quote(s)))
}

/// A row of a futures candlestick: REST's carry the quote volume in "sum",
/// live updates in "a" (and the contract count in "v").
#[derive(Deserialize, Default)]
#[serde(default)]
struct FutRow {
    #[serde(deserialize_with = "null_default")]
    t: i64,
    #[serde(deserialize_with = "null_default")]
    o: String,
    #[serde(deserialize_with = "null_default")]
    h: String,
    #[serde(deserialize_with = "null_default")]
    l: String,
    #[serde(deserialize_with = "null_default")]
    c: String,
    #[serde(deserialize_with = "null_default")]
    a: String, // quote volume
    #[serde(deserialize_with = "null_default")]
    sum: String,
    #[serde(deserialize_with = "null_default")]
    w: bool,
}

/// Decodes a futures.candlesticks update into bars and whether each closed;
/// "sum" is accepted where "a" is missing. An unreadable payload yields none.
fn gate_fut_stream_updates(result: &Value) -> anyhow::Result<Vec<(Bar, bool)>> {
    let Ok(rows) = Vec::<FutRow>::deserialize(result) else {
        return Ok(Vec::new());
    };
    rows.into_iter()
        .map(|r| {
            let quote = if r.a.is_empty() { &r.sum } else { &r.a };
            Ok((gate_fut_bar(r.t, &r.o, &r.h, &r.l, &r.c, quote)?, r.w))
        })
        .collect()
}

/// Each spot row is [time, quote volume, close, high, low, open, base volume,
/// closed], time in seconds.
fn parse_gate_spot_klines(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    let rows: Option<Vec<Vec<String>>> = serde_json::from_slice(body)?;
    rows.unwrap_or_default()
        .iter()
        .map(|r| {
            if r.len() < 7 {
                anyhow::bail!("kline row has {} fields", r.len());
            }
            let sec: i64 = r[0].parse().with_context(|| format!("parsing {}", rb_lang::go::quote(&r[0])))?;
            ohlcv(sec * 1000, [&r[5], &r[3], &r[4], &r[2], &r[6]]).with_context(|| format!("kline {sec}"))
        })
        .collect()
}

/// Each perpetual row is {"t": seconds, "o", "h", "l", "c", "sum": quote
/// volume, "v": contracts}. The base volume is the quote volume over close.
fn parse_gate_fut_klines(body: &[u8]) -> anyhow::Result<Vec<Bar>> {
    let rows: Option<Vec<FutRow>> = serde_json::from_slice(body)?;
    rows.unwrap_or_default()
        .iter()
        .map(|r| gate_fut_bar(r.t, &r.o, &r.h, &r.l, &r.c, &r.sum).with_context(|| format!("kline {}", r.t)))
        .collect()
}

/// A perpetual's bar from its OHLC and quote volume.
fn gate_fut_bar(sec: i64, o: &str, h: &str, l: &str, c: &str, quote: &str) -> anyhow::Result<Bar> {
    let close = num(c)?;
    let quote = num(quote)?;
    let base = if close > 0.0 { quote / close } else { 0.0 };
    ohlcv(sec * 1000, [o, h, l, c, &rb_lang::go::format_float(base, 'f', -1)])
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GatePair {
    #[serde(deserialize_with = "null_default")]
    id: String,
    #[serde(deserialize_with = "null_default")]
    base: String,
    #[serde(deserialize_with = "null_default")]
    quote: String,
    #[serde(deserialize_with = "null_default")]
    trade_status: String,
    #[serde(deserialize_with = "null_default")]
    precision: i64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct GateContract {
    #[serde(deserialize_with = "null_default")]
    pub(crate) name: String,
    #[serde(deserialize_with = "null_default")]
    order_price_round: String,
    #[serde(deserialize_with = "null_default")]
    quanto_multiplier: String,
    #[serde(deserialize_with = "null_default")]
    pub(crate) in_delisting: bool,
    #[serde(deserialize_with = "null_default")]
    pub(crate) contract_type: String,
}

pub(crate) fn gate_split_contract(name: &str) -> (&str, &str) {
    match name.rfind('_') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

// Each perpetual's contract size in its base coin, as Gate's contracts answer
// it, and when it was read. Gate's perpetual order book gives sizes in
// contracts, so the book weighs a level by the contract's quanto_multiplier to
// match Binance's and Bybit's books, which give the base coin.
static GATE_QUANTO: LazyLock<Mutex<HashMap<String, (f64, Instant)>>> = LazyLock::new(Default::default);

/// The base coin one contract of `code` holds. Gate changes it rarely, so it
/// is kept for a while.
async fn gate_quanto_multiplier(http: &Http, code: &str) -> anyhow::Result<f64> {
    let kept = GATE_QUANTO.lock().get(code).copied();
    if let Some((mult, at)) = kept
        && at.elapsed() < Duration::from_secs(600)
    {
        return Ok(mult);
    }
    let body = get(http, &format!("{GATE_REST}/futures/usdt/contracts/{}", path_escape(code))).await?;
    let c: GateContract = serde_json::from_slice(&body)?;
    let mult = c.quanto_multiplier.parse::<f64>().ok().filter(|m| !(*m <= 0.0));
    let Some(mult) = mult else {
        anyhow::bail!("contract {code}: quanto_multiplier {}", rb_lang::go::quote(&c.quanto_multiplier));
    };
    GATE_QUANTO.lock().insert(code.to_owned(), (mult, Instant::now()));
    Ok(mult)
}

/// TradingView's name for a Gate market as OpenBar's: "BTCUSDT" and
/// "BTCUSDT.P" into "GATE:BTC_USDT" and "GATE:BTC_USDT.P". A name that already
/// has Gate's underscore stays as it is.
pub(crate) fn gate_trading_view_name(code: &str) -> String {
    let perp = code.ends_with(".P");
    let mut sym = code.strip_suffix(".P").unwrap_or(code).to_uppercase();
    if !sym.contains('_') {
        // Longer quotes are matched first so USD1, GUSD and RLUSD do not fall into USD.
        for q in ["USDT", "USDC", "FDUSD", "USD1", "GUSD", "RLUSD", "USD", "BTC", "ETH", "BNB", "EUR", "TRY", "DAI"] {
            if sym.len() > q.len() && sym.ends_with(q) {
                sym.insert(sym.len() - q.len(), '_');
                break;
            }
        }
    }
    if perp {
        sym += ".P";
    }
    format!("{GATE_PREFIX}{sym}")
}

/// The symbols named, in that order, from `all`.
fn pick_gate_symbols(names: &[String], all: &[Symbol]) -> anyhow::Result<Vec<Symbol>> {
    names
        .iter()
        .map(|n| all.iter().find(|s| &s.name == n).cloned().with_context(|| format!("gate: no {n}")))
        .collect()
}

/// A [`Ticker`] from Gate's 24h last price, change percentage and quote volume.
fn gate_ticker(id: String, last: &str, change_pct: &str, quote_volume: &str) -> anyhow::Result<Ticker> {
    let last_v = num(last).with_context(|| format!("ticker {id} last"))?;
    let qv = num(quote_volume).with_context(|| format!("ticker {id} volume"))?;
    let open = match change_pct.parse::<f64>() {
        Ok(chg) if chg > -100.0 && last_v > 0.0 => last_v / (1.0 + chg / 100.0),
        _ => 0.0,
    };
    Ok(Ticker { symbol: id, open, last: last_v, quote_volume: qv })
}

/// What Gate's streams send: a subscription's answer or an update's result.
#[derive(Deserialize, Default)]
#[serde(default)]
struct GateWsMessage {
    #[serde(deserialize_with = "null_default")]
    channel: String,
    #[serde(deserialize_with = "null_default")]
    event: String,
    result: Value,
    error: Option<GateWsError>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GateWsError {
    #[serde(deserialize_with = "null_default")]
    code: i64,
    #[serde(deserialize_with = "null_default")]
    message: String,
}

/// One row of a ticker answer or update, spot's (`currency_pair`,
/// `quote_volume`) or a perpetual's (`contract`, `volume_24h_*`).
#[derive(Deserialize, Default)]
#[serde(default)]
struct GateTickerRow {
    #[serde(deserialize_with = "null_default")]
    currency_pair: String,
    #[serde(deserialize_with = "null_default")]
    contract: String,
    #[serde(deserialize_with = "null_default")]
    last: String,
    #[serde(deserialize_with = "null_default")]
    change_percentage: String,
    #[serde(deserialize_with = "null_default")]
    quote_volume: String,
    #[serde(deserialize_with = "null_default")]
    volume_24h_quote: String,
    #[serde(deserialize_with = "null_default")]
    volume_24h_settle: String,
}

/// Decodes a futures.tickers update. Gate sends an array of tickers (one per
/// subscribed contract); a bare object is accepted too.
fn gate_fut_ticker_rows(result: &Value) -> anyhow::Result<Vec<GateTickerRow>> {
    if let Ok(rows) = Vec::<GateTickerRow>::deserialize(result) {
        return Ok(rows);
    }
    Ok(vec![GateTickerRow::deserialize(result)?])
}

impl Gate {
    /// OpenBar's name for Gate's symbol.
    fn id(&self, symbol: &str) -> String {
        if self.perp { format!("{GATE_PREFIX}{symbol}.P") } else { format!("{GATE_PREFIX}{symbol}") }
    }

    /// Gate's name for a bar length: the spot's week is "7d" and its month
    /// "30d".
    fn interval(&self, key: &str) -> anyhow::Result<&'static str> {
        Ok(match key {
            // the perpetuals' "7d" opens on Thursdays
            "1w" if self.perp => "1w",
            "1m" => "1m",
            "5m" => "5m",
            "15m" => "15m",
            "30m" => "30m",
            "1h" => "1h",
            "4h" => "4h",
            "8h" => "8h",
            "1d" => "1d",
            "1w" => "7d",
            "1M" => "30d",
            _ => anyhow::bail!("gate: no bars of {}", rb_lang::go::quote(key)),
        })
    }

    /// How bars of `interval` are made of Gate's; the flag is false for its
    /// own. The perpetuals' months are made of days: their "30d" is thirty
    /// days.
    fn grouping(&self, interval: &str) -> anyhow::Result<(Grouping, bool)> {
        if self.perp && interval == "1M" {
            let iv = parse_interval("1M").context("1M")?;
            return Ok((Grouping::new(iv, "1d", 31, chrono_tz::UTC), true));
        }
        grouping_of(interval, &GATE_LENGTHS, chrono_tz::UTC)
    }

    fn spot_symbol(&self, p: &GatePair) -> Option<Symbol> {
        if p.trade_status != "tradable" || p.base.is_empty() || p.quote.is_empty() || p.precision < 0 {
            return None;
        }
        let tick = format!("1e-{}", p.precision).parse().ok()?;
        Some(Symbol { name: format!("{GATE_PREFIX}{}", p.id), base: p.base.clone(), quote: p.quote.clone(), tick, desc: String::new() })
    }

    fn perp_symbol(&self, c: &GateContract) -> Option<Symbol> {
        if c.in_delisting || c.name.is_empty() {
            return None;
        }
        let (base, quote) = gate_split_contract(&c.name);
        let tick = c.order_price_round.parse::<f64>().ok().filter(|t| !(*t <= 0.0))?;
        // Gate marks a perpetual's kind the way Binance's underlyingType does:
        // stocks, indices, metals, commodities, forex, or "" for a coin's.
        let desc = match c.contract_type.as_str() {
            "stocks" => "股票永续",
            "metals" | "commodities" => "商品永续",
            _ => "",
        };
        Some(Symbol { name: format!("{GATE_PREFIX}{}.P", c.name), base: base.into(), quote: quote.into(), tick, desc: desc.into() })
    }

    /// Keeps a connection open: Gate closes one it has sent nothing on for a
    /// minute, as on a quiet pair's.
    fn ping(&self) -> Value {
        json!({"channel": if self.perp { "futures.ping" } else { "spot.ping" }})
    }

    fn ws_url(&self, channel_perp: &'static str, spot: &'static str) -> String {
        if !self.ws.is_empty() {
            return self.ws.clone();
        }
        if self.perp { channel_perp } else { spot }.into()
    }

    async fn symbols_from<T>(&self, names: &[String], path: &str, one: impl Fn(&T) -> Option<Symbol> + Send) -> anyhow::Result<Vec<Symbol>>
    where
        T: serde::de::DeserializeOwned + Send,
    {
        if let [name] = names {
            let url = format!("{GATE_REST}{path}/{}", path_escape(code(name)));
            let body = get(&self.http, &url).await.context("gate symbols")?;
            let row: T = serde_json::from_slice(&body).context("gate symbols")?;
            return Ok(vec![one(&row).with_context(|| format!("gate: no {name}"))?]);
        }
        let body = get(&self.http, &format!("{GATE_REST}{path}")).await.context("gate symbols")?;
        let rows: Vec<T> = serde_json::from_slice(&body).context("gate symbols")?;
        let all: Vec<Symbol> = rows.iter().filter_map(one).collect();
        pick_gate_symbols(names, &all)
    }

    /// Gate's order book: prices to quantities in the base coin, as Binance's
    /// and Bybit's books give theirs, and its update id. Gate's perpetual book
    /// gives sizes in contracts, so each is times the contract's multiplier.
    async fn book_snapshot(&self, code: &str) -> anyhow::Result<(Levels, Levels, i64)> {
        let mut bids = Levels::new();
        let mut asks = Levels::new();
        if self.perp {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Level {
                #[serde(deserialize_with = "null_default")]
                p: String,
                #[serde(deserialize_with = "null_default")]
                s: i64,
            }
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Reply {
                #[serde(deserialize_with = "null_default")]
                current: f64,
                #[serde(deserialize_with = "null_default")]
                asks: Vec<Level>,
                #[serde(deserialize_with = "null_default")]
                bids: Vec<Level>,
            }
            let mult = gate_quanto_multiplier(&self.http, code).await.context("gate perp book")?;
            let url = format!("{GATE_REST}/futures/usdt/order_book?contract={}&limit=100", query_escape(code));
            let body = get(&self.http, &url).await.context("gate perp book")?;
            let r: Reply = serde_json::from_slice(&body).context("gate perp book")?;
            for (from, to) in [(&r.bids, &mut bids), (&r.asks, &mut asks)] {
                for x in from {
                    if let Ok(p) = x.p.parse::<f64>()
                        && x.s > 0
                    {
                        to.insert(Price(p), x.s as f64 * mult);
                    }
                }
            }
            return Ok((bids, asks, (r.current * 1000.0) as i64));
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Reply {
            #[serde(deserialize_with = "null_default")]
            id: i64,
            #[serde(deserialize_with = "null_default")]
            asks: Vec<Vec<String>>,
            #[serde(deserialize_with = "null_default")]
            bids: Vec<Vec<String>>,
        }
        let url = format!("{GATE_REST}/spot/order_book?currency_pair={}&limit=100&with_id=true", query_escape(code));
        let body = get(&self.http, &url).await.context("gate book")?;
        let r: Reply = serde_json::from_slice(&body).context("gate book")?;
        for (from, to) in [(&r.bids, &mut bids), (&r.asks, &mut asks)] {
            for row in from {
                if let [p, q, ..] = row.as_slice()
                    && let (Ok(p), Ok(q)) = (p.parse::<f64>(), q.parse::<f64>())
                    && q > 0.0
                {
                    to.insert(Price(p), q);
                }
            }
        }
        Ok((bids, asks, r.id))
    }
}

/// Gate's L2 snapshot for the order book and depth panels.
pub(crate) async fn gate_depth(http: &Http, sym: &str, limit: usize) -> anyhow::Result<OrderBook> {
    let g = Gate { http: http.clone(), perp: is_perp(sym), ws: String::new() };
    let (bids, asks, _) = g.book_snapshot(code(sym)).await?;
    fn levels<'a>(side: impl Iterator<Item = (&'a Price, &'a f64)>, limit: usize) -> Vec<DepthLevel> {
        let mut total = 0.0;
        side.take(if limit > 0 { limit } else { usize::MAX })
            .map(|(p, &qty)| {
                total += qty;
                DepthLevel { price: p.0, qty, total }
            })
            .collect()
    }
    Ok(OrderBook {
        symbol: sym.to_owned(),
        bids: levels(bids.iter().rev(), limit),
        asks: levels(asks.iter(), limit),
        updated_at: chrono::Utc::now().timestamp_millis(),
    })
}

#[async_trait]
impl Feed for Gate {
    /// Up to `limit` (at most 1000) bars opening at or before `end`, as
    /// Binance's klines.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = self.grouping(interval)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        let iv = self.interval(interval)?;
        let length = parse_interval(interval).with_context(|| format!("gate: no bars of {}", rb_lang::go::quote(interval)))?;
        let now = chrono::Utc::now().timestamp_millis();
        let last = if end > 0 { end.min(now) } else { now };
        let limit = (limit.min(1000) as i64).min((last - now) / length.ms() + GATE_REACH);
        if limit <= 0 {
            return Ok(Vec::new());
        }
        let limit_s = limit.to_string();
        let to = (end / 1000).to_string();
        let code = code(symbol);
        let mut q = vec![("interval", iv), ("limit", limit_s.as_str())];
        if end > 0 {
            q.push(("to", &to));
        }
        let path = if self.perp {
            q.push(("contract", code));
            "futures/usdt"
        } else {
            q.push(("currency_pair", code));
            "spot"
        };
        let body = get(&self.http, &format!("{GATE_REST}/{path}/candlesticks?{}", query(&q))).await.context("gate klines")?;
        if !self.perp {
            return parse_gate_spot_klines(&body).context("gate klines");
        }
        let mut bars = parse_gate_fut_klines(&body).context("gate klines")?;
        // Gate's futures answer with "to" can hold one bar more than limit.
        let extra = bars.len().saturating_sub(limit as usize);
        bars.drain(..extra);
        Ok(bars)
    }

    /// Follows the current bar as Binance's stream does. Gate's spot and
    /// perpetual candlesticks come over separate websocket hosts.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = self.grouping(interval)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let iv = self.interval(interval)?;
        let channel = if self.perp { "futures.candlesticks" } else { "spot.candlesticks" };
        let url = self.ws_url(GATE_FUT_WS, GATE_WS);
        let sub = json!({
            "time": chrono::Utc::now().timestamp(),
            "channel": channel,
            "event": "subscribe",
            "payload": [iv, code(symbol)],
        });
        subscribe(&self.http, &url, &[sub], Some(&self.ping()), |data| {
            let Ok(m) = serde_json::from_slice::<GateWsMessage>(data) else {
                return Ok(());
            };
            if let Some(e) = &m.error {
                anyhow::bail!("gate {}: {}", m.channel, e.message);
            }
            if m.channel != channel || m.event != "update" {
                return Ok(());
            }
            let at = chrono::Utc::now().timestamp_millis();
            if self.perp {
                for (bar, closed) in gate_fut_stream_updates(&m.result)? {
                    f(bar, closed, at);
                }
                return Ok(());
            }
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Candle {
                t: String,
                o: String,
                h: String,
                l: String,
                c: String,
                a: String, // base volume
                w: bool,
            }
            let Ok(r) = Candle::deserialize(&m.result) else {
                return Ok(());
            };
            let Ok(sec) = r.t.parse::<i64>() else {
                return Ok(());
            };
            f(ohlcv(sec * 1000, [&r.o, &r.h, &r.l, &r.c, &r.a])?, r.w, at);
            Ok(())
        })
        .await
        .context("gate stream")
    }

    /// Looks markets up by name: one by itself, more among them all. One
    /// unknown name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        if self.perp {
            self.symbols_from(names, "/futures/usdt/contracts", |c: &GateContract| self.perp_symbol(c)).await
        } else {
            self.symbols_from(names, "/spot/currency_pairs", |p: &GatePair| self.spot_symbol(p)).await
        }
    }

    /// Follows the markets' last 24 hours as Binance's watch does.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let channel = if self.perp { "futures.tickers" } else { "spot.tickers" };
        let url = self.ws_url(GATE_FUT_WS, GATE_WS);
        let now = chrono::Utc::now().timestamp();
        let subs: Vec<Value> = symbols
            .iter()
            .map(|s| json!({"time": now, "channel": channel, "event": "subscribe", "payload": [code(s)]}))
            .collect();
        subscribe(&self.http, &url, &subs, Some(&self.ping()), |data| {
            let Ok(m) = serde_json::from_slice::<GateWsMessage>(data) else {
                return Ok(());
            };
            if let Some(e) = &m.error {
                // a pair delisted: the others go on
                if m.event == "subscribe" && e.code == GATE_BAD_ARGUMENT {
                    return Ok(());
                }
                anyhow::bail!("gate {}: {}", m.channel, e.message);
            }
            if m.channel != channel || m.event != "update" {
                return Ok(());
            }
            if self.perp {
                for r in gate_fut_ticker_rows(&m.result).unwrap_or_default() {
                    let volume = if r.volume_24h_quote.is_empty() { &r.volume_24h_settle } else { &r.volume_24h_quote };
                    if let Ok(t) = gate_ticker(self.id(&r.contract), &r.last, &r.change_percentage, volume) {
                        f(t);
                    }
                }
                return Ok(());
            }
            if let Ok(r) = GateTickerRow::deserialize(&m.result)
                && let Ok(t) = gate_ticker(format!("{GATE_PREFIX}{}", r.currency_pair), &r.last, &r.change_percentage, &r.quote_volume)
            {
                f(t);
            }
            Ok(())
        })
        .await
        .context("gate watch")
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
    fn book_streamer(&self) -> Option<&dyn BookStreamer> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for Gate {
    /// Every market of Gate's that traded in the last day.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let path = if self.perp { "futures/usdt" } else { "spot" };
        let body = get(&self.http, &format!("{GATE_REST}/{path}/tickers")).await.context("gate tickers")?;
        let rows: Vec<GateTickerRow> = serde_json::from_slice(&body).context("gate tickers")?;
        let mut out = Vec::with_capacity(rows.len());
        for x in &rows {
            let t = if self.perp {
                let volume = if x.volume_24h_quote.is_empty() { &x.volume_24h_settle } else { &x.volume_24h_quote };
                gate_ticker(self.id(&x.contract), &x.last, &x.change_percentage, volume)?
            } else {
                gate_ticker(format!("{GATE_PREFIX}{}", x.currency_pair), &x.last, &x.change_percentage, &x.quote_volume)?
            };
            if t.quote_volume > 0.0 {
                out.push(t);
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl Funder for Gate {
    /// Asks for a perpetual's mark price and funding.
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        if !self.perp {
            anyhow::bail!("gate: {symbol} is no perpetual");
        }
        let code = code(symbol);
        let url = format!("{GATE_REST}/futures/usdt/tickers?contract={}", query_escape(code));
        let body = get(&self.http, &url).await.context("gate funding")?;
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Row {
            #[serde(deserialize_with = "null_default")]
            mark_price: String,
            #[serde(deserialize_with = "null_default")]
            index_price: String,
            #[serde(deserialize_with = "null_default")]
            funding_rate: String,
        }
        let row = match serde_json::from_slice::<Vec<Row>>(&body) {
            Ok(rows) if rows.len() == 1 => rows.into_iter().next(),
            _ => None,
        };
        let row = row.with_context(|| format!("gate funding: no ticker for {symbol}"))?;
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Contract {
            #[serde(deserialize_with = "null_default")]
            funding_next_apply: i64,
            #[serde(deserialize_with = "null_default")]
            funding_interval: i64,
        }
        let url = format!("{GATE_REST}/futures/usdt/contracts/{}", path_escape(code));
        let body = get(&self.http, &url).await.context("gate funding")?;
        let c: Contract = serde_json::from_slice(&body).context("gate funding")?;
        Ok(Funding {
            mark: row.mark_price.parse().unwrap_or(0.0),
            index: row.index_price.parse().unwrap_or(0.0),
            rate: row.funding_rate.parse().unwrap_or(0.0),
            next: c.funding_next_apply * 1000,
            hours: if c.funding_interval > 0 { c.funding_interval as f64 / 3600.0 } else { 0.0 },
        })
    }
}

#[async_trait]
impl BookStreamer for Gate {
    /// Gate's book is read as a fresh snapshot every 400 ms, each handed over
    /// whole, rather than followed diff by diff.
    async fn stream_book(&self, symbol: &str, f: OnBook<'_>) -> anyhow::Result<()> {
        let code = code(symbol);
        loop {
            let (bids, asks, id) = self.book_snapshot(code).await?;
            f(&Book::new(bids, asks, id));
            tokio::time::sleep(GATE_BOOK_EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        depth::fetch_depth,
        exchange::{exchange_of, from_trading_view},
    };
    use rb_net::{Response, Stub, WsMsg, ws_pair};
    use tokio::sync::mpsc;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn spot_klines() {
        let body = br#"[["1797912000","24671516.94786530","45623.7","45914.2","45580.5","45848.6","539.25674000","true"],["1797915600","54920509.83598280","44807.5","45650.9","44723.1","45623.6","1218.88620500","true"]]"#;
        let bars = parse_gate_spot_klines(body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0], Bar { t: 1797912000000, o: 45848.6, h: 45914.2, l: 45580.5, c: 45623.7, v: 539.25674, buy: 0.0 });
        assert!(bars.is_sorted_by_key(|b| b.t));
    }

    #[test]
    fn fut_klines() {
        let body = br#"[{"o":"45827.4","v":23450457,"t":1797912000,"c":"45594.6","l":"45550.8","h":"45888","sum":"107212944.00225"},{"o":"45594.7","v":57389084,"t":1797915600,"c":"44780","l":"44693.2","h":"45629.9","sum":"258434966.75601"}]"#;
        let bars = parse_gate_fut_klines(body).unwrap();
        assert_eq!(bars.len(), 2);
        let b = bars[0];
        assert_eq!((b.t, b.o, b.h, b.l, b.c), (1797912000000, 45827.4, 45888.0, 45550.8, 45594.6));
        let want = 107212944.00225 / 45594.6;
        assert!(b.v >= want * 0.999 && b.v <= want * 1.001, "volume {}, want about {want}", b.v);
    }

    #[test]
    fn intervals() {
        let g = Gate::default();
        for (key, want) in [("1m", "1m"), ("1h", "1h"), ("1d", "1d"), ("1w", "7d"), ("1M", "30d")] {
            assert_eq!(g.interval(key).unwrap(), want, "{key}");
        }
        assert!(g.interval("3m").is_err(), "3m should be grouped, not native");
        for (key, base) in [("3m", "1m"), ("2h", "1h"), ("6h", "1h"), ("12h", "4h")] {
            let (grp, grouped) = grouping_of(key, &GATE_LENGTHS, chrono_tz::UTC).unwrap();
            assert!(grouped && grp.base == base, "{key}: {grp:?}");
        }
        assert!(!grouping_of("1h", &GATE_LENGTHS, chrono_tz::UTC).unwrap().1);
    }

    #[test]
    fn ticker_and_split() {
        let t = gate_ticker("GATE:BTC_USDT".into(), "44880.8", "-2.15", "776833318.39").unwrap();
        assert_eq!((t.symbol.as_str(), t.last, t.quote_volume), ("GATE:BTC_USDT", 44880.8, 776833318.39));
        assert!(t.change() > -0.0216 && t.change() < -0.0214, "change {}", t.change());
        assert_eq!(gate_split_contract("BTC_USDT"), ("BTC", "USDT"));
        assert_eq!(gate_split_contract("1000PEPE_USDT"), ("1000PEPE", "USDT"));
    }

    #[test]
    fn exchange_registration() {
        let ex = exchange_of("GATE:BTC_USDT.P").unwrap();
        assert!(ex.prefix == GATE_PREFIX && is_perp("GATE:BTC_USDT.P"));
        assert_eq!(code("GATE:BTC_USDT.P"), "BTC_USDT");
        for (tv, want) in [
            ("GATEIO:BTCUSDT", "GATE:BTC_USDT"),
            ("GATEIO:BTCUSDT.P", "GATE:BTC_USDT.P"),
            ("GATEIO:ETHBTC", "GATE:ETH_BTC"),
            ("GATEIO:WIFUSDT", "GATE:WIF_USDT"),
            ("GATEIO:BTCUSD", "GATE:BTC_USD"),
            ("GATEIO:BTCUSD1", "GATE:BTC_USD1"),
            ("GATEIO:ETHGUSD", "GATE:ETH_GUSD"),
            ("GATEIO:BTCRLUSD", "GATE:BTC_RLUSD"),
            ("GATE:BTC_USDT", "GATE:BTC_USDT"),
            ("gateio:solusdt", "GATE:SOL_USDT"),
        ] {
            assert_eq!(from_trading_view(tv), want, "{tv}");
        }
        let bad = GateContract { name: "BTC_USDT".into(), order_price_round: "bad".into(), ..Default::default() };
        assert!(Gate::default().perp_symbol(&bad).is_none(), "a contract without a price step was accepted");
    }

    // Gate's contract_type says what a perpetual trades: a stock, a metal or an
    // oil is marked, a coin's is "".
    #[test]
    fn perp_kinds() {
        for (ct, want) in [("stocks", "股票永续"), ("metals", "商品永续"), ("commodities", "商品永续"), ("indices", ""), ("forex", ""), ("", "")] {
            let c: GateContract =
                serde_json::from_value(json!({"name": "NVDA_USDT", "order_price_round": "0.01", "contract_type": ct})).unwrap();
            assert_eq!(Gate::default().perp_symbol(&c).unwrap().desc, want, "{ct}");
        }
    }

    // A perpetual's book gives sizes in contracts, each worth quanto_multiplier
    // of the base coin, so the book and the depth panel weigh a level in coins.
    // Spot sizes are already in the base coin.
    #[tokio::test]
    async fn book_quantities() {
        let http = Stub::http(|r| {
            let path = url::Url::parse(&r.url).unwrap().path().to_owned();
            Ok(Response::ok(match path.as_str() {
                "/api/v4/futures/usdt/contracts/BTC_USDT" => {
                    r#"{"name":"BTC_USDT","order_price_round":"0.1","quanto_multiplier":"0.0001","in_delisting":false}"#
                }
                "/api/v4/futures/usdt/order_book" => {
                    r#"{"current":1797928572.753,"asks":[{"p":"100.2","s":2000},{"p":"100.3","s":500}],"bids":[{"p":"100.1","s":15000},{"p":"100.0","s":250}]}"#
                }
                "/api/v4/spot/order_book" => r#"{"id":7,"asks":[["100.2","0.4"]],"bids":[["100.1","1.5"],["100.0","2"]]}"#,
                _ => return Ok(Response::status(404, "")),
            }))
        });
        let g = Gate { http: http.clone(), perp: true, ws: String::new() };
        let (bids, asks, id) = g.book_snapshot("BTC_USDT").await.unwrap();
        assert_eq!(id, 1797928572753);
        assert!(near(bids[&Price(100.1)], 1.5) && near(bids[&Price(100.0)], 0.025), "{bids:?}");
        assert!(near(asks[&Price(100.2)], 0.2) && near(asks[&Price(100.3)], 0.05), "{asks:?}");
        let ob = fetch_depth(&http, "GATE:BTC_USDT.P", 1).await.unwrap();
        assert!(ob.bids.len() == 1 && ob.asks.len() == 1, "{ob:?}");
        assert!(ob.bids[0].price == 100.1 && near(ob.bids[0].qty, 1.5) && near(ob.asks[0].qty, 0.2), "{ob:?}");
        let spot = Gate { http, perp: false, ws: String::new() };
        let (bids, asks, id) = spot.book_snapshot("BTC_USDT").await.unwrap();
        assert_eq!(id, 7);
        assert!(near(bids[&Price(100.1)], 1.5) && near(asks[&Price(100.2)], 0.4));
    }

    // A futures.candlesticks websocket update carries the quote volume in "a"
    // (the contract count is "v") and has no "sum" field.
    const FUT_CANDLE_UPDATE: &str = r#"{"channel":"futures.candlesticks","event":"update","result":[{"t":1797934620,"c":"45375","h":"45375","l":"45341.8","o":"45355","a":"249907.83075","n":"1m_BTC_USDT","w":false,"v":55087}]}"#;

    #[test]
    fn fut_stream_updates() {
        let m: GateWsMessage = serde_json::from_str(FUT_CANDLE_UPDATE).unwrap();
        let got = gate_fut_stream_updates(&m.result).unwrap();
        assert!(got.len() == 1 && !got[0].1, "{got:?}");
        let b = got[0].0;
        assert_eq!((b.t, b.o, b.h, b.l, b.c), (1797934620000, 45355.0, 45375.0, 45341.8, 45375.0));
        let want = 249907.83075 / 45375.0;
        assert!((b.v - want).abs() <= want * 0.001, "volume {}", b.v);
        // The REST shape, with "sum", still decodes.
        let got = gate_fut_stream_updates(&json!([{"t":1797934620,"o":"1","h":"2","l":"1","c":"2","sum":"100","w":true}])).unwrap();
        assert!(got.len() == 1 && got[0].0.v == 50.0, "{got:?}");
    }

    /// A Gate websocket: each message of a client's goes to `answer`, and what
    /// it returns back to the client.
    fn server(answer: impl Fn(&str) -> Vec<String> + Send + Sync + Clone + 'static) -> Gate {
        let stub = Stub::new(|_| Ok(Response::status(404, ""))).with_ws(move |_| {
            let (ws, mut peer) = ws_pair();
            let answer = answer.clone();
            tokio::spawn(async move {
                while let Some(WsMsg::Text(msg)) = peer.rx.recv().await {
                    for s in answer(&msg) {
                        let _ = peer.tx.send(WsMsg::Text(s));
                    }
                }
            });
            Ok(ws)
        });
        Gate { http: Http::new(stub), perp: false, ws: "ws://gate.test".into() }
    }

    #[tokio::test]
    async fn fut_stream_delivers_bars() {
        let mut g = server(|_| vec![FUT_CANDLE_UPDATE.into()]);
        g.perp = true;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut f = |bar: Bar, _: bool, _: i64| {
            let _ = tx.send(bar);
        };
        let bar = tokio::select! {
            e = g.stream("GATE:BTC_USDT.P", "1m", &mut f) => panic!("stream ended: {e:?}"),
            bar = rx.recv() => bar.unwrap(),
        };
        assert!(bar.t == 1797934620000 && bar.c == 45375.0 && bar.v > 0.0, "{bar:?}");
    }

    const FUT_TICKER_UPDATE: &str = r#"{"channel":"futures.tickers","event":"update","result":[{"contract":"BTC_USDT","last":"45612.5","change_percentage":"0.9220","volume_24h_quote":"3730744834","volume_24h_settle":"3730744834","mark_price":"45612.9"}]}"#;

    #[test]
    fn fut_ticker_rows() {
        let m: GateWsMessage = serde_json::from_str(FUT_TICKER_UPDATE).unwrap();
        let rows = gate_fut_ticker_rows(&m.result).unwrap();
        assert!(rows.len() == 1 && rows[0].contract == "BTC_USDT" && rows[0].last == "45612.5");
        // A bare object decodes as one ticker too.
        let rows = gate_fut_ticker_rows(&json!({"contract":"ETH_USDT","last":"3000","change_percentage":"1","volume_24h_quote":"10"})).unwrap();
        assert!(rows.len() == 1 && rows[0].contract == "ETH_USDT");
    }

    async fn first_ticker(g: &Gate, symbols: &[String]) -> Ticker {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut f = |t: Ticker| {
            let _ = tx.send(t);
        };
        tokio::select! {
            e = g.watch(symbols, &mut f) => panic!("watch ended: {e:?}"),
            t = rx.recv() => t.unwrap(),
        }
    }

    #[tokio::test]
    async fn fut_watch_delivers_tickers() {
        let mut g = server(|_| vec![FUT_TICKER_UPDATE.into()]);
        g.perp = true;
        let t = first_ticker(&g, &["GATE:BTC_USDT.P".into()]).await;
        assert_eq!((t.symbol.as_str(), t.last, t.quote_volume), ("GATE:BTC_USDT.P", 45612.5, 3730744834.0));
    }

    // A watched pair Gate has delisted does not take the others' quotes with it:
    // Gate refuses that subscription alone.
    #[tokio::test]
    async fn watch_outlives_a_delisted_pair() {
        let g = server(|msg| {
            vec![if msg.contains("GONE_USDT") {
                r#"{"channel":"spot.tickers","event":"subscribe","payload":["GONE_USDT"],"error":{"code":2,"message":"unknown currency pair: GONE_USDT"},"result":{"status":"fail"}}"#.into()
            } else {
                r#"{"channel":"spot.tickers","event":"update","result":{"currency_pair":"BTC_USDT","last":"47194","change_percentage":"3.9","quote_volume":"100"}}"#.into()
            }]
        });
        let t = first_ticker(&g, &["GATE:GONE_USDT".into(), "GATE:BTC_USDT".into()]).await;
        assert_eq!(t.symbol, "GATE:BTC_USDT");
    }

    // Gate closes a connection a minute after its last message, and a quiet
    // pair sends none: OpenBar pings, on the spot's channel and the perpetuals'.
    #[tokio::test(start_paused = true)]
    async fn streams_ping() {
        for perp in [false, true] {
            let want = if perp { "futures.ping" } else { "spot.ping" };
            for watch in [false, true] {
                let (tx, mut pinged) = mpsc::unbounded_channel();
                let mut g = server(move |msg| {
                    if msg.contains("ping") {
                        let _ = tx.send(msg.to_owned());
                    }
                    Vec::new()
                });
                g.perp = perp;
                let id = g.id("BTC_USDT");
                let ids = [id.clone()];
                let mut on_bar = |_: Bar, _: bool, _: i64| {};
                let mut on_ticker = |_: Ticker| {};
                let run = async {
                    if watch { g.watch(&ids, &mut on_ticker).await } else { g.stream(&id, "1m", &mut on_bar).await }
                };
                let msg = tokio::select! {
                    e = run => panic!("perp {perp} watch {watch} sent no ping: {e:?}"),
                    m = pinged.recv() => m.unwrap(),
                };
                assert!(msg.contains(want), "{msg}");
            }
        }
    }

    /// Gate's candlesticks as its API answered on 2026-12-23: the limit bars up
    /// to `to`, 400 once they begin over 10000 bars ago; its perpetuals' 7d
    /// opens on Thursdays, their 1w on Mondays, their 30d every thirty days.
    fn candles() -> Http {
        Stub::http(|r| {
            let u = url::Url::parse(&r.url).unwrap();
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned());
            let perp = u.path().contains("/futures/");
            let interval = q("interval").unwrap_or_default();
            let size: i64 = match interval.as_str() {
                "1m" => 60,
                "1h" => 3600,
                "1d" => 86400,
                "1w" | "7d" => 7 * 86400,
                "30d" => 30 * 86400,
                _ => panic!("asked for {}", r.url),
            };
            let shift = if interval == "1w" || interval == "7d" && !perp { 4 * 86400 } else { 0 };
            let now = chrono::Utc::now().timestamp();
            let to: i64 = q("to").map_or(now, |s| s.parse().unwrap());
            let limit: i64 = q("limit").map_or(100, |s| s.parse().unwrap());
            if to - limit * size < now - 10_000 * size {
                return Ok(Response::status(
                    400,
                    r#"{"label":"INVALID_PARAM_VALUE","message":"Candlestick too long ago. Maximum 10000 points ago are allowed"}"#,
                ));
            }
            let last = (to - shift) / size * size + shift;
            let rows: Vec<String> = (0..limit)
                .map(|i| {
                    let s = last - (limit - 1 - i) * size;
                    if perp {
                        format!(r#"{{"t":{s},"o":"10","h":"12","l":"9","c":"10","sum":"100","v":1}}"#)
                    } else {
                        format!(r#"["{s}","100","10","12","9","10","10","true"]"#)
                    }
                })
                .collect();
            Ok(Response::ok(format!("[{}]", rows.join(","))))
        })
    }

    // Weeks open on Monday and months on the 1st, the perpetuals' too.
    #[tokio::test]
    async fn weeks_and_months_follow_the_calendar() {
        use chrono::{DateTime, Datelike, Months, Weekday};
        let at = |t: i64| DateTime::from_timestamp_millis(t).unwrap();
        let g = Gate { http: candles(), perp: true, ws: String::new() };
        let weeks = g.klines("GATE:BTC_USDT.P", "1w", 0, 5).await.unwrap();
        assert_eq!(weeks.len(), 5);
        for b in weeks {
            assert_eq!(at(b.t).weekday(), Weekday::Mon, "a week opens on {}", at(b.t));
        }
        let months = g.klines("GATE:BTC_USDT.P", "1M", 0, 5).await.unwrap();
        assert_eq!(months.len(), 5);
        for (i, b) in months.iter().enumerate() {
            let d = at(b.t);
            assert_eq!(d.day(), 1, "a month opens on {d}");
            if i > 0 {
                assert_eq!(at(months[i - 1].t).checked_add_months(Months::new(1)), Some(d));
            }
        }
    }

    // Gate keeps 10000 bars of a length. Scrolled back to there, a chart gets
    // what is left and then nothing, not an error it would ask again after.
    #[tokio::test]
    async fn history_ends() {
        for id in ["GATE:BTC_USDT", "GATE:BTC_USDT.P"] {
            let g = Gate { http: candles(), perp: is_perp(id), ws: String::new() };
            for (iv, want) in [("1m", 9900), ("3m", 3300)] {
                // Gate's own, and made of them
                let (mut end, mut pages, mut total) = (0, 0, 0);
                while pages < 20 {
                    let bars = g.klines(id, iv, end, 1000).await.unwrap_or_else(|e| panic!("{id} {iv} page {pages}: {e:#}"));
                    total += bars.len();
                    if bars.len() < 1000 {
                        break;
                    }
                    end = bars[0].t - 1;
                    pages += 1;
                }
                assert!(pages < 20 && total >= want, "{id} {iv}: {total} bars in {pages} pages, want over {want} and an end");
            }
        }
    }

    #[tokio::test]
    #[ignore = "asks Gate itself"]
    async fn live_gate() {
        for id in ["GATE:BTC_USDT", "GATE:BTC_USDT.P"] {
            let g = Gate { http: Http::default(), perp: is_perp(id), ws: String::new() };
            crate::hyperliquid::tests::live_feed(&g, id).await;

            let ob = fetch_depth(&g.http, id, 20).await.unwrap();
            assert!(!ob.bids.is_empty() && !ob.asks.is_empty());
            println!("depth: best bid {:?}, best ask {:?}", ob.bids[0], ob.asks[0]);
            assert!(!is_perp(id) || ob.bids[0].qty <= 1000.0, "perp depth quantity is in contracts, not BTC");

            let (tx, mut rx) = mpsc::unbounded_channel();
            let mut f = |b: &Book| {
                let _ = tx.send((b.bids.len(), b.asks.len()));
            };
            let (bids, asks) = tokio::select! {
                e = g.stream_book(id, &mut f) => panic!("StreamBook ended: {e:?}"),
                n = rx.recv() => n.unwrap(),
            };
            assert!(bids > 0 && asks > 0);
        }
    }
}
