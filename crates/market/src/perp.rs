//! Binance's USDⓈ-M perpetual futures (perp.go): perpetual contracts on coins,
//! and on stocks and gold too (Binance calls those TradFi perpetuals). Their
//! API has no mirror like data-api.binance.vision: fapi.binance.com and
//! fstream.binance.com take a proxy from mainland China (the system's). The
//! streams of market data are under /market: the old /ws and /stream still take
//! a connection but send nothing on it.

use std::any::Any;

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::{Deserialize, Serialize};

use crate::{
    binance::{Symbol, Ticker, parse_kline_event, parse_klines, parse_mini_ticker, parse_tickers},
    exchange::BINANCE_LENGTHS,
    feed::{BookStreamer, Crypto, DerivSource, Feed, Funder, LiqSource, OnBar, OnTicker, TradeFeed},
    interval::grouping_of,
    market::{Bar, get, null_default, query, query_escape},
    mt5::is_mt5,
    ws::stream_from,
};

pub(crate) const PERP_REST: &str = "https://fapi.binance.com";
const PERP_WS: &str = "wss://fstream.binance.com";

/// Whether OpenBar's name for a market is a perpetual's: its symbol and ".P",
/// as TradingView writes it, "BTCUSDT.P". An MT5 broker's own suffix is not
/// one.
pub fn is_perp(id: &str) -> bool {
    id.len() > 2 && id.ends_with(".P") && !is_mt5(id)
}

/// Binance's symbol for a perpetual OpenBar names `id`.
pub(crate) fn perp_symbol(id: &str) -> &str {
    id.strip_suffix(".P").unwrap_or(id)
}

/// Reads Binance's perpetuals, by OpenBar's names for them. The hosts are ""
/// for Binance's; tests set them.
#[derive(Debug, Clone, Default)]
pub struct Perp {
    pub http: Http,
    pub base: String,
    pub ws: String,
    /// The daily archives' host, as `base`.
    pub archive: String,
}

impl Perp {
    pub fn new(http: Http) -> Self {
        Self { http, ..Default::default() }
    }

    pub(crate) fn rest_url(&self) -> &str {
        if self.base.is_empty() { PERP_REST } else { &self.base }
    }

    pub(crate) fn ws_url(&self) -> &str {
        if self.ws.is_empty() { PERP_WS } else { &self.ws }
    }
}

#[async_trait]
impl Feed for Perp {
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let (g, grouped) = grouping_of(interval, &BINANCE_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.klines(self, symbol, end, limit, 1000).await;
        }
        let (limit, end_time) = (limit.to_string(), end.to_string());
        let mut q = vec![("symbol", perp_symbol(symbol)), ("interval", interval), ("limit", &limit)];
        if end > 0 {
            q.push(("endTime", &end_time));
        }
        let url = format!("{}/fapi/v1/klines?{}", self.rest_url(), query(&q));
        parse_klines(&get(&self.http, &url).await.context("binance perp klines")?)
    }

    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let (g, grouped) = grouping_of(interval, &BINANCE_LENGTHS, chrono_tz::UTC)?;
        if grouped {
            return g.stream(self, symbol, f).await;
        }
        let url = format!("{}/market/ws/{}@kline_{interval}", self.ws_url(), perp_symbol(symbol).to_lowercase());
        stream_from(&self.http, &url, |data| {
            let (bar, closed, at) = parse_kline_event(data)?;
            f(bar, closed, at);
            Ok(())
        })
        .await
        .context("binance perp stream")
    }

    /// Looks perpetuals up. Binance answers with all of them at once (50 KB
    /// compressed); one unknown name fails the lookup.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let url = format!("{}/fapi/v1/exchangeInfo", self.rest_url());
        let body = get(&self.http, &url).await.context("binance perp symbols")?;
        let all = parse_perp_symbols(&body).context("binance perp symbols")?;
        names
            .iter()
            .map(|n| all.iter().find(|s| &s.name == n).cloned().with_context(|| format!("binance perp: no {n}")))
            .collect()
    }

    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let streams: Vec<String> = symbols.iter().map(|s| format!("{}@miniTicker", perp_symbol(s).to_lowercase())).collect();
        let url = format!("{}/market/stream?streams={}", self.ws_url(), streams.join("/"));
        stream_from(&self.http, &url, |data| {
            let mut t = parse_mini_ticker(data)?;
            t.symbol += ".P";
            f(t);
            Ok(())
        })
        .await
        .context("binance perp watch")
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
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        Some(self)
    }
    fn deriv_source(&self) -> Option<&dyn DerivSource> {
        Some(self)
    }
    fn liq_source(&self) -> Option<&dyn LiqSource> {
        Some(self)
    }
}

#[async_trait]
impl Crypto for Perp {
    /// Every perpetual traded in the last two days, for the search; the
    /// quarterly contracts (BTCUSDT_261225) are left out.
    async fn tickers(&self) -> anyhow::Result<Vec<Ticker>> {
        let url = format!("{}/fapi/v1/ticker/24hr", self.rest_url());
        let body = get(&self.http, &url).await.context("binance perp tickers")?;
        let mut all = parse_tickers(&body, chrono::Utc::now().timestamp_millis() - 48 * 3_600_000).context("binance perp tickers")?;
        all.retain(|t| !t.symbol.contains('_'));
        for t in &mut all {
            t.symbol += ".P";
        }
        Ok(all)
    }
}

/// Keeps the perpetuals trading: coins' and TradFi's, not the quarterly
/// contracts nor those settling.
fn parse_perp_symbols(body: &[u8]) -> anyhow::Result<Vec<Symbol>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Filter {
        #[serde(deserialize_with = "null_default")]
        filter_type: String,
        #[serde(deserialize_with = "null_default")]
        tick_size: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Contract {
        symbol: String,
        contract_type: String,
        status: String,
        base_asset: String,
        quote_asset: String,
        underlying_type: String,
        filters: Vec<Filter>,
    }
    #[derive(Deserialize)]
    struct Info {
        #[serde(default)]
        symbols: Vec<Contract>,
    }
    let r: Info = serde_json::from_slice(body)?;
    Ok(r.symbols
        .into_iter()
        .filter(|s| s.status == "TRADING" && matches!(s.contract_type.as_str(), "PERPETUAL" | "TRADIFI_PERPETUAL"))
        .map(|s| {
            // EQUITY is a US stock; KR_EQUITY, HK_EQUITY, TW_EQUITY and
            // CN_EQUITY (SKHYNIX, TENCENT) the others.
            let desc = if s.underlying_type.ends_with("EQUITY") {
                "股票永续"
            } else if s.underlying_type == "COMMODITY" {
                "商品永续"
            } else {
                ""
            };
            let tick = s.filters.iter().filter(|f| f.filter_type == "PRICE_FILTER").next_back().and_then(|f| f.tick_size.parse().ok());
            Symbol {
                name: format!("{}.P", s.symbol),
                base: s.base_asset,
                quote: s.quote_asset,
                tick: tick.unwrap_or(0.0),
                desc: desc.into(),
            }
        })
        .collect())
}

/// A perpetual's mark price and funding: the rate the next settlement pays, as
/// a fraction, longs to shorts when positive, and when; Binance's also its
/// index price, and how many hours apart it settles once `funding_hours` told
/// it (0 unknown).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Funding {
    pub mark: f64,
    pub rate: f64,
    pub next: i64, // Unix ms
    pub index: f64,
    pub hours: f64,
}

#[async_trait]
impl Funder for Perp {
    async fn funding(&self, symbol: &str) -> anyhow::Result<Funding> {
        let url = format!("{}/fapi/v1/premiumIndex?symbol={}", self.rest_url(), query_escape(perp_symbol(symbol)));
        parse_funding(&get(&self.http, &url).await.context("binance funding")?)
    }

    /// Binance lists only those not 8 hours apart.
    async fn funding_hours(&self, symbol: &str) -> anyhow::Result<f64> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Row {
            symbol: String,
            #[serde(deserialize_with = "null_default")]
            funding_interval_hours: f64,
        }
        let url = format!("{}/fapi/v1/fundingInfo", self.rest_url());
        let body = get(&self.http, &url).await.context("binance funding info")?;
        let rows: Vec<Row> = serde_json::from_slice(&body).context("binance funding info")?;
        let listed = rows.iter().find(|r| r.symbol == perp_symbol(symbol) && r.funding_interval_hours > 0.0);
        Ok(listed.map_or(8.0, |r| r.funding_interval_hours))
    }
}

fn parse_funding(body: &[u8]) -> anyhow::Result<Funding> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Premium {
        mark_price: String,
        index_price: String,
        last_funding_rate: String,
        next_funding_time: i64,
    }
    let r: Premium = serde_json::from_slice(body)?;
    let quote = rb_lang::go::quote;
    Ok(Funding {
        mark: r.mark_price.parse().map_err(|_| anyhow::anyhow!("mark price {}", quote(&r.mark_price)))?,
        rate: r.last_funding_rate.parse().map_err(|_| anyhow::anyhow!("funding rate {}", quote(&r.last_funding_rate)))?,
        next: r.next_funding_time,
        index: r.index_price.parse().unwrap_or(0.0),
        hours: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{serve_ws, stub_ws};
    use rb_net::Response;

    // Binance's perpetuals API: REST answers by path, and on the streams under
    // /market, a message for each stream asked for.
    fn fake_perp() -> (Perp, std::sync::Arc<parking_lot::Mutex<Vec<String>>>) {
        let rest = |r: &rb_net::Request| {
            let u = url::Url::parse(&r.url).unwrap();
            let now = chrono::Utc::now().timestamp_millis();
            Ok(match u.path() {
                "/fapi/v1/klines" => Response::ok(r#"[[1000,"1.5","2","1","1.75","10",1999,"x"]]"#),
                "/fapi/v1/exchangeInfo" => Response::ok(
                    r#"{"symbols":[
                    {"symbol":"BTCUSDT","contractType":"PERPETUAL","status":"TRADING","baseAsset":"BTC","quoteAsset":"USDT","underlyingType":"COIN","filters":[{"filterType":"PRICE_FILTER","tickSize":"0.10"}]},
                    {"symbol":"NVDAUSDT","contractType":"TRADIFI_PERPETUAL","status":"TRADING","baseAsset":"NVDA","quoteAsset":"USDT","underlyingType":"EQUITY","filters":[{"filterType":"PRICE_FILTER","tickSize":"0.01"}]},
                    {"symbol":"SKHYNIXUSDT","contractType":"TRADIFI_PERPETUAL","status":"TRADING","baseAsset":"SKHYNIX","quoteAsset":"USDT","underlyingType":"KR_EQUITY","filters":[]},
                    {"symbol":"XAUUSDT","contractType":"TRADIFI_PERPETUAL","status":"TRADING","baseAsset":"XAU","quoteAsset":"USDT","underlyingType":"COMMODITY","filters":[]},
                    {"symbol":"BTCUSDT_261225","contractType":"CURRENT_QUARTER","status":"TRADING","baseAsset":"BTC","quoteAsset":"USDT","filters":[]},
                    {"symbol":"OLDUSDT","contractType":"PERPETUAL","status":"SETTLING","baseAsset":"OLD","quoteAsset":"USDT","filters":[]}]}"#,
                ),
                "/fapi/v1/ticker/24hr" => Response::ok(format!(
                    r#"[{{"symbol":"BTCUSDT","openPrice":"79000","lastPrice":"80000","quoteVolume":"9e9","closeTime":{now}}},
                    {{"symbol":"BTCUSDT_261225","openPrice":"79000","lastPrice":"81000","quoteVolume":"1e6","closeTime":{now}}},
                    {{"symbol":"OLDUSDT","openPrice":"1","lastPrice":"1","quoteVolume":"5","closeTime":1}}]"#
                )),
                "/fapi/v1/premiumIndex" => {
                    Response::ok(r#"{"symbol":"BTCUSDT","markPrice":"79953.4","lastFundingRate":"0.00004967","nextFundingTime":1793260800000}"#)
                }
                _ => Response::status(404, ""),
            })
        };
        let (http, asked) = stub_ws(rest, |url, peer| {
            if let Some((_, streams)) = url.split_once("/market/stream?streams=") {
                for s in streams.split('/') {
                    let sym = s.trim_end_matches("@miniTicker").to_uppercase();
                    serve_ws(peer, &format!(r#"{{"stream":"{s}","data":{{"e":"24hrMiniTicker","E":1,"s":"{sym}","c":"2","o":"1","q":"5"}}}}"#));
                }
            } else {
                serve_ws(peer, r#"{"e":"kline","E":5,"s":"BTCUSDT","k":{"t":1000,"T":1999,"s":"BTCUSDT","i":"1m","o":"1","h":"3","l":"0.5","c":"2","v":"7","x":false}}"#);
            }
        });
        (Perp { http, base: "http://p.test".into(), ws: "ws://p.test".into(), archive: String::new() }, asked)
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }

    // OpenBar's names for perpetuals end in .P; Binance's do not.
    #[tokio::test]
    async fn perp_rest_and_streams() {
        let (p, asked) = fake_perp();
        let bars = p.klines("BTCUSDT.P", "1h", 5000, 1000).await.unwrap();
        assert_eq!(bars, [Bar { t: 1000, o: 1.5, h: 2.0, l: 1.0, c: 1.75, v: 10.0, buy: 0.0 }]);
        assert!(asked.lock()[0].ends_with("symbol=BTCUSDT") && asked.lock()[0].contains("endTime=5000"), "{:?}", asked.lock());
        let syms = p.symbols(&names(&["NVDAUSDT.P", "BTCUSDT.P", "SKHYNIXUSDT.P"])).await.unwrap();
        let nvda = Symbol { name: "NVDAUSDT.P".into(), base: "NVDA".into(), quote: "USDT".into(), tick: 0.01, desc: "股票永续".into() };
        assert_eq!((syms.len(), &syms[0], syms[1].tick, syms[2].desc.as_str()), (3, &nvda, 0.1, "股票永续"));
        for n in ["BTCUSDT_261225.P", "OLDUSDT.P", "ETHUSDT.P"] {
            assert!(p.symbols(&names(&[n])).await.is_err(), "{n} looked up");
        }
        let tk = p.tickers().await.unwrap();
        assert_eq!(tk, [Ticker { symbol: "BTCUSDT.P".into(), open: 79000.0, last: 80000.0, quote_volume: 9e9 }]);
        let f = p.funding("BTCUSDT.P").await.unwrap();
        assert_eq!(f, Funding { mark: 79953.4, rate: 0.00004967, next: 1793260800000, ..Default::default() });
        assert!(asked.lock().last().unwrap().contains("symbol=BTCUSDT"));

        let mut got = Vec::new();
        assert!(p.stream("BTCUSDT.P", "1m", &mut |b, _, _| got.push(b)).await.is_err());
        assert_eq!((got.len(), got[0].c), (1, 2.0));
        assert!(asked.lock().iter().any(|u| u == "ws://p.test/market/ws/btcusdt@kline_1m"), "{:?}", asked.lock());

        let mut seen = Vec::new();
        assert!(p.watch(&names(&["BTCUSDT.P", "NVDAUSDT.P"]), &mut |t| seen.push(t.symbol)).await.is_err());
        assert_eq!(seen, ["BTCUSDT.P", "NVDAUSDT.P"]);
        for (id, want) in [("BTCUSDT.P", true), ("BTCUSDT", false), (".P", false), ("CME:NQ", false)] {
            assert_eq!(is_perp(id), want, "is_perp({id:?})");
        }
    }

    #[tokio::test]
    async fn watch_large_frame() {
        let (http, _) = stub_ws(|_| Ok(Response::status(404, "")), |_, peer| {
            let frame = format!(r#"{{"stream":"btcusdt@miniTicker","data":{{"e":"24hrMiniTicker","E":1,"s":"BTCUSDT","c":"2","o":"1","q":"5"}}}}{}"#, " ".repeat(33 << 10));
            serve_ws(peer, &frame);
        });
        let mut got = Ticker::default();
        assert!(Perp::new(http).watch(&names(&["BTCUSDT.P"]), &mut |t| got = t).await.is_err());
        assert_eq!((got.symbol.as_str(), got.last), ("BTCUSDT.P", 2.0));
    }
}
