//! paper_test.go's account rules, and the replay's steps on the model.

use rb_core::{Model, paper::*};
use rb_market::Bar;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn bar(t: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    Bar { t, o, h, l, c, ..Default::default() }
}

#[test]
fn fees_are_paid_both_sides() {
    let mut a = new_paper_account(10000.0, 1.0);
    assert!(a.open("", 1, 1.0, 100.0, 1));
    let entry_fee = a.positions[0].qty * 100.0 * PAPER_FEE_RATE;
    assert!(near(a.positions[0].qty * 100.0 + entry_fee, 10000.0) && near(a.cash, 10000.0 - entry_fee));
    assert!(!a.open("", 1, 1.0, 100.0, 2), "added past the buying power");
    a.close_all("", 0, 110.0, 3, EXIT_MANUAL);
    assert!(a.positions.is_empty() && a.trades.len() == 1);
    let tr = a.trades[0].clone();
    let exit_fee = tr.qty * 110.0 * PAPER_FEE_RATE;
    assert!(near(tr.pnl, tr.qty * 10.0 - entry_fee - exit_fee) && near(a.cash, 10000.0 + tr.pnl) && near(tr.return_pct, 10.0));
}

#[test]
fn leverage_and_liquidation() {
    let mut a = new_paper_account(10000.0, 10.0);
    assert!(near(a.buying_power("", 100.0), 100000.0));
    a.open("", 1, 0.5, 100.0, 1);
    let (liq, falling) = a.liquidation("");
    assert!(falling && (79.0..=81.0).contains(&liq));
    a.on_bar("", &bar(2, 90.0, 91.0, liq + 0.01, 85.0));
    assert_eq!(a.positions.len(), 1);
    a.on_bar("", &bar(3, 85.0, 85.0, 70.0, 72.0));
    assert!(a.positions.is_empty() && a.trades[0].why == EXIT_LIQUIDATED && near(a.trades[0].exit, liq));
    assert!(near(a.cash, (PAPER_MAINTENANCE - PAPER_FEE_RATE) * a.trades[0].qty * liq));

    let mut gap = new_paper_account(10000.0, 10.0);
    gap.open("", -1, 1.0, 100.0, 1);
    gap.on_bar("", &bar(2, 120.0, 125.0, 119.0, 121.0));
    assert_eq!(gap.trades[0].exit, 120.0);
    assert_eq!(new_paper_account(10000.0, 1.0).liquidation("").0, 0.0);
}

#[test]
fn stops_take_the_loss_first() {
    let cases = [
        (1, 95.0, 110.0, bar(2, 100.0, 111.0, 94.0, 105.0), Some((95.0, EXIT_STOP))),
        (1, 95.0, 110.0, bar(2, 100.0, 112.0, 99.0, 111.0), Some((110.0, EXIT_TARGET))),
        (1, 95.0, 110.0, bar(2, 90.0, 92.0, 89.0, 91.0), Some((90.0, EXIT_STOP))),
        (-1, 105.0, 90.0, bar(2, 100.0, 106.0, 99.0, 104.0), Some((105.0, EXIT_STOP))),
        (-1, 105.0, 90.0, bar(2, 100.0, 101.0, 89.0, 90.0), Some((90.0, EXIT_TARGET))),
        (1, 95.0, 110.0, bar(2, 100.0, 109.0, 96.0, 101.0), None),
    ];
    for (side, sl, tp, b, want) in cases {
        let mut a = new_paper_account(10000.0, 1.0);
        a.open("", side, 0.5, 100.0, 1);
        (a.positions[0].sl, a.positions[0].tp) = (sl, tp);
        a.on_bar("", &b);
        assert_eq!(a.trades.first().map(|t| (t.exit, t.why)), want);
    }
}

#[test]
fn orders_wait_for_their_price() {
    let cases = [
        (ORDER_LIMIT, 1, 98.0, bar(3, 99.0, 100.0, 97.5, 99.0), 98.0),
        (ORDER_LIMIT, 1, 98.0, bar(3, 96.0, 97.0, 95.0, 96.0), 96.0),
        (ORDER_LIMIT, -1, 102.0, bar(3, 101.0, 103.0, 100.0, 101.0), 102.0),
        (ORDER_STOP, 1, 102.0, bar(3, 101.0, 103.0, 100.0, 102.5), 102.0),
        (ORDER_STOP, 1, 102.0, bar(3, 104.0, 105.0, 103.0, 104.0), 104.0),
        (ORDER_STOP, -1, 98.0, bar(3, 99.0, 99.5, 97.0, 97.5), 98.0),
    ];
    for (kind, side, at, b, fill) in cases {
        let mut a = new_paper_account(10000.0, 1.0);
        assert!(a.place("", kind, side, 0.5, at, 100.0, 1));
        a.on_bar("", &bar(2, 100.0, 100.5, 99.5, 100.0));
        assert!(a.positions.is_empty());
        assert!(a.on_bar("", &b));
        assert_eq!((a.positions[0].side, a.positions[0].entry), (side, fill));
        assert!(a.orders.is_empty());
    }
}

#[test]
fn reverse_and_lock() {
    let mut a = new_paper_account(10000.0, 2.0);
    a.open("", 1, 0.5, 100.0, 10);
    let qty = a.positions[0].qty;
    assert!(a.reverse("", 101.0, 20));
    assert!(a.positions[0].side == -1 && near(a.positions[0].qty, qty) && a.trades.len() == 1);
    a.place("", ORDER_STOP, 1, 0.25, 110.0, 101.0, 30);
    assert_eq!(a.locked_at(), 30);
    assert_eq!(a.stats("", 101.0).equity_curve.len(), 3);
}

#[test]
fn replay_cuts_steps_and_leaves() {
    let mut m = Model::test();
    m.start_picking();
    m.cut_at(500);
    let c = m.c().unwrap();
    assert!(c.replay.active && c.bars.len() == 501 && c.live().len() == 600);
    m.replay_order(1);
    for _ in 0..10 {
        assert!(m.replay_step(1));
    }
    assert_eq!(m.c().unwrap().bars.len(), 511);
    // not back past the bar the account acted on
    while m.replay_step(-1) {}
    assert_eq!(m.c().unwrap().replay.cut, 500);
    m.replay_flatten();
    assert_eq!(m.c().unwrap().replay.sim.trades.len(), 1);
    m.exit_replay();
    let c = m.c().unwrap();
    assert!(!c.replay.active && c.bars.len() == 600);
}

use rb_core::{CellId, paper::EXIT_LIQUIDATED, settings::{default_settings, load_settings, save_settings}};

#[test]
fn replay_liquidates() {
    let mut m = Model::test();
    m.set.paper.acct.leverage = 100.0;
    let mut bars = rb_core::model::fake_bars(50, 3_600_000);
    for b in &mut bars {
        (b.o, b.h, b.l, b.c) = (100.0, 100.1, 99.9, 100.0);
    }
    (bars[41].l, bars[41].c) = (98.0, 98.5);
    m.c_mut().unwrap().bars = std::sync::Arc::new(bars);
    m.cut_at(39);
    m.replay_order(1);
    let sim = |m: &Model| m.c().unwrap().replay.sim.clone();
    assert!(sim(&m).positions[0].side == 1 && sim(&m).leverage == 100.0, "not long at 100x");
    m.replay_step(1);
    assert_eq!(sim(&m).positions.len(), 1, "liquidated by a quiet bar");
    m.replay_step(1);
    assert!(sim(&m).trades.len() == 1 && sim(&m).trades[0].why == EXIT_LIQUIDATED);
    assert!(!m.replay_step(-1) && m.c().unwrap().replay.cut == 41, "stepped back past the liquidation");
}

#[test]
fn paper_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut set = default_settings();
    let acct = &mut set.paper.acct;
    *acct = new_paper_account(25000.0, 5.0);
    acct.open("US:AAPL", 1, 0.5, 200.0, 1);
    acct.close_all("US:AAPL", 0, 210.0, 2, EXIT_MANUAL);
    acct.open("US:AAPL", 1, 0.25, 205.0, 3);
    (acct.positions[0].sl, acct.positions[0].tp) = (190.0, 230.0);
    acct.place("US:MSFT", ORDER_LIMIT, 1, 0.1, 395.0, 400.0, 4);
    (set.paper.on, set.paper.size) = (true, 0.25);
    let want = set.paper.clone();
    let file = dir.path().join("settings.json");
    save_settings(&file, &set, None).unwrap();
    assert_eq!(load_settings(&file, None).paper, want);
    let fresh = load_settings(&dir.path().join("none.json"), None).paper.acct;
    assert!(fresh.initial == PAPER_DEFAULT_CAPITAL && fresh.leverage == 1.0 && fresh.cash == PAPER_DEFAULT_CAPITAL);
}

fn last(m: &Model) -> f64 {
    m.c().unwrap().live().last().unwrap().c
}

/// The live bar's buttons: buy, a stop-loss closing on the price heard, a
/// limit order filling on it, and the bar put away.
#[test]
fn paper_trading_live() {
    let mut m = Model::test();
    m.toggle_paper();
    assert!(m.set.paper.on);
    let price = last(&m);
    m.paper_order(1);
    let acct = |m: &Model| m.set.paper.acct.clone();
    let p = acct(&m).positions[0].clone();
    assert!(p.side == 1 && p.entry == price && p.symbol == "BTCUSDT");

    m.paper.sl = (price * 1.01).to_string();
    assert!(!m.set_stops() && !m.paper.err.is_empty() && acct(&m).positions[0].sl == 0.0, "a long's stop above the price taken");
    m.paper.sl = (price * 0.99).to_string();
    assert!(m.set_stops() && acct(&m).positions[0].sl != 0.0 && m.paper.err.is_empty());
    m.on_price("ETHUSDT", 1.0); // another market's price
    m.on_price("BTCUSDT", price * 0.995);
    assert_eq!(acct(&m).positions.len(), 1, "closed above the stop loss");
    m.on_price("BTCUSDT", price * 0.98);
    assert!(acct(&m).positions.is_empty() && acct(&m).trades.len() == 1 && acct(&m).trades[0].why == EXIT_STOP);
    assert!(m.custom.notices.iter().any(|n| n.text.contains("BTC")), "the fill was not said");

    m.paper.kind = 1;
    m.paper.price = String::new();
    m.paper_order(1);
    assert!(!m.paper.err.is_empty() && acct(&m).orders.is_empty());
    let limit = price * 0.97;
    m.paper.price = limit.to_string();
    m.paper_order(1);
    assert!(acct(&m).orders.len() == 1 && acct(&m).positions.is_empty() && m.paper.err.is_empty());
    m.on_price("BTCUSDT", limit * 0.999);
    assert!(acct(&m).orders.is_empty() && acct(&m).positions[0].entry == limit * 0.999, "limit not filled");
    m.toggle_paper();
    assert!(!m.set.paper.on && acct(&m).positions.len() == 1);
}

fn two_charts() -> (Model, Vec<CellId>) {
    let mut m = Model::test();
    m.set_layout("2h");
    let ids = m.cell_ids();
    m.on(ids[1], |m| m.open("ETHUSDT", "1h"));
    let bars = std::sync::Arc::new(rb_core::model::fake_bars(600, 3_600_000));
    let c = m.cell_mut(ids[1]).unwrap();
    (c.bars, c.loading) = (bars, false);
    (m.set.draw_tools, m.set.paper.on) = (false, true);
    (m, ids)
}

#[test]
fn paper_bar_multi_chart() {
    let (mut m, _) = two_charts();
    m.set.paper.acct.leverage = 10.0;
    m.paper.lev = true;
    m.paper.capital = "50000".into();
    m.reset_paper();
    let acct = &m.set.paper.acct;
    assert!(acct.initial == 50000.0 && acct.leverage == 10.0 && !m.paper.lev, "{}", m.paper.err);
    m.paper.capital = "-1".into();
    m.reset_paper();
    assert!(!m.paper.err.is_empty() && m.set.paper.acct.initial == 50000.0);
    m.set_active(1);
    m.paper_order(1);
    assert_eq!(m.set.paper.acct.positions[0].symbol, "ETHUSDT");
}

/// Many positions in many markets (#163).
#[test]
fn paper_many_positions_and_markets() {
    let (mut m, _) = two_charts();
    m.set.paper.size = 0.25;
    m.paper_order(1);
    m.paper_order(1);
    let btc = m.set.paper.acct.in_market("BTCUSDT");
    assert!(btc.len() == 2 && btc[0].id != btc[1].id);
    assert!(!m.set_stops(), "the bar's stops with two positions: each sets its own on the chart");
    let price = last(&m);
    m.set_active(1);
    m.paper_order(1);
    assert!(m.set.paper.acct.in_market("ETHUSDT").len() == 1 && m.set.paper.acct.in_market("BTCUSDT").len() == 2);
    let quoted = m.quoted_symbols();
    assert!(quoted.contains(&"BTCUSDT".into()) && quoted.contains(&"ETHUSDT".into()));
    assert!(m.set.paper.acct.set_stop(btc[0].id, false, price * 1.02, price));
    m.on_price("BTCUSDT", price * 1.03);
    let acct = &m.set.paper.acct;
    assert!(acct.trades.len() == 1 && acct.trades[0].symbol == "BTCUSDT" && acct.trades[0].why == EXIT_TARGET && acct.in_market("BTCUSDT").len() == 1);
    m.paper_close();
    let acct = &m.set.paper.acct;
    assert!(acct.in_market("ETHUSDT").is_empty() && acct.in_market("BTCUSDT").len() == 1);
    m.paper.sl = String::new();
    m.paper_order(1);
    m.paper_reverse();
    assert_eq!(m.set.paper.acct.side("ETHUSDT"), -1);
}

/// paper_chart.go: × closes, a handle dragged sets the stop where let go.
#[test]
fn tags_close_and_drag_stops() {
    use rb_core::{chart::Prices, geom::Rect, paper_chart::{PaperHit, PaperPart}};
    let mut m = Model::test();
    m.set.paper.on = true;
    m.paper_order(1);
    let price = last(&m);
    let id = m.set.paper.acct.positions[0].id;
    let c = m.c_mut().unwrap();
    c.plot_h = 100.0;
    c.axis = rb_core::chart::Axis { h: 100.0, top: 0.0, bottom: 1.0, log: false };
    c.shown = Prices { manual: true, lo: price - 100.0, hi: price + 100.0 };
    let hit = |x: f32, part| PaperHit { r: Rect { x, y: 0.0, w: 10.0, h: 10.0 }, id, part };
    c.paper_hits = vec![hit(0.0, PaperPart::Sl), hit(20.0, PaperPart::Close)];
    assert!(!m.paper_press(50.0, 5.0));
    assert!(m.paper_press(5.0, 5.0));
    m.paper_drag(90.0); // below the price
    let at = m.c().unwrap().grab.price;
    assert!(at < price);
    m.paper_release(false);
    assert_eq!(m.set.paper.acct.positions[0].sl, at);
    assert!(m.paper_press(5.0, 5.0));
    m.paper_drag(10.0); // a long's stop above the price is refused
    m.paper_release(false);
    assert_eq!(m.set.paper.acct.positions[0].sl, at);
    assert!(m.paper_press(25.0, 5.0));
    assert!(m.set.paper.acct.positions.is_empty() && m.set.paper.acct.trades.len() == 1);
}
