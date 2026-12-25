//! replay_trade_test.go and replay_positions_test.go by the window: the paper
//! account's replay bar, tags and report.

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Shape, pos2, vec2};
use rb_core::{
    Model,
    paper::{EXIT_MANUAL, EXIT_STOP, EXIT_TARGET, PaperTrade},
    paper_chart::PaperPart,
    replay_trade::format_compact_signed_usd,
    settings::load_settings,
};
use rb_lang::{t, tf};
use rb_market::Bar;

use crate::testing::Harness;

const HOUR: i64 = 3_600_000;

fn model() -> Model {
    let mut m = Model::test();
    m.set.draw_tools = false;
    m
}

/// Starts the replay at bar `at`, by the replay button and a click on the bar.
fn replay_at(h: &mut Harness, at: usize) {
    h.click(&t("回放"));
    let x = h.app().charts.frame(h.app().m.active_id()).unwrap().x(at as i64);
    let y = h.plot().min.y + 200.0;
    h.click_at(pos2(x, y));
    let r = &h.app().m.active_cell().replay;
    assert!(r.active && r.cut == at, "replay at {}, active {}", r.cut, r.active);
}

/// How many vertices and rects of `color`'s hue are painted within `area`.
fn inked(h: &Harness, color: Color32, area: Rect) -> usize {
    fn walk(s: &Shape, f: &mut dyn FnMut(Color32, Pos2)) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, f)),
            Shape::Mesh(m) => m.vertices.iter().for_each(|v| f(v.color, v.pos)),
            Shape::Rect(r) => {
                f(r.fill, r.rect.left_center());
                f(r.stroke.color, r.rect.right_center());
            }
            _ => {}
        }
    }
    let hue = |c: Color32| {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        let [wr, wg, wb, _] = color.to_srgba_unmultiplied();
        a > 60 && (i32::from(r) - i32::from(wr)).abs() + (i32::from(g) - i32::from(wg)).abs() + (i32::from(b) - i32::from(wb)).abs() < 40
    };
    let mut n = 0;
    for s in &h.kit.output().shapes {
        walk(&s.shape, &mut |c, p| n += usize::from(hue(c) && area.contains(p)));
    }
    n
}

fn says(h: &Harness, want: &str) -> bool {
    h.has_text(want) || h.painted().iter().any(|s| s.contains(want))
}

/// TestReplayPaperTradingUI, up to its English part.
#[test]
fn replay_paper_trading_by_the_window() {
    let mut h = Harness::with(model());
    let k = crate::chart::palette(h.app());
    let (up, down) = (crate::util::col(k.up), crate::util::col(k.down));
    let at = h.app().m.active_cell().bars.len() - 80;
    replay_at(&mut h, at);
    assert!(h.has_text(&tf!("模拟 %s", "$10,000")));
    // flatten is off while flat
    h.click(&t("全部平仓"));
    let sim = |h: &Harness| h.app().m.active_cell().replay.sim.clone();
    let bar = |h: &Harness| *h.app().m.active_cell().bars.last().unwrap();
    assert!(sim(&h).trades.is_empty() && sim(&h).positions.is_empty());

    let entry = bar(&h);
    h.click(&t("买入"));
    let p = sim(&h).positions[0].clone();
    assert!(p.side == 1 && p.entry == entry.c && p.time == entry.t, "{p:?}");
    for _ in 0..10 {
        h.click(&t("步进"));
    }
    assert_eq!(h.app().m.active_cell().replay.cut, at + 10);
    h.hover_at(pos2(1319.0, 819.0));

    // the open position's dashed entry line and its tag, in the up color
    let line_at = |h: &Harness, price: f64| {
        let c = h.app().m.active_cell();
        h.plot().min.y + c.shown.y(price, c.axis)
    };
    let plot = h.plot();
    let y = line_at(&h, entry.c);
    let line = Rect::from_min_max(pos2(plot.min.x + 4.0, y - 2.0), pos2(plot.max.x - 4.0, y + 3.0));
    assert!(inked(&h, up, line) >= 100, "the entry line: {}", inked(&h, up, line));
    let tag = Rect::from_min_max(pos2(plot.max.x - 260.0, y - 16.0), pos2(plot.max.x - 4.0, y + 16.0));
    assert!(inked(&h, up, tag) > inked(&h, up, tag.translate(vec2(-300.0, 0.0))), "the position's tag");

    let exit = bar(&h);
    h.click(&t("全部平仓"));
    let s = sim(&h);
    assert!(s.positions.is_empty() && s.trades.len() == 1);
    let first = s.trades[0].clone();
    assert!(first.entry == entry.c && first.exit == exit.c && first.entry_time == entry.t && first.exit_time == exit.t, "{first:?}");
    let pill = tf!("%s (%d笔)", format_compact_signed_usd(s.cash - 10000.0), 1);
    assert!(says(&h, &pill), "no {pill}: {:?}", h.painted());

    h.click(&t("步进"));
    h.click(&t("步进"));
    let short = bar(&h);
    h.click(&t("卖出"));
    assert!(sim(&h).positions[0].side == -1 && sim(&h).positions[0].entry == short.c);
    for _ in 0..12 {
        h.click(&t("步进"));
    }
    h.hover_at(pos2(1319.0, 819.0));
    let y = line_at(&h, short.c);
    let line = Rect::from_min_max(pos2(plot.min.x + 4.0, y - 2.0), pos2(plot.max.x - 4.0, y + 3.0));
    assert!(inked(&h, down, line) >= 100, "the short's entry line: {}", inked(&h, down, line));

    // the replay bar fits the plot, wide and narrow, the tools shown or not
    let size = h.kit.ctx.content_rect().size();
    for (w, tools) in [(1320.0, false), (1320.0, true), (960.0, false), (960.0, true)] {
        h.app_mut().m.set.draw_tools = tools;
        h.kit.set_size(vec2(w, 820.0));
        h.run();
        h.run();
        let plot = h.plot();
        for name in ["买入", "卖出", "全部平仓", "回放统计", "退出回放"] {
            let r = h.rect(&t(name));
            assert!(r.width() > 0.0 && r.min.x >= plot.min.x - 1.0 && r.max.x <= plot.max.x + 1.0, "{w} tools={tools}: {name} at {r:?} outside {plot:?}");
        }
    }
    h.app_mut().m.set.draw_tools = false;
    h.kit.set_size(size);
    h.run();
    h.run();

    h.click(&t("全部平仓"));
    assert_eq!(sim(&h).trades.len(), 2);
    h.click(&t("回放统计"));
    let c = h.app().m.active_cell();
    for want in ["回放交易统计", "模拟权益", "净盈亏", "胜率", "盈亏比", "最大回撤", "成交笔数", "资金曲线", "成交记录", "重置模拟账户"] {
        assert!(says(&h, &t(want)), "the report lacks {want}");
    }
    for price in [first.entry, first.exit] {
        let words = crate::util::comma_price(&h.app().m, &c.symbol, price);
        assert!(says(&h, &words), "the report lacks {words}");
    }
    // the equity curve, painted in the account's color
    let st = sim(&h).stats("", c.bars.last().unwrap().c);
    let color = if st.net_pnl < 0.0 { down } else { up };
    let all = Rect::EVERYTHING;
    let before = inked(&h, color, all);
    h.click(&t("重置模拟账户"));
    let s = sim(&h);
    assert!(s.trades.is_empty() && s.positions.is_empty() && s.cash == 10000.0, "{s:?}");
    assert!(before > inked(&h, color, all), "the equity curve's ink");
    assert!(says(&h, &t("回放时点「买入」或「卖出」即可记录模拟成交")));
    h.click(&t("关闭"));
    assert!(!says(&h, &t("成交记录")), "the report stayed open");
    h.click(&t("买入"));
    h.click(&t("退出回放"));
    let r = &h.app().m.active_cell().replay;
    assert!(!r.active && r.sim.positions.is_empty());
}

/// TestReplayPaperTradingUI's English part.
#[test]
fn replay_trading_shows_no_chinese_in_english() {
    let _lang = rb_lang::scoped("en");
    let mut h = Harness::with(model());
    let clean = |h: &mut Harness, at: &str| {
        h.run();
        for s in h.painted() {
            assert!(!s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "English {at} showed {s:?}");
        }
    };
    let at = h.app().m.active_cell().bars.len() - 60;
    replay_at(&mut h, at);
    clean(&mut h, "replay flat");
    h.click("Buy");
    h.click("Step forward");
    h.click("Step forward");
    clean(&mut h, "replay long");
    h.click("Close all");
    h.click("Sell");
    h.click("Step forward");
    clean(&mut h, "replay short");
    h.kit.set_size(vec2(960.0, 820.0));
    h.app_mut().m.set.draw_tools = true;
    h.run();
    h.run();
    let plot = h.plot();
    for name in ["Buy", "Sell", "Close all", "Exit replay"] {
        let r = h.rect(name);
        assert!(r.min.x >= plot.min.x - 1.0 && r.max.x <= plot.max.x + 1.0, "{name} at {r:?} outside {plot:?}");
    }
    h.click("Close all");
    h.click(&t("回放统计"));
    clean(&mut h, "report");
    h.click("Reset account");
    clean(&mut h, "empty report");
}

/// TestPaperReportListsManyTrades (#162).
#[test]
fn a_report_of_thousands_of_trades_makes_only_the_rows_that_show() {
    let mut h = Harness::with(model());
    let at = h.app().m.active_cell().bars.len() - 80;
    replay_at(&mut h, at);
    const N: i64 = 5000;
    let sim = &mut h.app_mut().m.c_mut().unwrap().replay.sim;
    sim.trades = (1..=N).map(|id| PaperTrade { id, side: 1, qty: 1.0, entry: 100.0, exit: 101.0, pnl: 1.0, return_pct: 1.0, ..Default::default() }).collect();
    h.click(&t("回放统计"));
    h.run();
    let sides = |h: &Harness| h.painted().iter().filter(|s| **s == t("多")).count();
    let middle = h.kit.ctx.content_rect().center();
    let wheel = |h: &mut Harness, by: f32| {
        h.kit.hover_at(middle);
        h.kit.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, by), modifiers: egui::Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown });
        h.kit.run_steps(30);
    };
    wheel(&mut h, -600.0);
    assert!((1..=100).contains(&sides(&h)), "{} trade rows made of {N}", sides(&h));
    wheel(&mut h, -1e6);
    let shown = h.painted();
    assert!(shown.contains(&N.to_string()) && shown.contains(&(N - 1).to_string()), "the last trades are not shown: {shown:?}");
    assert!(sides(&h) <= 100);
}

/// Hourly bars drifting around 100, flat at 100 from the bar cut at on, but
/// for a spike to 115 three bars after it.
fn bars_at_100(n: usize, cut: usize) -> Vec<Bar> {
    let end = 1_000_000_000 / HOUR * HOUR;
    let mut prev = 100.0;
    let mut bars: Vec<Bar> = (0..n)
        .map(|i| {
            let c = if i + 1 >= cut { 100.0 } else { 100.0 + 3.0 * (i as f64 / 7.0).sin() };
            let b = Bar { t: end - (n - 1 - i) as i64 * HOUR, o: prev, c, h: f64::max(prev, c) + 0.2, l: f64::min(prev, c) - 0.2, v: 1000.0, ..Default::default() };
            prev = c;
            b
        })
        .collect();
    bars[cut + 3].h = 115.0;
    bars
}

/// The middle of a part of a position's tag on the screen.
fn part(h: &Harness, id: i64, part: PaperPart) -> Pos2 {
    let hits = &h.app().m.active_cell().paper_hits;
    let hit = hits.iter().find(|x| x.id == id && x.part == part).unwrap_or_else(|| panic!("no {part:?} of {id}: {hits:?}"));
    h.plot().min + vec2(hit.r.x + hit.r.w / 2.0, hit.r.y + hit.r.h / 2.0)
}

/// TestReplayManyPositionsDragStops
#[test]
fn many_positions_each_drag_their_own_stops() {
    let n = 600;
    let cut = n - 80;
    let mut m = model();
    m.c_mut().unwrap().bars = Arc::new(bars_at_100(n, cut));
    m.set.paper.size = 0.25;
    let mut h = Harness::with(m);
    replay_at(&mut h, cut);
    let sim = |h: &Harness| h.app().m.active_cell().replay.sim.clone();
    h.click(&t("买入"));
    h.click(&t("步进"));
    h.click(&t("买入"));
    h.click(&t("卖出"));
    let p = sim(&h).positions;
    assert_eq!(p.len(), 3, "{p:?}");
    let (long1, long2, short) = (p[0].clone(), p[1].clone(), p[2].clone());
    let bars = h.app().m.active_cell().replay.full.clone();
    assert!(long1.side == 1 && long2.side == 1 && short.side == -1 && long1.time == bars[cut].t && long2.time == bars[cut + 1].t, "{p:?}");
    let want = tf!("%d笔持仓 %s", 3, format_compact_signed_usd(sim(&h).unrealized("", 100.0)));
    assert!(says(&h, &want), "no {want}: {:?}", h.painted());
    h.hover_at(pos2(1319.0, 819.0));
    for p in &p {
        for what in [PaperPart::Tp, PaperPart::Sl, PaperPart::Close] {
            part(&h, p.id, what);
        }
    }
    let (a, b) = (part(&h, long1.id, PaperPart::Close), part(&h, short.id, PaperPart::Close));
    assert!((a.y - b.y).abs() >= rb_core::paper_chart::TAG_H, "tags at {a:?} and {b:?} overlap");
    let y_of = |h: &Harness, price: f64| {
        let c = h.app().m.active_cell();
        h.plot().min.y + c.shown.y(price, c.axis)
    };
    let drag = |h: &mut Harness, from: Pos2, price: f64| {
        let to = pos2(from.x - 40.0, y_of(h, price));
        h.kit.hover_at(from);
        h.kit.step();
        h.drag(from, to);
        assert_eq!(h.app().m.active_cell().drag, rb_core::cell::DRAG_NONE);
    };
    let near = |got: f64, want: f64| (got - want).abs() < 0.05;
    let held = |h: &Harness, id| sim(h).position(id).unwrap().clone();

    let from = part(&h, long1.id, PaperPart::Tp);
    drag(&mut h, from, 102.0);
    assert!(near(held(&h, long1.id).tp, 102.0), "take-profit {}", held(&h, long1.id).tp);
    let from = part(&h, short.id, PaperPart::Sl);
    drag(&mut h, from, 102.5);
    let from = part(&h, long1.id, PaperPart::Sl);
    drag(&mut h, from, 98.0);
    assert!(near(held(&h, short.id).sl, 102.5) && near(held(&h, long1.id).sl, 98.0), "{:?}", sim(&h).positions);
    let from = part(&h, long1.id, PaperPart::Tp);
    drag(&mut h, from, 101.5);
    assert!(near(held(&h, long1.id).tp, 101.5), "take-profit moved to {}", held(&h, long1.id).tp);
    // a long's take-profit under the price is not set
    assert!(!says(&h, &t("止损要在亏损一侧，止盈要在盈利一侧")));
    let from = part(&h, long2.id, PaperPart::Tp);
    drag(&mut h, from, 98.5);
    let words = t("止损要在亏损一侧，止盈要在盈利一侧");
    assert!(held(&h, long2.id).tp == 0.0 && says(&h, &words), "{:?}", h.painted());

    // × on a stop-loss takes it off; × on a position closes it
    let at = part(&h, long1.id, PaperPart::ClearSl);
    h.click_at(at);
    assert!(held(&h, long1.id).sl == 0.0 && held(&h, long1.id).tp != 0.0, "{:?}", held(&h, long1.id));
    let at = part(&h, long2.id, PaperPart::Close);
    h.click_at(at);
    let s = sim(&h);
    assert!(s.position(long2.id).is_none() && s.trades.len() == 1 && s.trades[0].exit == 100.0 && s.trades[0].why == EXIT_MANUAL, "{s:?}");

    // the spike reaches the long's take-profit and the short's stop-loss
    h.click(&t("步进"));
    assert_eq!(sim(&h).trades.len(), 1, "closed by a flat bar");
    h.click(&t("步进"));
    let spike = *h.app().m.active_cell().bars.last().unwrap();
    let s = sim(&h);
    assert!(spike.h == 115.0 && s.positions.is_empty() && s.trades.len() == 3, "after {spike:?}: {s:?}");
    for tr in &s.trades[1..] {
        let (why, price) = if tr.side > 0 { (EXIT_TARGET, 101.5) } else { (EXIT_STOP, 102.5) };
        assert!(tr.why == why && near(tr.exit, price) && tr.exit_time == spike.t, "{tr:?}");
    }

    h.click(&t("买入"));
    h.click(&t("卖出"));
    h.click(&t("全部平仓"));
    let s = sim(&h);
    assert!(s.positions.is_empty() && s.trades.len() == 5, "{s:?}");
}

/// TestPaperLiveTagStops
#[test]
fn a_live_positions_tag_sets_its_stop_and_closes_it() {
    let dir = std::env::temp_dir().join(format!("rustbar-paper-tag-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut m = model();
    m.file = dir.join("settings.json");
    m.set.paper.on = true;
    let file = m.file.clone();
    let mut h = Harness::with(m);
    h.click(&t("买入"));
    let acct = |h: &Harness| h.app().m.set.paper.acct.clone();
    let id = acct(&h).positions[0].id;
    h.hover_at(pos2(1319.0, 819.0));
    let price = h.app().m.live_price().unwrap();
    let from = part(&h, id, PaperPart::Sl);
    let c = h.app().m.active_cell();
    let to = pos2(from.x, h.plot().min.y + c.shown.y(price * 0.99, c.axis));
    h.kit.hover_at(from);
    h.kit.step();
    h.drag(from, to);
    let sl = acct(&h).positions[0].sl;
    assert!(sl > 0.0 && sl < price && (sl - price * 0.99).abs() <= price * 0.002, "stop-loss {sl}, want about {}", price * 0.99);
    let kept = load_settings(&file, None).paper.acct;
    assert!(kept.positions.len() == 1 && kept.positions[0].sl == sl, "kept {:?}", kept.positions);
    let at = part(&h, id, PaperPart::Close);
    h.click_at(at);
    assert!(acct(&h).positions.is_empty() && acct(&h).trades.len() == 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// TestReplaySyncEnglish: the charts following a replay read in English.
#[test]
fn a_synced_replay_shows_no_chinese_in_english() {
    let _lang = rb_lang::scoped("en");
    let mut h = Harness::with(model());
    h.app_mut().m.set_layout("2h");
    let bars = h.app().m.cells()[0].bars.clone();
    let id = h.app().m.cell_ids()[1];
    let c = h.app_mut().m.cell_mut(id).unwrap();
    (c.bars, c.loading) = (bars, false);
    h.app_mut().m.set_active(0);
    h.run();
    let at = h.app().m.cells()[0].bars.len() - 30; // in sight in half the width
    h.click(&t("回放"));
    let frame = h.app().charts.frame(h.app().m.active_id()).unwrap();
    let p = pos2(frame.x(at as i64), frame.plot.min.y + 200.0);
    h.click_at(p);
    assert!(h.app().m.cells()[0].replay.active, "no replay");
    assert!(h.has("Exit synced replay"), "no follow bar: {:?}", h.painted());
    for s in h.painted() {
        assert!(!s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "Chinese in English: {s:?}");
    }
}
