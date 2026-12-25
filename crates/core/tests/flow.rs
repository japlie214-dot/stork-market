//! flow_test.go, without the screen: the kinds' values from a tape of trades
//! fed through the footprint.

use std::{any::Any, sync::Arc, time::Duration};

use async_trait::async_trait;
use rb_core::{Model, footprint::DAY_MS, indicator::Indicator, spawn::Spawner};
use rb_lang::t;
use rb_market::{self as market, Bar, Feed, OnBar, OnTicker, OnTrade, Trade, TradeFeed};

/// The tape as a chart's feed: paged by id, its stream the newest trade.
struct Tape(Arc<Vec<Trade>>);

impl Tape {
    fn page(&self, lo: i64, hi: i64) -> Vec<Trade> {
        self.0.iter().filter(|t| t.id >= lo && t.id < hi).copied().collect()
    }
}

#[async_trait]
impl TradeFeed for Tape {
    async fn trades_before(&self, _: &str, before: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(self.page(before - 1000, before))
    }
    async fn trades_from(&self, _: &str, from: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(self.page(from, from + 1000))
    }
    async fn day_trades(&self, _: &str, _: i64, _: OnTrade<'_>) -> anyhow::Result<()> {
        Err(market::archive::NoArchive.into())
    }
    async fn stream_trades(&self, _: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        f(*self.0.last().unwrap());
        std::future::pending().await
    }
}

#[async_trait]
impl Feed for Tape {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        anyhow::bail!("offline")
    }
    async fn stream(&self, _: &str, _: &str, _: OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        Some(self)
    }
}

/// 200 trades in each of the last `n` bars, spread over each bar's range,
/// every third bought (footprint_test.go's tapeFor).
fn tape_for(bars: &[Bar], n: usize) -> Vec<Trade> {
    let mut out = Vec::new();
    let mut id = 1;
    for b in &bars[bars.len() - n..] {
        for j in 0..200i64 {
            out.push(Trade { id, t: b.t + j * 1000, price: b.l + (b.h - b.l) * ((j * 37 % 200) as f64) / 200.0, qty: 0.1 + (j % 7) as f64 * 0.3, buy: j % 3 == 0 });
            id += 1;
        }
    }
    out
}

fn add(m: &mut Model, key: &str) -> Indicator {
    let id = m.add_indicator(key).expect("no such kind");
    m.c().unwrap().indicators.iter().find(|i| i.id == id).unwrap().clone()
}

fn at(m: &mut Model, ind: &Indicator, j: usize, i: usize) -> f64 {
    m.update_series(ind);
    m.c().unwrap().series[&ind.id].at(j, i as i64)
}

fn status(m: &Model, key: &str) -> (String, bool) {
    rb_core::indicator::kind_of(key).unwrap().live.unwrap().status(m)
}

#[tokio::test]
async fn flow_kinds_from_trades() {
    let bars = Model::test().c().unwrap().bars.clone();
    let tape = Arc::new(tape_for(&bars, 8));
    let mut m = Model::test();
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    let feed = tape.clone();
    m.feed_override = Some(Arc::new(move |_| Arc::new(Tape(feed.clone())) as Arc<dyn Feed>));
    m.c_mut().unwrap().plot_w = 900.0;
    let cvd = add(&mut m, "cvd");
    let vwap = add(&mut m, "svwap");
    let mut big = add(&mut m, "bigtrades");
    big.params[0] = 1.5;
    m.sync_chart();
    assert!(m.c().unwrap().fp.is_some(), "no trades coming for the order flow kinds");
    assert_eq!(status(&m, "cvd"), (t("载入成交中…"), true));

    let newest = tape.last().unwrap().t; // streamed, the rest paged back
    let mut ready = false;
    for _ in 0..600 {
        m.drain();
        m.sync_chart();
        if status(&m, "cvd").0.is_empty() && m.c().unwrap().fp.as_ref().is_some_and(|fp| fp.newest == newest) {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ready, "timed out waiting for the trades");

    let n = bars.len();
    let last = bars[n - 1];
    let (mut delta, mut q, mut pq, mut p2q) = (0.0, 0.0, 0.0, 0.0);
    for tr in tape.iter() {
        delta += if tr.buy { tr.qty } else { -tr.qty };
        if tr.t >= last.t - last.t % DAY_MS {
            (q, pq, p2q) = (q + tr.qty, pq + tr.price * tr.qty, p2q + tr.price * tr.price * tr.qty);
        }
    }
    let got = at(&mut m, &cvd, 0, n - 1);
    assert!((got - delta).abs() <= 1e-9, "CVD {got}, want {delta}");
    assert_eq!(at(&mut m, &cvd, 0, 0), 0.0, "CVD on the first bar, which had no trades");
    let want = pq / q;
    let sd = (p2q / q - want * want).sqrt();
    let got = at(&mut m, &vwap, 0, n - 1);
    assert!((got - want).abs() <= 1e-6, "VWAP {got}, want {want}");
    let got = at(&mut m, &vwap, 3, n - 1) - at(&mut m, &vwap, 0, n - 1);
    assert!((got - 2.0 * sd).abs() <= 1e-6, "+2σ is VWAP {got:+}, want {:+}", 2.0 * sd);
    // The newest bar's biggest buy is its first 1.9 bought, worth over 1.5
    // times the session's average.
    let mut biggest = Trade::default();
    for tr in tape.iter().filter(|tr| tr.t >= last.t && tr.buy) {
        if tr.qty > biggest.qty {
            biggest = *tr;
        }
    }
    let (p, worth) = (at(&mut m, &big, 0, n - 1), at(&mut m, &big, 2, n - 1));
    assert!(p == biggest.price && worth == biggest.price * biggest.qty, "big buy {p} worth {worth}, want {} at {}", biggest.price, biggest.qty);
    big.params[0] = 5.0;
    let got = at(&mut m, &big, 0, n - 1);
    assert!(got.is_nan(), "1.9 is not 5 times the average trade, but {got} is big");

    // Taken off the chart, the trades stop.
    m.c_mut().unwrap().indicators.clear();
    m.sync_chart();
    assert!(m.c().unwrap().fp.is_none(), "the trades keep coming with no order flow kind shown");
}
