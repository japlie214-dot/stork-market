//! One-off L2 order book snapshots (depth.go).

use anyhow::Context;
use rb_net::Http;
use serde::Deserialize;

use crate::{
    bybit::{BYBIT_HOST, BYBIT_PREFIX, BYBIT_REST, parse_bybit},
    exchange::code,
    gate::{GATE_PREFIX, gate_depth},
    market::{get, null_default, query},
    perp::{PERP_REST, is_perp, perp_symbol},
    rest::note_throttle_err,
};

/// A single price level in an L2 order book. `total` is the cumulative quantity
/// from the best bid/ask outward through this level.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DepthLevel {
    pub price: f64,
    pub qty: f64,
    pub total: f64,
}

/// An L2 market depth snapshot. Bids are sorted descending (best bid first) and
/// asks ascending (best ask first).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderBook {
    pub symbol: String,
    pub asks: Vec<DepthLevel>,
    pub bids: Vec<DepthLevel>,
    pub updated_at: i64,
}

/// Whether OpenBar has a live L2 order book feed for `sym`: Binance Spot,
/// Binance USD-M Perpetuals, Bybit Spot, Bybit Linear Perpetuals, Gate Spot,
/// and Gate USDT Perpetuals.
pub fn supports_depth(sym: &str) -> bool {
    let coin = |s: &str| !s.strip_suffix(".P").unwrap_or(s).is_empty();
    for prefix in [BYBIT_PREFIX, GATE_PREFIX] {
        if let Some(s) = sym.strip_prefix(prefix) {
            return coin(s);
        }
    }
    !sym.contains(':') && coin(sym)
}

/// Converts [price, qty] string rows into sorted levels with cumulative totals
/// computed outward from the best level. Rows that are malformed, non-finite,
/// or have non-positive price or quantity are dropped.
pub(crate) fn parse_depth_levels(rows: &[Vec<String>], desc: bool) -> Vec<DepthLevel> {
    let good = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
    let out = rows
        .iter()
        .filter_map(|r| Some(DepthLevel { price: good(r.first()?)?, qty: good(r.get(1)?)?, total: 0.0 }))
        .collect();
    sorted(out, desc)
}

/// Sorts levels best first and sums their totals outward.
pub(crate) fn sorted(mut levels: Vec<DepthLevel>, desc: bool) -> Vec<DepthLevel> {
    levels.sort_by(|a, b| if desc { b.price.total_cmp(&a.price) } else { a.price.total_cmp(&b.price) });
    let mut cum = 0.0;
    for l in &mut levels {
        cum += l.qty;
        l.total = cum;
    }
    levels
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// Binance Spot (/api/v3/depth) and USD-M Perpetual (/fapi/v1/depth) order book
// responses.
fn parse_binance_depth(sym: &str, body: &[u8]) -> anyhow::Result<OrderBook> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Depth {
        code: i64,
        msg: String,
        #[serde(deserialize_with = "null_default")]
        bids: Vec<Vec<String>>,
        #[serde(deserialize_with = "null_default")]
        asks: Vec<Vec<String>>,
    }
    let r: Depth = serde_json::from_slice(body)?;
    if r.code != 0 {
        anyhow::bail!("binance depth {sym}: {} {}", r.code, r.msg);
    }
    Ok(OrderBook { symbol: sym.into(), bids: parse_depth_levels(&r.bids, true), asks: parse_depth_levels(&r.asks, false), updated_at: now() })
}

// Bybit v5 (/v5/market/orderbook) order book responses.
fn parse_bybit_depth(sym: &str, body: &[u8]) -> anyhow::Result<OrderBook> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Depth {
        #[serde(deserialize_with = "null_default")]
        b: Vec<Vec<String>>,
        #[serde(deserialize_with = "null_default")]
        a: Vec<Vec<String>>,
        ts: i64,
    }
    let r: Depth = parse_bybit(body).context("bybit depth")?;
    let updated_at = if r.ts <= 0 { now() } else { r.ts };
    Ok(OrderBook { symbol: sym.into(), bids: parse_depth_levels(&r.b, true), asks: parse_depth_levels(&r.a, false), updated_at })
}

// The smallest value Binance Futures /fapi/v1/depth accepts that holds `limit`.
fn binance_perp_depth_limit(limit: usize) -> usize {
    [5, 10, 20, 50, 100, 500, 1000].into_iter().find(|&a| limit <= a).unwrap_or(1000)
}

/// A live L2 order book snapshot for `sym` from Binance Spot, Binance USD-M
/// Perpetuals, Bybit Spot/Linear Perpetuals, or Gate Spot/USDT Perpetuals.
/// A `limit` of 0 is 20.
pub async fn fetch_depth(http: &Http, sym: &str, limit: usize) -> anyhow::Result<OrderBook> {
    if !supports_depth(sym) {
        anyhow::bail!("depth unsupported for {sym}");
    }
    let limit = if limit == 0 { 20 } else { limit };
    if sym.starts_with(BYBIT_PREFIX) {
        let (category, max) = if is_perp(sym) { ("linear", 500) } else { ("spot", 200) };
        let q = query(&[("category", category), ("symbol", code(sym)), ("limit", &limit.min(max).to_string())]);
        let body = get(http, &format!("{BYBIT_REST}/v5/market/orderbook?{q}")).await.context("bybit depth")?;
        let book = parse_bybit_depth(sym, &body);
        if let Err(e) = &book {
            note_throttle_err(http, BYBIT_HOST, e);
        }
        return book;
    }
    if sym.starts_with(GATE_PREFIX) {
        return gate_depth(http, sym, limit).await;
    }
    if is_perp(sym) {
        let q = query(&[("symbol", perp_symbol(sym)), ("limit", &binance_perp_depth_limit(limit).to_string())]);
        let body = get(http, &format!("{PERP_REST}/fapi/v1/depth?{q}")).await.context("binance perp depth")?;
        return parse_binance_depth(sym, &body);
    }
    let q = query(&[("symbol", sym), ("limit", &limit.min(5000).to_string())]);
    let body = get(http, &format!("https://data-api.binance.vision/api/v3/depth?{q}")).await.context("binance depth")?;
    parse_binance_depth(sym, &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::answers;

    #[test]
    fn depth_support() {
        for sym in ["BTCUSDT", "BTCUSDT.P", "BYBIT:ETHUSDT", "BYBIT:SOLUSDT.P"] {
            assert!(supports_depth(sym), "{sym}");
        }
        for sym in [
            "MEXC:BTCUSDT", "MEXC:BTCUSDT.P", "CME:NQ", "SHFE:au", "SSE:600795", "SZSE:000001", "HKEX:00700", "US:NVDA", "TSE:7203",
            "KRX:000660", "CBOE:VIX", "TVC:NI225", "FX:EURUSD", "", ".P", "BYBIT:", "BYBIT:.P",
        ] {
            assert!(!supports_depth(sym), "{sym}");
        }
    }

    fn level(price: f64, qty: f64, total: f64) -> DepthLevel {
        DepthLevel { price, qty, total }
    }

    #[test]
    fn binance_depth() {
        let raw = br#"{"lastUpdateId": 1027024,
            "bids": [["100.00","2.5"],["101.00","1.5"],["99.50","0"],["-5.00","3.0"],["bad","1.0"],["100.50","4.0"],["100.25"]],
            "asks": [["103.00","3.0"],["102.00","1.0"],["102.50","2.0"],["104.00","-1.0"],["105.00","NaN"]]}"#;
        let ob = parse_binance_depth("BTCUSDT", raw).unwrap();
        assert!(ob.symbol == "BTCUSDT" && ob.updated_at > 0, "{ob:?}");
        assert_eq!(ob.bids, [level(101.0, 1.5, 1.5), level(100.5, 4.0, 5.5), level(100.0, 2.5, 8.0)]);
        assert_eq!(ob.asks, [level(102.0, 1.0, 1.0), level(102.5, 2.0, 3.0), level(103.0, 3.0, 6.0)]);
        assert!(parse_binance_depth("BTCUSDT", b"{not-json").is_err());
        assert!(parse_binance_depth("BTCUSDT", br#"{"code":-1121,"msg":"Invalid symbol."}"#).is_err());
    }

    #[test]
    fn bybit_depth() {
        let raw = br#"{"retCode":0,"retMsg":"OK","result":{"s":"BTCUSDT",
            "b":[["65480.00","2.0"],["65485.50","1.25"],["65470.00","0"],["bad","1.0"]],
            "a":[["65500.00","5.0"],["65490.00","0.75"],["65495.00","1.25"]],"ts":1716863719031}}"#;
        let ob = parse_bybit_depth("BYBIT:BTCUSDT", raw).unwrap();
        assert_eq!((ob.symbol.as_str(), ob.updated_at), ("BYBIT:BTCUSDT", 1716863719031));
        assert_eq!(ob.bids, [level(65485.5, 1.25, 1.25), level(65480.0, 2.0, 3.25)]);
        assert_eq!(ob.asks, [level(65490.0, 0.75, 0.75), level(65495.0, 1.25, 2.0), level(65500.0, 5.0, 7.0)]);
        assert!(parse_bybit_depth("BYBIT:BTCUSDT", br#"{"retCode":10001,"retMsg":"params error","result":{}}"#).is_err());
        assert!(parse_bybit_depth("BYBIT:BTCUSDT", b"not-json").is_err());
    }

    #[tokio::test]
    async fn fetch_routes() {
        // Unsupported symbols fail without a request.
        let (http, asked) = answers(&[]);
        for sym in ["US:NVDA", "CME:NQ", "SSE:600795", "FX:EURUSD", "MEXC:BTCUSDT"] {
            assert!(fetch_depth(&http, sym, 20).await.is_err(), "{sym}");
        }
        assert!(asked.lock().is_empty(), "HTTP client was called for unsupported symbol");

        let bybit = r#"{"retCode":0,"result":{"b":[["180","5"]],"a":[["181","4"]],"ts":1700000000000}}"#;
        let plain = r#"{"bids":[["80000","1.5"]],"asks":[["80010","2.5"]]}"#;
        for (sym, limit, prefix, wants, body) in [
            ("BTCUSDT", 20, "https://data-api.binance.vision/api/v3/depth?", vec!["symbol=BTCUSDT", "limit=20"], plain),
            // snapped to a valid futures limit
            ("ETHUSDT.P", 15, "https://fapi.binance.com/fapi/v1/depth?", vec!["symbol=ETHUSDT", "limit=20"], plain),
            ("BYBIT:SOLUSDT", 20, "https://api.bybit.com/v5/market/orderbook?", vec!["category=spot", "symbol=SOLUSDT", "limit=20"], bybit),
            ("BYBIT:BTCUSDT.P", 20, "https://api.bybit.com/v5/market/orderbook?", vec!["category=linear", "symbol=BTCUSDT", "limit=20"], bybit),
        ] {
            let (http, asked) = answers(&[("depth", body), ("orderbook", body)]);
            let ob = fetch_depth(&http, sym, limit).await.unwrap();
            let url = asked.lock()[0].clone();
            assert!(url.starts_with(prefix), "{url}");
            for q in wants {
                assert!(url.contains(q), "{url} lacks {q}");
            }
            assert_eq!((ob.symbol.as_str(), ob.bids.len(), ob.asks.len()), (sym, 1, 1));
        }
    }
}
