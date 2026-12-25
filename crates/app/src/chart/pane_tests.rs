//! pane_test.go on the offline chart. There is no renderer, so where Go reads
//! pixels these read the painted shapes back, in the order they are drawn.
//! Go's fill seam, spreadTags and placeTags tests are in `rb_ui::canvas`.

use egui::{Color32, Pos2, Rect, Shape, pos2, vec2};
use rb_core::{Model, chart::TIME_H, indicator::Indicator, style::HexColor, view::ZOOM_PER_NOTCH};
use rb_lang::{t, tf};

use super::{PaneBox, layout};
use crate::testing::Harness;

/// Every vertex and filled rect painted, with its color, back to front.
fn painted(h: &Harness) -> Vec<(Color32, Rect)> {
    fn walk(s: &Shape, out: &mut Vec<(Color32, Rect)>) {
        let dot = |p: Pos2| Rect::from_min_max(p, p);
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            Shape::Mesh(m) => out.extend(m.vertices.iter().map(|v| (v.color, dot(v.pos)))),
            Shape::Rect(r) => out.push((r.fill, r.rect)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.kit.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// The chart with `keys` on it, after `set`.
fn with_indicators(keys: &[&str], set: impl FnOnce(&mut Model)) -> Harness {
    let mut m = Model::test();
    m.c_mut().unwrap().indicators.clear();
    for key in keys {
        m.add_indicator(key).unwrap();
    }
    set(&mut m);
    let mut h = Harness::with(m);
    h.run();
    h
}

fn panes(h: &Harness) -> Vec<PaneBox> {
    let c = h.app().m.active_cell();
    layout(&h.app().m, c.box_h - TIME_H).1
}

/// A pane on the screen.
fn pane_rect(h: &Harness, p: PaneBox) -> Rect {
    let plot = h.plot();
    Rect::from_min_size(pos2(plot.min.x, plot.min.y + p.y), vec2(plot.width(), p.h))
}

fn indicator(h: &Harness, n: usize) -> Indicator {
    h.app().m.active_cell().indicators[n].clone()
}

/// The x of bar `i` on the screen.
fn bar_x(h: &Harness, i: usize) -> f32 {
    h.app().charts.frame(h.app().m.active_id()).unwrap().x(i as i64)
}

/// Past a double click's time.
fn pause(h: &mut Harness) {
    h.kit.run_steps(40);
}

/// Pixels `step` apart between `from` and `to` that no `color` vertex reaches
/// within `near` of.
fn gaps(h: &Harness, color: Color32, area: Rect, step: f32, near: f32) -> usize {
    let xs: Vec<f32> = painted(h).into_iter().filter(|(c, r)| *c == color && area.contains(r.center())).map(|(_, r)| r.center().x).collect();
    let mut missing = 0;
    let mut x = area.min.x;
    while x < area.max.x {
        missing += usize::from(!xs.iter().any(|&v| (v - x).abs() <= near));
        x += step;
    }
    missing
}

fn hex(s: &str) -> HexColor {
    serde_json::from_value(serde_json::Value::String(s.into())).unwrap()
}

fn green(c: Color32) -> bool {
    let [r, g, b, _] = c.to_srgba_unmultiplied().map(i32::from);
    g - r > 25 && b - r > 20 && (g - b).abs() < 40
}

fn red(c: Color32) -> bool {
    let [r, g, b, _] = c.to_srgba_unmultiplied().map(i32::from);
    r - g > 25 && r - b > 25 && (g - b).abs() < 30
}

#[test]
fn bars_show_whatever_the_candles() {
    let h = with_indicators(&["macd", "vol"], |m| {
        let st = &mut m.set.chart;
        (st.up, st.down, st.border_up, st.background) = (hex("#ffffff"), hex("#000000"), hex("#000000"), hex("#ffffff"));
    });
    let shapes = painted(&h);
    let count = |area: Rect, f: fn(Color32) -> bool| shapes.iter().filter(|(c, r)| c.a() > 0 && area.contains_rect(*r) && f(*c)).count();
    for p in panes(&h) {
        let r = pane_rect(&h, p);
        let (g, rd) = (count(r.shrink2(vec2(0.0, 2.0)), green), count(r.shrink2(vec2(0.0, 2.0)), red));
        assert!(g >= 40 && rd >= 40, "pane {}: {g} green, {rd} red", p.idx);
    }
    let plot = h.plot();
    let under = Rect::from_min_max(pos2(plot.min.x, plot.min.y + plot.height() * 0.8), plot.max);
    assert!(count(under, green) >= 100, "the rising volume under the candles shows {}", count(under, green));
}

#[test]
fn pane_lines_are_over_their_bars() {
    let h = with_indicators(&["macd"], |_| {});
    let r = pane_rect(&h, panes(&h)[0]);
    let shapes = painted(&h);
    let inside: Vec<Color32> = shapes.iter().filter(|(_, x)| r.shrink(1.0).contains_rect(*x)).map(|(c, _)| *c).collect();
    let dif = Color32::from_rgb(0x29, 0x62, 0xff);
    let first_line = inside.iter().position(|&c| c == dif).expect("DIF is drawn");
    let last_bar = inside.iter().rposition(|&c| green(c) || red(c)).expect("the bars are drawn");
    assert!(last_bar < first_line, "bars at {last_bar} are drawn over DIF, from {first_line}");
}

#[test]
fn lines_show_in_a_crowded_chart() {
    let mut keys = vec!["ma"; 10];
    keys.push("stochrsi");
    let mut h = with_indicators(&keys, |m| {
        for (i, ind) in m.c_mut().unwrap().indicators.iter_mut().take(10).enumerate() {
            ind.params[0] = 3.0 + 7.0 * i as f64;
        }
    });
    h.kit.set_pixels_per_point(2.0);
    let c = h.app_mut().m.c_mut().unwrap();
    (c.view.spacing, c.view.offset) = (2.0, 0.0);
    h.run();
    let r = pane_rect(&h, *panes(&h).last().unwrap());
    let shown = Rect::from_min_max(pos2(r.min.x + 320.0, r.min.y), pos2(r.max.x - 10.0, r.max.y));
    for color in [Color32::from_rgb(0x29, 0x62, 0xff), Color32::from_rgb(0xff, 0x6d, 0x00)] {
        let missing = gaps(&h, color, shown, 0.5, 2.0);
        assert!(missing <= 60, "StochRSI's {color:?} is missing from {missing} columns");
    }
}

#[test]
fn a_panes_axis_scales_its_pane() {
    let mut h = with_indicators(&["macd", "rsi"], |_| {});
    let rel = |got: f64, want: f64| (got - want).abs() <= want.abs() * 1e-5;
    let (macd, rsi) = (indicator(&h, 0).id, indicator(&h, 1).id);
    let p = panes(&h)[0];
    let plot = h.plot();
    let (ax, y) = (plot.max.x + 30.0, plot.min.y + p.y + p.h / 2.0);
    let view = |h: &Harness, id| h.app().m.active_cell().pane_views[&id];
    h.hover_at(pos2(ax, y));
    assert_eq!(h.kit.output().platform_output.cursor_icon, egui::CursorIcon::ResizeVertical);
    let (shown, spacing) = (view(&h, macd).shown, h.app().m.active_cell().view.spacing);
    let rel_y = y - plot.min.y - p.y;
    let at = shown.at(rel_y, view(&h, macd).ax);
    h.wheel_at(pos2(ax, y), -1.0);
    let pv = view(&h, macd);
    assert!(pv.scale.manual && rel(pv.scale.hi - pv.scale.lo, (shown.hi - shown.lo) * f64::from(ZOOM_PER_NOTCH)), "a notch down: {pv:?} from {shown:?}");
    assert!(rel(pv.scale.at(rel_y, pv.ax), at), "the value under the pointer moved from {at} to {}", pv.scale.at(rel_y, pv.ax));
    assert_eq!((pv.shown.lo, pv.shown.hi), (pv.scale.lo, pv.scale.hi));
    let c = h.app().m.active_cell();
    assert!(!c.scale.manual && c.view.spacing == spacing && !view(&h, rsi).scale.manual, "the wheel scaled more than MACD");

    let span = pv.scale.hi - pv.scale.lo;
    pause(&mut h);
    h.drag(pos2(ax, y), pos2(ax, y + 60.0));
    let got = view(&h, macd).scale.hi - view(&h, macd).scale.lo;
    let want = span * (60.0 / f64::from(rb_core::view::AXIS_DRAG)).exp();
    assert!(rel(got, want), "dragging the axis 60 down: span {got}, want {want}");
    assert_eq!(h.app().m.active_cell().drag, rb_core::cell::DRAG_NONE);

    let (lo, off) = (view(&h, macd).scale.lo, h.app().m.active_cell().view.offset);
    let x = plot.min.x + 400.0;
    pause(&mut h);
    h.drag(pos2(x, y), pos2(x, y + 40.0));
    let c = h.app().m.active_cell();
    assert!(view(&h, macd).scale.lo > lo && !c.scale.manual && c.view.offset == off, "dragging the pane 40 down: lo {} was {lo}", view(&h, macd).scale.lo);

    pause(&mut h);
    h.double_click_at(pos2(ax, y));
    assert!(!view(&h, macd).scale.manual, "a double click on the axis left its prices by hand");
    pause(&mut h);
    h.wheel_at(pos2(ax, y), -1.0);
    assert!(view(&h, macd).scale.manual);
    pause(&mut h);
    h.double_click_at(pos2(x, y));
    assert!(!view(&h, macd).scale.manual, "a double click in the pane left its prices by hand");
}

#[test]
fn the_newest_values_are_labelled_on_their_axes() {
    let mut h = with_indicators(&["ma", "rsi"], |m| m.c_mut().unwrap().indicators[0].params[0] = 60.0);
    let n = h.app().m.active_cell().bars.len();
    let (ma, rsi) = (indicator(&h, 0), indicator(&h, 1));
    let labelled = |h: &Harness, ind: &Indicator| {
        let c = h.app().m.active_cell();
        let kind = rb_core::indicator::kind_of(&ind.kind).unwrap();
        let color = ind.colors.first().copied().filter(HexColor::is_set).unwrap_or_else(|| hex(&kind.plots[0].color));
        let color = crate::util::col(color.color());
        let v = c.series[&ind.id].at(0, n as i64 - 1);
        let y = match panes(h).iter().find(|p| c.indicators[p.idx].id == ind.id) {
            Some(p) => {
                let pv = c.pane_views[&ind.id];
                h.plot().min.y + p.y + pv.shown.y(v, pv.ax)
            }
            None => h.plot().min.y + c.shown.y(v, c.axis),
        };
        let at = pos2(h.plot().max.x + 3.0, y);
        h.kit.output().shapes.iter().any(|s| filled(&s.shape, color, at))
    };
    assert!(labelled(&h, &ma), "MA's label on the axis");
    assert!(labelled(&h, &rsi), "RSI's label on its axis");
    h.app_mut().m.set.chart.ind_values = false;
    h.run();
    assert!(!labelled(&h, &ma) && !labelled(&h, &rsi), "the labels stay with the setting off");
}

/// Whether a shape of `color` covers `at`.
fn filled(s: &Shape, color: Color32, at: Pos2) -> bool {
    match s {
        Shape::Vec(v) => v.iter().any(|s| filled(s, color, at)),
        Shape::Rect(r) => r.fill == color && r.rect.contains(at),
        Shape::Path(p) => p.fill == color && p.visual_bounding_rect().contains(at),
        Shape::Mesh(m) => m.indices.chunks(3).any(|t| {
            let v = [0, 1, 2].map(|i| m.vertices[t[i] as usize]);
            let side = |a: Pos2, b: Pos2| (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x);
            let d = [side(v[0].pos, v[1].pos), side(v[1].pos, v[2].pos), side(v[2].pos, v[0].pos)];
            v[0].color == color && (d.iter().all(|&d| d >= 0.0) || d.iter().all(|&d| d <= 0.0)) && d.iter().any(|&d| d != 0.0)
        }),
        _ => false,
    }
}

#[test]
fn an_offset_moves_what_the_legend_reads_and_what_the_prices_fit() {
    let mut h = with_indicators(&["ma"], |m| m.c_mut().unwrap().indicators[0].offset = 3.0);
    let n = h.app().m.active_cell().bars.len() as i64;
    let ind = indicator(&h, 0);
    let text = |h: &Harness, i: i64| {
        let c = h.app().m.active_cell();
        let v = c.series[&ind.id].at(0, i);
        rb_core::chart::format_price(v, h.app().m.chart_decimals(v.abs()))
    };
    let painted = h.painted();
    let reads = |s: String| h.has_text(&s) || painted.contains(&s);
    assert!(reads(text(&h, n - 4)), "the legend does not read the value three bars back: {}", text(&h, n - 4));
    assert!(!reads(text(&h, n - 1)));
    let name = format!("MA 5 {}", tf!("偏移 %s", "3"));
    assert!(h.has_text(&name), "the legend does not name the offset");

    let f = h.app().charts.frame(h.app().m.active_id()).unwrap();
    let (from, to) = (f.from, f.to);
    h.app_mut().m.c_mut().unwrap().indicators[0].offset = 40.0;
    let range = |h: &Harness, a: i64, b: i64| {
        let s = &h.app().m.active_cell().series[&ind.id];
        (a..=b).map(|i| s.at(0, i)).filter(|v| v.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let want = range(&h, from as i64 - 40, to as i64 - 40);
    assert_ne!(want, range(&h, from as i64, to as i64), "the test cannot tell an offset from none");
    let got = crate::indicators::overlay_range(h.app_mut(), from, to, f64::INFINITY, f64::NEG_INFINITY, false);
    assert_eq!(got, want);
}

#[test]
fn the_settings_pick_the_source_and_the_offset() {
    let mut h = with_indicators(&["ma"], |_| {});
    h.hover("MA 5");
    h.click(&t("指标设置"));
    h.click(&tf!("%s 源", "MA"));
    h.click(&t("最高价"));
    let field = h.rect(&tf!("%s 偏移", "MA"));
    h.click_at(pos2(field.min.x + 30.0, field.center().y));
    h.key_with(egui::Modifiers::COMMAND, egui::Key::A);
    h.type_text("3");
    h.click(&t("确认"));
    let ind = indicator(&h, 0);
    assert_eq!((ind.source.as_str(), ind.offset), ("high", 3.0));
    let name = format!("MA 5 {} {}", t("最高价"), tf!("偏移 %s", "3"));
    assert!(h.has_text(&name), "the legend does not read {name}");
    let c = h.app().m.active_cell();
    let want = c.bars[5..=9].iter().map(|b| b.h).sum::<f64>() / 5.0;
    let got = c.series[&ind.id].at(0, 9);
    assert!((got - want).abs() < 1e-9, "MA of the highs: {got}, want {want}");
}

#[test]
fn an_indicators_label_clears_the_last_price() {
    let magenta = Color32::from_rgb(255, 0, 255);
    let h = with_indicators(&["ma"], |m| {
        let ind = &mut m.c_mut().unwrap().indicators[0];
        ind.params = vec![1.0];
        ind.colors = vec![hex("#ff00ff")];
    });
    let c = h.app().m.active_cell();
    let last = c.bars.last().unwrap().c;
    let (plot, last_y) = (h.plot(), h.plot().min.y + c.shown.y(last, c.axis));
    let label = painted(&h).into_iter().filter(|(c, r)| *c == magenta && r.min.x >= plot.max.x - 0.5).fold(Rect::NOTHING, |a, (_, r)| a.union(r));
    assert!(label.height() >= 18.0 && label.width() > 50.0, "the label shows whole: {label:?}");
    // the last price's own label, with its countdown, is left clear
    assert!(label.min.y >= last_y + 9.0 || label.max.y <= last_y - 9.0, "{label:?} under the price's at {last_y}");
}

#[test]
fn zooming_out_shows_thousands_of_bars_and_asks_for_more() {
    let mut m = Model::test();
    let c = m.c_mut().unwrap();
    c.bars = rb_core::model::fake_bars(4000, 3_600_000).into();
    c.at_start = false;
    let mut h = Harness::with(m);
    let at = h.plot().min + vec2(h.plot().width() / 2.0, 120.0);
    for _ in 0..40 {
        h.wheel_at(at, 1.0 * -1.0);
    }
    std::thread::sleep(std::time::Duration::from_millis(400)); // the glide runs out
    h.run();
    let f = h.app().charts.frame(h.app().m.active_id()).unwrap();
    assert!(f.to - f.from + 1 >= 2200, "zoomed out fully shows {} bars at {}", f.to - f.from + 1, f.view.spacing);
    let c = h.app_mut().m.c_mut().unwrap();
    c.bars = rb_core::model::fake_bars(1000, 3_600_000).into();
    c.older = false;
    h.app_mut().m.history_changed();
    h.run();
    assert!(h.app().m.active_cell().older, "a zoomed out chart did not ask for older bars");
}

#[test]
fn turnover_is_found_and_added_as_its_own_pane() {
    let mut h = with_indicators(&[], |_| {});
    h.click(&t("指标"));
    h.app_mut().m.ind.query = "成交额".into();
    h.run();
    let row = rb_lang::tf!("添加 %s", "AMO");
    h.click(&row);
    h.key(egui::Key::Escape);
    let kinds: Vec<String> = h.app().m.active_cell().indicators.iter().map(|i| i.kind.clone()).collect();
    assert_eq!(kinds, ["amo"]);
    assert!(h.has_text("AMO 20"), "no AMO legend");
    let n = h.app().m.active_cell().bars.len() - 10;
    let at = pos2(bar_x(&h, n), h.plot().min.y + 100.0);
    h.hover_at(at);
    let c = h.app().m.active_cell();
    let b = c.bars[n];
    let got = c.series[&c.indicators[0].id].at(0, n as i64);
    assert!((got - b.v * (b.h + b.l + b.c) / 3.0).abs() <= got.abs() * 1e-12);
    let want = rb_core::chart::format_volume(got);
    assert!(h.has_text(&want) || h.painted().iter().any(|s| s.contains(&want)), "the legend does not read {want}: {:?}", h.painted());
}
