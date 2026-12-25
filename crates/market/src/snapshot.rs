//! The boards Eastmoney lists whole, for the market map and the screener
//! (snapshot.go).

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{eastfeed::number, eastmoney::Eastmoney, market::{null_default, query}};

/// A market listed whole, its stocks by market cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Board {
    Us,     // NASDAQ, NYSE and AMEX, sectors GICS's
    Cn,     // Shanghai and Shenzhen A shares, industries Shenwan's
    Hk,     // Hong Kong's main board and GEM
    /// The coins by market cap, TradingView's alone: its IDs are Binance's
    /// USDT markets.
    Crypto,
}

impl Board {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Cn => "cn",
            Self::Hk => "hk",
            Self::Crypto => "crypto",
        }
    }

    /// clist's `fs` for the board; Eastmoney has none of coins.
    fn filter(self) -> Option<&'static str> {
        match self {
            Self::Us => Some("m:105,m:106,m:107"),
            Self::Cn => Some("m:1+t:2,m:1+t:23,m:0+t:6,m:0+t:80"),
            Self::Hk => Some("m:116+t:3,m:116+t:4"),
            Self::Crypto => None,
        }
    }
}

/// One company of a board as the day stands. The ratios Eastmoney has none for
/// are 0; `change`, `turnover` and `ytd` are percents.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Stock {
    /// As the chart opens it: "US:BRK-B", "SSE:600519", "HKEX:00700".
    #[serde(rename = "ID")]
    pub id: String,
    pub code: String,
    pub name: String,
    pub sector: String, // "" when Eastmoney gives none
    pub last: f64,
    pub change: f64,
    pub cap: f64,      // in the board's currency
    pub amount: f64,   // today's turnover, in the board's currency
    pub turnover: f64, // of the float, today
    #[serde(rename = "PE")]
    pub pe: f64, // the dynamic one, as Eastmoney's lists show
    #[serde(rename = "PB")]
    pub pb: f64,
    #[serde(rename = "YTD")]
    pub ytd: f64,
    pub logo: String, // TradingView's logoid, "" for none
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    f2: Value,
    f3: Value,
    f6: Value,
    f8: Value,
    f9: Value,
    #[serde(deserialize_with = "null_default")]
    f12: String,
    #[serde(deserialize_with = "null_default")]
    f13: i64,
    #[serde(deserialize_with = "null_default")]
    f14: String,
    f20: Value,
    f23: Value,
    f25: Value,
    #[serde(deserialize_with = "null_default")]
    f100: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    #[serde(deserialize_with = "null_default")]
    total: usize,
    #[serde(deserialize_with = "null_default")]
    diff: Vec<Row>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    data: Option<Page>,
}

impl Eastmoney {
    /// The `n` largest stocks of `board` by market cap, largest first, in pages
    /// of 100, the most clist gives at once.
    pub async fn snapshot(&self, board: Board, n: usize) -> anyhow::Result<Vec<Stock>> {
        let Some(fs) = board.filter() else {
            anyhow::bail!("eastmoney snapshot: no board {}", rb_lang::go::quote(board.as_str()));
        };
        let mut out = Vec::new();
        let mut page = 1;
        while out.len() < n {
            let pn = page.to_string();
            let q = query(&[
                ("pn", &pn),
                ("pz", "100"),
                ("po", "1"),
                ("np", "1"),
                ("fltt", "2"),
                ("invt", "2"),
                ("fid", "f20"),
                ("fs", fs),
                ("fields", "f2,f3,f6,f8,f9,f12,f13,f14,f20,f23,f25,f100"),
            ]);
            let body = self.fetch(&self.push(), &format!("/api/qt/clist/get?{q}")).await.context("eastmoney snapshot")?;
            let answer: Answer = serde_json::from_slice(&body).context("eastmoney snapshot")?;
            let Some(data) = answer.data.filter(|d| !d.diff.is_empty()) else { break };
            for d in data.diff {
                let s = stock(board, d);
                // Unlisted, suspended for good, or Hong Kong's yuan counter of
                // a stock already listed in dollars (腾讯控股-R). In America
                // the ones of no sector are no company: ETNs, corporate units
                // and preferreds, their cap what was issued (36 of the largest
                // 500, 2026-12-17).
                if s.cap <= 0.0 || s.name.ends_with("-R") || board == Board::Us && s.sector.is_empty() {
                    continue;
                }
                out.push(s);
            }
            if page * 100 >= data.total {
                break;
            }
            page += 1;
        }
        out.truncate(n);
        Ok(out)
    }
}

fn stock(board: Board, d: Row) -> Stock {
    let (id, code) = match board {
        // BRK_B is Yahoo's BRK-B, written BRK.B
        Board::Us => (format!("US:{}", d.f12.replace('_', "-")), d.f12.replace('_', ".")),
        Board::Hk => (format!("HKEX:{}", d.f12), d.f12.clone()),
        _ if d.f13 == 1 => (format!("SSE:{}", d.f12), d.f12.clone()),
        _ => (format!("SZSE:{}", d.f12), d.f12.clone()),
    };
    Stock {
        id,
        code,
        name: d.f14,
        sector: if d.f100 == "-" { String::new() } else { d.f100 },
        last: number(&d.f2),
        change: number(&d.f3),
        cap: number(&d.f20),
        amount: number(&d.f6),
        turnover: number(&d.f8),
        pe: number(&d.f9),
        pb: number(&d.f23),
        ytd: number(&d.f25),
        logo: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rb_net::{Response, Stub};
    use std::sync::Arc;

    // A board comes in pages of 100, largest first, until n are in or the board
    // ends; its stocks named as the chart opens them, Hong Kong's yuan
    // counters, America's ETNs and units and the unlisted left out.
    #[tokio::test]
    async fn eastmoney_snapshot() {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        let http = Stub::http(move |r| {
            let u = url::Url::parse(&r.url).unwrap();
            let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned()).unwrap_or_default();
            let (fs, pn) = (q("fs"), q("pn"));
            log.lock().push(format!("{fs} pn={pn}"));
            let us = Board::Us.filter().unwrap();
            let body = if fs == us && pn == "1" {
                r#"{"data":{"total":103,"diff":[
                {"f2":250.1,"f3":-1.18,"f6":5e10,"f8":0.8,"f9":33.2,"f12":"AAPL","f13":105,"f14":"苹果","f20":3.7e12,"f23":50.1,"f25":12.5,"f100":"信息技术"},
                {"f2":480,"f3":0.49,"f6":2e9,"f8":0.2,"f9":"-","f12":"BRK_B","f13":106,"f14":"伯克希尔-B","f20":1e12,"f23":1.6,"f25":3,"f100":"金融"},
                {"f3":0.1,"f12":"NEE_S","f13":106,"f14":"NextEra Energy Inc Corporate Un","f20":9e11,"f100":"-"}]}}"#
            } else if fs == us && pn == "2" {
                r#"{"data":{"total":103,"diff":[{"f3":0,"f12":"GONE","f13":106,"f14":"Gone","f20":"-"},
                {"f3":2,"f12":"XOM","f13":106,"f14":"埃克森美孚","f20":4e11,"f100":"能源"}]}}"#
            } else if fs == Board::Hk.filter().unwrap() {
                r#"{"data":{"total":2,"diff":[
                {"f3":-0.93,"f12":"00700","f13":116,"f14":"腾讯控股","f20":3e12,"f100":"软件服务"},
                {"f3":-0.95,"f12":"80700","f13":116,"f14":"腾讯控股-R","f20":2.6e12,"f100":"软件服务"}]}}"#
            } else {
                r#"{"data":{"total":2,"diff":[
                {"f3":-1.6,"f12":"601398","f13":1,"f14":"工商银行","f20":3e12,"f100":"银行Ⅱ"},
                {"f3":0.5,"f12":"300750","f13":0,"f14":"宁德时代","f20":1.2e12,"f100":"电池"}]}}"#
            };
            Ok(Response::ok(body))
        });
        let e = Eastmoney { http, push: "http://east.test".into(), ..Default::default() };

        let us = e.snapshot(Board::Us, 500).await.unwrap();
        let s = |id: &str, code: &str, name: &str, sector: &str| Stock {
            id: id.into(),
            code: code.into(),
            name: name.into(),
            sector: sector.into(),
            ..Default::default()
        };
        let want = [
            Stock { last: 250.1, change: -1.18, cap: 3.7e12, amount: 5e10, turnover: 0.8, pe: 33.2, pb: 50.1, ytd: 12.5, ..s("US:AAPL", "AAPL", "苹果", "信息技术") },
            Stock { last: 480.0, change: 0.49, cap: 1e12, amount: 2e9, turnover: 0.2, pb: 1.6, ytd: 3.0, ..s("US:BRK-B", "BRK.B", "伯克希尔-B", "金融") },
            Stock { change: 2.0, cap: 4e11, ..s("US:XOM", "XOM", "埃克森美孚", "能源") },
        ];
        assert_eq!(us, want);
        let filter = Board::Us.filter().unwrap();
        assert_eq!(*asked.lock(), [format!("{filter} pn=1"), format!("{filter} pn=2")], "the two pages the board has");

        asked.lock().clear();
        let top = e.snapshot(Board::Us, 1).await.unwrap();
        assert_eq!((top.len(), top[0].id.as_str(), asked.lock().len()), (1, "US:AAPL", 1));
        let hk = e.snapshot(Board::Hk, 300).await.unwrap();
        assert_eq!(hk.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["HKEX:00700"], "its yuan counter left out");
        let cn = e.snapshot(Board::Cn, 500).await.unwrap();
        assert_eq!(cn.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["SSE:601398", "SZSE:300750"]);
    }
}
