//! Eastmoney's search is what the box of its site suggests as one types: the
//! stocks of every market it quotes, by code, by Chinese name (闪迪 is SNDK,
//! SK海力士 SKHY), or by the initials of a name's pinyin (ywd). Its US stocks
//! carry the Chinese names people in China know them by, which Nasdaq's list
//! lacks; its A shares and Hong Kong's are there for when OpenBar shows them.
//! The token is the site's own, the same for everyone. It answers from China
//! without a proxy, in a tenth of a second (eastmoney.go). Its bars and prices
//! are in eastfeed.rs.

use std::{sync::LazyLock, time::Duration};

use anyhow::Context as _;
use rb_net::Http;
use serde::Deserialize;

use crate::{
    adjustment::PriceAdjustment,
    ashare::AShareSource,
    instrument::Instrument,
    listed::{INDICES, listed_of},
    market::{get, null_default, query},
};

const EASTMONEY_BASE: &str = "https://searchapi.eastmoney.com";
const EASTMONEY_TOKEN: &str = "D43BF722C8E33BDC906FB84D85E326E8";

/// Reads Eastmoney, and Tencent and TDX where it does not answer.
#[derive(Debug, Clone, Default)]
pub struct Eastmoney {
    pub a_share_source: AShareSource,
    pub adjustment: PriceAdjustment,
    pub http: Http,
    /// The search's host; "" Eastmoney's.
    pub base: String,
    /// The bars'; "" Eastmoney's.
    pub his: String,
    /// The prices'; "" Eastmoney's.
    pub push: String,
    /// How often Stream and Watch ask again; 0, every 5 seconds.
    pub every: Duration,
    /// Tencent's bars and prices, both at one URL (a test's server), asked when
    /// Eastmoney does not answer; "" Tencent's own while `his` and `push` are
    /// Eastmoney's, and none when they are not.
    pub tencent: String,
    /// Enables the public TDX servers for older A-share minutes.
    pub minute_history: bool,
    /// Overrides their address, including for local TCP tests.
    pub tdx: String,
}

/// A market Eastmoney's search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Suggestion {
    pub code: String,     // as Eastmoney writes it: "SNDK", "BRK_B", "600519", "00700"
    pub name: String,     // "闪迪"; some foreign funds go by their English names
    pub initials: String, // of the name's pinyin: "SD"
    /// Eastmoney's: 105 Nasdaq, 106 NYSE, 107 NYSE American and Arca, 1
    /// Shanghai, 0 Shenzhen, 116 Hong Kong, 177 Korea, 176 Tokyo.
    pub market: i64,
    pub kind: String, // "美股", "沪A", "港股"…
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default, rename = "QuotationCodeTable", deserialize_with = "null_default")]
    table: Table,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Table {
    #[serde(deserialize_with = "null_default")]
    data: Vec<Row>,
    #[serde(deserialize_with = "null_default")]
    status: i64,
    #[serde(deserialize_with = "null_default")]
    message: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Row {
    #[serde(deserialize_with = "null_default")]
    code: String,
    #[serde(deserialize_with = "null_default")]
    name: String,
    #[serde(rename = "PinYin", deserialize_with = "null_default")]
    pinyin: String,
    #[serde(deserialize_with = "null_default")]
    mkt_num: String,
    #[serde(deserialize_with = "null_default")]
    security_type_name: String,
}

impl Eastmoney {
    pub fn new(http: Http) -> Self {
        Self { http, ..Default::default() }
    }

    /// Asks Eastmoney's search for `q`, the best first.
    pub async fn suggest(&self, q: &str, count: usize) -> anyhow::Result<Vec<Suggestion>> {
        let base = if self.base.is_empty() { EASTMONEY_BASE } else { &self.base };
        let v = query(&[("input", q), ("type", "14"), ("token", EASTMONEY_TOKEN), ("count", &count.to_string())]);
        let body = get(&self.http, &format!("{base}/api/suggest/get?{v}")).await.context("eastmoney search")?;
        let r: Answer = serde_json::from_slice(&body).context("eastmoney search")?;
        let t = r.table;
        anyhow::ensure!(t.status == 0, "eastmoney search: {} {}", t.status, t.message);
        Ok(t.data
            .into_iter()
            .filter_map(|d| {
                let market = d.mkt_num.parse().ok()?;
                (!d.code.is_empty()).then(|| Suggestion {
                    code: d.code,
                    name: d.name.trim().to_owned(),
                    initials: d.pinyin,
                    market,
                    kind: d.security_type_name,
                })
            })
            .collect())
    }
}

// Whether `code` is a stock's or an ETF's, BRK.B's class and all, not a
// preferred share's (ABR$D) or a when-issued one's (usdir.go's usCode).
fn us_code(code: &str) -> bool {
    !code.is_empty() && code.matches('.').count() <= 1 && code.bytes().all(|b| b.is_ascii_uppercase() || b == b'.')
}

fn us_stock(x: &Suggestion) -> Option<Instrument> {
    if !matches!(x.market, 105..=107) {
        return None;
    }
    let code = x.code.replace(['_', '.'], "-");
    if !us_code(&code.replace('-', ".")) {
        return None;
    }
    let mut i = Instrument { id: format!("US:{code}"), ticker: code.clone(), code, tick: 0.01, ..Default::default() };
    if has_han(&x.name) {
        i.alias = x.name.clone();
    } else {
        i.name = x.name.clone();
    }
    Some(i)
}

/// The US stocks among `s` as OpenBar names them ("US:BRK-B": Yahoo writes the
/// class after a dash, Eastmoney after an underscore), in `s`'s order, their
/// Chinese names as alias.
pub fn us_stocks(s: &[Suggestion]) -> Vec<Instrument> {
    s.iter().filter_map(us_stock).collect()
}

/// The markets among `s` OpenBar has, as it names them, in `s`'s order, with
/// the Chinese names Eastmoney gives them as alias: US stocks, Shanghai's and
/// Shenzhen's A shares and indices, Hong Kong's, Korea's and Japan's shares,
/// and the indices of [`INDICES`] (恒生指数).
pub fn found(s: &[Suggestion]) -> Vec<Instrument> {
    let mut out = Vec::new();
    for x in s {
        let listed = |ex: &str| listed_of(&format!("{ex}:{}", x.code));
        let found = match x.market {
            105..=107 => {
                out.extend(us_stock(x));
                continue;
            }
            1 => listed("SSE"),
            0 => listed("SZSE"),
            116 => listed("HKEX"),
            177 => listed("KRX"),
            176 => listed("TSE"),
            m => {
                let secid = format!("{m}.{}", x.code);
                INDICES.iter().find(|i| i.ticker == secid).cloned()
            }
        };
        let Some(mut i) = found else { continue };
        if has_han(&x.name) {
            i.alias = x.name.clone();
        }
        out.push(i);
    }
    out
}

/// Whether `s` holds a Chinese character, as a name or a query does that is not
/// a code.
pub fn has_han(s: &str) -> bool {
    static HAN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\p{Han}").expect("a valid class"));
    HAN.is_match(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rb_net::{Response, Stub};
    use std::sync::Arc;

    // Eastmoney's search answers with its markets, the US stocks among them by
    // their Chinese names; OpenBar takes the US stocks, as Yahoo names them.
    #[tokio::test]
    async fn suggest_and_us_stocks() {
        let asked: Arc<Mutex<String>> = Arc::default();
        let log = asked.clone();
        let http = Stub::http(move |r| {
            let u = url::Url::parse(&r.url).expect("url");
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default();
            *log.lock() = format!("{} {} {} {}", q("input"), q("type"), q("token"), q("count"));
            Ok(Response::ok(
                r#"{"QuotationCodeTable":{"Data":[
                {"Code":"000660","Name":"SK海力士","PinYin":"SKHLS","MktNum":"177","SecurityTypeName":"韩股"},
                {"Code":"SKHY","Name":"SK海力士","PinYin":"SKHLS","MktNum":"105","SecurityTypeName":"美股"},
                {"Code":"BRK_B","Name":"伯克希尔哈撒韦-B","PinYin":"BKXEHSWB","MktNum":"106","SecurityTypeName":"美股"},
                {"Code":"BITB","Name":"Bitwise Bitcoin ETF","PinYin":"BITWISEBITCOINETF","MktNum":"107","SecurityTypeName":"美股"},
                {"Code":"600519","Name":"贵州茅台","PinYin":"GZMT","MktNum":"1","SecurityTypeName":"沪A"},
                {"Code":"BKNVDA","Name":"英伟达概念","PinYin":"YWDGN","MktNum":"90","SecurityTypeName":"板块"},
                {"Code":"BAD$","Name":"坏代码","MktNum":"105"},
                {"Code":"X","Name":"没有市场","MktNum":""}
            ],"Status":0,"Message":"成功","TotalCount":7}}"#,
            ))
        });
        let e = Eastmoney { http, base: "http://search.test".into(), ..Default::default() };
        let got = e.suggest("海力士", 30).await.unwrap();
        assert_eq!(*asked.lock(), format!("海力士 14 {EASTMONEY_TOKEN} 30"));
        assert_eq!(got.len(), 7);
        let first = Suggestion { code: "000660".into(), name: "SK海力士".into(), initials: "SKHLS".into(), market: 177, kind: "韩股".into() };
        assert_eq!(got[0], first);
        let us = us_stocks(&got);
        let ids: Vec<&str> = us.iter().map(|i| i.id.as_str()).collect();
        let names: Vec<String> = us.iter().map(|i| format!("{}|{}", i.alias, i.name)).collect();
        for i in &us {
            assert!(i.code == i.ticker && i.tick == 0.01 && i.id == format!("US:{}", i.code), "{i:?}");
        }
        assert_eq!(ids, ["US:SKHY", "US:BRK-B", "US:BITB"]);
        assert_eq!(names, ["SK海力士|", "伯克希尔哈撒韦-B|", "|Bitwise Bitcoin ETF"]);
    }

    #[tokio::test]
    async fn search_fails() {
        for body in [r#"{"QuotationCodeTable":{"Data":null,"Status":-1,"Message":"token"}}"#, "<html>"] {
            let e = Eastmoney { http: Stub::http(move |_| Ok(Response::ok(body))), ..Default::default() };
            assert!(e.suggest("闪迪", 30).await.is_err(), "{body}");
        }
    }

    #[test]
    fn han() {
        for (s, want) in [("闪迪", true), ("SK海力士", true), ("sndk", false), ("", false), ("ＡＢ", false), ("，", false)] {
            assert_eq!(has_han(s), want, "{s}");
        }
    }

    // Of what Eastmoney's search finds, the markets OpenBar has, as it names
    // them, with their Chinese names: A shares, indices, Hong Kong's, Korea's
    // and Japan's shares, US stocks; not Beijing's, nor an index OpenBar has no
    // clock for.
    #[test]
    fn found_markets() {
        let s: Vec<Suggestion> = [
            ("600795", "国电电力", 1),
            ("000001", "上证指数", 1),
            ("000001", "平安银行", 0),
            ("830799", "艾融软件", 0),
            ("00700", "腾讯控股", 116),
            ("HSI", "恒生指数", 100),
            ("N225", "日经225", 100),
            ("000660", "SK海力士", 177),
            ("7203", "丰田汽车", 176),
            ("SKHY", "SK海力士", 105),
            ("07709", "南方东英SK海力士", 116),
        ]
        .iter()
        .map(|&(code, name, market)| Suggestion { code: code.into(), name: name.into(), market, ..Default::default() })
        .collect();
        let got = found(&s);
        let ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
        let zh: Vec<&str> = got.iter().map(|i| i.alias.as_str()).collect();
        assert_eq!(
            ids,
            ["SSE:600795", "SSE:000001", "SZSE:000001", "HKEX:00700", "HKEX:HSI", "KRX:000660", "TSE:7203", "US:SKHY", "HKEX:07709"]
        );
        assert_eq!(zh, ["国电电力", "上证指数", "平安银行", "腾讯控股", "恒生指数", "SK海力士", "丰田汽车", "SK海力士", "南方东英SK海力士"]);
        assert!(got[1].index && !got[2].index && got[4].ticker == "100.HSI", "{got:?}");
    }

    // Against the real search. 闪迪 is SNDK, 海力士 finds SKHY.
    #[tokio::test]
    #[ignore = "asks Eastmoney"]
    async fn live_suggest() {
        let e = Eastmoney::default();
        for (q, want) in [("闪迪", "US:SNDK"), ("海力士", "US:SKHY"), ("英伟达", "US:NVDA"), ("伯克希尔", "US:BRK-B")] {
            let us = us_stocks(&e.suggest(q, 30).await.unwrap());
            let i = us.iter().position(|i| i.id == want);
            assert!(i.is_some(), "{q}: {us:?}, no {want}");
            println!("{q}: {want} {} of {}", i.unwrap() + 1, us.len());
        }
    }
}
