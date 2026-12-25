//! gex_test.go, and gex_view_test.go without the screen (the panel is checked
//! in the app's flow.rs).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use chrono::{DateTime, TimeZone, Utc};
use rb_core::{Model, gex::*, spawn::Spawner};
use rb_market::deribit::DeribitOption;

const H: i64 = 3_600_000;
const D: i64 = 24 * H;

#[test]
fn bs_gammas() {
    // φ(d1)/(Sσ√T) with S=K=100, σ=0.5, T=0.1: d1 = 0.0125/0.158114 = 0.0790569.
    let g = bs_gamma(100.0, 100.0, 0.5, 0.1);
    assert!((g - 0.02515260040048569).abs() <= 1e-12, "bs_gamma = {g:.15}");
    assert_eq!(bs_gamma(100.0, 100.0, 0.0, 0.1), 0.0, "no volatility should have no gamma");
}

#[test]
fn gex_buckets() {
    for (left, want) in [
        (-H, GEX_0DTE), (23 * H, GEX_0DTE), (D, GEX_1DTE), (2 * D - 1000, GEX_1DTE), (2 * D, GEX_WEEK),
        (7 * D, GEX_WEEK), (7 * D + 1000, GEX_MONTH), (30 * D, GEX_MONTH), (31 * D, GEX_QUARTER),
        (90 * D, GEX_QUARTER), (90 * D + H, GEX_LATER),
    ] {
        assert_eq!(gex_bucket_of(left), want, "{left} ms");
    }
}

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap()
}

fn opt(strike: f64, call: bool, oi: f64, expires_in: i64) -> DeribitOption {
    DeribitOption { strike, call, oi, iv: 0.5, underlying: 100.0, index: 100.0, expiry: now() + chrono::Duration::milliseconds(expires_in) }
}

#[test]
fn builds_gex() {
    let opts = [
        opt(110.0, true, 500.0, 10 * D),   // the call wall above
        opt(105.0, true, 300.0, 10 * D),   // a smaller one
        opt(90.0, false, 600.0, 10 * D),   // the put wall below
        opt(95.0, false, 100.0, 10 * D),   // a smaller one
        opt(100.0, true, 400.0, 12 * H),   // at the money, expiring today
        opt(100.0, false, 100.0, 40 * D),
        opt(120.0, true, 50.0, 200 * D),
    ];
    let at = now().timestamp_millis();
    let r = build_gex("BTC", &opts, at);
    assert!(r.spot == 100.0 && r.currency == "BTC" && r.at == at);
    assert!(r.strikes.len() == 6 && r.strikes[0].strike == 90.0 && r.strikes[5].strike == 120.0, "{:?}", r.strikes);
    let mut at100 = GexStrike::default();
    for st in &r.strikes {
        let sum: f64 = st.by.iter().sum();
        assert!((sum - st.net).abs() <= 1e-6 && (st.call + st.put - st.net).abs() <= 1e-6, "{st:?}");
        if st.strike == 100.0 {
            at100 = *st;
        }
    }
    assert!(at100.by[GEX_0DTE] > 0.0 && at100.by[GEX_QUARTER] < 0.0 && at100.by[GEX_MONTH] == 0.0, "{:?}", at100.by);
    // One contract: γ × OI × S² × 1%.
    let want = bs_gamma(100.0, 100.0, 0.5, 0.5 / 365.0) * 400.0 * 100.0 * 100.0 * 0.01;
    assert!((at100.by[GEX_0DTE] - want).abs() <= 1e-6, "0DTE GEX = {}, want {want}", at100.by[GEX_0DTE]);
    let of = |kind| r.levels.iter().filter(|l| l.kind == kind).map(|l| l.price).collect::<Vec<_>>();
    assert_eq!(of(GexLevelKind::CallRes), [110.0]);
    assert_eq!(of(GexLevelKind::PutSup), [90.0]);
    assert_eq!(of(GexLevelKind::Magnet), [100.0]);
    let ranks = of(GexLevelKind::Rank);
    assert!(ranks.len() == 2 && !ranks.contains(&120.0), "{ranks:?}: 120 is past 15%");
    assert!(ranks.iter().all(|p| ![110.0, 90.0, 100.0].contains(p)), "{ranks:?} repeats a level");
    assert!(r.at_price > 0.0, "gamma at price = {}", r.at_price);
}

#[test]
fn gex_flips() {
    let opts = [opt(85.0, false, 1000.0, 20 * D), opt(115.0, true, 1000.0, 20 * D)];
    let at = now().timestamp_millis();
    let r = build_gex("ETH", &opts, at);
    assert!(r.flip > 85.0 && r.flip < 115.0, "flip = {}", r.flip);
    let (lo, hi) = (total_gex_at(&opts, r.flip * 0.98, at), total_gex_at(&opts, r.flip * 1.02, at));
    assert!(lo < 0.0 && hi > 0.0, "below {lo} above {hi}");
    // Puts only: negative everywhere, no flip, and negative gamma at price.
    let r = build_gex("ETH", &opts[..1], at);
    assert!(r.flip == 0.0 && r.at_price < 0.0, "flip {} at_price {}", r.flip, r.at_price);
}

async fn until(m: &mut Model, mut done: impl FnMut(&Model) -> bool) {
    for _ in 0..200 {
        m.drain();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out");
}

fn one() -> Vec<DeribitOption> {
    let mut o = opt(80_000.0, true, 900.0, 0);
    o.expiry = Utc::now() + chrono::Duration::days(9);
    (o.index, o.underlying) = (80_000.0, 80_000.0);
    vec![o]
}

#[tokio::test]
async fn gex_polling_follows_the_panel_and_keeps_the_last_report() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(AtomicBool::new(false));
    let mut m = Model::test();
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m.gex.poll_every_ms = 10;
    let (n, f) = (calls.clone(), fail.clone());
    m.gex.fetch = Some(Arc::new(move |coin| {
        assert_eq!(coin, "BTC");
        n.fetch_add(1, Ordering::SeqCst);
        let fail = f.load(Ordering::SeqCst);
        Box::pin(async move {
            if fail {
                anyhow::bail!("deribit down");
            }
            Ok(one())
        })
    }));
    m.toggle_gex();
    until(&mut m, |m| calls.load(Ordering::SeqCst) >= 2 && !m.gex.report.currency.is_empty()).await;
    // A failed poll keeps the last report.
    fail.store(true, Ordering::SeqCst);
    until(&mut m, |m| m.gex.err == "deribit down").await;
    assert_eq!(m.gex.report.currency, "BTC");
    m.toggle_gex();
    assert!(!m.set.gex && m.gex.stop.is_none(), "closing left it polling");
    let n = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(calls.load(Ordering::SeqCst), n, "fetched after closing");

    // A market without Deribit options asks for nothing; Bybit's BTC perpetual
    // follows BTC options.
    m.open("US:NVDA", "1h");
    m.toggle_gex();
    assert!(m.gex.stop.is_none() && m.gex.coin.is_empty());
    m.open("BYBIT:BTCUSDT.P", "1h");
    m.sync_gex();
    assert!(m.gex.coin == "BTC" && m.gex.stop.is_some(), "coin {:?}", m.gex.coin);
}
