//! book_test.go and heatmap_test.go, without the screen.

use std::{any::Any, sync::Arc, time::Duration};

use async_trait::async_trait;
use rb_core::{
    Model,
    book::{BookFeed, BookWall, ObiPoint, OBI_KEEP, find_walls},
    footprint::row_step,
    heatmap::{HEAT_GAMMA, Heatmap, depth_column},
    indicator::{Series, kind_of},
    spawn::Spawner,
};
use rb_market::{
    self as market, Bar, Feed, OnBar, OnBook, OnTicker,
    book::{Book, Price},
    feed::BookStreamer,
};

fn book(bids: &[(f64, f64)], asks: &[(f64, f64)]) -> Book {
    let side = |l: &[(f64, f64)]| l.iter().map(|&(p, q)| (Price(p), q)).collect();
    Book::new(side(bids), side(asks), 1)
}

/// Streams the same book every 10ms.
#[derive(Clone)]
struct Books(Book);

#[async_trait]
impl BookStreamer for Books {
    async fn stream_book(&self, _: &str, f: OnBook<'_>) -> anyhow::Result<()> {
        loop {
            tokio::time::sleep(Duration::from_millis(10)).await;
            f(&self.0);
        }
    }
}

#[async_trait]
impl Feed for Books {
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
    fn book_streamer(&self) -> Option<&dyn BookStreamer> {
        Some(self)
    }
}

/// BTCUSDT's book around 80,000: within ±0.5% of the mid 7 bid and 2 asked,
/// and an ask of 50 at 81,000, the wall. The bars aligned with the clock.
fn book_model() -> Model {
    let mut m = Model::test();
    let now = chrono::Utc::now().timestamp_millis();
    let c = m.c_mut().unwrap();
    let shift = now / 3_600_000 * 3_600_000 - c.bars.last().unwrap().t;
    Arc::make_mut(&mut c.bars).iter_mut().for_each(|b| b.t += shift);
    let feed = Books(book(&[(79990.0, 6.0), (79900.0, 1.0), (79500.0, 0.5)], &[(80010.0, 2.0), (81000.0, 50.0)]));
    m.feed_override = Some(Arc::new(move |_| Arc::new(feed.clone()) as Arc<dyn Feed>));
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m
}

async fn until(m: &mut Model, mut done: impl FnMut(&mut Model) -> bool) {
    for _ in 0..500 {
        m.drain();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for the book");
}

/// The panel of a market that streams its book shows it from the stream, its
/// wall found; closed, the stream stops.
#[tokio::test]
async fn order_book_streams() {
    let mut m = book_model();
    m.set.order_book = true;
    m.sync_order_book();
    assert!(m.books.feeds.contains_key("BTCUSDT"));
    until(&mut m, |m| !m.ob.book.bids.is_empty()).await;
    let b = &m.ob.book;
    assert!(b.bids[0].price == 79990.0 && b.asks[0].price == 80010.0 && b.bids[2].total == 7.5 && !m.ob.loading, "{b:?}");
    let f = &m.books.feeds["BTCUSDT"];
    assert!(f.walls.len() == 1 && !f.walls[0].bid && f.walls[0].qty == 50.0 && (f.walls[0].price - 81000.0).abs() <= 1e-6, "{:?}, a wall at least {}", f.walls, f.wall);
    m.set.order_book = false;
    m.sync_order_book();
    assert!(m.books.feeds.is_empty(), "the book streams on with the panel closed");
}

fn series(m: &mut Model, key: &str, s: &mut Series) {
    let ind = m.c().unwrap().indicators.iter().find(|i| i.kind == key).unwrap().clone();
    let bars = m.c().unwrap().bars.clone();
    s.update(&kind_of(key).unwrap(), &ind.params, "", &bars, 0, Default::default(), "", Some(m));
}

/// The imbalance kind streams its chart's book with the panel closed, and each
/// bar has the imbalance's EMA at its end: a steady 5/9.
#[tokio::test]
async fn obi_kind() {
    let mut m = book_model();
    m.add_indicator("obi").unwrap();
    m.sync_books();
    assert!(m.books.feeds.contains_key("BTCUSDT"), "the imbalance does not stream the book");
    let n = m.c().unwrap().bars.len() as i64;
    let mut s = Series::default();
    until(&mut m, |m| {
        series(m, "obi", &mut s);
        !s.at(0, n - 1).is_nan()
    })
    .await;
    assert!((s.at(0, n - 1) - 5.0 / 9.0).abs() <= 1e-9, "imbalance {}", s.at(0, n - 1));
    assert!(s.at(0, n - 2).is_nan(), "a bar from before the book streamed has an imbalance");
    let since = m.set.chart.loc().at(m.books.feeds["BTCUSDT"].since).format("%H:%M").to_string();
    let live = kind_of("obi").unwrap().live.unwrap();
    assert_eq!(live.status(&m).0, rb_lang::tf!("盘口记录自 %s，币安不提供历史盘口", since));
    m.feed_override = None;
    m.c_mut().unwrap().symbol = "CME:ES".into();
    assert_eq!(live.status(&m), (rb_lang::t("需要实时盘口：只支持币安现货和永续"), false));
}

/// The heatmap kind takes a column of the book a second, within ±3% of the mid
/// in rows a footprint row high; hidden, the stream stops.
#[tokio::test]
async fn heatmap_columns() {
    let mut m = book_model();
    m.add_indicator("heatmap").unwrap();
    m.sync_books();
    assert!(m.books.feeds["BTCUSDT"].want_depth.load(std::sync::atomic::Ordering::SeqCst), "the heatmap does not stream the book's depth");
    until(&mut m, |m| m.books.feeds["BTCUSDT"].depth.len() >= 2).await;
    let step = row_step(m.tick("BTCUSDT"), 80000.0);
    let f = &m.books.feeds["BTCUSDT"];
    let c = f.depth.last().unwrap();
    let sum: f32 = c.q.iter().sum();
    assert!(sum == 59.5 && f.step == step && c.lo == (80000.0 * 0.97 / step).round() as i32 && c.t % 1000 == 0, "column at {} from row {}: {sum}, rows of {}", c.t, c.lo, f.step);
    m.c_mut().unwrap().indicators[0].hidden = true;
    m.sync_books();
    assert!(!m.books.feeds.contains_key("BTCUSDT"), "the book streams on with the heatmap hidden");
}

/// Rows a footprint row high, a wall at least 4 × the median and the 90th
/// percentile.
#[test]
fn finds_walls() {
    let b = book(&[(99.5, 1.0), (99.2, 1.0), (98.0, 1.0), (97.0, 9.0)], &[(100.1, 1.0), (100.4, 2.0), (101.0, 1.0), (102.0, 1.0)]);
    let (wall, walls) = find_walls(&b, 1.0);
    // Bid rows 100 (99.5 and 99.2): 2, 98: 1, 97: 9; ask rows 100 (100.1 and
    // 100.4): 3, 101: 1, 102: 1. The median 2, the 90th percentile 9.
    assert!(wall == 9.0 && walls == [BookWall { price: 97.0, qty: 9.0, bid: true }], "wall {wall}: {walls:?}");
}

#[test]
fn obi_clock_gaps_and_rollover() {
    let mut f = BookFeed::default();
    for i in 0..OBI_KEEP + 2 {
        f.add(&[ObiPoint { t: i as i64 * 1000, v: i as f64 }]);
    }
    let last = (OBI_KEEP as i64 + 1) * 1000;
    f.add(&[ObiPoint { t: last, v: 0.5 }, ObiPoint { t: last + 120_000, v: 0.7 }]);
    let bars: Vec<Bar> = [-59_999, last, last + 60_000, last + 120_000].iter().map(|&t| Bar { t, ..Default::default() }).collect();
    let mut values = [-1.0; 4];
    f.calc_obi(60_000, &bars, &mut values);
    assert_eq!(values, [-1.0, 0.5, -1.0, 0.7], "expired, repeated, missing, resumed readings");
}

#[test]
fn heatmap_sparse_rows_stay_at_original_prices() {
    let b = book(&[(9700.0, 2.25), (10000.0, 0.125)], &[(10000.0, 0.25), (10300.0, 5.5)]);
    let c = depth_column(&b, 10000.0, 1.0, 120_000);
    let (lo, hi) = (c.lo, c.hi);
    let cols = [c];
    let mut h = Heatmap::default();
    h.update(&cols, true);
    let top = h.hi;
    let tile = h.tile(1, &cols).clone();
    assert!(h.scale == 5.5 && !tile.indices.is_empty(), "scale {}", h.scale);
    for row in lo..=hi {
        let q: f32 = match row {
            9700 => 2.25,
            10000 => 0.375,
            10300 => 5.5,
            _ => 0.0,
        };
        let want = (f64::from(q * (1.0 / h.scale)).powf(HEAT_GAMMA) * 255.0).round() as u8;
        assert_eq!(tile.indices[(top - row) as usize * tile.width], want, "row {row}");
    }
}
