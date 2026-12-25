//! orderbook_test.go's and gex_view_test.go's panel tests, on made-up books and
//! options.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use egui::{Key, Modifiers};
use rb_core::Model;
use rb_market::{DepthLevel, OrderBook, deribit::DeribitOption};

use crate::testing::Harness;

fn sample(symbol: String) -> OrderBook {
    let side = |qtys: [f64; 12], first: f64, step: f64| {
        let mut total = 0.0;
        qtys.iter()
            .enumerate()
            .map(|(i, &qty)| {
                total += qty;
                DepthLevel { price: first + i as f64 * step, qty, total }
            })
            .collect()
    };
    OrderBook {
        symbol,
        bids: side([1.2, 2.4, 1.8, 3.1, 2.6, 4.0, 3.5, 5.2, 4.8, 6.4, 7.0, 8.0], 80000.0, -10.0),
        asks: side([0.9, 1.4, 1.2, 2.0, 1.8, 2.5, 2.2, 3.0, 3.1, 3.9, 4.2, 4.8], 80010.0, 10.0),
        ..Default::default()
    }
}

/// A model whose book comes from `fail`'s answer at once.
fn book_model(fail: Arc<AtomicBool>) -> Model {
    let mut m = Model::test();
    m.ob.poll_every_ms = -1;
    m.ob.fetch = Some(Arc::new(move |symbol, _| {
        let failed = fail.load(Ordering::SeqCst);
        Box::pin(async move {
            if failed {
                anyhow::bail!("exchange timeout");
            }
            Ok(sample(symbol))
        })
    }));
    m
}

/// Lets the queued fetch run and its answer be drawn.
fn settle(h: &mut Harness, work: Vec<rb_core::spawn::Work>) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    for w in work {
        rt.block_on(w);
    }
    h.app_mut().m.drain();
    h.run();
}

fn shows(h: &Harness, want: &str) -> bool {
    h.has_text(want) || h.painted().iter().any(|s| s.contains(want))
}

#[test]
fn order_book_panel() {
    let fail = Arc::new(AtomicBool::new(false));
    let mut m = book_model(fail.clone());
    let held: Arc<parking_lot::Mutex<Vec<rb_core::spawn::Work>>> = Default::default();
    m.spawner = rb_core::spawn::Spawner::Hold(held.clone());
    let mut h = Harness::with(m);
    let chart_w = h.app().area.width();

    h.click("工具");
    h.click("盘口深度");
    assert!(h.app().m.set.order_book);
    assert!(shows(&h, "正在加载盘口深度…"), "no loading state");
    settle(&mut h, std::mem::take(&mut *held.lock()));
    assert!((chart_w - h.app().area.width() - rb_core::orderbook::ORDER_BOOK_WIDTH - rb_core::view::PANEL_GAP).abs() <= 1.5);
    for want in [
        "盘口深度", "BTC/USDT", "买盘 62%", "卖盘 38%", "价格", "数量", "累计", "80,005.00", "价差 10.00 · 1.25 bps",
        "80,010.00", "80,000.00", "79,990.00", "80,020.00", "点击价格设警报", "50.00",
    ] {
        assert!(shows(&h, want), "order book panel missing {want}: {:?}", h.painted());
    }

    for (row, price) in [("买盘 79,990.00", "79990.00"), ("卖盘 80,020.00", "80020.00")] {
        h.click(row);
        let a = &h.app().m.alerts;
        assert!(a.open && a.form.symbol == "BTCUSDT" && a.form.price == price, "clicking {row}: {:?}", a.form.price);
        h.app_mut().m.alerts.open = false;
        h.run();
    }

    h.app_mut().m.open("US:NVDA", "1h");
    h.run();
    assert!(shows(&h, "当前品种不支持实时 L2 盘口"));
    assert!(!h.has("刷新盘口"));

    fail.store(true, Ordering::SeqCst);
    h.app_mut().m.open("BTCUSDT", "1h");
    h.run();
    settle(&mut h, std::mem::take(&mut *held.lock()));
    assert!(shows(&h, "盘口深度加载失败") && shows(&h, "exchange timeout"));
    fail.store(false, Ordering::SeqCst);
    h.click("重试");
    settle(&mut h, std::mem::take(&mut *held.lock()));
    assert!(shows(&h, "80,005.00") && shows(&h, "买盘 62%"), "retry did not restore the book");

    // A failed poll keeps the last book and says why under it.
    h.app_mut().m.ob.err = "exchange timeout".into();
    h.run();
    assert!(shows(&h, "80,005.00") && shows(&h, "exchange timeout") && h.has("重试"));

    h.key_with(Modifiers::ALT, Key::D);
    assert!(!h.app().m.set.order_book, "Alt+D did not close the panel");
    assert!((h.app().area.width() - chart_w).abs() <= 1.5);

    h.click("工具");
    h.click("盘口深度");
    h.click("关闭盘口深度");
    assert!(!h.app().m.set.order_book);
}

#[test]
fn gex_panel_states() {
    let fail = Arc::new(AtomicBool::new(false));
    let mut m = Model::test();
    let held: Arc<parking_lot::Mutex<Vec<rb_core::spawn::Work>>> = Default::default();
    m.spawner = rb_core::spawn::Spawner::Hold(held.clone());
    m.gex.poll_every_ms = -1;
    let spot = m.c().unwrap().bars.last().unwrap().c;
    let f = fail.clone();
    m.gex.fetch = Some(Arc::new(move |_| {
        let failed = f.load(Ordering::SeqCst);
        Box::pin(async move {
            if failed {
                anyhow::bail!("deribit down");
            }
            let k0 = (spot / 1000.0).round() * 1000.0;
            let now = chrono::Utc::now();
            let opt = |strike, call, oi, hours| DeribitOption {
                strike, call, oi, iv: 0.45, underlying: spot, index: spot, expiry: now + chrono::Duration::hours(hours),
            };
            Ok(vec![
                opt(k0, true, 900.0, 10),
                opt(k0 + 2000.0, true, 1500.0, 9 * 24),
                opt(k0 + 1000.0, true, 300.0, 40 * 24),
                opt(k0 - 2000.0, false, 1800.0, 9 * 24),
                opt(k0 - 1000.0, false, 400.0, 3 * 24),
                opt(k0 - 5000.0, false, 200.0, 120 * 24),
            ])
        })
    }));
    let mut h = Harness::with(m);
    let chart_w = h.app().area.width();
    h.click("工具");
    h.click("期权 Gamma（GEX）");
    assert!(h.app().m.set.gex);
    assert!(shows(&h, "正在加载 Deribit 期权…"));
    settle(&mut h, std::mem::take(&mut *held.lock()));
    assert!((chart_w - h.app().area.width() - rb_core::gex_view::GEX_WIDTH - rb_core::view::PANEL_GAP).abs() <= 1.5);
    for want in ["期权 Gamma（GEX）", "BTC · Deribit · 刚刚更新", "正 Gamma · 波动被压制", "零 Gamma 价", "看涨阻力", "看跌支撑", "磁吸", "行权价", "0DTE", "2-7DTE", "90+", "合计"] {
        assert!(shows(&h, want), "GEX panel missing {want}");
    }

    fail.store(true, Ordering::SeqCst);
    h.click("刷新期权数据");
    settle(&mut h, std::mem::take(&mut *held.lock()));
    assert!(shows(&h, "刚刚更新 · deribit down") && shows(&h, "正 Gamma · 波动被压制"), "a failed refresh should keep the report");

    h.app_mut().m.open("US:NVDA", "1h");
    h.run();
    assert!(shows(&h, "GEX 只支持 BTC、ETH（数据来自 Deribit 期权）") && h.app().m.gex.stop.is_none());

    h.click("关闭期权 Gamma");
    assert!(!h.app().m.set.gex);
    assert!((h.app().area.width() - chart_w).abs() <= 1.5);
}
