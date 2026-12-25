//! A perpetual's open interest and liquidations (derivs.go). Its funding is in
//! perp.rs.

use anyhow::Context;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    feed::{DerivSource, LiqSource, OnForceOrder},
    market::{get, query, query_escape},
    perp::{Perp, perp_symbol},
    ws::stream_from,
};

/// A perpetual's open interest at `t` (Unix ms): in its base coin, and its
/// value in the quote, 0 where Binance does not tell it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenInterest {
    #[serde(rename = "T")]
    pub t: i64,
    #[serde(rename = "OI")]
    pub oi: f64,
    #[serde(rename = "Value")]
    pub value: f64,
}

/// The periods Binance keeps open interest's history in, and their lengths in
/// ms. It keeps the last 30 days only.
pub const OI_PERIODS: [(&str, i64); 9] = [
    ("5m", 300_000),
    ("15m", 900_000),
    ("30m", 1_800_000),
    ("1h", 3_600_000),
    ("2h", 7_200_000),
    ("4h", 14_400_000),
    ("6h", 21_600_000),
    ("12h", 43_200_000),
    ("1d", 86_400_000),
];

#[async_trait]
impl DerivSource for Perp {
    /// The open interest now (weight 1).
    async fn open_interest(&self, symbol: &str) -> anyhow::Result<OpenInterest> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Now {
            open_interest: String,
            time: i64,
        }
        let url = format!("{}/fapi/v1/openInterest?symbol={}", self.rest_url(), query_escape(perp_symbol(symbol)));
        let body = get(&self.http, &url).await.context("binance open interest")?;
        let r: Now = serde_json::from_slice(&body).context("binance open interest")?;
        match r.open_interest.parse() {
            Ok(oi) if r.time != 0 => Ok(OpenInterest { t: r.time, oi, value: 0.0 }),
            _ => {
                let text: String = String::from_utf8_lossy(&body).chars().take(200).collect();
                anyhow::bail!("binance open interest: {text}")
            }
        }
    }

    /// Up to `limit` (500 at most) samples of open interest a period apart, the
    /// newest at or before `end` (0 for now), oldest first. Each is stamped
    /// with the period's boundary it was taken at.
    async fn open_interest_hist(&self, symbol: &str, period: &str, end: i64, limit: usize) -> anyhow::Result<Vec<OpenInterest>> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Row {
            sum_open_interest: String,
            sum_open_interest_value: String,
            timestamp: i64,
        }
        let (limit, end_time) = (limit.to_string(), end.to_string());
        let mut q = vec![("symbol", perp_symbol(symbol)), ("period", period), ("limit", &limit)];
        if end > 0 {
            q.push(("endTime", &end_time));
        }
        let url = format!("{}/futures/data/openInterestHist?{}", self.rest_url(), query(&q));
        let body = get(&self.http, &url).await.context("binance open interest history")?;
        let rows: Vec<Row> = serde_json::from_slice(&body).context("binance open interest history")?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let oi: f64 = r.sum_open_interest.parse().ok().filter(|&v| !(v <= 0.0))?;
                Some(OpenInterest { t: r.timestamp, oi, value: r.sum_open_interest_value.parse().unwrap_or(0.0) })
            })
            .collect())
    }
}

/// A liquidation Binance tells of: a long's sold off when `sell`, a short's
/// bought back otherwise, filled at `t` (Unix ms).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ForceOrder {
    pub symbol: String, // OpenBar's name: BTCUSDT.P
    pub t: i64,
    pub sell: bool,
    pub price: f64, // the average fill
    pub qty: f64,   // the quantity filled
}

#[async_trait]
impl LiqSource for Perp {
    /// Binance sends at most one a second for a market, the newest, and nothing
    /// while there are none.
    async fn stream_force_orders(&self, symbol: &str, f: OnForceOrder<'_>) -> anyhow::Result<()> {
        let url = format!("{}/market/ws/{}@forceOrder", self.ws_url(), perp_symbol(symbol).to_lowercase());
        stream_from(&self.http, &url, |data| {
            f(parse_force_order(data)?);
            Ok(())
        })
        .await
        .context("binance liquidations")
    }
}

fn parse_force_order(data: &[u8]) -> anyhow::Result<ForceOrder> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Order {
        s: String,
        #[serde(rename = "S")]
        side: String,
        p: String,
        ap: String,
        q: String,
        z: String,
        #[serde(rename = "T")]
        t: i64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Event {
        e: String,
        o: Order,
    }
    let m: Event = serde_json::from_slice(data)?;
    let o = m.o;
    if m.e != "forceOrder" || o.s.is_empty() || o.t == 0 {
        let text: String = String::from_utf8_lossy(data).chars().take(200).collect();
        anyhow::bail!("not a liquidation: {text}");
    }
    let num = |s: [&String; 2]| s.iter().find_map(|x| x.parse::<f64>().ok().filter(|&v| v > 0.0)).unwrap_or(0.0);
    Ok(ForceOrder { symbol: format!("{}.P", o.s), t: o.t, sell: o.side == "SELL", price: num([&o.ap, &o.p]), qty: num([&o.z, &o.q]) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        feed::Funder,
        testutil::{serve_ws, stub_ws},
    };
    use rb_net::{Response, Stub};

    // Binance's open interest and funding, as it answered on 2026-12-09.
    fn fake_derivs() -> Perp {
        let http = Stub::http(|r| {
            let u = url::Url::parse(&r.url).unwrap();
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default();
            Ok(match u.path() {
                "/fapi/v1/openInterest" => Response::ok(format!(r#"{{"symbol":"{}","openInterest":"111435.599","time":1796824254037}}"#, q("symbol"))),
                "/futures/data/openInterestHist" => {
                    if q("symbol") != "BTCUSDT" || q("period") != "5m" || q("limit") != "2" || q("endTime") != "1796823900000" {
                        return Ok(Response::status(400, u.query().unwrap_or_default().to_owned()));
                    }
                    Response::ok(
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"111557.72900000","sumOpenInterestValue":"5548368274.90660000","CMCCirculatingSupply":"20119925.00000000","timestamp":1796823600000},
                        {"symbol":"BTCUSDT","sumOpenInterest":"111398.13900000","sumOpenInterestValue":"5535026369.13946500","timestamp":1796823900000}]"#,
                    )
                }
                "/fapi/v1/fundingInfo" => Response::ok(r#"[{"symbol":"GTCUSDT","adjustedFundingRateCap":"0.02000000","adjustedFundingRateFloor":"-0.02000000","fundingIntervalHours":4,"disclaimer":false,"updateTime":1791950460152}]"#),
                "/fapi/v1/premiumIndex" => Response::ok(r#"{"symbol":"BTCUSDT","markPrice":"49772.29666667","indexPrice":"49785.37434783","estimatedSettlePrice":"49716.42974118","lastFundingRate":"0.00003620","interestRate":"0.00010000","nextFundingTime":1796832000000,"time":1796824263000}"#),
                _ => Response::status(404, ""),
            })
        });
        Perp::new(http)
    }

    #[tokio::test]
    async fn open_interest_and_funding() {
        let p = fake_derivs();
        let oi = p.open_interest("BTCUSDT.P").await.unwrap();
        assert_eq!(oi, OpenInterest { t: 1796824254037, oi: 111435.599, value: 0.0 });
        let h = p.open_interest_hist("BTCUSDT.P", "5m", 1796823900000, 2).await.unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0], OpenInterest { t: 1796823600000, oi: 111557.729, value: 5548368274.9066 });
        assert_eq!(h[1].t, 1796823900000);
        for (sym, want) in [("GTCUSDT.P", 4.0), ("BTCUSDT.P", 8.0)] {
            assert_eq!(p.funding_hours(sym).await.unwrap(), want, "{sym}");
        }
        let f = p.funding("BTCUSDT.P").await.unwrap();
        assert_eq!((f.index, f.mark, f.rate), (49785.37434783, 49772.29666667, 0.0000362));
    }

    // A liquidation, as order-flow-screener's __tests__/derivatives.test.ts has
    // it: a forced SELL is a long's.
    #[tokio::test]
    async fn force_orders() {
        let (http, asked) = stub_ws(
            |_| Ok(Response::status(404, "")),
            |_, peer| {
                serve_ws(peer, r#"{"e":"forceOrder","E":1,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","f":"IOC","q":"0.5","p":"49000","ap":"49100","X":"FILLED","l":"0.5","z":"0.5","T":1700000000000}}"#);
                serve_ws(peer, r#"{"e":"forceOrder","E":2,"o":{"s":"BTCUSDT","S":"BUY","o":"LIMIT","f":"IOC","q":"2","p":"50000","ap":"0","X":"FILLED","l":"2","z":"0","T":1700000001000}}"#);
            },
        );
        let mut got = Vec::new();
        assert!(Perp::new(http).stream_force_orders("BTCUSDT.P", &mut |o| got.push(o)).await.is_err());
        assert!(asked.lock()[0].ends_with("/market/ws/btcusdt@forceOrder"));
        let order = |t, sell, price, qty| ForceOrder { symbol: "BTCUSDT.P".into(), t, sell, price, qty };
        assert_eq!(got, [order(1700000000000, true, 49100.0, 0.5), order(1700000001000, false, 50000.0, 2.0)]);
    }
}
