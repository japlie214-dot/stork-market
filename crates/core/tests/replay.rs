//! replay_sync_test.go, replay_timeframe_test.go and replay_steps_test.go,
//! as far as they are the model's: the bars are handed in where Go's tests
//! answer the feed's requests.

use std::sync::Arc;

use rb_core::{
    Model,
    model::fake_bars,
    paper::{EXIT_STOP, EXIT_TARGET, PAPER_MAINTENANCE, PaperPosition, new_paper_account},
    settings::{default_settings, load_settings, save_settings},
};
use rb_market::Bar;

const HOUR: i64 = 3_600_000;
const QUARTER: i64 = HOUR / 4;

/// `bars` merged into bars of `ms` each, as an exchange makes them.
fn bucketed(bars: &[Bar], ms: i64) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    for b in bars {
        let t = b.t / ms * ms;
        match out.last_mut() {
            Some(o) if o.t == t => (o.h, o.l, o.c, o.v) = (o.h.max(b.h), o.l.min(b.l), b.c, o.v + b.v),
            _ => out.push(Bar { t, ..*b }),
        }
    }
    out
}

/// The bar of `parts` together, opening at `t`.
fn forming(parts: &[Bar], t: i64) -> Bar {
    let mut b = Bar { t, v: 0.0, ..parts[0] };
    for s in parts {
        (b.h, b.l, b.v, b.c) = (b.h.max(s.h), b.l.min(s.l), b.v + s.v, s.c);
    }
    b
}

/// The same bar but for the last bits of its volume and buys.
fn near(a: Bar, b: Bar) -> bool {
    (a.t, a.o, a.h, a.l, a.c) == (b.t, b.o, b.h, b.l, b.c) && (a.v - b.v).abs() < 1e-6
}

fn index_at(bars: &[Bar], t: i64) -> usize {
    bars.iter().position(|b| b.t == t).unwrap_or_else(|| panic!("no bar at {t}"))
}

/// Hands the active chart its bars, as a feed's first page does.
fn bars_come(m: &mut Model, bars: &[Bar]) {
    let id = m.c().unwrap().share.expect("the chart has no feed");
    m.receive_bars(id, bars, false);
    m.c_mut().unwrap().loading = false;
}

fn shown(m: &Model, i: usize) -> Arc<Vec<Bar>> {
    m.cells()[i].bars.clone()
}

/// Two charts of BTC, 15 minutes and 1 hour, the hours made of the quarters,
/// and a third of ETH when three.
fn sync_model(layout: &str) -> (Model, Vec<Bar>, Vec<Bar>) {
    let mut m = Model::test();
    let quarters = fake_bars(2400, QUARTER);
    let hours = bucketed(&quarters, HOUR);
    m.set_layout(layout);
    let ids = m.cell_ids();
    let markets = [("BTCUSDT", "15m", quarters.clone()), ("BTCUSDT", "1h", hours.clone()), ("ETHUSDT", "1h", fake_bars(500, HOUR))];
    for (&id, (sym, iv, bars)) in ids.iter().zip(markets).take(m.shown_cells()) {
        m.on(id, |m| {
            m.open(sym, iv);
            let c = m.c_mut().unwrap();
            (c.bars, c.loading, c.at_start) = (Arc::new(bars), false, true);
        });
    }
    (m, quarters, hours)
}

/// TestReplaySyncsTheMarketsCharts
#[test]
fn a_replay_takes_the_markets_other_charts_along() {
    let (mut m, quarters, hours) = sync_model("2h");
    let ids = m.cell_ids();
    let mut q = quarters.len() - 24;
    while quarters[q].t % HOUR != QUARTER {
        q += 1; // the second quarter of an hour
    }
    let h = index_at(&hours, quarters[q].t - QUARTER);
    m.on(ids[0], |m| m.cut_at(q));
    let follow = &m.cells()[1];
    assert!(follow.replay.active && follow.replay.lead == Some(ids[0]) && follow.bars.len() == h + 1);
    let check = |m: &Model, q: usize| {
        let from = q - (quarters[q].t % HOUR / QUARTER) as usize;
        let want = forming(&quarters[from..=q], quarters[from].t);
        let got = shown(m, 1);
        assert!(near(got[got.len() - 1], want), "at quarter {q}: {:?}, want {want:?}", got[got.len() - 1]);
        assert_eq!(got.len(), index_at(&hours, want.t) + 1);
    };
    check(&m, q);
    for s in 1..=3 {
        m.on(ids[0], |m| m.replay_step(1));
        check(&m, q + s);
    }
    assert!(near(shown(&m, 1)[h], hours[h]), "the ended hour");
    // the follower's step button steps the replay it follows
    m.on(ids[0], |m| m.replay_step(1));
    check(&m, q + 4);
    m.on(ids[0], |m| m.exit_replay());
    assert!(m.cells()[..2].iter().all(|c| !c.replay.active));
    assert_eq!((shown(&m, 0).len(), shown(&m, 1).len()), (quarters.len(), hours.len()));

    // The hour chart leads: the quarters show up to its hour's end.
    let k = hours.len() - 10;
    m.on(ids[1], |m| m.cut_at(k));
    let last = index_at(&quarters, hours[k].t + 3 * QUARTER);
    assert_eq!(m.cells()[0].replay.lead, Some(ids[1]));
    assert_eq!((shown(&m, 0).len(), shown(&m, 0)[last]), (last + 1, quarters[last]));
    m.on(ids[1], |m| m.replay_step(1));
    assert_eq!((shown(&m, 0).len(), shown(&m, 0)[last + 4]), (last + 5, quarters[last + 4]));
    m.on(ids[1], |m| m.exit_replay());
    assert_eq!((shown(&m, 0).len(), shown(&m, 1).len()), (quarters.len(), hours.len()));
}

/// TestReplaySyncKeepsOtherMarketsAndLayout (the close tag is pressed in the
/// app's tests; here the lead flattens).
#[test]
fn another_market_keeps_out_and_a_hidden_chart_lets_go() {
    let (mut m, quarters, hours) = sync_model("3h");
    let ids = m.cell_ids();
    let eth = shown(&m, 2).len();
    let q = quarters.len() - 20;
    m.on(ids[0], |m| m.cut_at(q));
    assert!(!m.cells()[2].replay.active && shown(&m, 2).len() == eth);
    assert_eq!(m.cells()[1].replay.lead, Some(ids[0]));
    m.set_layout("");
    assert!(!m.cells()[1].replay.active && m.cells()[0].replay.active);
    m.set_layout("2h");
    let c = &m.cells()[1];
    assert!(c.replay.active && c.replay.lead == Some(ids[0]) && c.bars.is_empty(), "before its bars: {} shown", c.bars.len());
    m.on(ids[1], |m| bars_come(m, &hours));
    let h = index_at(&hours, quarters[q].t / HOUR * HOUR);
    let c = &m.cells()[1];
    assert_eq!((c.bars.len(), c.bars[h].t), (h + 1, hours[h].t));
    assert_eq!(c.replay.full.last(), hours.last());
    m.on(ids[0], |m| m.exit_replay());
    assert!(!m.cells()[1].replay.active && shown(&m, 1).len() == hours.len());
}

/// TestReplayKeepsAcrossTimeframes
#[test]
fn a_replay_goes_on_through_changes_of_timeframe() {
    let mut m = Model::test();
    let hours = fake_bars(1200, HOUR);
    let fours = bucketed(&hours, 4 * HOUR);
    let recent = &hours[hours.len() - 300..];
    let r = |m: &Model| m.c().unwrap().replay.clone();
    let bars = |m: &Model| m.c().unwrap().bars.clone();
    m.open("BTCUSDT", "4h");
    bars_come(&mut m, &fours);
    let k = fours.len() - 40;
    m.cut_at(k);
    m.replay_order(1);
    m.replay_step(1);
    let (pos, cash) = (r(&m).sim.positions[0].clone(), r(&m).sim.cash);
    assert!(pos.side == 1 && pos.entry == fours[k].c && r(&m).cut == k + 1);

    // 4 hours to 1 hour: nothing shown nor stepped to till the hours come.
    m.open("BTCUSDT", "1h");
    assert!(r(&m).active && bars(&m).is_empty());
    m.replay_step(1);
    m.set_replay_step("15m");
    assert!(bars(&m).is_empty() && r(&m).step.is_empty(), "stepped before the hours came");
    bars_come(&mut m, recent);
    let h = index_at(&hours, fours[k + 1].t + 3 * HOUR);
    assert_eq!((bars(&m).len(), *bars(&m).last().unwrap()), (h - (hours.len() - 300) + 1, hours[h]));
    assert!(r(&m).sim.positions[0] == pos && r(&m).sim.cash == cash && r(&m).sim.marks[""] == hours[h].c);

    // 1 hour to 4 hours, an hour into the next 4: that one forms from it.
    m.replay_step(1);
    let next = hours[h + 1];
    m.open("BTCUSDT", "4h");
    bars_come(&mut m, &fours);
    assert!(r(&m).active && r(&m).step == "1h" && r(&m).subbed());
    assert_eq!((bars(&m).len(), m.replay_at()), (k + 3, next.t));
    assert!(near(bars(&m)[k + 2], Bar { t: fours[k + 2].t, ..next }), "{:?}", bars(&m)[k + 2]);
    assert!(r(&m).sim.positions[0] == pos && r(&m).sim.marks[""] == next.c);
    m.replay_step(1);
    let formed = bars(&m)[k + 2];
    assert!(bars(&m).len() == k + 3 && formed.o == next.o && formed.c == hours[h + 2].c && formed.h == next.h.max(hours[h + 2].h));

    // To 1 hour and back before the hours come: the same time, formed alike.
    m.open("BTCUSDT", "1h");
    m.open("BTCUSDT", "4h");
    bars_come(&mut m, &fours);
    assert!(r(&m).active && bars(&m).len() == k + 3 && near(bars(&m)[k + 2], formed));

    // Its hours are the 1 hour chart's own size: it steps by that chart's.
    m.open("BTCUSDT", "1h");
    bars_come(&mut m, recent);
    assert!(r(&m).active && r(&m).step.is_empty() && !r(&m).stepping && !r(&m).subbed());
    assert_eq!(*bars(&m).last().unwrap(), hours[h + 2]);
    m.open("ETHUSDT", "1h");
    assert!(!r(&m).active && r(&m).full.is_empty() && !r(&m).restoring(), "another market kept the replay");
}

/// TestReplayTimeframeFromAnotherChart
#[test]
fn a_timeframe_another_chart_has_is_cut_at_once() {
    let mut m = Model::test();
    let hours = fake_bars(1200, HOUR);
    let fours = bucketed(&hours, 4 * HOUR);
    m.set_layout("2h");
    let ids = m.cell_ids();
    m.on(ids[1], |m| {
        m.open("BTCUSDT", "4h");
        bars_come(m, &fours);
    });
    m.c_mut().unwrap().bars = Arc::new(hours.clone());
    let h = index_at(&hours, fours[fours.len() - 30].t + 3 * HOUR);
    m.cut_at(h);
    m.open("BTCUSDT", "4h");
    let c = m.c().unwrap();
    assert!(c.replay.active && !c.replay.restoring());
    assert_eq!(c.bars.len(), fours.len() - 29);
    assert!(near(*c.bars.last().unwrap(), fours[fours.len() - 30]));
    let other = &m.cells()[1];
    assert_eq!((other.live().len(), other.live().last()), (fours.len(), fours.last()));
    assert_eq!((other.bars.len(), other.bars.last()), (c.bars.len(), c.bars.last()));
}

/// Four 15-minute bars to each of `bars`, making it exactly.
fn quarters_of(bars: &[Bar]) -> Vec<Bar> {
    let mut out = Vec::new();
    for b in bars {
        let step = (b.c - b.o) / 4.0;
        let path = [b.o, b.o + step, b.o + 2.0 * step, b.o + 3.0 * step, b.c];
        for i in 0..4 {
            let (o, c) = (path[i], path[i + 1]);
            let mut q = Bar { t: b.t + i as i64 * QUARTER, o, c, h: o.max(c), l: o.min(c), v: b.v / 4.0, ..*b };
            if i == 1 {
                q.h = b.h;
            }
            if i == 2 {
                q.l = b.l;
            }
            out.push(q);
        }
    }
    out
}

/// TestReplayStepsSmallerBars, the smaller bars handed in where Go's answers
/// their request.
#[test]
fn an_hour_forms_quarter_by_quarter() {
    let mut m = Model::test();
    let full = m.c().unwrap().bars.to_vec();
    let at = full.len() - 80;
    let mut sub = quarters_of(&full);
    let sell = full[at + 1].h * 1.01; // a quarter of the next hour spikes past it
    sub[4 * (at + 1) + 3].h = full[at + 1].h * 1.02;
    let r = |m: &Model| m.c().unwrap().replay.clone();
    let bars = |m: &Model| m.c().unwrap().bars.clone();
    m.cut_at(at);
    m.set_replay_step("15m");
    assert!(r(&m).stepping);
    m.start_sub_steps(sub[4 * at..].to_vec(), full[at].t);
    assert!(r(&m).subbed() && r(&m).step == "15m" && r(&m).cut == at && bars(&m).len() == at + 1);
    assert!(near(bars(&m)[at], Bar { t: full[at].t, ..full[at] }), "{:?} {:?}", bars(&m)[at], full[at]);
    let q = sub[4 * (at + 1)..4 * (at + 3)].to_vec(); // the next two hours'
    for n in 1..=3 {
        m.replay_step(1);
        let want = forming(&q[..n], full[at + 1].t);
        assert!(r(&m).cut == at + 1 && bars(&m).len() == at + 2 && near(bars(&m)[at + 1], want), "{n} quarters in: {:?}, want {want:?}", bars(&m)[at + 1]);
    }
    m.replay_step(-1);
    assert!(near(bars(&m)[at + 1], forming(&q[..2], full[at + 1].t)));

    m.replay_order(1);
    let p = r(&m).sim.positions[0].clone();
    assert!(p.side == 1 && p.entry == q[1].c && p.time == q[1].t, "bought inside the hour: {p:?}");
    let was = r(&m).sub_cut;
    assert!(!m.replay_step(-1) && r(&m).sub_cut == was, "stepped back before the buy");
    assert!(m.c_mut().unwrap().replay.sim.set_stop(p.id, false, sell, q[1].c));
    m.replay_step(1);
    assert!(r(&m).sim.trades.is_empty(), "sold before reaching {sell}");
    m.replay_step(1);
    let trades = r(&m).sim.trades.clone();
    assert!(trades.len() == 1 && trades[0].exit_time == q[3].t && trades[0].exit == q[3].o.max(sell), "{trades:?}");

    m.replay_step(1); // into the next hour
    assert!(r(&m).cut == at + 2 && bars(&m).len() == at + 3);
    assert!(near(bars(&m)[at + 1], Bar { t: full[at + 1].t, h: bars(&m)[at + 1].h, ..full[at + 1] }));
    assert!(near(bars(&m)[at + 2], q[4]));

    m.set_replay_step("");
    assert!(!r(&m).subbed() && r(&m).step.is_empty() && bars(&m).len() == at + 3 && near(bars(&m)[at + 2], full[at + 2]));
    m.replay_step(1);
    assert!(r(&m).cut == at + 3 && near(bars(&m)[at + 3], full[at + 3]));
    m.exit_replay();
    assert!(!r(&m).active && !r(&m).subbed() && r(&m).step.is_empty() && bars(&m).len() == full.len());
}

/// TestReplayStepsFallBack
#[test]
fn with_no_smaller_bars_the_replay_keeps_to_the_charts() {
    let mut m = Model::test();
    let n = m.c().unwrap().bars.len();
    m.cut_at(n - 50);
    let from = m.c().unwrap().bars.last().unwrap().t;
    m.set_replay_step("15m");
    m.start_sub_steps(Vec::new(), from);
    let r = &m.c().unwrap().replay;
    assert!(!r.subbed() && r.step.is_empty() && !r.stepping);
    assert!(m.replay_step(1) && m.c().unwrap().replay.cut == n - 49);
}

/// TestReplayTimeframeReachesBack, the older page handed in where Go's answers
/// the request.
#[test]
fn a_timeframe_switched_to_reaches_back() {
    let mut m = Model::test();
    let hours = fake_bars(1200, HOUR);
    let fours = bucketed(&hours, 4 * HOUR);
    let k = 50; // a thousand hours back
    let r = |m: &Model| m.c().unwrap().replay.clone();
    let bars = |m: &Model| m.c().unwrap().bars.clone();
    m.open("BTCUSDT", "4h");
    bars_come(&mut m, &fours);
    m.cut_at(k);
    m.open("BTCUSDT", "1h");
    bars_come(&mut m, &hours[hours.len() - 300..]);
    assert!(m.c().unwrap().older && bars(&m).is_empty() && r(&m).restoring(), "the page before was not asked for");
    m.replay_older_came(Ok(hours[..hours.len() - 300].to_vec()));
    let h = index_at(&hours, fours[k].t + 3 * HOUR);
    assert!(r(&m).active && r(&m).full.len() == hours.len() && r(&m).full[0] == hours[0], "{} bars", r(&m).full.len());
    assert_eq!((bars(&m).len(), bars(&m)[h]), (h + 1, hours[h]));
    let live = Bar { t: hours[hours.len() - 1].t + HOUR, o: 1.0, h: 2.0, l: 0.5, c: 1.5, ..Default::default() };
    let id = m.c().unwrap().share.unwrap();
    m.receive_bars(id, &[live], false);
    let full = r(&m).full;
    assert!(full.len() == hours.len() + 1 && full[0] == hours[0] && full[hours.len()] == live && bars(&m).len() == h + 1, "a live bar behind the cut: {}", full.len());

    m.open("BTCUSDT", "4h");
    bars_come(&mut m, &fours);
    m.cut_at(k);
    m.open("BTCUSDT", "1h");
    bars_come(&mut m, &hours[hours.len() - 300..]);
    m.replay_older_came(Ok(Vec::new()));
    assert!(!r(&m).active && !r(&m).restoring() && bars(&m).len() == 300, "no hours back that far: {} bars", bars(&m).len());
    let words = rb_lang::t("这个周期取不到回放到的那段 K 线，已退出回放");
    assert!(m.custom.notices.iter().any(|n| n.text == words), "{:?}", m.custom.notices);
}

/// TestPaperPositionsEachTheirOwn
#[test]
fn positions_each_have_their_own_stops() {
    let mut acct = new_paper_account(10000.0, 10.0);
    for side in [1, 1, -1] {
        assert!(acct.open("", side, 0.25, 100.0, 1), "no position on side {side}");
    }
    assert!(acct.positions.len() == 3 && acct.side("") == 0 && acct.positions[0].id != acct.positions[1].id, "{:?}", acct.positions);
    let (liq, falling) = acct.liquidation("");
    let held: f64 = acct.positions.iter().map(|p| p.qty).sum();
    assert!(falling && (acct.equity("", liq) - PAPER_MAINTENANCE * held * liq).abs() < 1e-6, "liquidation {liq} falling {falling}");
    let ids: Vec<i64> = acct.positions.iter().map(|p| p.id).collect();
    let (long1, long2, short) = (ids[0], ids[1], ids[2]);
    assert!(!acct.set_stop(long1, false, 99.0, 100.0) && !acct.set_stop(short, true, 98.0, 100.0), "a stop set where it would fill at once");
    assert!(acct.set_stop(long1, false, 104.0, 100.0) && acct.set_stop(short, true, 103.0, 100.0) && acct.set_stop(long2, true, 90.0, 100.0));
    acct.on_bar("", &Bar { t: 2, o: 100.0, h: 105.0, l: 99.5, c: 101.0, ..Default::default() });
    assert!(acct.trades.len() == 2 && acct.positions.len() == 1 && acct.positions[0].id == long2, "{acct:?}");
    let by = |why| acct.trades.iter().find(|t| t.why == why).unwrap();
    let (tp, sl) = (by(EXIT_TARGET), by(EXIT_STOP));
    assert!(tp.exit == 104.0 && tp.side == 1 && sl.exit == 103.0 && sl.side == -1 && tp.exit_time == 2, "{:?}", acct.trades);
    assert!(acct.set_stop(long2, true, 0.0, 101.0) && acct.positions[0].sl == 0.0, "stop not taken off");
}

/// TestPaperLegacyPositionLoads
#[test]
fn a_position_of_an_old_settings_file_loads() {
    let dir = std::env::temp_dir().join(format!("rustbar-paper-legacy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.json");
    let mut set = default_settings();
    set.paper.acct = new_paper_account(10000.0, 2.0);
    (set.paper.acct.seq, set.paper.acct.legacy_symbol, set.paper.acct.legacy_last) = (4, "BTCUSDT".into(), 101.0);
    save_settings(&file, &set, None).unwrap();
    let mut raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    raw["Paper"]["Acct"]["Pos"] = serde_json::json!({"Side": 1, "Qty": 2, "Entry": 100, "Time": 7, "SL": 90});
    std::fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
    let acct = load_settings(&file, None).paper.acct;
    let want = PaperPosition { id: 5, symbol: "BTCUSDT".into(), side: 1, qty: 2.0, entry: 100.0, time: 7, sl: 90.0, ..Default::default() };
    assert!(acct.positions == [want] && acct.legacy_pos == PaperPosition::default() && acct.marks["BTCUSDT"] == 101.0 && acct.legacy_symbol.is_empty(), "{acct:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// TestReplayOrderWithoutMargin
#[test]
fn an_order_without_margin_opens_nothing_and_says_so() {
    let mut m = Model::test();
    let n = m.c().unwrap().bars.len();
    m.cut_at(n - 40);
    m.replay_order(1);
    m.replay_order(-1);
    let sim = &m.c().unwrap().replay.sim;
    assert_eq!(sim.positions.len(), 1, "{:?}", sim.positions);
    let words = rb_lang::t("可用保证金不够，开不了新仓");
    assert!(m.custom.notices.iter().any(|n| n.text == words), "{:?}", m.custom.notices);
}
