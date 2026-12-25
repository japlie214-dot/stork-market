//! chart_test.go: the view, the price scale and what the axes read.
//! TestTimeTicks is in ticks.rs; TestNewBarsMoveTheViewOnlyAtTheNewestBar in
//! rb-core's tests/feeds.rs; the cap of TestVolumeSurge is rb_ui's.

use rb_core::chart::{Axis, Prices, auto_decimals, countdown, decimals, default_view, merge, nice_step, price_ticks, step_decimals};
use rb_market::{Bar, Ticker};

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn zoom_keeps_the_bar_under_the_pointer() {
    let mut v = default_view();
    let at = v.index(300.0, 900.0, 1000);
    v.zoom(1.5, 300.0, 900.0, 1000, 100.0);
    assert!(near(v.index(300.0, 900.0, 1000), at) && v.spacing == 12.0, "{v:?}");
}

#[test]
fn a_pan_stops_with_a_few_bars_in_sight() {
    let mut v = default_view();
    let (w, n) = (800.0, 1000);
    v.pan(80.0);
    assert!(near(v.offset, -4.0), "panning 10 bars right left the offset at {}", v.offset);
    v.pan(1e6);
    v.clamp(w, n, 100.0);
    let (from, to) = v.span(w, n);
    assert!(from == 0 && to >= 1, "scrolled to the first bar, {from}..{to} is in sight");
    v.pan(-1e6);
    v.clamp(w, n, 100.0);
    let (from, to) = v.span(w, n);
    assert!(to == 999 && to - from >= 1, "scrolled past the newest bar, {from}..{to} is in sight");
}

#[test]
fn steps_and_price_ticks_are_round() {
    for (span, n, want) in [(1000.0, 10, 100.0), (3.0, 10, 0.5), (7.0, 3, 2.5), (0.000123, 5, 0.000025), (1450.0, 12, 200.0)] {
        let got = nice_step(span, n);
        assert!((got - want).abs() <= want * 1e-9, "nice_step({span}, {n}) = {got}, want {want}");
    }
    assert_eq!(price_ticks(78000.0, 80500.0, 5, false), [78000.0, 78500.0, 79000.0, 79500.0, 80000.0, 80500.0]);
    assert_eq!(price_ticks(3000.0, 120000.0, 6, true), [5000.0, 10000.0, 20000.0, 50000.0, 100000.0]);
    assert_eq!(price_ticks(3000.0, 3e7, 5, true), [1e4, 1e5, 1e6, 1e7]);
    // within a factor of two a log scale takes even steps
    assert_eq!(price_ticks(70000.0, 80000.0, 6, true), [70000.0, 72000.0, 74000.0, 76000.0, 78000.0, 80000.0]);
    for (step, want) in [(1.0, 0), (0.5, 1), (2.5, 1), (0.25, 2), (0.000025, 6)] {
        assert_eq!(step_decimals(step), want, "step_decimals({step})");
    }
    // a scale across zero reads 0 there, not -0
    let zero = price_ticks(-12.0, 110.0, 4, false);
    assert!(!zero.iter().any(|v| *v == 0.0 && v.is_sign_negative()), "{zero:?}");
}

#[test]
fn newer_bars_are_merged_over_the_old() {
    let bar = |t: i64, c: f64| Bar { t, o: c, h: c, l: c, c, ..Default::default() };
    let mut have = vec![bar(1, 1.0), bar(2, 2.0), bar(3, 3.0)];
    assert_eq!(merge(&mut have, &[bar(3, 30.0), bar(4, 4.0)]), 1);
    assert!(have.len() == 4 && have[2].c == 30.0 && have[3].t == 4, "{have:?}");
    assert_eq!(merge(&mut have, &[bar(0, 0.0), bar(2, 20.0)]), 0);
    assert!(have.len() == 5 && have[0].t == 0 && have[2].c == 20.0, "{have:?}");
}

#[test]
fn the_price_scale_zooms_and_pans_about_a_price() {
    let mut s = Prices { lo: 100.0, hi: 200.0, ..Default::default() };
    let m = Axis { h: 500.0, top: 0.08, bottom: 0.78, log: false }; // a band 350 points tall
    assert!((s.at(s.y(150.0, m), m) - 150.0).abs() <= 1e-9);
    let p = s.at(120.0, m);
    s.zoom(2.0, p, m);
    assert!((s.at(120.0, m) - p).abs() <= 1e-9 && (s.hi - s.lo - 200.0).abs() <= 1e-9, "{s:?}");
    s.pan(35.0, m); // a tenth of the band: a tenth of the 200 span
    assert!((s.at(120.0, m) - (p + 20.0)).abs() <= 1e-5);
    let r = s.lo.abs().max(s.hi.abs());
    s.zoom(1e-9, s.lo, m);
    assert!((s.hi - s.lo - r * 1e-5).abs() <= r * 1e-12, "zoomed all the way in, {s:?}");
}

#[test]
fn a_log_scale_gives_equal_ratios_equal_heights() {
    let mut s = Prices { lo: 1000.0, hi: 100000.0, ..Default::default() };
    let m = Axis { h: 500.0, top: 0.1, bottom: 0.9, log: true };
    let (a, b) = (s.y(1000.0, m) - s.y(10000.0, m), s.y(10000.0, m) - s.y(100000.0, m));
    assert!((a - b).abs() <= 1e-3, "{a} {b}");
    let p = s.at(200.0, m);
    s.zoom(0.5, p, m);
    assert!((s.at(200.0, m) / p - 1.0).abs() <= 1e-6 && ((s.hi / s.lo).log10() - 1.0).abs() <= 1e-9, "{s:?}");
    s.pan(40.0, m); // a tenth of the band: a tenth of a decade
    assert!(((s.at(200.0, m) / p).log10() - 0.1).abs() <= 1e-5);
    s.zoom(1e9, p, m);
    assert!((s.hi / s.lo).log10() <= 8.0 + 1e-9 && s.lo > 0.0, "zoomed all the way out: {s:?}");
}

#[test]
fn the_crosshairs_time_reads_as_set() {
    let ms = 1_792_988_100_000; // Monday 2026-10-26 04:15 UTC
    let mut st = rb_core::style::default_style();
    st.zone = "Asia/Shanghai".into();
    assert_eq!(st.cross_time(ms, 3_600_000), "周一 2026-10-26 12:15");
    (st.weekday, st.date_format, st.clock12, st.zone) = (false, "2006年1月2日".into(), true, "America/New_York".into());
    assert_eq!(st.cross_time(ms, 3_600_000), "2026年10月26日 上午12:15");
    assert_eq!(st.cross_time(ms, 86_400_000), "2026年10月26日", "a daily bar");
}

#[test]
fn countdowns_and_decimals() {
    for (ms, want) in [(59_500, "00:59"), (3_725_000, "01:02:05"), (2 * 86_400_000 + 3 * 3_600_000, "2天03时"), (-5, "00:00")] {
        assert_eq!(countdown(ms), want, "countdown({ms})");
    }
    for (tick, want) in [(0.01, 2), (1e-8, 8), (1.0, 0), (10.0, 0), (0.1, 1), (0.25, 2), (0.005, 3)] {
        assert_eq!(decimals(tick), want, "decimals({tick})");
    }
    for (p, want) in [(79703.0, 2), (2.31, 4), (0.0000041, 10), (0.0, 2)] {
        assert_eq!(auto_decimals(p), want, "auto_decimals({p})");
    }
}

#[test]
fn the_search_finds_the_code_first_then_the_busiest() {
    let all: Vec<Ticker> = [("ETHBTC", 1e3), ("BTTCUSDT", 1e7), ("BTCFDUSD", 5e8), ("WBTCUSDT", 1e8), ("BTCUSDT", 9e9)]
        .into_iter()
        .map(|(symbol, quote_volume)| Ticker { symbol: symbol.into(), quote_volume, ..Default::default() })
        .collect();
    let names = |q: &str, n: usize| -> Vec<String> { rb_core::symsearch::search_all(q, &all, &[], &[], &[]).into_iter().take(n).map(|t| t.symbol).collect() };
    assert_eq!(names("btc", 10), ["BTCUSDT", "BTCFDUSD", "WBTCUSDT", "ETHBTC"]);
    assert_eq!(names(" btc/usdt", 1), ["BTCUSDT"]);
}
