//! Which coin an amount of rupiah buys the most of now, by the order books of
//! the rupiah pairs. Tokocrypto trades on Binance's books, so these are the
//! prices of both. It compares; it never places an order.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures_util::future::join_all;
use rb_market::{self as market, DepthLevel, OrderBook};
use serde::{Deserialize, Serialize};

use crate::{
    app::{err_text, shorten},
    model::Model,
    orderbook::BookFetch,
    spawn::Task,
};

pub const COINS: [&str; 4] = ["USDT", "USDC", "BTC", "ETH"];
pub const POLL: Duration = Duration::from_secs(5);
/// What a buy at once costs on Tokocrypto in percent, everything counted, from
/// 18 June 2026: its fee of 0.20 and the exchange's 0.0222 when paying rupiah;
/// 0.15, the exchange's 0.0444 and 0.21 income tax when paying USDT.
/// https://support.tokocrypto.com/hc/en-us/articles/360004044591
pub const FEE_RUPIAH: f64 = 0.2222;
pub const FEE_USDT: f64 = 0.4044;
pub const DEFAULT_AMOUNT: f64 = 10_000_000.0;
pub const MAX_AMOUNT: f64 = 1e12;

/// The books read, and how deep. A big buy goes far into the thin rupiah
/// books; Binance weighs up to 100 levels at 5 and up to 500 at 25.
const BOOKS: [(&str, usize); 7] =
    [("USDTIDR", 500), ("USDCIDR", 500), ("BTCIDR", 500), ("ETHIDR", 500), ("USDCUSDT", 100), ("BTCUSDT", 100), ("ETHUSDT", 100)];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RupiahPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
}

impl RupiahPrefs {
    pub fn amount(&self) -> f64 {
        self.amount.filter(|a| *a > 0.0 && *a <= MAX_AMOUNT).unwrap_or(DEFAULT_AMOUNT)
    }
}

#[derive(Default)]
pub struct RupiahState {
    pub open: bool,
    /// The field as typed.
    pub amount: String,
    pub books: HashMap<String, OrderBook>,
    pub at: i64,
    pub loading: bool,
    pub err: String,
    pub generation: u64,
    pub stop: Option<Task>,
    pub fetch: Option<BookFetch>,
}

/// One way to buy a coin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Way {
    /// USDT first, then the coin with it: two trades and two fees.
    pub via_usdt: bool,
    /// Of the coin, after fees.
    pub gets: f64,
    /// What that is worth in rupiah, at the middle of the dollar books.
    pub worth: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub coin: &'static str,
    /// Best first; none when no book holds enough for the amount.
    pub ways: Vec<Way>,
}

impl Offer {
    pub fn best(&self) -> Option<&Way> {
        self.ways.first()
    }
}

/// What `money` buys going up the asks; None when they run out before it does.
pub fn fill(asks: &[DepthLevel], money: f64) -> Option<f64> {
    let (mut left, mut got) = (money, 0.0);
    for l in asks {
        let cost = l.price * l.qty;
        if cost >= left {
            return Some(got + left / l.price);
        }
        got += l.qty;
        left -= cost;
    }
    None
}

fn mid(book: Option<&OrderBook>) -> Option<f64> {
    let b = book?;
    Some((b.bids.first()?.price + b.asks.first()?.price) / 2.0)
}

/// The coins `money` rupiah buys after fees, the one worth the most first and
/// those that cannot be bought last.
pub fn compare(books: &HashMap<String, OrderBook>, money: f64) -> Vec<Offer> {
    let buy = |pair: String, money: f64, fee: f64| Some(fill(&books.get(&pair)?.asks, money)? * (1.0 - fee / 100.0));
    let usdt = buy("USDTIDR".into(), money, FEE_RUPIAH);
    let rupiah = mid(books.get("USDTIDR"));
    let mut offers: Vec<Offer> = COINS
        .into_iter()
        .map(|coin| {
            let dollars = if coin == "USDT" { Some(1.0) } else { mid(books.get(&format!("{coin}USDT"))) };
            let via = if coin == "USDT" { None } else { usdt.and_then(|u| buy(format!("{coin}USDT"), u, FEE_USDT)) };
            let mut ways: Vec<Way> = [(false, buy(format!("{coin}IDR"), money, FEE_RUPIAH)), (true, via)]
                .into_iter()
                .filter_map(|(via_usdt, gets)| Some(Way { via_usdt, gets: gets?, worth: gets? * dollars? * rupiah? }))
                .collect();
            ways.sort_by(|a, b| b.worth.total_cmp(&a.worth));
            Offer { coin, ways }
        })
        .collect();
    let worth = |o: &Offer| o.best().map_or(f64::NEG_INFINITY, |w| w.worth);
    offers.sort_by(|a, b| worth(b).total_cmp(&worth(a)));
    offers
}

/// An amount of rupiah as people write one: 10000000, 10.000.000, 10,000,000,
/// Rp 10 jt, 1,5 miliar. A dot or comma that could be read two ways is refused.
pub fn parse_amount(s: &str) -> Option<f64> {
    let s = s.trim().to_lowercase();
    let s = s.strip_prefix("rp").or_else(|| s.strip_prefix("idr")).unwrap_or(&s).trim_start_matches('.').trim();
    let cut = s.find(|c: char| c.is_alphabetic()).unwrap_or(s.len());
    let (digits, unit) = (s[..cut].trim(), s[cut..].trim());
    let n = match unit {
        "" => {
            let groups: Vec<&str> = digits.split(['.', ',', ' ']).collect();
            let whole = |g: &&str| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit());
            if !groups.iter().all(whole) || groups.len() > 1 && (groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3)) {
                return None;
            }
            groups.concat().parse::<f64>().ok()?
        }
        _ => {
            let by = match unit {
                "rb" | "ribu" | "k" => 1e3,
                "jt" | "juta" => 1e6,
                "m" | "miliar" | "milyar" => 1e9,
                _ => return None,
            };
            if !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b',') {
                return None;
            }
            digits.replace(',', ".").parse::<f64>().ok()? * by
        }
    };
    (n > 0.0 && n <= MAX_AMOUNT).then_some(n)
}

impl Model {
    pub fn open_rupiah(&mut self) {
        self.rupiah.amount = format!("{:.0}", self.set.rupiah.amount());
        self.rupiah.open = true;
        self.watch_rupiah();
    }

    pub fn close_rupiah(&mut self) {
        let r = &mut self.rupiah;
        r.generation += 1;
        (r.open, r.loading, r.stop) = (false, false, None);
        r.books.clear();
        r.err.clear();
    }

    /// Reads the books now and every [`POLL`] while the window is open.
    pub fn watch_rupiah(&mut self) {
        let (http, post) = (self.http.clone(), self.post());
        let fetch: BookFetch = self.rupiah.fetch.clone().unwrap_or_else(|| {
            Arc::new(move |sym, limit| {
                let http = http.clone();
                Box::pin(async move { tokio::time::timeout(Duration::from_secs(10), market::fetch_depth(&http, &sym, limit)).await? })
            })
        });
        self.rupiah.generation += 1;
        self.rupiah.loading = true;
        let generation = self.rupiah.generation;
        self.rupiah.stop = None;
        self.rupiah.stop = Some(self.spawn(async move {
            loop {
                let got = join_all(BOOKS.map(|(sym, limit)| fetch(sym.into(), limit))).await;
                post.post(move |m| {
                    let now = m.now();
                    let r = &mut m.rupiah;
                    if r.generation != generation {
                        return;
                    }
                    r.loading = false;
                    r.err.clear();
                    // A book that did not come is left out: an old price is not
                    // set against the new ones.
                    r.books.clear();
                    for ((sym, _), book) in BOOKS.iter().zip(got) {
                        match book {
                            Ok(b) => _ = r.books.insert(sym.to_string(), b),
                            Err(e) => r.err = format!("{sym}: {}", shorten(&err_text(&e), 120)),
                        }
                    }
                    r.at = now;
                });
                tokio::time::sleep(POLL).await;
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(bid: f64, asks: &[(f64, f64)]) -> OrderBook {
        let level = |&(price, qty): &(f64, f64)| DepthLevel { price, qty, total: 0.0 };
        OrderBook { bids: vec![level(&(bid, 1.0))], asks: asks.iter().map(level).collect(), ..Default::default() }
    }

    /// Rupiah 10,000 to the dollar; ETH's rupiah book holds little.
    fn books() -> HashMap<String, OrderBook> {
        [
            ("USDTIDR", book(9_990.0, &[(10_010.0, 1e6)])),
            ("USDCIDR", book(9_990.0, &[(10_000.0, 1e6)])),
            ("BTCIDR", book(4.9e8, &[(5.02e8, 10.0)])),
            ("ETHIDR", book(1.9e7, &[(2.0e7, 1.0), (3.0e7, 1.0)])),
            ("USDCUSDT", book(1.0, &[(1.0, 1e6)])),
            ("BTCUSDT", book(50_000.0, &[(50_000.0, 10.0)])),
            ("ETHUSDT", book(2_000.0, &[(2_000.0, 1e3)])),
        ]
        .map(|(s, b)| (s.to_string(), b))
        .into()
    }

    #[test]
    fn a_buy_goes_up_the_book_and_stops_where_it_ends() {
        let asks = book(0.0, &[(10.0, 1.0), (20.0, 1.0)]).asks;
        assert_eq!(fill(&asks, 5.0), Some(0.5));
        assert_eq!(fill(&asks, 20.0), Some(1.5));
        assert_eq!(fill(&asks, 30.0), Some(2.0));
        assert_eq!(fill(&asks, 30.1), None);
        assert_eq!(fill(&[], 1.0), None);
    }

    #[test]
    fn the_coin_worth_the_most_comes_first() {
        let o = compare(&books(), 1e7);
        assert_eq!(o.iter().map(|o| o.coin).collect::<Vec<_>>(), ["USDC", "ETH", "USDT", "BTC"]);
        let near = |a: f64, b: f64| assert!((a / b - 1.0).abs() < 1e-12, "{a} {b}");
        // half an ETH at 2,000 dollars of 10,000 rupiah, less the fee
        let eth = o[1].best().unwrap();
        assert!(!eth.via_usdt);
        near(eth.gets, 0.5 * 0.997778);
        near(eth.worth, 1e7 * 0.997778);
        assert_eq!(o[2].ways.len(), 1, "USDT is bought one way");
        // Through USDT BTC costs 5.005e8 and straight 5.02e8, which is less
        // than the second trade's fee.
        assert!(!o[3].ways[0].via_usdt && o[3].ways[1].via_usdt);
        near(o[3].ways[0].gets, 1e7 / 5.02e8 * 0.997778);
        near(o[3].ways[1].gets, 1e7 / 10_010.0 * 0.997778 / 50_000.0 * 0.995956);
        // 1% dearer straight, USDT first is the better way
        let mut b = books();
        b.insert("BTCIDR".into(), book(4.9e8, &[(5.055e8, 10.0)]));
        assert!(compare(&b, 1e7).iter().find(|o| o.coin == "BTC").unwrap().best().unwrap().via_usdt);
    }

    #[test]
    fn a_thin_or_missing_book_offers_only_what_it_can() {
        // 5e7 is all ETH's rupiah book holds
        let o = compare(&books(), 6e7);
        let eth = o.iter().find(|o| o.coin == "ETH").unwrap();
        assert!(eth.ways.len() == 1 && eth.ways[0].via_usdt, "{eth:?}");
        let mut b = books();
        b.remove("ETHUSDT");
        let o = compare(&b, 1e7);
        assert!(o[3].coin == "ETH" && o[3].ways.is_empty(), "no dollar price to rank it by: {o:?}");
        assert!(compare(&HashMap::new(), 1e7).iter().all(|o| o.ways.is_empty()));
    }

    #[test]
    fn amounts_as_people_write_them() {
        for (s, want) in [
            ("10000000", 1e7), ("10.000.000", 1e7), ("10,000,000", 1e7), ("Rp 10.000.000", 1e7), ("Rp. 500 rb", 5e5), ("10jt", 1e7),
            ("2,5 juta", 2.5e6), ("1.5 miliar", 1.5e9), ("250", 250.0),
        ] {
            assert_eq!(parse_amount(s), Some(want), "{s}");
        }
        for s in ["", "0", "-5", "10.5", "1000.000", "1,00", "abc", "10 usd", "1.2.3 jt", "9999999999999", "rp"] {
            assert_eq!(parse_amount(s), None, "{s}");
        }
    }

    #[test]
    fn a_book_that_fails_is_left_out_and_closing_stops_the_reading() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let held = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let mut m = Model::test();
        m.spawner = crate::spawn::Spawner::Hold(held.clone());
        m.rupiah.fetch = Some(Arc::new(|sym, _| {
            Box::pin(async move { if sym == "BTCIDR" { anyhow::bail!("down") } else { Ok(books().remove(&sym).unwrap()) } })
        }));
        m.open_rupiah();
        assert!(m.rupiah.loading && m.rupiah.amount == "10000000");
        let run = |w| rt.block_on(async { _ = tokio::time::timeout(Duration::from_millis(50), w).await });
        run(held.lock().pop().unwrap());
        m.drain();
        assert!(!m.rupiah.loading && m.rupiah.books.len() == 6 && m.rupiah.err.contains("BTCIDR"), "{}", m.rupiah.err);
        m.watch_rupiah();
        m.close_rupiah();
        run(held.lock().pop().unwrap());
        m.drain();
        assert!(m.rupiah.books.is_empty() && !m.rupiah.loading && m.rupiah.stop.is_none());
    }
}
