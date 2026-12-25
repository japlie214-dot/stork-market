use std::sync::Arc;

use std::{
    sync::atomic::{AtomicI64, Ordering},
    time::Duration,
};

use rb_core::{
    Model,
    orderbook::{BookMetrics, ORDER_BOOK_FETCH_LIMIT, compute_book_metrics, format_spread_bps},
    spawn::Spawner,
};
use rb_market::{DepthLevel, OrderBook};

#[tokio::test]
async fn depth_snapshot_is_loaded_and_a_late_reply_is_discarded() {
    let mut m = Model::test();
    let held = Arc::new(parking_lot::Mutex::new(Vec::new()));
    m.spawner = Spawner::Hold(held.clone());
    m.ob.poll_every_ms = -1;
    m.ob.fetch = Some(Arc::new(|symbol, limit| Box::pin(async move {
        assert_eq!(symbol, "BTCUSDT");
        assert_eq!(limit, ORDER_BOOK_FETCH_LIMIT);
        Ok(OrderBook {
            symbol,
            bids: vec![DepthLevel { price: 100.0, qty: 2.0, total: 2.0 }],
            asks: vec![DepthLevel { price: 101.0, qty: 3.0, total: 3.0 }],
            ..Default::default()
        })
    })));
    m.set.order_book = true;
    m.sync_order_book();
    m.sync_order_book();
    assert!(m.ob.loading);
    let queued = std::mem::take(&mut *held.lock());
    assert_eq!(queued.len(), 1);
    for work in queued { work.await; }
    m.drain();
    assert!(!m.ob.loading);
    assert_eq!(m.ob.book.bids[0].price, 100.0);

    m.stop_order_book();
    m.sync_order_book();
    let late = held.lock().pop().unwrap();
    m.set.order_book = false;
    m.sync_order_book();
    late.await;
    m.drain();
    assert!(m.ob.book.bids.is_empty());
    assert!(!m.ob.loading);
}

fn level(price: f64, qty: f64, total: f64) -> DepthLevel {
    DepthLevel { price, qty, total }
}

/// A 12-level book around 80,000: 50 bid against 31 asked, a spread of 10.
fn sample() -> OrderBook {
    let side = |qtys: [f64; 12], first: f64, step: f64| {
        let mut total = 0.0;
        qtys.iter().enumerate().map(|(i, &q)| {
            total += q;
            level(first + i as f64 * step, q, total)
        }).collect()
    };
    OrderBook {
        symbol: "BTCUSDT".into(),
        bids: side([1.2, 2.4, 1.8, 3.1, 2.6, 4.0, 3.5, 5.2, 4.8, 6.4, 7.0, 8.0], 80000.0, -10.0),
        asks: side([0.9, 1.4, 1.2, 2.0, 1.8, 2.5, 2.2, 3.0, 3.1, 3.9, 4.2, 4.8], 80010.0, 10.0),
        ..Default::default()
    }
}

#[test]
fn book_metrics_two_sided() {
    let m = compute_book_metrics(&sample());
    assert!(m.valid);
    assert_eq!((m.best_bid, m.best_ask, m.mid_price, m.spread), (80000.0, 80010.0, 80005.0, 10.0));
    assert!((m.spread_bps - 10.0 / 80005.0 * 10000.0).abs() < 1e-9);
    assert!((m.total_bid_qty - 50.0).abs() < 1e-9 && (m.total_ask_qty - 31.0).abs() < 1e-9);
    assert!((m.bid_ratio - 50.0 / 81.0).abs() < 1e-9);
    assert!((m.max_cum_qty - 50.0).abs() < 1e-9);
    assert_eq!(format_spread_bps(m.spread_bps), "1.25");
    assert_eq!(format_spread_bps(-12.34), "-12.3");
}

#[test]
fn book_metrics_without_totals_empty_and_one_sided() {
    let m = compute_book_metrics(&OrderBook {
        bids: vec![level(3000.0, 4.0, 0.0), level(2999.0, 6.0, 0.0)],
        asks: vec![level(3002.0, 10.0, 0.0)],
        ..Default::default()
    });
    assert!(m.valid && m.total_bid_qty == 10.0 && m.total_ask_qty == 10.0 && (m.bid_ratio - 0.5).abs() < 1e-9, "{m:?}");
    assert_eq!(compute_book_metrics(&OrderBook::default()), BookMetrics::default());
    let m = compute_book_metrics(&OrderBook { bids: vec![level(80000.0, 2.5, 2.5)], ..Default::default() });
    assert!(!m.valid && m.best_bid == 80000.0 && m.best_ask == 0.0 && m.total_bid_qty == 2.5 && m.bid_ratio == 1.0 && m.max_cum_qty == 2.5, "{m:?}");
    let m = compute_book_metrics(&OrderBook { asks: vec![level(80010.0, 3.5, 3.5)], ..Default::default() });
    assert!(!m.valid && m.best_ask == 80010.0 && m.best_bid == 0.0 && m.total_ask_qty == 3.5 && m.bid_ratio == 0.0 && m.max_cum_qty == 3.5, "{m:?}");
}

#[tokio::test]
async fn order_book_polls_until_shut_down() {
    let calls = Arc::new(AtomicI64::new(0));
    let mut m = Model::test();
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m.ob.poll_every_ms = 15;
    let n = calls.clone();
    m.ob.fetch = Some(Arc::new(move |_, _| {
        let at = n.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move { Ok(OrderBook { updated_at: at, ..sample() }) })
    }));
    m.set.order_book = true;
    m.sync_order_book();
    for _ in 0..400 {
        m.drain();
        if m.ob.book.updated_at >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(m.ob.book.updated_at >= 2, "no second poll");
    m.shutdown();
    assert!(m.ob.stop.is_none(), "shutdown left the poller");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let n = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(calls.load(Ordering::SeqCst), n, "fetched after shutdown");
}

#[test]
fn order_book_names_a_perpetual() {
    let m = Model::test();
    assert_eq!(m.order_book_symbol_name("BTCUSDT"), "BTC/USDT");
    assert_eq!(m.order_book_symbol_name("BTCUSDT.P"), "BTC/USDT.P");
}
