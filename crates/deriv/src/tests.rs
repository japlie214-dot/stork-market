//! The cases of order-flow-screener's __tests__/derivatives.test.ts and
//! liquidationLevels.test.ts.

use super::*;

fn near(what: &str, got: f64, want: f64) {
    assert!((got - want).abs() <= 1e-9 * want.abs().max(1.0), "{what} = {got}, want {want}");
}

#[test]
fn funding_and_basis() {
    near("1h funding over 8h", funding_8h(0.00001, 1.0), 0.00008);
    near("8h funding over 8h", funding_8h(0.0001, 8.0), 0.0001);
    near("unknown interval", funding_8h(0.0001, 0.0), 0.0001);
    near("4h funding over 8h", funding_8h(0.0001, 4.0), 0.0002);
    near("annualized", annualized(0.0001, 8.0), 0.1095);
    near("annualized 4h", annualized(0.0001, 4.0), 0.219);
    near("basis", basis_bps(50_010.0, 50_000.0), 2.0);
    assert!(basis_bps(50_010.0, 0.0).is_nan(), "a basis without the index");
}

#[test]
fn classifies() {
    use Regime::*;
    for (price, oi, want) in [
        (0.01, 0.01, NewLongs),
        (0.01, -0.01, ShortCovering),
        (-0.01, 0.01, NewShorts),
        (-0.01, -0.01, LongUnwind),
        (0.0001, 0.05, Flat),
        (0.05, 0.0001, Flat),
        (0.0004999, 0.05, Flat),
        (0.0005, 0.001, NewLongs),
        (-0.0005, -0.001, LongUnwind),
    ] {
        assert_eq!(classify(price, oi), want, "classify({price}, {oi})");
    }
}

fn point(t: i64, oi: f64, price: f64) -> Point {
    Point { t, oi, price }
}

#[test]
fn window_changes() {
    let h: Vec<Point> = (0..601).map(|i| point(i * 1000, 1000.0 + i as f64, 100.0 - i as f64 * 0.01)).collect();
    let c = window_change(&h, 300_000).unwrap();
    assert_eq!((c.from.t, c.regime), (300_000, Regime::NewShorts));
    near("OI delta", c.oi_delta, 300.0);
    near("OI change", c.oi, 300.0 / 1300.0);
    near("price change", c.price, (94.0 - 97.0) / 97.0);
    assert!(window_change(&h[..1], 300_000).is_none(), "one point");
    // Ten minutes of history is no fifteen minutes' change.
    assert!(window_change(&h, 900_000).is_none(), "a window longer than the history");
    // Samples five minutes apart: read between them.
    let sparse = [
        point(0, 100.0, 10.0),
        point(300_000, 103.0, 10.0),
        point(600_000, 102.0, 10.0),
        point(900_000, 104.0, 10.1),
        point(1_000_000, 105.0, 10.2),
    ];
    let c = window_change(&sparse, 900_000).unwrap();
    assert_eq!((c.from.t, c.from.oi, c.regime), (100_000, 101.0, Regime::NewLongs));
    // Not across a gap longer than MAX_GAP.
    let gap = [point(0, 100.0, 10.0), point(600_000, 101.0, 10.0), point(700_000, 102.0, 11.0)];
    assert!(window_change(&gap, 300_000).is_none(), "across a gap of ten minutes");
}

fn liq(t: i64, long: bool, notional: f64) -> Liquidation {
    Liquidation { id: String::new(), t, long, price: 100.0, qty: notional / 100.0, notional }
}

fn bucket(long: f64) -> Bucket {
    Bucket { long, ..Bucket::default() }
}

#[test]
fn buckets_liquidations() {
    let liqs = [liq(1_000, true, 500.0), liq(59_000, true, 100.0), liq(59_500, false, 50.0), liq(60_100, false, 25.0)];
    let b = buckets(&liqs, 10_000, 7, 60_500);
    let times: Vec<i64> = b.iter().map(|x| x.t).collect();
    assert_eq!(times, [0, 10_000, 20_000, 30_000, 40_000, 50_000, 60_000]);
    assert_eq!(b[0].long, 500.0);
    assert_eq!(b[5], Bucket { t: 50_000, long: 100.0, short: 50.0, count: 2 });
    assert_eq!(b[6], Bucket { t: 60_000, long: 0.0, short: 25.0, count: 1 });
    assert_eq!(b[1].count, 0);
}

#[test]
fn paces() {
    let mut list: Vec<Bucket> = [10.0, 12.0, 9.0, 11.0, 10.0].map(bucket).into();
    assert_eq!(pace_of(&list, 0.0), Pace::Active, "quiet");
    list.push(Bucket::default());
    assert_eq!(pace_of(&list, 0.0), Pace::Quiet, "nothing in the newest");
    list[5] = bucket(80.0);
    assert_eq!(pace_of(&list, 0.0), Pace::Cascade, "spike");
    // Under the floor, five times a small median is no cascade.
    assert_eq!(pace_of(&list, 100.0), Pace::Active, "spike under the floor");
    // Too few buckets before it with any.
    let few = [0.0, 0.0, 1.0, 1.0, 1000.0].map(bucket);
    assert_eq!(pace_of(&few, 0.0), Pace::Active, "two before");
    assert_eq!(cascade_floor(15_000), 62_500.0);
}

#[test]
fn a_busy_market_cascades() {
    let mut liqs: Vec<Liquidation> = (0..200).map(|i| liq(i * 1000, i % 2 == 0, 2000.0)).collect();
    liqs[199].notional = 500_000.0;
    assert_eq!(pace_of(&buckets(&liqs, 10_000, 20, 199_000), cascade_floor(10_000)), Pace::Cascade);
}

fn level_bar(t: i64, close: f64, oi: f64, buy_share: f64, range: f64) -> LevelBar {
    LevelBar {
        t,
        c: close,
        h: close * (1.0 + range),
        l: close * (1.0 - range),
        oi,
        v: 100.0,
        buy: 100.0 * buy_share,
    }
}

fn total(a: &[f32], col: usize, bins: usize) -> f64 {
    a[col * bins..(col + 1) * bins].iter().map(|&v| f64::from(v)).sum()
}

#[test]
fn liquidation_prices() {
    near("10x long", liq_price(100.0, 10.0, true), 90.4);
    near("10x short", liq_price(100.0, 10.0, false), 109.6);
    near("100x long", liq_price(100.0, 100.0, true), 99.4);
}

#[test]
fn builds_a_map() {
    let (r, bins) = (Range { min: 80.0, max: 120.0 }, 400);
    let first = level_bar(0, 100.0, 1000.0, 0.5, 0.001);

    // Levels come as open interest rises, split by the taker side.
    let m = build_map(&[first, level_bar(1, 100.0, 1100.0, 0.75, 0.001)], r, bins);
    let (longs, shorts) = (total(&m.long, 1, bins), total(&m.short, 1, bins));
    assert!(
        (longs + shorts - 100.0 * 100.0).abs() <= 1.0
            && (longs / (longs + shorts) - 0.75).abs() <= 1e-6
            && total(&m.long, 0, bins) == 0.0,
        "new positions: longs {longs} shorts {shorts}"
    );

    // Price trading through a level clears it; the rest stay.
    let second = level_bar(1, 100.0, 1100.0, 0.5, 0.001);
    let mut third = level_bar(2, 99.0, 1100.0, 0.5, 0.001);
    third.l = 98.9;
    let m = build_map(&[first, second, third], r, bins);
    let (before, after) = (total(&m.long, 1, bins), total(&m.long, 2, bins));
    assert!(after < before && after > 0.0, "traded through: {before} -> {after}");
    assert!((total(&m.short, 2, bins) - total(&m.short, 1, bins)).abs() <= 1e-3);

    // Falling open interest shrinks them.
    let m = build_map(
        &[first, level_bar(1, 100.0, 1200.0, 0.5, 0.001), level_bar(2, 100.0, 600.0, 0.5, 0.001)],
        r,
        bins,
    );
    let (got, want) = (total(&m.short, 2, bins), total(&m.short, 1, bins) * 0.5);
    assert!((got - want).abs() <= 0.1, "shrunk: {got}, want {want}");

    // The strongest band each side of price.
    let m = build_map(&[first, second], r, bins);
    let s = summarize_clusters(&m, 100.0, 2);
    let (above, below) = (s.above.unwrap(), s.below.unwrap());
    assert!(
        !above.long && above.price > 100.0 && below.long && below.price < 100.0 && s.long_total + s.short_total > 0.0,
        "clusters: {s:?}"
    );
    assert!(m.scale > 0.0, "no color scale");
}

#[test]
fn attaches_oi_and_ranges() {
    let bar = |t, buy| LevelBar { t, h: 2.0, l: 0.5, c: 1.5, v: 10.0, buy, oi: 0.0 };
    let mut bars = [bar(0, 6.0), bar(300_000, 4.0)];
    attach_oi(&mut bars, &[OiSample { t: 300_000, oi: 7.0 }], 300_000);
    assert_eq!((bars[0].oi, bars[1].oi), (7.0, 7.0), "open interest by the bars' close");
    let r = price_range(&[level_bar(0, 100.0, 1.0, 0.5, 0.001), level_bar(1, 101.0, 1.0, 0.5, 0.001)]).unwrap();
    assert!(r.min <= 101.0 * 0.96 && r.max >= 101.0 * 1.04, "range {r:?}");
}
