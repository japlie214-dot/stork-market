//! What Gate's coins stand for (gatecoins.go).
//!
//! Gate's lists say what its codes do not: its spot currencies, which codes are
//! tokenized stocks ("AAPLG" is Apple's share, "MUG" Micron's) and leveraged
//! tokens ("ETH5S" is 5× short on ETH), and its perpetuals, which of them are
//! on a stock, an index, a metal, a commodity or a currency. Their codes are in
//! neither Binance's nor CoinMarketCap's icon lists, so OpenBar draws them from
//! what they track.

use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::Context;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{
    gate::{GATE_REST, Gate, GateContract, gate_split_contract},
    market::{get, null_default},
};

/// A Gate code that stands for another coin or for a stock.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateCoin {
    /// A coin's code ("ETH") or a stock's ticker ("AAPL").
    pub underlying: String,
    /// "3L", "5S": the leverage and side; "" for a tokenized stock.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub leveraged: String,
}

/// What Gate's spot currencies and perpetuals say for the icons: the codes that
/// stand for another coin or a stock, and the perpetuals' kinds by base coin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateInfo {
    #[serde(deserialize_with = "null_default")]
    pub coins: BTreeMap<String, GateCoin>,
    /// Gate's contract_type by base coin: "stocks", "indices", "metals",
    /// "commodities" or "forex"; a coin's has none and is left out.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "null_default")]
    pub perps: BTreeMap<String, String>,
}

impl Gate {
    /// Reads Gate's tokenized stocks, leveraged tokens and perpetual kinds.
    pub async fn info(&self) -> anyhow::Result<GateInfo> {
        let body = get(&self.http, &format!("{GATE_REST}/spot/currencies")).await.context("gate coins")?;
        let coins = parse_gate_coins(&body)?;
        let body = get(&self.http, &format!("{GATE_REST}/futures/usdt/contracts")).await.context("gate perps")?;
        let perps = parse_gate_perps(&body)?;
        Ok(GateInfo { coins, perps })
    }
}

fn parse_gate_coins(body: &[u8]) -> anyhow::Result<BTreeMap<String, GateCoin>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Tokenized {
        #[serde(deserialize_with = "null_default")]
        underlying: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Row {
        #[serde(deserialize_with = "null_default")]
        currency: String,
        #[serde(deserialize_with = "null_default")]
        name: String,
        #[serde(deserialize_with = "null_default")]
        category: Vec<String>,
        #[serde(rename = "tokenized_security_info", deserialize_with = "null_default")]
        tokenized: Tokenized,
    }
    let rows: Vec<Row> = serde_json::from_slice(body).context("gate coins")?;
    let mut out = BTreeMap::new();
    for r in rows {
        let code = r.currency.trim().to_uppercase();
        if code.is_empty() {
            continue;
        }
        if let Some((underlying, leveraged)) = gate_leveraged(&r.name, &code) {
            out.insert(code, GateCoin { underlying, leveraged });
            continue;
        }
        let underlying = r.tokenized.underlying.trim().to_uppercase();
        if !underlying.is_empty() && r.category.iter().any(|c| c == "stocks") {
            out.insert(code, GateCoin { underlying, leveraged: String::new() });
        }
    }
    if out.is_empty() {
        anyhow::bail!("gate coins: none");
    }
    Ok(out)
}

// Each perpetual's kind by base coin: Gate's contract_type, left out for a
// coin's and for one being delisted.
fn parse_gate_perps(body: &[u8]) -> anyhow::Result<BTreeMap<String, String>> {
    let rows: Vec<GateContract> = serde_json::from_slice(body).context("gate perps")?;
    let mut out = BTreeMap::new();
    for c in rows {
        let base = gate_split_contract(&c.name).0.trim().to_uppercase();
        if c.in_delisting || base.is_empty() || c.contract_type.is_empty() {
            continue;
        }
        out.insert(base, c.contract_type);
    }
    if out.is_empty() {
        anyhow::bail!("gate perps: none");
    }
    Ok(out)
}

// Reads "SOXL5xLong" and "JPN2253xShort": the digits right before the x are the
// leverage.
static LEVERAGED_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+)([0-9]+)x(Long|Short)$").expect("regex"));
// Reads the codes whose names are not in English, as "PENGU3S" ("三倍空PENGU").
static LEVERAGED_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+)([0-9]+)([LS])$").expect("regex"));

/// The coin or stock a leveraged token tracks and its leverage ("3L", "5S"),
/// read from its name, or from its code where the name is not in English.
fn gate_leveraged(name: &str, code: &str) -> Option<(String, String)> {
    if let Some(m) = LEVERAGED_NAME.captures(name) {
        let side = if &m[3] == "Short" { "S" } else { "L" };
        return Some((m[1].to_uppercase(), format!("{}{side}", &m[2])));
    }
    let m = LEVERAGED_CODE.captures(code)?;
    Some((m[1].to_uppercase(), format!("{}{}", &m[2], &m[3])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rb_net::{Http, Response, Stub};

    // Cut down from Gate's currencies: a leveraged token named in English, an
    // index's whose digits run into its name, one named in Chinese, tokenized
    // stocks whose codes differ from their tickers or are them, a plain coin
    // and an ordinary coin whose tokenized info names itself.
    #[test]
    fn coins_parse() {
        let body = r#"[
            {"currency":"SOXL5L","name":"SOXL5xLong","tokenized_security_info":{"underlying":"SOXL5L"},"category":[]},
            {"currency":"JPN2253S","name":"JPN2253xShort","tokenized_security_info":{"underlying":"JPN2253S"}},
            {"currency":"PENGU3S","name":"三倍空PENGU","tokenized_security_info":{"underlying":"PENGU3S"}},
            {"currency":"AAPLG","name":"Apple","tokenized_security_info":{"underlying":"AAPL"},"category":["gstocks","stocks"]},
            {"currency":"MUG","name":"Micron Technology,","tokenized_security_info":{"underlying":"MU"},"category":["gstocks","stocks"]},
            {"currency":"V","name":"Visa","tokenized_security_info":{"underlying":"V"},"category":["stocks"]},
            {"currency":"BTC","name":"Bitcoin","tokenized_security_info":{"underlying":"BTC"},"category":[]},
            {"currency":"ETH","name":"Ethereum"},
            {"currency":"","name":"Empty"}
        ]"#;
        let got = parse_gate_coins(body.as_bytes()).unwrap();
        let want: BTreeMap<String, GateCoin> = [
            ("SOXL5L", "SOXL", "5L"),
            ("JPN2253S", "JPN225", "3S"),
            ("PENGU3S", "PENGU", "3S"),
            ("AAPLG", "AAPL", ""),
            ("MUG", "MU", ""),
            ("V", "V", ""),
        ]
        .into_iter()
        .map(|(c, u, l)| (c.into(), GateCoin { underlying: u.into(), leveraged: l.into() }))
        .collect();
        assert_eq!(got, want);
        for bad in ["[]", r#"[{"currency":"BTC","name":"Bitcoin"}]"#, "<html>"] {
            assert!(parse_gate_coins(bad.as_bytes()).is_err(), "{bad} parsed");
        }
    }

    // Cut down from Gate's contracts: a stock, an index, a metal, an oil, a
    // currency, a coin, and one being delisted.
    #[test]
    fn perps_parse() {
        let body = r#"[
            {"name":"NVDA_USDT","contract_type":"stocks"},
            {"name":"NAS100_USDT","contract_type":"indices"},
            {"name":"XAU_USDT","contract_type":"metals"},
            {"name":"CL_USDT","contract_type":"commodities"},
            {"name":"EURUSD_USDT","contract_type":"forex"},
            {"name":"BTC_USDT","contract_type":""},
            {"name":"OLD_USDT","contract_type":"stocks","in_delisting":true}
        ]"#;
        let got = parse_gate_perps(body.as_bytes()).unwrap();
        let want: BTreeMap<String, String> =
            [("NVDA", "stocks"), ("NAS100", "indices"), ("XAU", "metals"), ("CL", "commodities"), ("EURUSD", "forex")]
                .into_iter()
                .map(|(a, b)| (a.into(), b.into()))
                .collect();
        assert_eq!(got, want);
        for bad in ["[]", r#"[{"name":"BTC_USDT"}]"#, "<html>"] {
            assert!(parse_gate_perps(bad.as_bytes()).is_err(), "{bad} parsed");
        }
    }

    #[tokio::test]
    async fn info() {
        let http = Stub::http(|r| {
            Ok(match url::Url::parse(&r.url).unwrap().path() {
                "/api/v4/spot/currencies" => Response::ok(
                    r#"[{"currency":"AAPLG","name":"Apple","tokenized_security_info":{"underlying":"AAPL"},"category":["stocks"]}]"#,
                ),
                "/api/v4/futures/usdt/contracts" => Response::ok(r#"[{"name":"NVDA_USDT","contract_type":"stocks"}]"#),
                _ => Response::status(404, "no"),
            })
        });
        let info = Gate { http, ..Default::default() }.info().await.unwrap();
        assert_eq!(info.coins["AAPLG"].underlying, "AAPL");
        assert_eq!(info.perps["NVDA"], "stocks");
        let failing: Http = Stub::http(|_| Ok(Response::status(500, "no")));
        assert!(Gate { http: failing, ..Default::default() }.info().await.is_err(), "a failing list gave info");
    }

    #[tokio::test]
    #[ignore = "asks Gate itself"]
    async fn live_gate_info() {
        let info = Gate::default().info().await.unwrap();
        println!("{} coins, {} perps", info.coins.len(), info.perps.len());
    }
}
