use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    client::{Client, Row, Values, field, first, query_rows, rows, str_of, values},
    types::*,
};

/// The leverage configured at the exchange for one symbol, margin mode and
/// position side. Live leverage is always set at the exchange; this crate only
/// reads it back for display and for percentage sizing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LeverageSetting {
    pub symbol: String,
    /// cross / isolated; empty when the exchange does not split by mode
    pub margin_mode: String,
    /// net / long / short
    pub position_side: String,
    pub value: f64,
}

impl Client {
    /// The exchange's account-level leverage settings. Spot has none. A caller
    /// may keep using position leverage when the read fails.
    pub async fn account_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        use Exchange as E;
        if self.cfg.market == Market::Spot {
            return Ok(Vec::new());
        }
        if !symbol.is_empty() {
            self.validate_symbol(symbol)?;
        }
        match self.cfg.exchange {
            E::Binance => self.binance_leverages(symbol).await,
            E::OKX => self.okx_leverages(symbol).await,
            E::Bybit => self.bybit_leverages(symbol).await,
            E::Gate => self.gate_leverages(symbol).await,
            E::Hyperliquid => self.hl_leverages(symbol).await,
            E::Coinbase => self.coinbase_leverages(symbol).await,
            E::Kraken => self.kraken_leverages(symbol).await,
            E::CoinbaseInt => self.coinbase_int_leverages(symbol).await,
            E::KrakenFutures => self.kraken_futures_leverages(symbol).await,
            E::Exness => self.exness_leverages(symbol).await,
            E::Bitget | E::None if self.cfg.account_mode == "unified" => self.uta_leverages(symbol).await,
            E::Bitget | E::None => self.bitget_leverages(symbol).await,
        }
    }

    // Binance positionRisk returns a leverage for every contract, even with no
    // open position, so it doubles as the account leverage-setting endpoint.
    async fn binance_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let v = self.request("GET", "/fapi/v2/positionRisk", values(&[("symbol", symbol)]), None, "").await?;
        Ok(parse_binance_leverage(&query_rows(&v)?, symbol))
    }

    // OKX splits leverage by margin mode, so both modes are queried. One may be
    // unavailable for an account (portfolio margin); a successful partial
    // answer is still useful.
    async fn okx_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let mut out = Vec::new();
        let mut first_error = None;
        for mode in ["cross", "isolated"] {
            let q = values(&[("mgnMode", mode), ("instId", symbol)]);
            match self.request("GET", "/api/v5/account/leverage-info", q, None, "").await {
                Ok(v) => out.extend(parse_okx_leverage(&v, mode, symbol)),
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        match first_error {
            Some(e) if out.is_empty() => Err(e),
            _ => Ok(out),
        }
    }

    async fn bitget_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let q = values(&[("symbol", symbol), ("productType", "USDT-FUTURES"), ("marginCoin", "USDT")]);
        let v = self.request("GET", "/api/v2/mix/account/account", q, None, "").await?;
        Ok(parse_bitget_leverage(&v, symbol))
    }

    async fn uta_leverages(&self, symbol: &str) -> Result<Vec<LeverageSetting>> {
        let v = self.request("GET", "/api/v3/account/settings", Values::default(), None, "").await?;
        parse_uta_leverage(&v, symbol)
    }
}

/// A positive, finite leverage, or 0.
pub(crate) fn leverage_value(s: &str) -> f64 {
    match s.trim().parse::<f64>() {
        Ok(v) if v > 0.0 => v,
        _ => 0.0,
    }
}

pub(crate) fn append_leverage(out: &mut Vec<LeverageSetting>, sym: &str, mode: &str, side: &str, raw: &str) {
    let value = leverage_value(raw);
    if sym.is_empty() || value <= 0.0 {
        return;
    }
    out.push(LeverageSetting { symbol: sym.into(), margin_mode: mode.into(), position_side: side.into(), value });
}

fn net_unless_hedged(side: &str) -> &str {
    if side == "long" || side == "short" { side } else { "net" }
}

pub(crate) fn parse_binance_leverage(rs: &[&Row], symbol: &str) -> Vec<LeverageSetting> {
    let mut out = Vec::new();
    for r in rs {
        let sym = str_of(r, "symbol");
        if sym.is_empty() || !symbol.is_empty() && sym != symbol {
            continue;
        }
        let side = str_of(r, "positionSide").to_lowercase();
        append_leverage(&mut out, &sym, "", net_unless_hedged(&side), &str_of(r, "leverage"));
    }
    out
}

pub(crate) fn parse_okx_leverage(v: &Value, mode: &str, symbol: &str) -> Vec<LeverageSetting> {
    let mut out = Vec::new();
    for r in rows(v) {
        let inst = str_of(r, "instId");
        if inst.is_empty() || !symbol.is_empty() && inst != symbol {
            continue;
        }
        let side = str_of(r, "posSide").to_lowercase();
        append_leverage(&mut out, &inst, mode, net_unless_hedged(&side), &str_of(r, "lever"));
    }
    out
}

pub(crate) fn parse_bitget_leverage(v: &Value, symbol: &str) -> Vec<LeverageSetting> {
    let r = first(v);
    if r.is_empty() {
        return Vec::new();
    }
    let mut sym = str_of(r, "symbol").to_uppercase();
    if sym.is_empty() && !symbol.is_empty() {
        sym = symbol.to_uppercase();
    }
    if !symbol.is_empty() && sym != symbol.to_uppercase() {
        return Vec::new();
    }
    let mut out = Vec::new();
    append_leverage(&mut out, &sym, "cross", "net", &str_of(r, "crossedMarginLeverage"));
    append_leverage(&mut out, &sym, "isolated", "long", &str_of(r, "isolatedLongLever"));
    append_leverage(&mut out, &sym, "isolated", "short", &str_of(r, "isolatedShortLever"));
    out
}

pub(crate) fn parse_uta_leverage(v: &Value, symbol: &str) -> Result<Vec<LeverageSetting>> {
    let m = v.as_object().ok_or_else(|| anyhow!("Invalid Bitget unified account settings"))?;
    let mut out = Vec::new();
    for r in query_rows(field(m, "symbolConfigList"))? {
        if str_of(r, "category").to_uppercase() != "USDT-FUTURES" {
            continue;
        }
        let sym = str_of(r, "symbol").to_uppercase();
        if sym.is_empty() || !symbol.is_empty() && sym != symbol.to_uppercase() {
            continue;
        }
        let mut mode = str_of(r, "marginMode").to_lowercase();
        if mode == "crossed" {
            mode = "cross".into();
        }
        append_leverage(&mut out, &sym, &mode, "net", &str_of(r, "leverage"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{client::obj, testutil::*};

    #[test]
    fn binance_leverage() {
        let data = json!([
            {"symbol": "BTCUSDT", "positionSide": "BOTH", "leverage": "10"},
            {"symbol": "BTCUSDT", "positionSide": "LONG", "leverage": "20"},
            {"symbol": "BTCUSDT", "positionSide": "SHORT", "leverage": "5"},
            {"symbol": "ETHUSDT", "positionSide": "BOTH", "leverage": "3"},
            {"symbol": "XRPUSDT", "positionSide": "BOTH", "leverage": "0"},
        ]);
        let rows: Vec<&Row> = data.as_array().unwrap().iter().map(obj).collect();
        let got = parse_binance_leverage(&rows, "BTCUSDT");
        let pairs: Vec<(&str, f64)> = got.iter().map(|l| (l.position_side.as_str(), l.value)).collect();
        assert_eq!(pairs, [("net", 10.0), ("long", 20.0), ("short", 5.0)]);
        assert_eq!(parse_binance_leverage(&rows, "").len(), 4);
    }

    #[test]
    fn okx_leverage() {
        let v = json!([
            {"instId": "BTC-USDT-SWAP", "lever": "10", "posSide": "long"},
            {"instId": "BTC-USDT-SWAP", "lever": "10", "posSide": "short"},
            {"instId": "ETH-USDT-SWAP", "lever": "3", "posSide": "net"},
            {"instId": "BTC-USDT-SWAP", "lever": "", "posSide": "net"},
        ]);
        let got = parse_okx_leverage(&v, "cross", "BTC-USDT-SWAP");
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].value, got[0].margin_mode.as_str()), (10.0, "cross"));
        assert_eq!(got[1].position_side, "short");
    }

    #[test]
    fn bitget_leverage() {
        let v = json!({"symbol": "btcusdt", "crossedMarginLeverage": "20", "isolatedLongLever": "5", "isolatedShortLever": "4"});
        let got = parse_bitget_leverage(&v, "BTCUSDT");
        let got: Vec<_> = got
            .iter()
            .map(|l| (l.symbol.as_str(), l.margin_mode.as_str(), l.position_side.as_str(), l.value))
            .collect();
        assert_eq!(
            got,
            [
                ("BTCUSDT", "cross", "net", 20.0),
                ("BTCUSDT", "isolated", "long", 5.0),
                ("BTCUSDT", "isolated", "short", 4.0)
            ]
        );
        assert!(parse_bitget_leverage(&v, "ETHUSDT").is_empty());
    }

    #[test]
    fn uta_leverage() {
        let v = json!({"symbolConfigList": [
            {"category": "USDT-FUTURES", "symbol": "BTCUSDT", "marginMode": "crossed", "leverage": "10"},
            {"category": "USDT-FUTURES", "symbol": "ETHUSDT", "marginMode": "crossed", "leverage": "3"},
            {"category": "MARGIN", "symbol": "BTCUSDT", "marginMode": "crossed", "leverage": "2"},
        ]});
        let got = parse_uta_leverage(&v, "BTCUSDT").unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].symbol.as_str(), got[0].margin_mode.as_str(), got[0].value), ("BTCUSDT", "cross", 10.0));
    }

    #[tokio::test]
    async fn spot_has_no_leverage() {
        let c = wire_client(Exchange::Binance, Market::Spot, |r| panic!("asked {}", r.url));
        assert!(c.account_leverages("BTCUSDT").await.unwrap().is_empty());
    }
}
