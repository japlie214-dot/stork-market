use anyhow::{Result, anyhow, bail};

use crate::{
    client::{Client, Values, first, first_text, str_of, values},
    types::*,
};

impl Client {
    /// The account's position mode: "net" for one-way, "hedge" for long/short.
    /// Orders must carry a positionSide the account accepts, otherwise Binance
    /// answers "position side does not match setting".
    pub async fn position_mode(&self) -> Result<String> {
        use Exchange as E;
        if self.cfg.market == Market::Spot {
            return Ok("net".into());
        }
        let mode = match self.cfg.exchange {
            E::Binance => {
                if self.binance_dual_side().await? {
                    "hedge"
                } else {
                    "net"
                }
            }
            E::Bybit => return self.bybit_position_mode("").await,
            E::Gate => return self.gate_position_mode().await,
            // one-way positions only
            E::Hyperliquid | E::Coinbase | E::Kraken | E::KrakenFutures => "net",
            E::CoinbaseInt => return self.coinbase_int_position_mode().await,
            // each position has its own ID; opposite ones stand side by side
            E::Exness => "hedge",
            E::OKX => {
                let v = self.request("GET", "/api/v5/account/config", Values::default(), None, "").await?;
                // OKX names this field posMode; older SDKs used posSideMode.
                match first_text(first(&v), &["posMode", "posSideMode"]).to_lowercase().as_str() {
                    "long_short_mode" => "hedge",
                    "net_mode" => "net",
                    _ => bail!("Unsupported OKX position mode"),
                }
            }
            E::Bitget | E::None if self.cfg.account_mode == "unified" => {
                let v = self.request("GET", "/api/v3/account/settings", Values::default(), None, "").await?;
                let m = v.as_object().ok_or_else(|| anyhow!("Invalid Bitget unified account settings"))?;
                match str_of(m, "holdMode").to_lowercase().as_str() {
                    "hedge_mode" => "hedge",
                    "one_way_mode" => "net",
                    _ => bail!("Unsupported Bitget unified position mode"),
                }
            }
            E::Bitget | E::None => {
                let q = values(&[("symbol", "BTCUSDT"), ("productType", "USDT-FUTURES"), ("marginCoin", "USDT")]);
                let v = self.request("GET", "/api/v2/mix/account/account", q, None, "").await?;
                match str_of(first(&v), "posMode").to_lowercase().as_str() {
                    "hedge_mode" => "hedge",
                    "one_way_mode" => "net",
                    _ => bail!("Unsupported Bitget position mode"),
                }
            }
        };
        Ok(mode.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::{testutil::*, types::*};

    #[tokio::test]
    async fn parses_exchange_config() {
        let c = wire_client(Exchange::OKX, Market::Perpetual, |_| {
            reply(envelope(Exchange::OKX, r#"[{"posMode":"long_short_mode"}]"#))
        });
        assert_eq!(c.position_mode().await.unwrap(), "hedge");
        let c = wire_client(Exchange::Bitget, Market::Perpetual, |_| {
            reply(envelope(Exchange::Bitget, r#"{"posMode":"one_way_mode"}"#))
        });
        assert_eq!(c.position_mode().await.unwrap(), "net");
    }

    #[tokio::test]
    async fn binance_order_side_follows_account_mode() {
        for (dual, side, reduce_only, input, want) in [
            (true, "buy", false, "net", "long"),
            (true, "sell", false, "net", "short"),
            (true, "sell", true, "net", "long"),
            (true, "buy", true, "net", "short"),
            (true, "buy", false, "long", "long"),
            (false, "buy", false, "long", "both"),
            (false, "sell", false, "short", "both"),
        ] {
            let c = wire_client(Exchange::Binance, Market::Perpetual, move |r| {
                assert!(path_of(r).ends_with("positionSide/dual"), "unexpected request {}", r.url);
                reply(format!(r#"{{"dualSidePosition":{dual}}}"#))
            });
            let got = c
                .binance_order_side(&OrderRequest {
                    symbol: "BTCUSDT".into(),
                    side: side.into(),
                    position_side: input.into(),
                    reduce_only,
                    ..Default::default()
                })
                .await;
            assert_eq!(got, want, "dual={dual} {side} reduce={reduce_only} input={input}");
        }
    }

    #[tokio::test]
    async fn binance_place_sends_resolved_position_side() {
        let c = wire_client(Exchange::Binance, Market::Perpetual, |r| {
            let path = path_of(r);
            if path.ends_with("positionSide/dual") {
                return reply(r#"{"dualSidePosition":true}"#);
            }
            if path.ends_with("symbolConfig") {
                return reply(r#"[{"symbol":"BTCUSDT","marginType":"CROSSED"}]"#);
            }
            assert!(path.ends_with("/order"), "unexpected request {path}");
            assert_eq!(query(r, "positionSide"), "LONG");
            reply(r#"{"orderId":1,"clientOrderId":"c1"}"#)
        });
        c.place(OrderRequest {
            symbol: "BTCUSDT".into(),
            side: "buy".into(),
            kind: "market".into(),
            amount: "0.001".into(),
            position_side: "net".into(),
            margin_mode: "cross".into(),
            client_id: "c1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    }
}
