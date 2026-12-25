//! strategy_test.go.

use crate::tests::{NA, check_plot, compiled, near, run, test_bars};
use crate::{Bar, Env, StrategyResult};

fn bar(i: usize, o: f64, h: f64, l: f64, c: f64) -> Bar {
    Bar { t: i as i64 * 3_600_000, o, h, l, c, v: 100.0, ..Bar::default() }
}

fn bars(rows: &[[f64; 4]]) -> Vec<Bar> {
    rows.iter().enumerate().map(|(i, &[o, h, l, c])| bar(i, o, h, l, c)).collect()
}

#[test]
fn strategy_decl_defaults() {
    // Default percent_of_equity -> 100%, initial_capital 10000.
    let s = compiled("//@version=6\nstrategy(\"Default Strat\", overlay = true)\nplot(close)\n");
    let c = &s.strategy;
    assert!(s.is_strategy && s.overlay, "{c:?}");
    assert_eq!(
        (c.initial_capital, c.default_qty_type.as_str(), c.default_qty_value, c.commission_type.as_str()),
        (10000.0, "percent_of_equity", 100.0, "percent")
    );
    assert_eq!((c.commission_value, c.pyramiding), (0.0, 0));

    // Explicit strategy.fixed -> default qty 1.
    let s = compiled(
        "//@version=6
strategy(\"Fixed Strat\", default_qty_type = strategy.fixed, initial_capital = 25000, commission_type = strategy.commission.cash_per_order, commission_value = 2.5, slippage = 2, pyramiding = 3)
plot(close)
",
    );
    let c = &s.strategy;
    assert_eq!(
        (c.default_qty_type.as_str(), c.default_qty_value, c.initial_capital, c.commission_type.as_str()),
        ("fixed", 1.0, 25000.0, "cash_per_order")
    );
    assert_eq!((c.commission_value, c.slippage, c.pyramiding), (2.5, 2, 3));

    // Explicit strategy.cash -> default qty 1000.
    let s = compiled("//@version=6\nstrategy(\"Cash Strat\", default_qty_type = strategy.cash)\nplot(close)\n");
    assert_eq!((s.strategy.default_qty_type.as_str(), s.strategy.default_qty_value), ("cash", 1000.0));

    // Duplicate strategy() fails cleanly.
    let e = crate::compile("strategy(\"A\")\nstrategy(\"B\")\nplot(close)").err().expect("compiled twice");
    assert!(e.msg.contains("只能写一次"), "duplicate strategy error = {e}");
}

#[test]
fn strategy_no_lookahead_and_reversal() {
    // Signal on bar 1 fills on bar 2 open (102); reverse signal on bar 3 fills
    // on bar 4 open (112); close on bar 5 fills on bar 6 open (104); signal on
    // last bar 6 must NOT fill (no lookahead).
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],
        [100.0, 102.0, 99.0, 101.0],  // entry Long queued
        [102.0, 106.0, 101.0, 105.0], // fills Long @ 102
        [105.0, 113.0, 104.0, 110.0], // reversal Short queued
        [112.0, 113.0, 107.0, 108.0], // closes Long @ 112, opens Short @ 112
        [108.0, 109.0, 103.0, 105.0], // close_all queued
        [104.0, 106.0, 103.0, 105.0], // closes Short @ 104; new entry stays pending
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"NoLookahead\", overlay = true, initial_capital = 10000, default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 1
    strategy.entry(\"L1\", strategy.long)
if bar_index == 3
    strategy.entry(\"S1\", strategy.short)
if bar_index == 5
    strategy.close_all(\"Flat\")
if bar_index == 6
    strategy.entry(\"L2\", strategy.long)
plot(strategy.position_size)
plot(strategy.position_avg_price)
plot(strategy.closedtrades)
",
        &bars,
    );
    let res = m.strategy.as_ref().expect("StrategyResult");
    assert!(res.pos_side == 0 && res.pos_size == 0.0, "expected flat at end: {res:?}");
    assert_eq!(res.trades.len(), 2, "{:?}", res.trades);
    let tr = &res.trades[0];
    assert_eq!((tr.side, tr.entry_bar, tr.exit_bar, &*tr.entry_id, &*tr.exit_id), (1, 2, 4, "L1", "S1"));
    assert!(near(tr.entry, 102.0) && near(tr.exit, 112.0) && near(tr.pnl, 100.0), "{tr:?}");
    let tr = &res.trades[1];
    assert_eq!((tr.side, tr.entry_bar, tr.exit_bar, &*tr.entry_id, &*tr.exit_id), (-1, 4, 6, "S1", "Flat"));
    assert!(near(tr.entry, 112.0) && near(tr.exit, 104.0) && near(tr.pnl, 80.0), "{tr:?}");
    assert!(near(res.net_profit, 180.0) && near(res.equity, 10180.0) && near(res.win_rate, 100.0), "{res:?}");
    assert!(res.profit_factor.is_infinite(), "{res:?}");
    // Every fill also becomes a live-tradable signal, in chronological order.
    let got: Vec<(&str, &str, usize)> = res.signals.iter().map(|s| (s.kind, &*s.id, s.bar)).collect();
    assert_eq!(got, [("entry", "L1", 2), ("exit", "S1", 4), ("entry", "S1", 4), ("exit", "Flat", 6)]);
    check_plot(&m, 0, &[0.0, 0.0, 10.0, 10.0, -10.0, -10.0, 0.0]);
    check_plot(&m, 1, &[NA, NA, 102.0, 102.0, 112.0, 112.0, NA]);
    check_plot(&m, 2, &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 2.0]);
}

/// strategy.entry called on every bar opens once without pyramiding; the
/// refused repeats must not show up as signals, or live trading would buy again
/// on every bar.
#[test]
fn strategy_refused_entry_emits_no_signal() {
    let bars = bars(&[[100.0, 101.0, 99.0, 100.0]; 8]);
    let (_, m) = run(
        "//@version=6
strategy(\"Repeat\", overlay = true, default_qty_type = strategy.fixed, default_qty_value = 1)
strategy.entry(\"L\", strategy.long)
plot(strategy.position_size)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.pos_size, 1.0);
    assert!(res.signals.len() == 1 && res.signals[0].kind == "entry" && res.signals[0].bar == 1, "{:?}", res.signals);
}

#[test]
fn strategy_close_and_cancel() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],
        [100.0, 102.0, 99.0, 101.0], // queue L1 and cancel it before next bar
        [102.0, 103.0, 101.0, 102.0],
        [102.0, 105.0, 101.0, 104.0], // queue L2
        [105.0, 108.0, 104.0, 107.0], // fills L2 @ 105; queue partial close 50%
        [110.0, 112.0, 109.0, 111.0], // closes 50% @ 110 (+25); close the rest @ 111 (+30)
        [111.0, 113.0, 110.0, 112.0],
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"CloseCancel\", default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 1
    strategy.entry(\"L1\", strategy.long)
    strategy.cancel(\"L1\")
if bar_index == 3
    strategy.entry(\"L2\", strategy.long)
if bar_index == 4
    strategy.close(\"L2\", qty_percent = 50, comment = \"Half\")
if bar_index == 5
    strategy.close(\"L2\", immediately = true, comment = \"Rest\")
plot(strategy.position_size)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 2, "{:?}", res.trades);
    for (tr, (qty, exit, pnl, id)) in res.trades.iter().zip([(5.0, 110.0, 25.0, "Half"), (5.0, 111.0, 30.0, "Rest")]) {
        assert!(near(tr.qty, qty) && near(tr.exit, exit) && near(tr.pnl, pnl) && tr.exit_id == id, "{tr:?}");
    }
    assert!(res.pos_side == 0 && near(res.net_profit, 55.0), "{res:?}");
}

#[test]
fn strategy_exit_stop_limit_gap_and_conservative_tie_break() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queue Long1 + exit (stop 95, limit 110)
        [100.0, 112.0, 94.0, 108.0],  // fills @ 100, both touched -> stop fills @ 95
        [100.0, 101.0, 99.0, 100.0],  // queue Long2 + exit (stop 95)
        [100.0, 101.0, 99.0, 100.0],  // fills Long2 @ 100
        [90.0, 96.0, 89.0, 92.0],     // gap down open 90 < stop 95 -> fills at open
        [100.0, 101.0, 99.0, 100.0],  // queue Long3 + exit (stop 95, limit 110)
        [100.0, 102.0, 99.0, 101.0],  // fills Long3 @ 100
        [105.0, 112.0, 104.0, 111.0], // limit 110 hit -> fills @ 110
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"ExitBrackets\", default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 0
    strategy.entry(\"L1\", strategy.long)
    strategy.exit(\"X1\", \"L1\", stop = 95, limit = 110, comment_loss = \"SL\", comment_profit = \"TP\")
if bar_index == 2
    strategy.entry(\"L2\", strategy.long)
    strategy.exit(\"X2\", \"L2\", stop = 95, comment_loss = \"GapSL\")
if bar_index == 5
    strategy.entry(\"L3\", strategy.long)
    strategy.exit(\"X3\", \"L3\", stop = 95, limit = 110, comment_loss = \"SL\", comment_profit = \"TP\")
plot(close)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 3, "{:?}", res.trades);
    let want = [(95.0, -50.0, "SL"), (90.0, -100.0, "GapSL"), (110.0, 100.0, "TP")];
    for (tr, (exit, pnl, id)) in res.trades.iter().zip(want) {
        assert!(near(tr.exit, exit) && near(tr.pnl, pnl) && tr.exit_id == id, "{tr:?}");
    }
}

#[test]
fn strategy_commissions_slippage_metrics_and_builtins() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queue Long
        [100.0, 106.0, 99.0, 105.0],  // fills Long @ 100 (qty 100, fee 10)
        [105.0, 106.0, 94.0, 95.0],   // dip close 95 -> equity 9490
        [96.0, 112.0, 95.0, 110.0],   // recovery; queue Short reversal
        [110.0, 112.0, 108.0, 109.0], // closes Long @ 110: PnL 979; opens Short @ 110
        [112.0, 116.0, 111.0, 115.0], // queue close_all (losing short)
        [115.0, 116.0, 114.0, 115.0], // closes Short @ 115
    ]);
    let src = "//@version=6
strategy(\"Metrics\", initial_capital = 10000, default_qty_type = strategy.percent_of_equity, default_qty_value = 100, commission_type = strategy.commission.percent, commission_value = 0.1)
if bar_index == 0
    strategy.entry(\"L\", strategy.long)
if bar_index == 3
    strategy.entry(\"S\", strategy.short)
if bar_index == 5
    strategy.close_all(\"Exit\")
plot(strategy.equity)
plot(strategy.netprofit)
plot(strategy.openprofit)
plot(strategy.grossprofit)
plot(strategy.grossloss)
plot(strategy.wintrades)
plot(strategy.losstrades)
plot(strategy.initial_capital)
plot(strategy.position_size[1])
";
    let (_, m) = run(src, &bars);
    let res = m.strategy.as_ref().unwrap();
    assert_eq!((res.total_trades, res.winning_trades, res.losing_trades), (2, 1, 1), "{res:?}");
    assert!(near(res.trades[0].fee, 21.0) && near(res.trades[0].pnl, 979.0), "{:?}", res.trades[0]);
    let q2: f64 = 10979.0 / 110.0;
    let f2 = 10979.0 * 0.001 + q2 * 115.0 * 0.001;
    let pnl2 = (115.0 - 110.0) * -1.0 * q2 - f2;
    assert!(near(res.trades[1].pnl, pnl2), "trade 2 pnl = {}, want {pnl2}", res.trades[1].pnl);
    assert!(near(res.win_rate, 50.0) && near(res.profit_factor, 979.0 / -pnl2), "{res:?}");
    assert!(near(res.avg_win, 979.0) && near(res.avg_loss, pnl2) && near(res.avg_trade, (979.0 + pnl2) / 2.0), "{res:?}");
    // Peak at bar 1 = 10490; trough at bar 2 = 9490 => DD >= 1000 (9.532888%).
    assert!(res.max_drawdown >= 999.9 && res.max_drawdown_pct >= 9.5, "{res:?}");
    assert!(res.sharpe_ratio.is_finite() && res.sharpe_ratio != 0.0, "{}", res.sharpe_ratio);
    check_plot(&m, 0, &[10000.0, 10490.0, 9490.0]);
    check_plot(&m, 1, &[0.0, 0.0, 0.0, 0.0, 979.0, 979.0, 979.0 + pnl2]);
    check_plot(&m, 2, &[0.0, 490.0, -510.0]);
    check_plot(&m, 3, &[0.0, 0.0, 0.0, 0.0, 979.0, 979.0, 979.0]);
    check_plot(&m, 4, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -pnl2]);
    check_plot(&m, 5, &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    check_plot(&m, 6, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    check_plot(&m, 7, &[10000.0, 10000.0]);
    check_plot(&m, 8, &[NA, 0.0, 100.0]);

    // Incremental rerun (from > 0) produces a bit-identical StrategyResult.
    let s = compiled(src);
    let env = Env { interval_ms: 3_600_000, period: "60".into(), ..Env::default() };
    let inc = s.run(None, &bars[..6], &[], 0, env.clone());
    let inc = s.run(Some(inc), &bars, &[], 5, env);
    assert_eq!(inc.last_from, 5, "expected incremental run");
    let got = inc.strategy.as_ref().unwrap();
    assert!(
        near(got.net_profit, res.net_profit)
            && got.trades.len() == res.trades.len()
            && near(got.max_drawdown_pct, res.max_drawdown_pct),
        "incremental run diverged: {got:?} vs {res:?}"
    );
}

#[test]
fn pyramiding_close_specific_lot() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queue E1
        [100.0, 104.0, 99.0, 103.0],  // fills E1 @ 100
        [104.0, 111.0, 103.0, 109.0], // queue E2
        [110.0, 115.0, 109.0, 114.0], // fills E2 @ 110
        [115.0, 121.0, 114.0, 119.0], // queue close E2
        [120.0, 123.0, 119.0, 121.0], // closes E2 @ 120; E1 stays open
        [121.0, 126.0, 120.0, 125.0],
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"PyramidClose\", pyramiding = 2, default_qty_type = strategy.fixed, default_qty_value = 10, commission_type = strategy.commission.percent, commission_value = 0.1)
if bar_index == 0
    strategy.entry(\"E1\", strategy.long)
if bar_index == 2
    strategy.entry(\"E2\", strategy.long)
if bar_index == 4
    strategy.close(\"E2\", comment = \"CloseE2\")
plot(strategy.position_size)
plot(strategy.position_avg_price)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 1, "{:?}", res.trades);
    let tr = &res.trades[0];
    assert_eq!((&*tr.entry_id, &*tr.exit_id, tr.entry_bar, tr.exit_bar), ("E2", "CloseE2", 3, 5));
    assert!(near(tr.qty, 10.0) && near(tr.entry, 110.0) && near(tr.exit, 120.0), "{tr:?}");
    assert!(near(tr.fee, 2.3) && near(tr.pnl, 97.7), "{tr:?}");
    assert_eq!((res.pos_side, &*res.pos_entry_id, res.pos_entry_bar), (1, "E1", 1));
    assert!(near(res.pos_size, 10.0) && near(res.pos_avg_price, 100.0), "{res:?}");
    check_plot(&m, 0, &[0.0, 10.0, 10.0, 20.0, 20.0, 10.0, 10.0]);
    check_plot(&m, 1, &[NA, 100.0, 100.0, 105.0, 105.0, 100.0, 100.0]);
}

#[test]
fn pyramiding_exit_from_entry_specific_lot() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queue E1
        [100.0, 104.0, 99.0, 103.0],  // fills E1 @ 100
        [105.0, 110.0, 104.0, 109.0], // queue E2 + exit X2(from_entry="E2", limit=125)
        [110.0, 118.0, 109.0, 116.0], // fills E2 @ 110
        [116.0, 127.0, 115.0, 124.0], // closes E2 @ 125; E1 stays open
        [124.0, 126.0, 122.0, 125.0],
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"PyramidExit\", pyramiding = 2, default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 0
    strategy.entry(\"E1\", strategy.long)
if bar_index == 2
    strategy.entry(\"E2\", strategy.long)
    strategy.exit(\"X2\", from_entry = \"E2\", limit = 125, comment_profit = \"TP2\")
plot(strategy.position_size)
plot(strategy.position_avg_price)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 1, "{:?}", res.trades);
    let tr = &res.trades[0];
    assert_eq!((&*tr.entry_id, &*tr.exit_id, tr.entry_bar, tr.exit_bar), ("E2", "TP2", 3, 4));
    assert!(near(tr.qty, 10.0) && near(tr.entry, 110.0) && near(tr.exit, 125.0) && near(tr.pnl, 150.0), "{tr:?}");
    assert_eq!((res.pos_side, &*res.pos_entry_id, res.pos_entry_bar), (1, "E1", 1));
    assert!(near(res.pos_size, 10.0) && near(res.pos_avg_price, 100.0), "{res:?}");
    check_plot(&m, 0, &[0.0, 10.0, 10.0, 20.0, 10.0, 10.0]);
    check_plot(&m, 1, &[NA, 100.0, 100.0, 105.0, 100.0, 100.0]);
}

#[test]
fn pyramiding_partial_close_and_fifo_reversal() {
    let bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queue E1
        [100.0, 104.0, 99.0, 103.0],  // fills E1 @ 100
        [104.0, 111.0, 103.0, 109.0], // queue E2
        [110.0, 115.0, 109.0, 114.0], // fills E2 @ 110
        [115.0, 121.0, 114.0, 119.0], // queue 50% close of E2
        [120.0, 123.0, 119.0, 121.0], // closes 5 of E2 @ 120
        [121.0, 129.0, 120.0, 128.0], // queue reversal S1
        [130.0, 132.0, 129.0, 131.0], // FIFO closes E1 and E2; opens S1 short @ 130
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"PyramidPartialRev\", pyramiding = 2, default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 0
    strategy.entry(\"E1\", strategy.long)
if bar_index == 2
    strategy.entry(\"E2\", strategy.long)
if bar_index == 4
    strategy.close(\"E2\", qty_percent = 50, comment = \"HalfE2\")
if bar_index == 6
    strategy.entry(\"S1\", strategy.short)
plot(strategy.position_size)
plot(strategy.position_avg_price)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 3, "{:?}", res.trades);
    let want = [
        ("E2", "HalfE2", 5.0, 110.0, 50.0),
        ("E1", "S1", 10.0, 100.0, 300.0),
        ("E2", "S1", 5.0, 110.0, 100.0),
    ];
    for (tr, (entry_id, exit_id, qty, entry, pnl)) in res.trades.iter().zip(want) {
        assert!(tr.entry_id == entry_id && tr.exit_id == exit_id, "{tr:?}");
        assert!(near(tr.qty, qty) && near(tr.entry, entry) && near(tr.pnl, pnl), "{tr:?}");
    }
    assert_eq!((res.pos_side, &*res.pos_entry_id), (-1, "S1"));
    assert!(near(res.pos_size, -10.0) && near(res.pos_avg_price, 130.0), "{res:?}");
    check_plot(&m, 0, &[0.0, 10.0, 10.0, 20.0, 20.0, 15.0, 15.0, -10.0]);
    check_plot(&m, 1, &[NA, 100.0, 100.0, 105.0, 105.0, 1550.0 / 15.0, 1550.0 / 15.0, 130.0]);
}

#[test]
fn process_on_close_zero_limit_stop_is_market() {
    let bars = bars(&[
        [100.0, 102.0, 99.0, 101.0],  // entry with limit=0, stop=0 fills on bar 0 close
        [102.0, 107.0, 101.0, 106.0], // close_all fills on bar 1 close
    ]);
    let (_, m) = run(
        "//@version=6
strategy(\"OnCloseMarket\", process_orders_on_close = true, default_qty_type = strategy.fixed, default_qty_value = 10)
if bar_index == 0
    strategy.entry(\"L1\", strategy.long, limit = 0, stop = 0)
if bar_index == 1
    strategy.close_all(\"Exit\")
plot(strategy.position_size)
",
        &bars,
    );
    let res = m.strategy.as_ref().unwrap();
    assert_eq!(res.trades.len(), 1, "{:?}", res.trades);
    let tr = &res.trades[0];
    assert!(tr.entry_bar == 0 && tr.exit_bar == 1, "{tr:?}");
    assert!(near(tr.entry, 101.0) && near(tr.exit, 106.0) && near(tr.pnl, 50.0), "{tr:?}");
}

/// Floats by their bits, as Debug tells NaNs apart from numbers but not from
/// each other.
#[track_caller]
fn assert_bit_identical(label: &str, got: &StrategyResult, want: &StrategyResult) {
    assert_eq!(format!("{:?}", got.trades), format!("{:?}", want.trades), "{label}: trades");
    let bits = |r: &StrategyResult| r.equity_curve.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(got), bits(want), "{label}: equity curve");
    let summary = |r: &StrategyResult| {
        let mut r = r.clone();
        (r.trades, r.signals, r.equity_curve) = Default::default();
        format!("{r:?}")
    };
    assert_eq!(summary(got), summary(want), "{label}: summary");
}

#[test]
fn strategy_incremental_live_ticks_parity() {
    let all = test_bars(320);
    let env = Env {
        interval_ms: 3_600_000,
        period: "60".into(),
        day_of: Some(std::sync::Arc::new(|t| t / 86_400_000)),
        ..Env::default()
    };
    // Pyramiding, per-entry exit brackets, reversals, commissions, and an array.
    let s = compiled(
        "//@version=6
strategy(\"IncParity\", overlay = true, pyramiding = 2, initial_capital = 10000, default_qty_type = strategy.percent_of_equity, default_qty_value = 40, commission_type = strategy.commission.percent, commission_value = 0.05)
var hist = array.new_float()
fast = ta.ema(close, 8)
slow = ta.ema(close, 21)
if ta.crossover(fast, slow)
    strategy.entry(\"L1\", strategy.long)
if strategy.position_size > 0 and close > strategy.position_avg_price * 1.008
    strategy.entry(\"L2\", strategy.long)
    strategy.exit(\"X2\", from_entry = \"L2\", limit = close * 1.015, stop = close * 0.99, comment_profit = \"TP2\", comment_loss = \"SL2\")
if ta.crossunder(fast, slow)
    strategy.entry(\"S1\", strategy.short)
array.push(hist, strategy.equity)
if array.size(hist) > 10
    array.shift(hist)
plot(fast)
plot(slow)
plot(strategy.equity)
plot(strategy.position_size)
plot(array.avg(hist))
",
    );
    let mut m = s.run(None, &all[..200], &[], 0, env.clone());
    assert!(m.err.is_none(), "{:?}", m.err);
    assert_eq!((m.last_from, m.saved_at), (0, 199), "initial run state");

    // Live ticks on bars 200..319: each arrives with two half-formed ticks
    // before completing.
    for n in 201..=all.len() {
        for tick in 0..2 {
            let mut partial = all[..n].to_vec();
            let last = &mut partial[n - 1];
            let frac = 0.35 + f64::from(tick) * 0.3;
            last.c = last.o + (last.c - last.o) * frac;
            last.h = last.o.max(last.c) * 1.002;
            last.l = last.o.min(last.c) * 0.998;
            // tick 0: the previous bar just finalized, the new one just opened
            let from = if tick == 0 { n - 2 } else { n - 1 };
            m = s.run(Some(m), &partial, &[], from, env.clone());
            assert!(m.err.is_none(), "n={n} tick={tick}: {:?}", m.err);
            assert_eq!((m.last_from, m.saved_at), (from, n as i64 - 1), "n={n} tick={tick}");
        }
        m = s.run(Some(m), &all[..n], &[], n - 1, env.clone());
        assert!(m.err.is_none(), "n={n} close: {:?}", m.err);
        assert_eq!(m.last_from, n - 1, "n={n} close");
    }

    let full = s.run(None, &all, &[], 0, env.clone());
    assert!(full.err.is_none(), "{:?}", full.err);
    let res = full.strategy.as_ref().unwrap();
    assert!(res.total_trades >= 2 && res.trades.iter().any(|t| t.exit_bar >= 200), "{res:?}");
    for id in ["L1", "L2", "S1"] {
        assert!(res.trades.iter().any(|t| t.entry_id == id), "no trade of {id}");
    }
    assert_bit_identical("incremental live ticks", m.strategy.as_ref().unwrap(), res);
    for j in 0..s.plots.len() {
        for i in 0..all.len() {
            let (a, b) = (m.plots[j][i], full.plots[j][i]);
            assert!(a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(), "plot {j} bar {i}: {a} != {b}");
        }
    }

    // A from other than saved_at falls back to bar 0 and still matches.
    let m = s.run(Some(m), &all, &[], 50, env);
    assert_eq!(m.last_from, 0, "out-of-order from=50");
    assert_bit_identical("fallback rerun", m.strategy.as_ref().unwrap(), res);
}

#[test]
fn strategy_preserves_exit_for_pending_entry_on_flat() {
    let s = compiled(
        "//@version=5
strategy(\"Pending Entry Exit\", overlay=true, initial_capital=10000, default_qty_type=strategy.fixed, default_qty_value=1, pyramiding=2)
if bar_index == 0
    strategy.entry(\"L1\", strategy.long)
    strategy.exit(\"X1\", from_entry=\"L1\", limit=105)
if bar_index == 1
    strategy.entry(\"L2\", strategy.long, limit=95)
    strategy.exit(\"X2\", from_entry=\"L2\", limit=110)
",
    );
    let mut bars = bars(&[
        [100.0, 101.0, 99.0, 100.0],  // queues L1 + X1
        [100.0, 102.0, 99.0, 101.0],  // fills L1 @100; queues limit L2@95 + X2@110
        [101.0, 106.0, 100.0, 105.0], // X1 fills @105 (flat); L2 pending, X2 survives
        [98.0, 99.0, 94.0, 96.0],     // L2 limit fills @95
        [96.0, 112.0, 96.0, 111.0],   // X2 fills @110
    ]);
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = i as i64 * 60;
    }
    let m = s.run(None, &bars, &[], 0, Env::default());
    assert!(m.err.is_none(), "{:?}", m.err);
    let trades = &m.strategy.as_ref().unwrap().trades;
    assert_eq!(trades.len(), 2, "{trades:?}");
    assert_eq!((&*trades[1].entry_id, &*trades[1].exit_id, trades[1].exit), ("L2", "X2", 110.0));
}
