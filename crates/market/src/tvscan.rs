//! TradingView's scanner (tvscan.go).
//!
//! TVScan reads TradingView's screener, scanner.tradingview.com: what its stock
//! heatmap draws, a board's largest stocks by market cap with their sector,
//! ratios and logo, 500 in one request. No key; reached from mainland China
//! without a proxy (measured 2026-12-17: 1.6 to 2.4 s a board). It is no
//! published API, so OpenBar falls back to Eastmoney when it does not answer.

use std::{collections::HashMap, sync::LazyLock};

use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, Utc};
use rb_net::{Http, Request};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    eastfeed::number,
    icons::NoIcon,
    instrument::{ExtQuote, Session, ext_session},
    market::{query, status_line, null_default},
    snapshot::{Board, Stock},
};

const TV_SCAN_BASE: &str = "https://scanner.tradingview.com";

/// The most bytes of a logo kept (icons.rs's limit for an icon).
const MAX_LOGO: usize = 1 << 20;

#[derive(Debug, Clone, Default)]
pub struct TVScan {
    pub http: Http,
    /// The scanner's host, "" for TradingView's; for the tests.
    pub base: String,
}

/// The scanner's market for each board.
fn tv_scan_market(b: Board) -> &'static str {
    match b {
        Board::Us => "america",
        Board::Cn => "china",
        Board::Hk => "hongkong",
        Board::Crypto => "coin",
    }
}

const TV_STOCK_COLS: [&str; 13] = [
    "name",
    "description",
    "logoid",
    "sector",
    "close",
    "change",
    "market_cap_basic",
    "Value.Traded",
    "volume",
    "float_shares_outstanding",
    "price_earnings_ttm",
    "price_book_ratio",
    "Perf.YTD",
];
const TV_COIN_COLS: [&str; 7] = ["base_currency", "base_currency_desc", "base_currency_logoid", "close", "24h_close_change|5", "market_cap_calc", "24h_vol_cmc"];

/// A row of the scanner's answer: the symbol, as "NASDAQ:AAPL", and its columns
/// as asked.
#[derive(Deserialize)]
struct TvRow {
    #[serde(default, deserialize_with = "null_default")]
    s: String,
    #[serde(default, deserialize_with = "null_default")]
    d: Vec<Value>,
}

/// A row's column `i` as a string, "" for none or not a string.
fn col_str(row: &TvRow, i: usize) -> String {
    row.d.get(i).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// A row's column `i` as a number, 0 for none.
fn col_num(row: &TvRow, i: usize) -> f64 {
    row.d.get(i).map_or(0.0, number)
}

impl TVScan {
    fn base(&self) -> String {
        if self.base.is_empty() { TV_SCAN_BASE.into() } else { self.base.clone() }
    }

    /// The n largest of `b` by market cap, largest first. The names are as
    /// TradingView's Chinese site has them: an A share's Chinese, the others'
    /// English; the sectors are its English ones, [`TV_SECTORS`] in Chinese.
    pub async fn snapshot(&self, b: Board, n: usize) -> anyhow::Result<Vec<Stock>> {
        let mkt = tv_scan_market(b);
        let mut q = json!({ "range": [0, n], "options": { "lang": "zh" } });
        if b == Board::Crypto {
            q["columns"] = json!(TV_COIN_COLS);
            q["sort"] = json!({ "sortBy": "market_cap_calc", "sortOrder": "desc" });
            q["filter"] = json!([{ "left": "market_cap_calc", "operation": "nempty" }]);
        } else {
            q["columns"] = json!(TV_STOCK_COLS);
            q["sort"] = json!({ "sortBy": "market_cap_basic", "sortOrder": "desc" });
            q["filter"] = json!([
                { "left": "is_primary", "operation": "equal", "right": true },
                { "left": "market_cap_basic", "operation": "nempty" }
            ]);
            q["symbols"] = json!({ "query": { "types": ["stock", "dr"] } });
        }
        let rows = self.scan(mkt, "heatmap-stock", &q).await?;
        let mut out = Vec::new();
        for row in &rows {
            let mut st;
            if b == Board::Crypto {
                let (base, desc) = (col_str(row, 0), col_str(row, 1));
                if not_a_coin(&base, &desc) {
                    continue;
                }
                let name = if desc.is_empty() { base.clone() } else { desc };
                st = Stock {
                    id: format!("{base}USDT"),
                    code: base,
                    name,
                    logo: col_str(row, 2),
                    last: col_num(row, 3),
                    change: col_num(row, 4),
                    cap: col_num(row, 5),
                    amount: col_num(row, 6),
                    ..Default::default()
                };
            } else {
                st = Stock {
                    code: col_str(row, 0),
                    name: col_str(row, 1),
                    logo: col_str(row, 2),
                    sector: col_str(row, 3),
                    last: col_num(row, 4),
                    change: col_num(row, 5),
                    cap: col_num(row, 6),
                    amount: col_num(row, 7),
                    pe: col_num(row, 10),
                    pb: col_num(row, 11),
                    ytd: col_num(row, 12),
                    ..Default::default()
                };
                let float = col_num(row, 9);
                if float > 0.0 {
                    st.turnover = col_num(row, 8) / float * 100.0;
                }
                if st.sector == "Miscellaneous" {
                    st.sector.clear();
                }
                let exchange = row.s.split_once(':').map_or(row.s.as_str(), |x| x.0);
                st.id = match b {
                    // Berkshire's BRK.B is Yahoo's BRK-B.
                    Board::Us => format!("US:{}", st.code.replace('.', "-")),
                    // 700 is Eastmoney's 00700.
                    Board::Hk => format!("HKEX:{:0>5}", st.code),
                    _ => format!("{exchange}:{}", st.code),
                };
            }
            if st.cap > 0.0 {
                out.push(st);
            }
        }
        if out.is_empty() {
            bail!("tradingview scan: no {mkt} stocks");
        }
        Ok(out)
    }

    /// Asks the scanner's market `mkt` the query `q`, as TradingView's product
    /// label `label` asks it.
    async fn scan(&self, mkt: &str, label: &str, q: &Value) -> anyhow::Result<Vec<TvRow>> {
        let url = format!("{}/{mkt}/scan?{}", self.base(), query(&[("label-product", label)]));
        let req = Request::post(url, q.to_string())
            .header("Content-Type", "application/json")
            .header("Origin", "https://www.tradingview.com")
            .header("User-Agent", "Mozilla/5.0");
        let res = self.http.send(req).await.map_err(|e| anyhow!("tradingview scan: {e}"))?;
        if res.status != 200 {
            bail!("tradingview scan: {}", status_line(res.status));
        }
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default, deserialize_with = "null_default")]
            data: Vec<TvRow>,
        }
        let r: Reply = serde_json::from_slice(&res.body).context("tradingview scan")?;
        Ok(r.data)
    }

    /// The pre-market or after-hours price and move of each of the US stocks
    /// `ids` that has one at `now`, by id, all in one request: the session
    /// [`ext_session`] gives. Yahoo has them a request a stock; TradingView's
    /// scanner has a watchlist's at once.
    pub async fn extended(&self, ids: &[String], now: DateTime<Utc>) -> anyhow::Result<HashMap<String, ExtQuote>> {
        // Yahoo's BRK-B is TradingView's BRK.B.
        let names: Vec<String> = ids.iter().filter_map(|id| id.strip_prefix("US:")).map(|c| c.replace('-', ".")).collect();
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        let session = ext_session(now);
        let mut cols = ["name", "is_primary", "postmarket_close", "postmarket_change"];
        if session == Session::Pre {
            cols[2] = "premarket_close";
            cols[3] = "premarket_change";
        }
        let q = json!({
            "columns": cols,
            "filter": [{ "left": "name", "operation": "in_range", "right": names }],
            "range": [0, 4 * names.len()],
        });
        let rows = self.scan("america", "watchlist", &q).await?;
        let mut out: HashMap<String, ExtQuote> = HashMap::new();
        let mut primary: HashMap<String, bool> = HashMap::new();
        for row in &rows {
            if row.d.len() < 4 || row.s.starts_with("OTC:") {
                continue;
            }
            let name = col_str(row, 0);
            let first = row.d[1].as_bool().unwrap_or(false);
            let id = format!("US:{}", name.replace('.', "-"));
            let (price, pct) = (col_num(row, 2), col_num(row, 3));
            let seen = out.contains_key(&id);
            if price <= 0.0 || seen && (primary[&id] || !first) {
                continue;
            }
            out.insert(id.clone(), ExtQuote { session, price, base: price / (1.0 + pct / 100.0), at: 0 });
            primary.insert(id, first);
        }
        Ok(out)
    }

    /// Downloads the SVG of a TradingView logoid; [`NoIcon`] for an id it has
    /// none for.
    pub async fn logo(&self, id: &str) -> anyhow::Result<Vec<u8>> {
        let res = self.http.send(Request::get(tv_logo(id))).await.map_err(|e| anyhow!("logo: {e}"))?;
        match res.status {
            403 | 404 => Err(anyhow::Error::new(NoIcon)),
            200 => {
                let mut body = res.body;
                body.truncate(MAX_LOGO);
                Ok(body)
            }
            code => bail!("logo: {}", status_line(code)),
        }
    }
}

/// Whether TradingView's coin base, described as `desc`, is another thing's
/// price: a stablecoin's, which does not move, a wrapped or staked coin's, a
/// tokenized stock's or gold's. TradingView files none of them apart (its
/// coin_category is empty, 2026-12-17).
fn not_a_coin(base: &str, desc: &str) -> bool {
    if base.contains("USD") || base == "DAI" || base == "EURC" {
        return true;
    }
    ["Wrapped", "Staked", "wst", "Dollar", "Gold", "tokenized", "Restaked"].iter().any(|w| desc.contains(w))
}

/// Where the logo of a TradingView logoid is: an SVG of a disc's square, the
/// mark on its own color.
pub fn tv_logo(id: &str) -> String {
    format!("https://s3-symbol-logo.tradingview.com/{id}--big.svg")
}

/// TradingView's sectors in Chinese, as its Chinese site names them.
pub static TV_SECTORS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    [
        ("Electronic Technology", "电子科技"),
        ("Technology Services", "科技服务"),
        ("Retail Trade", "零售行业"),
        ("Communications", "通讯"),
        ("Consumer Durables", "耐用消费品"),
        ("Health Technology", "健康科技"),
        ("Finance", "金融"),
        ("Energy Minerals", "能源矿产"),
        ("Consumer Non-Durables", "非耐用消费品"),
        ("Health Services", "健康服务"),
        ("Producer Manufacturing", "制造业"),
        ("Process Industries", "加工制造业"),
        ("Commercial Services", "商业服务"),
        ("Consumer Services", "消费者服务"),
        ("Utilities", "公用事业"),
        ("Transportation", "运输"),
        ("Distribution Services", "配送服务"),
        ("Non-Energy Minerals", "非能源矿业"),
        ("Industrial Services", "工业服务"),
    ]
    .into_iter()
    .collect()
});

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::TimeZone;
    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};

    use super::*;
    use crate::instrument::NEW_YORK;

    /// The scanner's answers by path, as the test's own rows.
    #[derive(Default)]
    struct Asked {
        /// Each request's path and range, as "/america/scan[0 500]".
        scans: Vec<String>,
        /// Each watchlist request's columns and filter's names.
        watch: Vec<(Vec<String>, Vec<String>)>,
    }

    type Shared = Arc<Mutex<Asked>>;

    fn answer(st: &Shared, r: &Request) -> Response {
        let url = url::Url::parse(&r.url).expect("url");
        let path = url.path().to_owned();
        let q: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let range = q["range"].as_array().map(|a| a.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        st.lock().scans.push(format!("{path}[{range}]"));
        if q["columns"].as_array().is_some_and(|c| c.iter().any(|v| v == "premarket_change" || v == "postmarket_change")) {
            let cols = q["columns"].as_array().unwrap().iter().map(|v| v.as_str().unwrap_or_default().to_owned()).collect();
            let names = q["filter"][0]["right"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap_or_default().to_owned()).collect()).unwrap_or_default();
            st.lock().watch.push((cols, names));
        }
        let body = match path.as_str() {
            "/america/scan" if q["columns"].as_array().is_some_and(|c| c.iter().any(|v| v == "premarket_change" || v == "postmarket_change")) => {
                r#"{"data":[
                    {"s":"OTC:AAPL","d":["AAPL",false,1,50]},
                    {"s":"BATS:AAPL","d":["AAPL",false,2,50]},
                    {"s":"NASDAQ:AAPL","d":["AAPL",true,102,2]},
                    {"s":"NYSE:BRK.B","d":["BRK.B",false,99,-1]},
                    {"s":"NASDAQ:MSFT","d":["MSFT",true,null,null]}]}"#
            }
            "/america/scan" => {
                r#"{"data":[
                    {"s":"NASDAQ:AAPL","d":["AAPL","Apple Inc.","apple","Electronic Technology",326.57,-0.34,4.7e12,1.8e10,55e6,14.5e9,36.4,42.3,19.9]},
                    {"s":"NYSE:BRK.B","d":["BRK.B","Berkshire Hathaway","berkshire-hathaway","Finance",480,0.49,1e12,2e9,null,null,null,1.6,3]},
                    {"s":"NYSE:X","d":["X","Misc","","Miscellaneous",1,0,0,0,0,0,0,0,0]}]}"#
            }
            "/hongkong/scan" => {
                r#"{"data":[{"s":"HKEX:700","d":["700","Tencent Holdings Ltd","tencent","Technology Services",340,-0.7,3.1e12,1.7e9,5e6,6e9,11.7,2.4,-43]}]}"#
            }
            "/china/scan" => {
                r#"{"data":[{"s":"SZSE:300750","d":["300750","宁德时代","contemporary-amperex-technology","Producer Manufacturing",400,0.5,1.8e12,9e9,2e7,4e9,25,6,30]}]}"#
            }
            "/coin/scan" => {
                r#"{"data":[
                    {"s":"CRYPTO:BTCUSD","d":["BTC","Bitcoin","crypto/XTVCBTC",90000,0.24,9e11,3e10]},
                    {"s":"CRYPTO:USDTUSD","d":["USDT","Tether USDt","crypto/XTVCUSDT",1,0,1.7e11,5e10]},
                    {"s":"CRYPTO:WBTCUSD","d":["WBTC","Wrapped Bitcoin","crypto/XTVCWBTC",90000,0.18,5e9,1e8]}]}"#
            }
            _ => return Response::status(404, ""),
        };
        Response::ok(body)
    }

    fn fake_scanner(base: &str) -> (Shared, TVScan) {
        let st: Shared = Arc::new(Mutex::new(Asked::default()));
        let s = st.clone();
        let http = Stub::http(move |r| Ok(answer(&s, r)));
        (st, TVScan { http, base: base.into() })
    }

    /// A board comes in one request, its stocks named as the chart opens them, a
    /// coin that is another thing's price left out.
    #[tokio::test]
    async fn tv_scan_snapshot() {
        let (st, s) = fake_scanner("http://tvscan-snapshot.test");
        let us = s.snapshot(Board::Us, 500).await.unwrap();
        let want = vec![
            Stock {
                id: "US:AAPL".into(),
                code: "AAPL".into(),
                name: "Apple Inc.".into(),
                logo: "apple".into(),
                sector: "Electronic Technology".into(),
                last: 326.57,
                change: -0.34,
                cap: 4.7e12,
                amount: 1.8e10,
                turnover: 55e6 / 14.5e9 * 100.0,
                pe: 36.4,
                pb: 42.3,
                ytd: 19.9,
                ..Default::default()
            },
            Stock {
                id: "US:BRK-B".into(),
                code: "BRK.B".into(),
                name: "Berkshire Hathaway".into(),
                logo: "berkshire-hathaway".into(),
                sector: "Finance".into(),
                last: 480.0,
                change: 0.49,
                cap: 1e12,
                amount: 2e9,
                pb: 1.6,
                ytd: 3.0,
                ..Default::default()
            },
        ];
        assert_eq!(us, want);
        let hk = s.snapshot(Board::Hk, 300).await.unwrap();
        assert_eq!((hk.len(), hk[0].id.as_str()), (1, "HKEX:00700"));
        let cn = s.snapshot(Board::Cn, 500).await.unwrap();
        assert_eq!((cn.len(), cn[0].id.as_str(), cn[0].name.as_str()), (1, "SZSE:300750", "宁德时代"));
        let coins = s.snapshot(Board::Crypto, 150).await.unwrap();
        assert_eq!((coins.len(), coins[0].id.as_str(), coins[0].cap), (1, "BTCUSDT", 9e11));
        assert_eq!(st.lock().scans, ["/america/scan[0 500]", "/hongkong/scan[0 300]", "/china/scan[0 500]", "/coin/scan[0 150]"]);
    }

    /// A watchlist's US stocks' pre-market or after-hours moves come in one
    /// request, the session's as New York's clock has it: Yahoo's BRK-B asked as
    /// TradingView's BRK.B, the primary listing's taken over another, the OTC's
    /// and those without a move left out.
    #[tokio::test]
    async fn tv_scan_extended() {
        let (st, s) = fake_scanner("http://tvscan-extended.test");
        let pre = NEW_YORK.with_ymd_and_hms(2026, 12, 18, 8, 0, 0).unwrap().with_timezone(&Utc); // a Friday's pre-market
        let after = NEW_YORK.with_ymd_and_hms(2026, 12, 19, 8, 0, 0).unwrap().with_timezone(&Utc); // Saturday: Friday's after-hours
        let ids: Vec<String> = ["US:AAPL", "US:BRK-B", "BTCUSDT", "US:MSFT"].map(String::from).to_vec();
        let got = s.extended(&ids, pre).await.unwrap();
        assert_eq!(got.len(), 2);
        for (id, price) in [("US:AAPL", 102.0), ("US:BRK-B", 99.0)] {
            let g = got[id];
            assert_eq!((g.session, g.price), (Session::Pre, price), "{id}");

            assert!((g.base - 100.0).abs() < 1e-9, "{id} base {}", g.base);
        }
        {
            let a = st.lock();
            assert_eq!(a.watch[0].1, ["AAPL", "BRK.B", "MSFT"]);
            assert!(a.watch[0].0.contains(&"premarket_change".to_owned()), "before the open it asked {:?}", a.watch[0].0);
        }
        let got = s.extended(&["US:AAPL".into()], after).await.unwrap();
        assert_eq!(got["US:AAPL"].session, Session::Post);
        assert!(st.lock().watch[1].0.contains(&"postmarket_change".to_owned()));
        let got = s.extended(&["BTCUSDT".into()], pre).await.unwrap();
        assert!(got.is_empty());
        assert_eq!(st.lock().watch.len(), 2, "no US stock, no request");
    }

    #[test]
    fn coins_that_are_another_prices_are_left_out() {
        assert!(not_a_coin("USDT", "Tether USDt"));
        assert!(not_a_coin("DAI", "Dai"));
        assert!(not_a_coin("WBTC", "Wrapped Bitcoin"));
        assert!(!not_a_coin("BTC", "Bitcoin"));
        assert_eq!(tv_logo("apple"), "https://s3-symbol-logo.tradingview.com/apple--big.svg");
    }

    #[tokio::test]
    async fn an_answer_of_null_data_is_no_rows() {
        let tv = TVScan { http: rb_net::Stub::http(|_| Ok(rb_net::Response::ok(r#"{"data":null}"#))), ..Default::default() };
        let got = tv.extended(&["US:AAPL".to_owned()], Utc::now()).await.unwrap();
        assert!(got.is_empty());
    }
}
