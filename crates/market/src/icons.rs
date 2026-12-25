//! Coins' and stocks' icons (icons.go).

use std::collections::HashMap;

use anyhow::Context;
use futures_util::StreamExt;
use rb_net::{Http, Request};
use serde::Deserialize;

use crate::{
    binance::Binance,
    market::{get, null_default, path_escape, status_line},
};

// Binance's website lists every coin with its icon; the market-data mirror has
// neither. Like binance.com itself, it needs a proxy from mainland China:
// without one there are no icons, and the rest works as before.
const BINANCE_ASSETS: &str = "https://www.binance.com/bapi/asset/v2/public/asset/asset/get-all-asset";

// CoinMarketCap's website maps every coin it follows to its id, and a coin's
// icon is at a fixed address for the id. Binance lists a little over a thousand
// coins; CoinMarketCap some seven thousand, among them most of the ones Gate
// trades and Binance does not.
const CMC_MAP: &str = "https://api.coinmarketcap.com/data-api/v3/map/all?listing_status=active";

/// Bounds an icon's download: they are a few KB.
const MAX_ICON: usize = 1 << 20;

/// [`Binance::icon`]'s answer for an address with no picture.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("no such icon")]
pub struct NoIcon;

// The icon of the coin with `id` on CoinMarketCap: 64 pixels across, a PNG.
fn cmc_icon_url(id: i64) -> String {
    format!("https://s2.coinmarketcap.com/static/img/coins/64x64/{id}.png")
}

/// Where a US stock's or ETF's logo is: Financial Modeling Prep's, free and
/// without a key, reached from mainland China without a proxy. Its logos are
/// PNGs of 100 or 250 pixels, drawn on nothing.
pub fn stock_logo(code: &str) -> String {
    format!("https://financialmodelingprep.com/image-stock/{}.png", path_escape(code))
}

impl Binance {
    /// Each coin Binance lists, as "BTC", to its icon's address. The list is
    /// about 100 KB compressed.
    pub async fn icons(&self) -> anyhow::Result<HashMap<String, String>> {
        parse_icons(&get(&self.http, BINANCE_ASSETS).await.context("binance icons")?)
    }

    /// Downloads an icon from an address [`Binance::icons`] gave: PNG, JPEG or
    /// WebP.
    pub async fn icon(&self, u: &str) -> anyhow::Result<Vec<u8>> {
        if !icon_url(u) {
            anyhow::bail!("icon {}: not an https address", rb_lang::go::quote(u));
        }
        let req = Request::get(u).header("User-Agent", "Mozilla/5.0");
        let mut res = self.http.stream(req).await.context("icon")?;
        if res.head.status == 404 {
            return Err(anyhow::Error::new(NoIcon).context(format!("icon {u}")));
        }
        if res.head.status != 200 {
            anyhow::bail!("icon {u}: {}", status_line(res.head.status));
        }
        if let Some(ct) = res.head.header("Content-Type")
            && !ct.is_empty()
            && !ct.starts_with("image/")
            && !ct.starts_with("application/octet-stream")
        {
            anyhow::bail!("icon {u}: {ct}");
        }
        let mut data = Vec::new();
        while let Some(chunk) = res.body.next().await {
            data.extend_from_slice(&chunk.context("icon")?);
            if data.len() > MAX_ICON {
                anyhow::bail!("icon {u}: over {MAX_ICON} bytes");
            }
        }
        Ok(data)
    }
}

fn parse_icons(body: &[u8]) -> anyhow::Result<HashMap<String, String>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Coin {
        #[serde(rename = "assetCode", deserialize_with = "null_default")]
        code: String,
        #[serde(rename = "logoUrl", deserialize_with = "null_default")]
        logo: String,
        #[serde(rename = "fullLogoUrl", deserialize_with = "null_default")]
        full: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct List {
        #[serde(deserialize_with = "null_default")]
        success: bool,
        #[serde(deserialize_with = "null_default")]
        message: String,
        #[serde(deserialize_with = "null_default")]
        data: Vec<Coin>,
    }
    let r: List = serde_json::from_slice(body).context("binance icons")?;
    if !r.success || r.data.is_empty() {
        anyhow::bail!("binance icons: {} coins, {}", r.data.len(), rb_lang::go::quote(&r.message));
    }
    let mut out = HashMap::with_capacity(r.data.len());
    for d in r.data {
        let u = if d.logo.is_empty() { d.full } else { d.logo };
        if !d.code.is_empty() && icon_url(&u) {
            out.insert(d.code, u);
        }
    }
    Ok(out)
}

// Whether `u` is an address to fetch an icon from: https, with a host.
fn icon_url(u: &str) -> bool {
    url::Url::parse(u).is_ok_and(|p| p.scheme() == "https" && p.host_str().is_some_and(|h| !h.is_empty()))
}

// Every coin CoinMarketCap follows to its icon's address.
async fn cmc_icons(http: &Http) -> anyhow::Result<HashMap<String, String>> {
    parse_cmc(&get(http, CMC_MAP).await.context("coinmarketcap icons")?)
}

// Keeps the best ranked coin of each code CoinMarketCap lists: a code can stand
// for more than one coin, and the one with the best rank is the one a market's
// code most likely is. Coins without a rank are kept too, after the ranked ones
// of the same code. Tokenized stocks and ETFs and derivatives on them are left
// out: their icons are the issuers' marks and their codes real tickers', which
// OpenBar draws as stocks (stock_logo).
fn parse_cmc(body: &[u8]) -> anyhow::Result<HashMap<String, String>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Coin {
        #[serde(deserialize_with = "null_default")]
        id: i64,
        #[serde(deserialize_with = "null_default")]
        name: String,
        #[serde(deserialize_with = "null_default")]
        symbol: String,
        #[serde(deserialize_with = "null_default")]
        slug: String,
        #[serde(deserialize_with = "null_default")]
        rank: i64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Data {
        #[serde(rename = "cryptoCurrencyMap", deserialize_with = "null_default")]
        coins: Vec<Coin>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Map {
        #[serde(deserialize_with = "null_default")]
        data: Data,
    }
    let r: Map = serde_json::from_slice(body).context("coinmarketcap icons")?;
    let mut best: HashMap<String, i64> = HashMap::new(); // code -> the rank of the icon kept
    let mut out = HashMap::new();
    for c in r.data.coins {
        let code = c.symbol.trim().to_uppercase();
        if c.id <= 0 || !coin_code(&code) || cmc_wrapper(&c.name, &c.slug) {
            continue;
        }
        let rank = if c.rank <= 0 { 1 << 30 } else { c.rank };
        if best.get(&code).is_some_and(|&old| old <= rank) {
            continue;
        }
        best.insert(code.clone(), rank);
        out.insert(code, cmc_icon_url(c.id));
    }
    if out.is_empty() {
        anyhow::bail!("coinmarketcap icons: no coins");
    }
    Ok(out)
}

// Whether CoinMarketCap's entry is a tokenized stock or ETF, or a derivative on
// one: its icon is the issuer's mark and its code a real ticker's, as "NVDA"
// for NVIDIA's share or "MU" for Micron's.
fn cmc_wrapper(name: &str, slug: &str) -> bool {
    let (n, s) = (name.to_lowercase(), slug.to_lowercase());
    ["tokenized", "tokenised", "derivative"].iter().any(|w| n.contains(w) || s.contains(w))
        || n.ends_with("(backpack)")
        || n.contains("pre-ipo stock")
}

// Whether `s` can be a coin's code: a short run of letters and digits, as
// "BTC", "1000SATS" or "A8".
fn coin_code(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Each coin found to an icon's address: Binance's list first, CoinMarketCap's
/// for the coins Binance does not list. With one of them out of reach the icons
/// `kept`, of an older answer, stand in for it: they give way to Binance's and
/// not to CoinMarketCap's. Only both failing is an error.
pub async fn coin_icons(http: &Http, kept: &HashMap<String, String>) -> anyhow::Result<HashMap<String, String>> {
    let bin = Binance::new(http.clone()).icons().await;
    let cmc = cmc_icons(http).await;
    if let (Err(b), Err(c)) = (&bin, &cmc) {
        anyhow::bail!("{b:#}; {c:#}");
    }
    let failed = bin.is_err() || cmc.is_err();
    let mut out = cmc.unwrap_or_default();
    if failed {
        out.extend(kept.clone());
    }
    out.extend(bin.unwrap_or_default());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rb_net::{Response, Stub};

    // Cut down from the real list: a coin with its icon, one whose logoUrl is
    // empty but fullLogoUrl is not, one with neither and one whose address is
    // not https.
    #[test]
    fn icons_parse() {
        let body = r#"{"code":"000000","message":null,"messageDetail":null,"success":true,"data":[
            {"id":"1","assetCode":"BTC","assetName":"Bitcoin","logoUrl":"https://bin.bnbstatic.com/a/6a.png","fullLogoUrl":"https://bin.bnbstatic.com/a/6a.png","trading":true},
            {"id":"2","assetCode":"SUI","logoUrl":"","fullLogoUrl":"https://bin.bnbstatic.com/image/sui.jpg"},
            {"id":"3","assetCode":"NONE","logoUrl":"","fullLogoUrl":null},
            {"id":"4","assetCode":"PLAIN","logoUrl":"http://example.com/a.png"}
        ]}"#;
        let got = parse_icons(body.as_bytes()).unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got["BTC"].ends_with("6a.png"));
        assert_eq!(got["SUI"], "https://bin.bnbstatic.com/image/sui.jpg");
        for bad in [r#"{"success":false,"message":"busy","data":null}"#, r#"{"success":true,"data":[]}"#, "<html>"] {
            assert!(parse_icons(bad.as_bytes()).is_err(), "{bad} parsed");
        }
    }

    #[tokio::test]
    async fn icon_refuses_what_is_no_image() {
        let http = Stub::http(|r| {
            let typed = |ct: &str, body: Vec<u8>| {
                let mut res = Response::ok(body);
                res.headers.push(("Content-Type".into(), ct.into()));
                res
            };
            Ok(match r.url.rsplit('/').next().unwrap() {
                "ok.png" => typed("image/png", b"\x89PNG".to_vec()),
                "page" => typed("text/html", b"<html>".to_vec()),
                "huge" => typed("image/png", vec![0; MAX_ICON + 1]),
                _ => Response::status(404, ""),
            })
        });
        let b = Binance::new(http);
        assert_eq!(b.icon("https://x.test/ok.png").await.unwrap(), b"\x89PNG");
        for path in ["page", "huge"] {
            assert!(b.icon(&format!("https://x.test/{path}")).await.is_err(), "{path}");
        }
        let missing = b.icon("https://x.test/missing").await.unwrap_err();
        assert!(missing.chain().any(|e| e.is::<NoIcon>()), "{missing:#}");
        assert!(b.icon("http://example.com/a.png").await.is_err(), "an http address was fetched");
    }

    // Ranked coins, a code with two coins (the better ranked kept), an
    // unranked coin, symbols that are no codes, and tokenized stocks and
    // derivatives on them, which are no coins.
    #[test]
    fn cmc_parses() {
        let body = r#"{"data":{"cryptoCurrencyMap":[
            {"id":1,"name":"Bitcoin","symbol":"BTC","slug":"bitcoin","rank":1},
            {"id":1027,"name":"Ethereum","symbol":"ETH","slug":"ethereum","rank":2},
            {"id":4269,"name":"GateToken","symbol":"GT","slug":"gatetoken","rank":60},
            {"id":9001,"name":"Other Cat","symbol":"CAT","slug":"other-cat","rank":5000},
            {"id":9002,"name":"Simon's Cat","symbol":"CAT","slug":"simons-cat","rank":300},
            {"id":9003,"name":"No Rank","symbol":"GTX","slug":"no-rank"},
            {"id":9004,"name":"Weird","symbol":"༼ つ ◕_◕ ༽つ","rank":5},
            {"id":0,"name":"No Id","symbol":"NONE","rank":1},
            {"id":9005,"name":"Lower","symbol":" a8 ","slug":"lower","rank":4000},
            {"id":40685,"name":"NVIDIA Tokenized Stock (Robinhood)","symbol":"NVDA","slug":"nvidia-tokenized-stock-robinhood","rank":549},
            {"id":40817,"name":"Micron Technology Inc tokenized stock (Backpack)","symbol":"MU","slug":"micron-technology-inc-tokenized-stock-backpack","rank":1064},
            {"id":38153,"name":"NVIDIA (Derivatives)","symbol":"NVDA","slug":"nvidia-derivatives","rank":10},
            {"id":41001,"name":"Nokia Oyj (Backpack)","symbol":"NOK","slug":"nokia-oyj-backpack","rank":2311},
            {"id":41002,"name":"AMD Tokenised Stock (xStock)","symbol":"AMDx","slug":"amd-tokenised-stock-xstock","rank":976},
            {"id":41003,"name":"OpenAI Pre-IPO stock (Republic)","symbol":"preOPAI","slug":"openai-pre-ipo-stock-republic","rank":460}
        ]}}"#;
        let got = parse_cmc(body.as_bytes()).unwrap();
        assert_eq!(got.len(), 6, "{got:?}");
        for (code, id) in [("BTC", 1), ("GT", 4269), ("CAT", 9002), ("GTX", 9003), ("A8", 9005)] {
            assert_eq!(got[code], cmc_icon_url(id), "{code}");
        }
        for code in ["NVDA", "MU", "NOK", "AMDX", "PREOPAI"] {
            assert!(!got.contains_key(code), "{code} kept a security's icon");
        }
        for bad in [r#"{"data":{"cryptoCurrencyMap":[]}}"#, "<html>", r#"{"data":null}"#] {
            assert!(parse_cmc(bad.as_bytes()).is_err(), "{bad} parsed");
        }
    }

    // Binance's icon wins where both have a coin, and one source failing still
    // gives the other's.
    #[tokio::test]
    async fn coin_icons_merge() {
        const BIN: &str = r#"{"success":true,"data":[{"assetCode":"BTC","logoUrl":"https://bin.bnbstatic.com/btc.png"}]}"#;
        const CMC: &str = r#"{"data":{"cryptoCurrencyMap":[{"id":1,"symbol":"BTC","rank":1},{"id":4269,"symbol":"GT","rank":60}]}}"#;
        let serve = |bin: u16, cmc: u16| {
            Stub::http(move |r| {
                let (status, body) = match r.host().as_str() {
                    "www.binance.com" => (bin, BIN),
                    "api.coinmarketcap.com" => (cmc, CMC),
                    _ => (404, "no"),
                };
                Ok(Response::status(status, if status == 200 { body } else { "no" }))
            })
        };
        let none = HashMap::new();
        let got = coin_icons(&serve(200, 200), &none).await.unwrap();
        assert_eq!((got["BTC"].as_str(), got["GT"].clone(), got.len()), ("https://bin.bnbstatic.com/btc.png", cmc_icon_url(4269), 2));
        let got = coin_icons(&serve(500, 200), &none).await.unwrap();
        assert!(got.len() == 2 && !got["BTC"].is_empty() && !got["GT"].is_empty(), "CoinMarketCap only: {got:?}");
        let got = coin_icons(&serve(200, 500), &none).await.unwrap();
        assert!(got.len() == 1 && got["BTC"] == "https://bin.bnbstatic.com/btc.png", "Binance only: {got:?}");
        assert!(coin_icons(&serve(500, 500), &none).await.is_err(), "both failing: no error");
    }
}
