//! Stablecoins: how much each chain holds, how that changes, what the chain
//! earns, and whether each coin keeps its peg. From DefiLlama's open figures.

use std::collections::HashMap;

use rb_net::{Http, Request};
use serde_json::Value;

use crate::{
    app::{err_text, shorten},
    model::Model,
};

pub const TTL_MS: i64 = 60 * 60_000;
const CHAINS_URL: &str = "https://stablecoins.llama.fi/stablecoinchains";
const COINS_URL: &str = "https://stablecoins.llama.fi/stablecoins?includePrices=true";
const REVENUE_URL: &str = "https://api.llama.fi/overview/fees?excludeTotalDataChart=true&excludeTotalDataChartBreakdown=true&dataType=dailyRevenue";
const MAX_BODY: usize = 40 << 20;
/// Further from its peg than this, in percent, and a coin is said to be off it.
pub const OFF_PEG: f64 = 0.5;

/// The market of each chain's own coin. A chain not here has none, as Base,
/// which takes its fees in ether.
const COINS: [(&str, &str); 28] = [
    ("Ethereum", "ETHUSDT"), ("Tron", "TRXUSDT"), ("BSC", "BNBUSDT"), ("Solana", "SOLUSDT"), ("Hyperliquid L1", "HYPERLIQUID:HYPEUSDC.P"),
    ("Arbitrum", "ARBUSDT"), ("Polygon", "POLUSDT"), ("X Layer", "GATE:OKBUSDT"), ("Avalanche", "AVAXUSDT"), ("XRPL", "XRPUSDT"),
    ("Plasma", "XPLUSDT"), ("Aptos", "APTUSDT"), ("Stellar", "XLMUSDT"), ("Sui", "SUIUSDT"), ("OP Mainnet", "OPUSDT"), ("TON", "TONUSDT"),
    ("Mantle", "BYBIT:MNTUSDT"), ("Monad", "MONUSDT"), ("Celo", "CELOUSDT"), ("Kaia", "KAIAUSDT"), ("Near", "NEARUSDT"), ("Berachain", "BERAUSDT"),
    ("Sei", "SEIUSDT"), ("Cardano", "ADAUSDT"), ("Hedera", "HBARUSDT"), ("Starknet", "STRKUSDT"), ("Linea", "LINEAUSDT"), ("Injective", "INJUSDT"),
];

/// Revenue DefiLlama counts to an app but that its chain's coin lives on.
const SAME_COIN: [(&str, &str); 1] = [("Hyperliquid L1", "parent#hyperliquid")];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chain {
    pub name: String,
    /// The market of its coin, "" for none.
    pub market: String,
    /// Dollars of stablecoins on it.
    pub float: f64,
    /// Its part of all of them.
    pub share: f64,
    /// Change in percent.
    pub week: Option<f64>,
    pub month: Option<f64>,
    /// The coins most of it is, with their parts.
    pub mix: Vec<(String, f64)>,
    /// Dollars earned by the chain in a year, and in the last 30 days.
    pub year: Option<f64>,
    pub last30: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Coin {
    pub symbol: String,
    pub name: String,
    pub supply: f64,
    pub month: Option<f64>,
    pub price: f64,
    /// How far from a dollar, in percent.
    pub off: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stables {
    pub total: f64,
    pub month: Option<f64>,
    pub chains: Vec<Chain>,
    /// Those pegged to the dollar, the biggest first.
    pub coins: Vec<Coin>,
}

#[derive(Default)]
pub struct StablesState {
    pub open: bool,
    pub loading: bool,
    pub err: String,
    /// The revenue did not come, but the rest did.
    pub revenue_err: String,
    pub at: i64,
    pub data: Option<Stables>,
    pub generation: u64,
}

pub fn market_of(chain: &str) -> &'static str {
    COINS.iter().find(|c| c.0 == chain).map_or("", |c| c.1)
}

/// The weights an index of `chains` by the square root of their stablecoins
/// gives each coin, in percent: the biggest does not drown the rest.
pub fn root_weights(chains: &[Chain]) -> Vec<Option<f64>> {
    let root = |c: &Chain| (!c.market.is_empty()).then(|| c.float.max(0.0).sqrt());
    let sum: f64 = chains.iter().filter_map(root).sum();
    chains.iter().map(|c| root(c).filter(|_| sum > 0.0).map(|r| r / sum * 100.0)).collect()
}

fn total(v: &Value) -> f64 {
    v.as_object().map_or(0.0, |m| m.values().filter_map(Value::as_f64).sum())
}

fn change(now: f64, was: f64) -> Option<f64> {
    (now > 0.0 && was > 0.0).then(|| (now / was - 1.0) * 100.0)
}

pub fn parse(chains: &Value, coins: &Value, revenue: Option<&Value>) -> anyhow::Result<Stables> {
    let list = coins["peggedAssets"].as_array().ok_or_else(|| anyhow::anyhow!("no list of coins"))?;
    #[derive(Default)]
    struct Sums {
        now: f64,
        week: f64,
        month: f64,
        by: HashMap<String, f64>,
    }
    let mut sums: HashMap<&str, Sums> = HashMap::new();
    let mut out = Stables::default();
    let (mut now, mut was) = (0.0, 0.0);
    for a in list {
        // A coin nobody prices any more is counted by no one either.
        let Some(price) = a["price"].as_f64().filter(|p| *p > 0.0) else { continue };
        let symbol = a["symbol"].as_str().unwrap_or("");
        let supply = total(&a["circulating"]) * price;
        let before = total(&a["circulatingPrevMonth"]) * price;
        now += supply;
        was += before;
        if a["pegType"] == "peggedUSD" {
            out.coins.push(Coin {
                symbol: symbol.into(),
                name: a["name"].as_str().unwrap_or("").into(),
                supply,
                month: change(supply, before),
                price,
                off: (price - 1.0) * 100.0,
            });
        }
        for (chain, v) in a["chainCirculating"].as_object().into_iter().flatten() {
            let s = sums.entry(chain).or_default();
            let here = total(&v["current"]) * price;
            s.now += here;
            s.week += total(&v["circulatingPrevWeek"]) * price;
            s.month += total(&v["circulatingPrevMonth"]) * price;
            *s.by.entry(symbol.into()).or_default() += here;
        }
    }
    out.coins.sort_by(|a, b| b.supply.total_cmp(&a.supply));
    out.month = change(now, was);
    let mut earned: HashMap<&str, (f64, f64)> = HashMap::new();
    for p in revenue.and_then(|r| r["protocols"].as_array()).into_iter().flatten() {
        let chain = if p["protocolType"] == "chain" {
            p["name"].as_str()
        } else {
            SAME_COIN.iter().find(|s| p["parentProtocol"] == s.1).map(|s| s.0)
        };
        let Some(chain) = chain else { continue };
        let e = earned.entry(chain).or_default();
        e.0 += p["total1y"].as_f64().unwrap_or(0.0);
        e.1 += p["total30d"].as_f64().unwrap_or(0.0);
    }
    let rows = chains.as_array().ok_or_else(|| anyhow::anyhow!("no list of chains"))?;
    for c in rows {
        let name = c["name"].as_str().unwrap_or("");
        // The chain's own figure leaves out what a bridge would count twice;
        // the coins' sums give its changes and what it is made of.
        let float = total(&c["totalCirculatingUSD"]);
        if name.is_empty() || float < 1e6 {
            continue;
        }
        out.total += float;
        let s = sums.get(name);
        let mut mix: Vec<(String, f64)> =
            s.map(|s| s.by.iter().map(|(k, v)| (k.clone(), v / s.now.max(1.0))).collect()).unwrap_or_default();
        mix.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        mix.truncate(3);
        let earned = earned.get(name).copied();
        out.chains.push(Chain {
            name: name.into(),
            market: market_of(name).into(),
            float,
            share: 0.0,
            week: s.and_then(|s| change(s.now, s.week)),
            month: s.and_then(|s| change(s.now, s.month)),
            mix,
            year: earned.map(|e| e.0).filter(|v| *v > 0.0),
            last30: earned.map(|e| e.1).filter(|v| *v > 0.0),
        });
    }
    anyhow::ensure!(!out.chains.is_empty(), "no chains");
    out.chains.sort_by(|a, b| b.float.total_cmp(&a.float));
    for c in &mut out.chains {
        c.share = c.float / out.total * 100.0;
    }
    Ok(out)
}

async fn read(http: &Http, url: &str) -> anyhow::Result<Value> {
    let req = Request::get(url).header("Accept", "application/json");
    let res = tokio::time::timeout(std::time::Duration::from_secs(40), http.send(req)).await??;
    anyhow::ensure!(res.status == 200, "HTTP {}", res.status);
    anyhow::ensure!(res.body.len() <= MAX_BODY, "response too large");
    Ok(serde_json::from_slice(&res.body)?)
}

impl Model {
    pub fn open_stables(&mut self) {
        self.stables.open = true;
        self.want_stables();
    }

    /// Asks for the figures unless they are fresh or on their way.
    pub fn want_stables(&mut self) {
        let s = &self.stables;
        if s.loading || s.at > 0 && self.now() - s.at < if s.data.is_some() && s.err.is_empty() { TTL_MS } else { 60_000 } {
            return;
        }
        self.refresh_stables();
    }

    pub fn refresh_stables(&mut self) {
        let s = &mut self.stables;
        s.generation += 1;
        s.loading = true;
        let generation = s.generation;
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let (chains, coins, revenue) = tokio::join!(read(&http, CHAINS_URL), read(&http, COINS_URL), read(&http, REVENUE_URL));
            let got = match (chains, coins) {
                (Ok(chains), Ok(coins)) => parse(&chains, &coins, revenue.as_ref().ok()),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            let words = |e: &anyhow::Error| shorten(&err_text(e), 120);
            let revenue_err = revenue.as_ref().err().map(words).unwrap_or_default();
            post.post(move |m| {
                let now = m.now();
                let s = &mut m.stables;
                if s.generation != generation {
                    return;
                }
                (s.loading, s.at, s.revenue_err) = (false, now, revenue_err);
                match got {
                    Ok(data) => (s.data, s.err) = (Some(data), String::new()),
                    Err(e) => s.err = words(&e),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample(revenue: bool) -> Stables {
        let at = |now: f64, week: f64, month: f64| json!({"current": {"peggedUSD": now}, "circulatingPrevWeek": {"peggedUSD": week}, "circulatingPrevMonth": {"peggedUSD": month}});
        let chains = json!([
            {"name": "Tron", "totalCirculatingUSD": {"peggedUSD": 25e9}},
            {"name": "Ethereum", "totalCirculatingUSD": {"peggedUSD": 99e9, "peggedEUR": 1e9}},
            {"name": "Base", "totalCirculatingUSD": {"peggedUSD": 4e9}},
            {"name": "Hyperliquid L1", "totalCirculatingUSD": {"peggedUSD": 1e9}},
            {"name": "Dust", "totalCirculatingUSD": {"peggedUSD": 10.0}},
        ]);
        let coins = json!({"peggedAssets": [
            {"symbol": "USDC", "name": "USD Coin", "pegType": "peggedUSD", "price": 1.0, "circulating": {"peggedUSD": 44e9}, "circulatingPrevMonth": {"peggedUSD": 40e9},
             "chainCirculating": {"Ethereum": at(40e9, 40e9, 36e9), "Base": at(4e9, 5e9, 4e9)}},
            {"symbol": "USDT", "name": "Tether", "pegType": "peggedUSD", "price": 0.99, "circulating": {"peggedUSD": 85e9}, "circulatingPrevMonth": {"peggedUSD": 85e9},
             "chainCirculating": {"Ethereum": at(60e9, 60e9, 60e9), "Tron": at(25e9, 25e9, 25e9)}},
            {"symbol": "DEAD", "pegType": "peggedUSD", "price": null, "circulating": {"peggedUSD": 9e9}, "chainCirculating": {"Ethereum": at(9e9, 0.0, 0.0)}},
            {"symbol": "EURC", "pegType": "peggedEUR", "price": 1.1, "circulating": {"peggedEUR": 1e9}, "circulatingPrevMonth": {"peggedEUR": 1e9}, "chainCirculating": {}},
        ]});
        let earned = json!({"protocols": [
            {"name": "Ethereum", "protocolType": "chain", "total1y": 55e6, "total30d": 10e6},
            {"name": "Hyperliquid L1", "protocolType": "chain", "total1y": 9e6, "total30d": 1e6},
            {"name": "Hyperliquid Perps", "protocolType": "protocol", "parentProtocol": "parent#hyperliquid", "total1y": 700e6, "total30d": null},
            {"name": "Tron", "protocolType": "protocol", "total1y": 1e6},
        ]});
        parse(&chains, &coins, revenue.then_some(&earned)).unwrap()
    }

    #[test]
    fn chains_are_ranked_with_their_changes_mix_and_revenue() {
        let s = sample(true);
        assert_eq!(s.chains.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Ethereum", "Tron", "Base", "Hyperliquid L1"]);
        let eth = &s.chains[0];
        assert!(eth.market == "ETHUSDT" && eth.float == 100e9 && (eth.share - 100.0 / 1.30).abs() < 1e-9 && s.total == 130e9, "{eth:?}");
        let now = 40e9 + 60e9 * 0.99;
        assert!((eth.month.unwrap() - (now / (36e9 + 60e9 * 0.99) - 1.0) * 100.0).abs() < 1e-9);
        assert!(eth.mix.len() == 2 && eth.mix[0].0 == "USDT", "a coin without a price is left out: {:?}", eth.mix);
        assert_eq!((s.chains[1].year, s.chains[2].market.as_str(), s.chains[2].week), (None, "", Some(-19.999999999999996)));
        assert_eq!((s.chains[3].year, s.chains[3].last30), (Some(709e6), Some(1e6)));
        assert!(sample(false).chains.iter().all(|c| c.year.is_none()));
    }

    #[test]
    fn coins_say_how_far_from_a_dollar_they_are() {
        let s = sample(true);
        assert_eq!(s.coins.iter().map(|c| c.symbol.as_str()).collect::<Vec<_>>(), ["USDT", "USDC"]);
        assert!((s.coins[0].off + 1.0).abs() < 1e-9 && s.coins[1].off == 0.0 && (s.coins[1].month.unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn an_index_weighs_by_the_root_and_skips_a_chain_without_a_coin() {
        let w = root_weights(&sample(true).chains);
        // roots 10, 5 and 1; Base has no coin
        assert!((w[0].unwrap() - 62.5).abs() < 1e-9 && (w[1].unwrap() - 31.25).abs() < 1e-9 && w[2].is_none());
        assert!((w.iter().flatten().sum::<f64>() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn an_answer_of_another_shape_is_an_error() {
        assert!(parse(&json!({}), &json!({"peggedAssets": []}), None).is_err());
        assert!(parse(&json!([]), &json!({}), None).is_err());
    }
}
