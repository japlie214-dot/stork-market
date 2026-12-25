//! Binance's aggregate trades (trades.go).

use async_trait::async_trait;
use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::{
    binance::{Binance, unexpected},
    feed::{OnTrade, TradeFeed},
    market::{get, query},
    perp::{Perp, perp_symbol},
    ws::stream_from,
};

/// One of Binance's aggregate trades: the fills of one taker order at one
/// price. `buy` is whether the taker bought (Binance's m false: the buyer was
/// not the maker).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trade {
    #[serde(rename = "ID")]
    pub id: i64, // the aggregate trade's id, ascending
    #[serde(rename = "T")]
    pub t: i64, // its time in Unix ms
    #[serde(rename = "Price")]
    pub price: f64,
    #[serde(rename = "Qty")]
    pub qty: f64,
    #[serde(rename = "Buy")]
    pub buy: bool,
}

/// How many trades one aggTrades request answers with at most.
pub const TRADE_PAGE: i64 = 1000;

// A trade as the REST API and the stream write it.
#[derive(Deserialize, Default)]
#[serde(default)]
struct AggTrade {
    #[serde(rename = "e")]
    kind: String,
    #[serde(rename = "a")]
    id: i64,
    p: String,
    q: String,
    #[serde(rename = "T")]
    t: i64,
    m: bool, // the buyer was the maker
}

impl AggTrade {
    fn trade(&self) -> anyhow::Result<Trade> {
        let num = |s: &str, what: &str| s.parse::<f64>().map_err(|_| anyhow::anyhow!("trade {} {what} {}", self.id, rb_lang::go::quote(s)));
        Ok(Trade { id: self.id, t: self.t, price: num(&self.p, "price")?, qty: num(&self.q, "qty")?, buy: !self.m })
    }
}

pub(crate) fn parse_agg_trades(body: &[u8]) -> anyhow::Result<Vec<Trade>> {
    serde_json::from_slice::<Vec<AggTrade>>(body)?.iter().map(AggTrade::trade).collect()
}

pub(crate) fn parse_agg_trade_event(data: &[u8]) -> anyhow::Result<Trade> {
    let r: AggTrade = serde_json::from_slice(data)?;
    if r.kind != "aggTrade" {
        return Err(unexpected(data));
    }
    r.trade()
}

// The page to ask for to get the trades before `before_id`: Binance pages
// forward from fromId only.
fn page_before(before_id: i64) -> i64 {
    (before_id - TRADE_PAGE).max(0)
}

// Keeps those under `before_id`.
fn under(mut got: Vec<Trade>, before_id: i64) -> Vec<Trade> {
    let n = got.iter().take_while(|t| t.id < before_id).count();
    got.truncate(n);
    got
}

fn agg_trades_query(symbol: &str, from_id: i64) -> String {
    query(&[("symbol", symbol), ("fromId", &from_id.to_string()), ("limit", &TRADE_PAGE.to_string())])
}

#[async_trait]
impl TradeFeed for Binance {
    async fn trades_from(&self, symbol: &str, from_id: i64) -> anyhow::Result<Vec<Trade>> {
        let url = format!("{}/api/v3/aggTrades?{}", self.rest_url(), agg_trades_query(symbol, from_id));
        parse_agg_trades(&get(&self.http, &url).await.context("binance trades")?)
    }

    async fn trades_before(&self, symbol: &str, before_id: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(under(self.trades_from(symbol, page_before(before_id)).await?, before_id))
    }

    async fn stream_trades(&self, symbol: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        let url = format!("{}/ws/{}@aggTrade", self.ws_url(), symbol.to_lowercase());
        stream_from(&self.http, &url, |data| {
            f(parse_agg_trade_event(data)?);
            Ok(())
        })
        .await
        .context("binance trades stream")
    }

    async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        Binance::day_trades(self, symbol, day, f).await
    }
}

#[async_trait]
impl TradeFeed for Perp {
    async fn trades_from(&self, symbol: &str, from_id: i64) -> anyhow::Result<Vec<Trade>> {
        let url = format!("{}/fapi/v1/aggTrades?{}", self.rest_url(), agg_trades_query(perp_symbol(symbol), from_id));
        parse_agg_trades(&get(&self.http, &url).await.context("binance perp trades")?)
    }

    async fn trades_before(&self, symbol: &str, before_id: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(under(self.trades_from(symbol, page_before(before_id)).await?, before_id))
    }

    async fn stream_trades(&self, symbol: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        let url = format!("{}/market/ws/{}@aggTrade", self.ws_url(), perp_symbol(symbol).to_lowercase());
        stream_from(&self.http, &url, |data| {
            f(parse_agg_trade_event(data)?);
            Ok(())
        })
        .await
        .context("binance perp trades stream")
    }

    async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        Perp::day_trades(self, symbol, day, f).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{serve_ws, stub_ws};
    use rb_net::Response;

    // aggTrades from ids 1..5000, ten ms apart, even ids sold into the bid (m
    // true), and on any socket a stream of one trade event.
    async fn check(feed: impl Fn(rb_net::Http) -> Box<dyn TradeFeed>, rest: &'static str, stream: &str, symbol: &str) {
        let (http, asked) = stub_ws(
            move |r| {
                let u = url::Url::parse(&r.url).unwrap();
                assert_eq!(u.path(), rest);
                let from: i64 = u.query_pairs().find(|p| p.0 == "fromId").unwrap().1.parse().unwrap();
                let rows: Vec<String> = (from.max(1)..=5000)
                    .take(1000)
                    .map(|id| format!(r#"{{"a":{id},"p":"100.5","q":"2","f":1,"l":1,"T":{},"m":{},"M":true}}"#, id * 10, id % 2 == 0))
                    .collect();
                Ok(Response::ok(format!("[{}]", rows.join(","))))
            },
            |_, peer| serve_ws(peer, r#"{"e":"aggTrade","E":9,"s":"BTCUSDT","a":7,"p":"90000.1","q":"0.25","f":1,"l":2,"T":8,"m":false,"M":true}"#),
        );
        let f = feed(http);
        let query = |i: usize| asked.lock()[i].split_once('?').unwrap().1.to_owned();

        let got = f.trades_before(symbol, 3000).await.unwrap();
        assert_eq!((got.len(), got[0].id, got[999].id), (1000, 2000, 2999));
        assert_eq!(query(0), "fromId=2000&limit=1000&symbol=BTCUSDT");
        // The taker sold into the bid when m is true.
        assert_eq!(got[0], Trade { id: 2000, t: 20000, price: 100.5, qty: 2.0, buy: false });
        assert!(got[1].buy);

        let got = f.trades_before(symbol, 300).await.unwrap();
        assert_eq!((got.len(), got[0].id), (299, 1));
        assert!(query(1).starts_with("fromId=0&"), "{}", query(1));

        let got = f.trades_from(symbol, 4500).await.unwrap();
        assert_eq!((got.len(), got[0].id, got[500].id), (501, 4500, 5000));

        let mut tr = Trade::default();
        assert!(f.stream_trades(symbol, &mut |t| tr = t).await.is_err());
        assert_eq!(tr, Trade { id: 7, t: 8, price: 90000.1, qty: 0.25, buy: true });
        assert!(asked.lock().last().unwrap().ends_with(stream), "{:?}", asked.lock().last());
    }

    #[tokio::test]
    async fn spot_trades() {
        check(|h| Box::new(Binance::new(h)), "/api/v3/aggTrades", "/ws/btcusdt@aggTrade", "BTCUSDT").await;
    }

    #[tokio::test]
    async fn perp_trades() {
        check(|h| Box::new(Perp::new(h)), "/fapi/v1/aggTrades", "/market/ws/btcusdt@aggTrade", "BTCUSDT.P").await;
    }
}
