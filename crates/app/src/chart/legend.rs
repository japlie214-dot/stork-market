//! The legend over the candles: the market's name and the bar under the
//! crosshair read out, else the newest; the status line settings pick the
//! parts. The indicators' rows under it are theirs.

use egui::{Color32, Rect, Ui, UiBuilder, pos2, text::LayoutJob, vec2};
use rb_core::{chart, geom};
use rb_lang::{t, tf};
use rb_market as market;
use rb_ui::kit::text;

use crate::{app::App, chartkinds, util};

fn add(job: &mut LayoutJob, words: &str, size: f32, weight: u16, color: Color32) {
    job.append(words, 0.0, egui::TextFormat { font_id: text::font(size, weight), color, valign: egui::Align::Max, ..Default::default() });
}

/// The title's and the values' rows for bar `i`.
pub fn rows(app: &mut App, i: i64) -> (LayoutJob, LayoutJob) {
    let (mut title, mut values) = (LayoutJob::default(), LayoutJob::default());
    let st = app.m.set.chart.clone();
    let k = super::palette(app);
    let (bars, brick) = app.m.display_bars();
    if bars.is_empty() {
        return (title, values);
    }
    let i = if i < 0 || i as usize >= bars.len() { bars.len() - 1 } else { i as usize };
    let b = bars[i];
    let Some(c) = app.m.c() else { return (title, values) };
    let (sym, interval, funding, funding_of) = (c.symbol.clone(), c.interval.clone(), c.funding, c.funding_of.clone());
    let m = &app.m;
    let d = m.chart_decimals(bars[bars.len() - 1].c);
    let (base, quote) = m.names(&sym);
    let (text_color, muted) = (util::col(k.text), util::col(k.muted));
    if st.title {
        let iv = chart::interval_of(&interval).map(|i| i.name()).unwrap_or_default();
        add(&mut title, &base, 14.0, 600, text_color);
        if market::is_perp(&sym) {
            // BTC/USDT, then 永续 and the funding
            add(&mut title, &rb_core::app::suffix(&quote), 14.0, 600, text_color);
            add(&mut title, &format!(" {}", m.perp_kind(&sym)), 12.0, 400, muted);
        } else if !market::is_listed(&sym) {
            // a pair reads as one name: BTC/USDT
            add(&mut title, &m.after(&sym), 14.0, 600, text_color);
        } else {
            add(&mut title, &m.after(&sym), 12.0, 400, muted);
        }
        let rth = if m.rth() { " · RTH" } else { "" };
        add(&mut title, &format!("  ·  {iv}  ·  {}{rth}", m.venue(&sym)), 12.0, 400, muted);
        if market::is_perp(&sym) && funding_of == sym {
            let left = (funding.next - m.now()).max(0) / 1000;
            let words = tf!(
                "  ·  标记 %s  ·  资金费率 %+.4f%%  %02d:%02d:%02d",
                util::price_text(m, &sym, funding.mark),
                funding.rate * 100.0,
                left / 3600,
                left / 60 % 60,
                left % 60
            );
            add(&mut title, &(words + &rb_core::derivs::funding_text(&funding)), 12.0, 400, muted);
        }
        if st.kind == "renko" && brick > 0.0 {
            add(&mut title, &format!("  ·  {} {}", t("砖形图"), chart::format_price(brick, d)), 12.0, 400, muted);
        }
        if st.kind == "footprint" {
            let hint = m.fp_hint();
            if !hint.is_empty() {
                add(&mut title, &format!("  ·  {hint}"), 12.0, 400, muted);
            }
        }
    }
    let ink = chartkinds::ink(&k, &st, chartkinds::rising(&st, &bars, i));
    if st.values {
        for (name, v) in [("开", b.o), ("高", b.h), ("低", b.l), ("收", b.c)] {
            add(&mut values, &format!("{} ", t(name)), 12.0, 400, muted);
            add(&mut values, &format!("{}    ", chart::format_price(v, d)), 12.0, 400, ink);
        }
    }
    if st.change {
        let prev = if i > 0 { bars[i - 1].c } else { b.o };
        let diff = b.c - prev;
        let pct = if prev != 0.0 { diff / prev * 100.0 } else { 0.0 };
        let words = format!("{} ({pct:+.2}%)    ", chart::format_signed(diff, d));
        add(&mut values, &words, 12.0, 400, util::col(k.mv(diff)));
    }
    if st.volume_value && rb_core::app::has_volume(&sym) {
        add(&mut values, &format!("{} ", t("量")), 12.0, 400, muted);
        add(&mut values, &format!("{} {}", chart::format_volume(b.v), app.m.volume_unit(&sym)), 12.0, 400, text_color);
    }
    (title, values)
}

/// Draws the legend at the chart's top left and notes how far it reaches.
pub fn show(app: &mut App, ui: &mut Ui) {
    let rect = ui.max_rect();
    let Some(c) = app.m.c() else { return };
    let (i, plot_w) = (c.hovered_bar, c.plot_w);
    let (title, values) = rows(app, i);
    let area = Rect::from_min_max(rect.min + vec2(10.0, 8.0), pos2(rect.min.x + plot_w.max(10.0), rect.max.y));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt("legend").layout(egui::Layout::top_down(egui::Align::Min)));
    child.spacing_mut().item_spacing = vec2(6.0, 2.0);
    let logo = app.m.set.chart.logo.then(|| app.m.c().map(|c| c.symbol.clone())).flatten();
    for (job, logo) in [(title, logo), (values, None)] {
        if !job.text.is_empty() {
            child.horizontal(|ui| {
                ui.add_space(4.0);
                if let Some(sym) = logo {
                    let (r, seen) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
                    seen.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("logo {sym}")));
                    crate::symicon::paint(app, ui, r.center(), 20.0, &sym);
                }
                ui.add(egui::Label::new(job).truncate());
            });
        }
    }
    crate::compare::legend_rows(app, &mut child, i);
    crate::indicators::legend_rows(app, &mut child, i);
    fold(app, &mut child);
    let used = child.min_rect();
    if let Some(c) = app.m.c_mut() {
        c.legend_box = geom::Rect::new(used.min.x - rect.min.x, used.min.y - rect.min.y, used.width(), used.height());
    }
}

/// Where an indicator's row was, to know the pointer is on it.
fn row_id(id: i64) -> egui::Id {
    egui::Id::new(("legend-row", id))
}

/// Whether the pointer is on indicator `id`'s row, whose buttons then show.
/// Asked inside the row, before the buttons.
pub fn over_row(ui: &mut Ui, id: i64) -> bool {
    ui.set_min_width(30.0); // a row without name and values is still found
    let top = ui.max_rect().min;
    let last: Option<Rect> = ui.data(|d| d.get_temp(row_id(id)));
    // a row moved away from where it was leaves its buttons behind
    last.is_some_and(|r| r.min == top && ui.rect_contains_pointer(r))
}

/// Notes how far indicator `id`'s row reached.
pub fn keep_row(ui: &mut Ui, id: i64) {
    let r = Rect::from_min_max(ui.max_rect().min, ui.min_rect().max);
    ui.data_mut(|d| d.insert_temp(row_id(id), r));
}

/// Cut to `n` characters: a script's words would push the row's buttons off
/// the chart.
pub fn shorten(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.into(),
    }
}

/// Under the rows of the indicators over the candles, folds them away to
/// leave the candles room, and opens them again; folded, it says how many
/// there are.
fn fold(app: &mut App, ui: &mut Ui) {
    let Some(c) = app.m.c() else { return };
    let iv = c.interval.clone();
    let n = c.indicators.iter().filter(|i| !i.hidden_on_interval(&iv) && rb_core::indicator::kind_of(&i.kind).is_some_and(|k| !k.pane)).count();
    if n == 0 {
        return;
    }
    let folded = c.ind_collapsed;
    let name = t(if folded { "展开指标" } else { "收起指标" });
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let b = ui.horizontal(|ui| {
        ui.add_space(4.0);
        let (r, b) = ui.allocate_exact_size(vec2(if folded { 34.0 } else { 21.0 }, 20.0), egui::Sense::click());
        let back = if b.hovered() { k.hover } else { k.bg };
        ui.painter().rect(r, 4.0, back, egui::Stroke::new(1.0, k.line), egui::StrokeKind::Inside);
        let at = Rect::from_min_size(pos2(r.min.x + 5.0, r.center().y - 5.5), vec2(11.0, 11.0));
        rb_ui::kit::icons::CHEVRON.rotated(if folded { 90 } else { -90 }).paint(ui.painter(), at, k.muted);
        if folded {
            let count = text::layout(ui.painter(), &n.to_string(), 11.0, 400, k.muted);
            ui.painter().galley(pos2(at.max.x + 4.0, r.center().y - count.size().y / 2.0), count, k.muted.into());
        }
        b
    });
    let b = rb_ui::kit::widgets::tooltip::tooltip(b.inner, &name);
    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    if b.clicked() {
        if let Some(c) = app.m.c_mut() {
            c.ind_collapsed = !folded;
        }
        app.m.save();
    }
}

/// The logo of icons_test.go and indicator_hover_test.go's legend checks.
#[cfg(test)]
mod tests {
    use crate::testing::Harness;

    #[test]
    fn the_legend_shows_the_markets_logo_by_its_setting() {
        let mut h = Harness::new();
        assert!(h.app().m.set.chart.logo, "on at first");
        let logo = h.rect("logo BTCUSDT");
        let plot = h.plot();
        assert!(logo.width() == 20.0 && logo.min.x < plot.min.x + 30.0 && logo.min.y < plot.min.y + 30.0, "{logo:?}");
        h.app_mut().m.set.chart.logo = false;
        h.run();
        assert!(!h.has("logo BTCUSDT"));
    }

    fn with_indicator(key: &str, set: impl FnOnce(&mut rb_core::Model)) -> Harness {
        let mut m = rb_core::Model::test();
        m.c_mut().unwrap().indicators.clear();
        m.add_indicator(key).unwrap();
        set(&mut m);
        let mut h = Harness::with(m);
        h.run();
        h
    }

    /// TestLegendInputVisibilityOverrides
    #[test]
    fn an_indicator_shows_or_hides_its_inputs_over_the_charts_setting() {
        for (mode, global, want) in [("", true, true), ("", false, false), ("show", false, true), ("hide", true, false)] {
            let h = with_indicator("ma", |m| {
                m.set.chart.ind_inputs = global;
                m.c_mut().unwrap().indicators[0].legend_inputs = mode.into();
            });
            assert_eq!(h.has_text("MA 5"), want, "mode {mode:?}, global {global}");
        }
    }

    /// TestGlobalLegendValuesDoNotHidePriceScaleLabels
    #[test]
    fn hiding_the_legends_values_keeps_the_price_scales_labels() {
        let mut h = with_indicator("ma", |m| m.set.chart.ind_legend_values = false);
        let c = h.app().m.active_cell();
        let v = c.series[&c.indicators[0].id].at(0, c.bars.len() as i64 - 1);
        let words = rb_core::chart::format_price(v, h.app().m.chart_decimals(v.abs()));
        assert!(!h.has_text(&words), "the status line setting left the value: {words}");
        assert!(h.painted().contains(&words), "no {words} on the price scale");
        h.app_mut().m.set.chart.ind_values = false;
        h.run();
        assert!(!h.painted().contains(&words));
    }

    /// TestSuperTrendLegendSkipsInactive
    #[test]
    fn supertrends_legend_reads_only_the_side_that_is_live() {
        let h = with_indicator("supertrend", |_| {});
        let c = h.app().m.active_cell();
        let (s, last) = (&c.series[&c.indicators[0].id], c.bars.len() as i64 - 1);
        let (up, down) = (s.at(0, last), s.at(1, last));
        assert!(up.is_nan() != down.is_nan(), "one side must be live: {up} {down}");
        let live = if up.is_nan() { down } else { up };
        let words = |v: f64| rb_core::chart::format_price(v, h.app().m.chart_decimals(v.abs()));
        assert!(h.has_text(&words(live)) && !h.has_text("NaN"), "{:?}", h.painted());
    }

    /// TestChartBesideShortLegendRow
    #[test]
    fn the_chart_beside_a_short_legend_row_is_the_charts() {
        let mut h = with_indicator("ma", |_| {});
        h.hover("MA 5");
        let del = h.rect(&rb_lang::t("删除指标"));
        let at = egui::pos2(del.max.x + 40.0, del.center().y);
        h.hover_at(at);
        let before = h.app().m.active_cell().hovered_bar;
        h.hover_at(at + egui::vec2(40.0, 0.0));
        assert_ne!(h.app().m.active_cell().hovered_bar, before, "the crosshair stayed beside the row");
        h.right_click_at(at + egui::vec2(40.0, 0.0));
        assert!(h.has(&rb_lang::t("重置图表")), "no chart menu beside the row");
    }

    /// TestLegendLongNameKeepsButtons
    #[test]
    fn a_long_named_script_keeps_its_buttons_on_the_chart() {
        let long = "Smart Money Concepts with Order Blocks, Fair Value Gaps, Liquidity Sweeps and Market Structure Breaks";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("smc.pine"), format!("//@version=6\nindicator(\"{long}\", overlay = true)\nplot(close)\n")).unwrap();
        let mut m = rb_core::Model::test();
        m.custom.dir = Some(dir.path().into());
        m.scan_scripts();
        m.c_mut().unwrap().indicators.clear();
        m.add_indicator("pine:smc").unwrap();
        let mut h = Harness::with(m);
        h.run();
        h.hover(long);
        let edge = h.plot().max.x;
        for name in ["隐藏指标", "指标设置", "删除指标"] {
            let b = h.rect(&rb_lang::t(name));
            assert!(b.max.x <= edge, "{name} at {b:?}, past the chart's edge at {edge}");
        }
        h.click(&rb_lang::t("删除指标"));
        assert!(h.app().m.active_cell().indicators.is_empty());
    }

    /// TestLegendButtons
    #[test]
    fn a_rows_buttons_show_under_the_pointer_and_do_their_work() {
        let mut m = rb_core::Model::test();
        m.c_mut().unwrap().indicators.clear();
        m.add_indicator("ma").unwrap();
        m.add_indicator("macd").unwrap();
        let mut h = Harness::with(m);
        h.run();
        assert!(!h.has("指标设置"), "buttons without the pointer on a row");
        h.hover("MACD 12 26 9");
        let gear = h.rect("指标设置");
        h.hover_at(gear.center());
        assert_eq!(h.rect("指标设置"), gear, "the button moved under the pointer");
        h.click("隐藏指标");
        assert!(h.app().m.active_cell().indicators[1].hidden && h.has("显示指标"));
        h.click("显示指标");
        assert!(!h.app().m.active_cell().indicators[1].hidden);
        // hidden, only the eye stays
        h.app_mut().m.c_mut().unwrap().indicators[1].hidden = true;
        h.hover_at(h.plot().center());
        assert!(h.has("显示指标") && !h.has("指标设置") && !h.has("删除指标"));
        h.hover("MA 5");
        h.click("删除指标");
        let c = h.app().m.active_cell();
        assert!(c.indicators.len() == 1 && c.indicators[0].kind == "macd", "{:?}", c.indicators);
    }

    /// TestLegendRowKeepsNoRoomForButtons, TestLegendRowMovedAwayDropsButtons
    #[test]
    fn a_row_keeps_no_room_for_buttons_and_one_moved_away_drops_them() {
        let mut m = rb_core::Model::test();
        m.c_mut().unwrap().indicators.clear();
        m.add_indicator("ma").unwrap();
        m.add_indicator("boll").unwrap();
        m.set.chart.ind_legend_values = false;
        let mut h = Harness::with(m);
        h.run();
        assert!(!h.has("删除指标"));
        h.hover("BOLL 20 2");
        assert!(h.has("指标设置"), "no buttons on the row under the pointer");
        let id = h.app().m.active_cell().indicators[0].id;
        h.app_mut().m.remove_indicator(id);
        h.run();
        assert!(!h.has("指标设置"), "the row moved up from under the pointer and kept its buttons");
    }

    /// TestHighLowMarkClearsTheLegend: the fold under the rows
    #[test]
    fn the_rows_over_the_candles_fold_away_and_open_again() {
        let mut h = with_indicator("ma", |_| {});
        let tall = h.app().m.active_cell().legend_box.h;
        h.click("收起指标");
        assert!(h.app().m.active_cell().ind_collapsed && !h.has_text("MA 5"));
        assert!(h.app().m.active_cell().legend_box.h < tall);
        h.click("展开指标");
        assert!(!h.app().m.active_cell().ind_collapsed && h.has_text("MA 5"));
        assert_eq!(h.app().m.active_cell().legend_box.h, tall);
    }

    /// TestLegendInputVisibilityModePersists
    #[test]
    fn an_indicators_own_choice_of_inputs_is_saved() {
        let h = with_indicator("ma", |m| {
            m.set.chart.ind_inputs = false;
            m.c_mut().unwrap().indicators[0].legend_inputs = "show".into();
        });
        let saved = serde_json::to_string(&h.app().m.active_cell().saved()).unwrap();
        let back: rb_core::settings::ChartSettings = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.indicators[0].legend_inputs, "show", "{saved}");
    }

    // the scripts' kinds are the process's: each test names its own file
    fn pine(name: &str, source: &str) -> (Harness, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(format!("{name}.pine")), source).unwrap();
        let mut m = rb_core::Model::test();
        m.custom.dir = Some(dir.path().into());
        m.scan_scripts();
        m.c_mut().unwrap().indicators.clear();
        m.add_indicator(&format!("pine:{name}")).unwrap();
        let mut h = Harness::with(m);
        h.run();
        (h, dir)
    }

    /// TestLegendLongInputsKeepButtons
    #[test]
    fn long_inputs_are_cut_short_so_the_buttons_stay_on_the_chart() {
        let mut src = String::from("//@version=6\nindicator(\"SMC\", overlay = true)\n");
        for n in "ABCDEFGH".chars() {
            src += &format!("m{n} = input.string(\"a rather long choice\", \"{n}\", options = [\"a rather long choice\", \"other\"])\n");
        }
        src += "plot(close)\n";
        let (mut h, _dir) = pine("longinputs", &src);
        let title = h.painted().into_iter().find(|s| s.starts_with("SMC ")).unwrap();
        assert!(title.ends_with('…') && title.chars().count() <= 4 + 41, "{title}");
        h.hover(&title);
        assert!(h.rect("指标设置").max.x <= h.plot().max.x);
    }

    const ERRS: &str = "//@version=5\nindicator(\"Array preview\", overlay=true)\nrows = input.int(17, \"Rows\", minval=16, maxval=17)\nvar values = array.new_float(17, 100)\nif barstate.islast\n    value = values.get(rows)\n    box.new(bar_index-95, close*1.005, bar_index-85, close*0.995)\nplot(close)\n";

    /// TestPineErrorLegendParameterPreview, TestPineErrorLegendLiveRecovery
    #[test]
    fn a_script_stopped_says_why_in_its_row_until_it_runs_again() {
        let (mut h, _dir) = pine("errpreview", ERRS);
        let stopped = rb_lang::tf!("运行出错：%s", "");
        let shows = |h: &Harness| h.painted().iter().any(|s| s.starts_with(stopped.as_str()));
        assert!(shows(&h), "{:?}", h.painted());
        for (rows, failed) in [(16.0, false), (17.0, true), (16.0, false)] {
            h.app_mut().m.c_mut().unwrap().indicators[0].params[0] = rows;
            h.run();
            assert_eq!(shows(&h), failed, "rows {rows}: {:?}", h.painted());
        }
        // a tick stops it and starts it again
        let (mut h, _dir) = pine("errlive", &ERRS.replace("values.get(rows)", "values.get(close > open ? 16 : 17)"));
        for failed in [true, false, true, false] {
            let c = h.app_mut().m.c_mut().unwrap();
            let last = c.bars.len() - 1;
            let mut b = c.bars[last];
            b.o = if failed { b.c + 1.0 } else { b.c - 1.0 };
            (b.h, b.l) = (b.o.max(b.c) + 1.0, b.o.min(b.c) - 1.0);
            std::sync::Arc::make_mut(&mut c.bars)[last] = b;
            c.repaint_data();
            h.run();
            assert_eq!(shows(&h), failed, "{:?}", h.painted());
        }
    }
}
