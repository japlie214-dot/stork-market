//! The strategy tester: the report of a `strategy()` script on the active chart.

use egui::{Color32, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2};
use rb_core::{
    replay_trade::{format_signed_usd, format_usd, format_whole_usd},
    strategy_view::{StrategyEntry, StrategyFigure, strategy_commission_text, strategy_figures, strategy_signal_text, strategy_trade_time},
};
use rb_lang::{t, tf};
use rb_pine::{StrategyResult, StrategyTrade};
use rb_ui::kit::{Button, Color, Dialog, TextField, text, theme};

use crate::app::App;

#[path = "strategy_auto.rs"]
pub mod auto;

#[derive(Debug, Default)]
pub struct StrategyUi {
    pub open: bool,
    /// The runs' page goes back to its top: a strategy was just added.
    scroll_top: bool,
}

const RANGES: [(&str, &str); 4] = [("30d", "最近30天"), ("60d", "最近60天"), ("180d", "最近180天"), ("1y", "最近1年")];

/// What the report's buttons ask for, done after it is drawn.
enum Do {
    Close,
    Apply,
    Settings,
    Export,
    List,
    Add(&'static str),
    Choose(usize),
    Jump(usize),
}

fn ink(k: &rb_ui::kit::Palette, tone: i8) -> Color {
    match tone {
        1 => k.up,
        -1 => k.down,
        2 => k.muted,
        _ => k.text,
    }
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    auto::dialog(app, ctx);
    if !app.strategy.open {
        return;
    }
    let mut act = None;
    let out = Dialog::new("strategy", t("策略回测")).width(900.0).show(ctx, |ui| body(app, ui, &mut act));
    if out.close {
        act = Some(Do::Close);
    }
    let m = &mut app.m;
    match act {
        None => return,
        Some(Do::Add(key)) => {
            if let Some(id) = m.add_indicator(key) {
                m.strategy.id = id;
            }
            return;
        }
        Some(Do::Choose(i)) => {
            if let Some(choice) = m.strategy_choices().get(i) {
                m.choose_strategy(choice, false);
            }
            return;
        }
        Some(Do::Export) => {
            m.export_strategy_excel();
            return;
        }
        Some(Do::Apply) => {
            let id = m.strategy.id;
            auto::open(app, id);
        }
        Some(Do::Settings) => {
            let id = app.m.strategy.id;
            crate::indicators::open_settings(app, id);
        }
        Some(Do::List) => crate::indicators::open_list(app),
        Some(Do::Jump(bar)) => app.m.jump_to_strategy_bar(bar),
        Some(Do::Close) => {}
    }
    app.strategy.open = false;
}

/// Every runnable strategy, those on the chart apart from those a click adds.
/// The index of the one clicked.
fn picker(app: &App, ui: &mut Ui, current: i64) -> Option<usize> {
    let choices = app.m.strategy_choices();
    let mut picked = None;
    let shown = choices.iter().find(|c| c.ind_id > 0 && c.ind_id == current);
    let label = shown.map_or_else(|| t("选择策略"), |c| tf!("策略：%s", t(&c.kind.name)));
    let button = ui.add(Button::new(label));
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(260.0);
        for (title, on_chart) in [("图表上的策略", true), ("可添加的策略", false)] {
            let mut first = true;
            for (i, c) in choices.iter().enumerate().filter(|(_, c)| (c.ind_id > 0) == on_chart) {
                if std::mem::take(&mut first) {
                    ui.label(text::rich(t(title), 11.5, 400, theme::palette(ui.ctx()).muted));
                }
                let name = if on_chart { t(&c.kind.name) } else { format!("{} · {}", t("添加"), t(&c.kind.name)) };
                if ui.add(Button::new(name).ghost().selected(on_chart && c.ind_id == current)).clicked() {
                    picked = Some(i);
                    ui.close();
                }
            }
        }
    });
    picked
}

fn body(app: &mut App, ui: &mut Ui, act: &mut Option<Do>) {
    let entries = app.m.strategy_entries();
    if !entries.iter().any(|e| e.ind_id == app.m.strategy.id) {
        app.m.strategy.id = entries.first().map_or(0, |e| e.ind_id);
    }
    if let Some(i) = picker(app, ui, app.m.strategy.id) {
        *act = Some(Do::Choose(i));
    }
    let Some(active) = entries.iter().find(|e| e.ind_id == app.m.strategy.id).cloned() else {
        empty(ui, act);
        return;
    };
    // The footer stays; what is above it scrolls.
    let height = (ui.ctx().content_rect().height() - 190.0).max(120.0);
    ScrollArea::vertical().id_salt("strategy-report").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
        report(app, ui, &entries, &active, act);
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui.add(Button::new(t("应用到模拟盘")).primary()).clicked() {
            *act = Some(Do::Apply);
        }
        if ui.add(Button::new(t("参数设置"))).clicked() {
            *act = Some(Do::Settings);
        }
        if ui.add(Button::new(t("导出 Excel"))).on_hover_text(t("把当前回测报告导出为 Excel 文件")).clicked() {
            *act = Some(Do::Export);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(Button::new(t("关闭"))).clicked() {
                *act = Some(Do::Close);
            }
        });
    });
}

fn empty(ui: &mut Ui, act: &mut Option<Do>) {
    let k = theme::palette(ui.ctx());
    ui.separator();
    ui.vertical_centered(|ui| {
        ui.add_space(20.0);
        ui.label(text::rich(t("当前图表还没有回测策略"), 16.0, 600, k.text));
        ui.label(text::rich(t("原生支持 Pine Script v5/v6 strategy() 脚本：无未来函数逐根撮合、手续费与滑点计算、图表开平仓标记与绩效报告。你可以一键添加内置策略，或在「指标」里导入自己的 Pine 策略代码。"), 13.0, 400, k.muted));
        ui.add_space(8.0);
        if ui.add(Button::new(t("添加双均线交叉策略")).primary()).clicked() {
            *act = Some(Do::Add("strat_ma_cross"));
        }
        if ui.add(Button::new(t("添加超级趋势策略"))).clicked() {
            *act = Some(Do::Add("strat_supertrend"));
        }
        ui.add_space(20.0);
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui.add(Button::new(t("打开指标列表"))).clicked() {
            *act = Some(Do::List);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(Button::new(t("关闭"))).clicked() {
                *act = Some(Do::Close);
            }
        });
    });
}

fn report(app: &mut App, ui: &mut Ui, entries: &[StrategyEntry], active: &StrategyEntry, act: &mut Option<Do>) {
    let k = theme::palette(ui.ctx());
    let muted = |words: String| text::rich(words, 12.0, 400, k.muted);
    if entries.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for e in entries {
                let mut name = t(&e.kind.name);
                if let Some(r) = &e.res {
                    name = format!("{name} {:+.1}%", r.net_profit_pct);
                }
                if ui.add(Button::new(name).ghost().selected(e.ind_id == active.ind_id)).clicked() {
                    app.m.strategy.id = e.ind_id;
                }
            }
        });
    }
    let (symbol, interval) = app.m.c().map_or_else(Default::default, |c| (c.symbol.clone(), c.interval.clone()));
    if let Some(script) = &active.kind.script {
        let cfg = &script.strategy;
        let base = app.m.names(&symbol).0 + &app.m.after(&symbol);
        let iv = rb_core::chart::interval_of(&interval).map_or(interval, |v| v.name());
        let money = tf!("初始资金 %s · 手续费 %s", format_whole_usd(cfg.initial_capital), strategy_commission_text(cfg));
        ui.label(muted(format!("{} · {base} · {iv} · {money}", t(&active.kind.name))));
    }
    ui.horizontal(|ui| {
        ui.label(text::rich(t("回测区间"), 12.0, 600, k.text));
        for (key, name) in RANGES {
            if ui.add(Button::new(t(name)).ghost().selected(app.m.strategy.range.preset == key)).clicked() {
                let r = &mut app.m.strategy.range;
                r.preset = key.into();
                (r.from, r.to) = Default::default();
            }
        }
        ui.label(muted(t("开始日期")));
        let from = TextField::new(&mut app.m.strategy.range.from, t("开始日期")).hint("2006-01-02").width(106.0).show(ui).response.changed();
        ui.label(muted(t("结束日期")));
        let to = TextField::new(&mut app.m.strategy.range.to, t("结束日期")).hint("2006-01-02").width(106.0).show(ui).response.changed();
        if from || to {
            app.m.strategy.range.preset = "custom".into();
        }
    });
    let Some(report) = app.m.strategy_report() else { return };
    let Some(res) = report.entry.res.clone() else { return };
    if !app.m.strategy.range.invalid.is_empty() {
        ui.label(text::rich(app.m.strategy.range.invalid.clone(), 11.5, 400, k.accent));
    }
    ui.separator();
    cards(ui, &res);

    ui.horizontal(|ui| {
        ui.label(text::rich(t("资金曲线与回撤"), 12.5, 600, k.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(muted(tf!("当前权益 %s · 基准 %s", format_usd(res.equity), format_whole_usd(res.initial_capital))));
        });
    });
    curve(ui, &res);

    ui.horizontal(|ui| {
        ui.label(text::rich(t("成交明细"), 12.5, 600, k.text));
        ui.label(muted(res.trades.len().to_string()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(muted(t("点击任意一笔跳转到图表对应 K 线")));
        });
    });
    let heads = ["时间", "#", "方向", "信号", "开仓价", "平仓价", "收益率", "净盈亏"].map(|h| if h == "#" { h.to_string() } else { t(h) });
    cells(ui, Sense::hover(), &heads.map(|h| (h, k.muted)));
    if res.trades.is_empty() {
        ui.label(muted(t("当前 K 线范围内还没有产生完整平仓交易")));
    }
    // A range's trades count from its first bar, the chart's from its own.
    let shift = app.m.display_bars().0.partition_point(|b| b.t < app.m.strategy.range.first);
    let shift = if app.m.strategy.range.invalid.is_empty() { shift } else { 0 };
    for tr in &res.trades {
        if trade_row(app, ui, &symbol, tr) {
            *act = Some(Do::Jump(tr.entry_bar + shift));
        }
    }
}

/// Where each column of the trade list ends, of the row's width.
const COLUMNS: [f32; 8] = [0.17, 0.21, 0.26, 0.45, 0.58, 0.71, 0.84, 1.0];

fn cells(ui: &mut Ui, sense: Sense, words: &[(String, Color); 8]) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), sense);
    if ui.is_rect_visible(rect) {
        if resp.hovered() && sense.senses_click() {
            ui.painter().rect_filled(rect, 3.0, theme::palette(ui.ctx()).hover.to32());
        }
        let mut from = rect.left();
        for ((s, color), to) in words.iter().zip(COLUMNS) {
            let to = rect.left() + rect.width() * to;
            let clip = Rect::from_min_max(pos2(from, rect.top()), pos2(to - 4.0, rect.bottom()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(pos2(from + 2.0, rect.center().y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(12.0), color.to32());
            from = to;
        }
    }
    resp
}

fn trade_row(app: &App, ui: &mut Ui, symbol: &str, tr: &StrategyTrade) -> bool {
    let k = theme::palette(ui.ctx());
    let (side, side_ink) = if tr.side < 0 { ("空", k.down) } else { ("多", k.up) };
    let pnl = if tr.pnl < 0.0 { k.down } else { k.up };
    let words = [
        (strategy_trade_time(tr), k.muted),
        (tr.id.to_string(), k.muted),
        (t(side), side_ink),
        (strategy_signal_text(tr), k.muted),
        (app.m.comma_price(symbol, tr.entry), k.text),
        (app.m.comma_price(symbol, tr.exit), k.text),
        (format!("{:+.2}%", tr.return_pct), pnl),
        (format_signed_usd(tr.pnl), pnl),
    ];
    let resp = cells(ui, Sense::click(), &words);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tf!("跳转到第 %d 笔交易", tr.id)));
    resp.clicked()
}

/// The eight figures, four to a line.
fn cards(ui: &mut Ui, res: &StrategyResult) {
    let k = theme::palette(ui.ctx());
    let traded = res.total_trades > 0 || res.pos_side != 0;
    let figure = |title: &str, value: String, note: String, ink| StrategyFigure { title: t(title), value, note, ink, note_ink: 2 };
    let sharpe_ink = if !traded || res.sharpe_ratio == 0.0 { 0 } else if res.sharpe_ratio > 0.0 { 1 } else { -1 };
    let dash = || "—".to_string();
    let more = [
        figure("夏普比率", if traded { format!("{:.2}", res.sharpe_ratio) } else { dash() }, t("年化"), sharpe_ink),
        figure("总成交", res.total_trades.to_string(), t(if res.pos_side != 0 { "持仓中" } else { "空仓" }), 0),
        figure("平均盈利", if res.winning_trades > 0 { format_signed_usd(res.avg_win) } else { dash() }, tf!("%d笔盈利", res.winning_trades), if res.winning_trades > 0 { 1 } else { 2 }),
        figure("平均亏损", if res.losing_trades > 0 { format_signed_usd(res.avg_loss) } else { dash() }, tf!("%d笔亏损", res.losing_trades), if res.losing_trades > 0 { -1 } else { 2 }),
    ];
    for line in [strategy_figures(res), more] {
        ui.columns(4, |cols| {
            for (ui, f) in cols.iter_mut().zip(&line) {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.label(text::rich(&f.title, 11.0, 400, k.muted));
                    ui.label(text::rich(&f.value, 15.0, 700, ink(&k, f.ink)));
                    // a figure without a note keeps the line's height
                    let note = if f.note.is_empty() { " " } else { &f.note };
                    ui.label(text::rich(note, 11.0, 400, ink(&k, f.note_ink)));
                });
            }
        });
    }
}

/// The mark-to-market equity curve above its underwater drawdown.
fn curve(ui: &mut Ui, res: &StrategyResult) {
    let k = theme::palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 148.0), Sense::hover());
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, 8.0, k.field.to32());
    let points: Vec<f64> = if res.equity_curve.is_empty() { vec![res.initial_capital] } else { res.equity_curve.clone() };
    let inner = Rect::from_min_max(r.min + vec2(12.0, 10.0), r.max - vec2(74.0, 8.0));
    if inner.width() < 10.0 {
        return;
    }
    let eq_h = ((inner.height() - 6.0) * 0.68).round();
    let dd_top = inner.top() + eq_h + 6.0;
    let dd_h = inner.bottom() - dd_top;

    let mut peak = res.initial_capital;
    let mut worst = 0.0f64;
    let drawdown: Vec<f64> = points
        .iter()
        .map(|&v| {
            peak = peak.max(v);
            let d = if peak > 0.0 { (peak - v) / peak * 100.0 } else { 0.0 };
            worst = worst.max(d);
            d
        })
        .collect();
    // one point to a pixel: the last equity of each, and its worst drawdown
    let n = points.len().min((inner.width() as usize).max(2));
    let slice = |b: usize| b * points.len() / n..((b + 1) * points.len() / n).max(b * points.len() / n + 1);
    let eq: Vec<f64> = (0..n).map(|b| points[slice(b).end - 1]).collect();
    let dd: Vec<f64> = (0..n).map(|b| drawdown[slice(b)].iter().copied().fold(0.0, f64::max)).collect();

    let (mut lo, mut hi) = eq.iter().fold((res.initial_capital, res.initial_capital), |(a, b), &v| (a.min(v), b.max(v)));
    let min_span = (res.initial_capital * 0.005).max(10.0);
    if hi - lo < min_span {
        let mid = (lo + hi) / 2.0;
        (lo, hi) = (mid - min_span / 2.0, mid + min_span / 2.0);
    } else {
        let pad = (hi - lo) * 0.12;
        (lo, hi) = (lo - pad, hi + pad);
    }
    let y = |v: f64| inner.top() + ((hi - v) / (hi - lo)) as f32 * eq_h;
    let x = |i: usize| inner.left() + inner.width() * i as f32 / (n - 1).max(1) as f32;
    let color = if res.net_profit < 0.0 { k.down.to32() } else { k.up.to32() };
    p.extend(Shape::dashed_line(&[pos2(inner.left(), y(res.initial_capital)), pos2(inner.right(), y(res.initial_capital))], Stroke::new(1.0, k.muted.to32().gamma_multiply(0.55)), 4.0, 3.0));
    let line: Vec<Pos2> = if n == 1 {
        vec![pos2(inner.left(), y(eq[0])), pos2(inner.right(), y(eq[0]))]
    } else {
        eq.iter().enumerate().map(|(i, &v)| pos2(x(i), y(v))).collect()
    };
    p.add(Shape::line(line, Stroke::new(1.8, color)));

    p.hline(inner.x_range(), dd_top - 3.0, Stroke::new(1.0, k.line.to32()));
    let dd_max = (worst * 1.15).max(1.0);
    if n > 1 && worst > 0.0 {
        let line: Vec<Pos2> = dd.iter().enumerate().map(|(i, &v)| pos2(x(i), dd_top + (v / dd_max) as f32 * dd_h)).collect();
        p.add(Shape::line(line, Stroke::new(1.2, k.down.to32().gamma_multiply(0.85))));
    }
    let label = |at_y: f32, s: String, color: Color32| p.text(pos2(inner.right() + 8.0, at_y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(10.0), color);
    label(inner.top() + 5.0, format_whole_usd(hi), k.muted.to32());
    label(y(res.equity).clamp(inner.top() + 18.0, inner.top() + eq_h - 5.0), format_whole_usd(res.equity), color);
    label(dd_top + 5.0, "0%".into(), k.muted.to32());
    if worst >= 0.01 {
        label(inner.bottom() - 4.0, format!("-{worst:.1}%"), k.down.to32());
    }
}

#[cfg(test)]
mod tests {
    use egui::{Key, Modifiers, vec2};
    use egui_kittest::kittest::Queryable;
    use rb_core::Model;
    use rb_lang::{t, tf};

    use crate::testing::{Harness, SIZE};

    fn kinds(h: &Harness) -> Vec<String> {
        h.app().m.active_cell().indicators.iter().map(|i| i.kind.clone()).collect()
    }

    fn alt_b(h: &mut Harness) {
        h.key_with(Modifiers::ALT, Key::B);
    }

    fn result(h: &mut Harness) -> std::sync::Arc<rb_pine::StrategyResult> {
        h.app_mut().m.strategy_report().unwrap().entry.res.unwrap()
    }

    /// Go's TestStrategyTesterUI: the empty state, the eight figures, the
    /// ranges and a trade's row jumping the chart.
    #[test]
    fn the_tester_shows_the_report_and_jumps_to_a_trade() {
        let mut h = Harness::new();
        alt_b(&mut h);
        assert!(h.app().strategy.open);
        for want in ["当前图表还没有回测策略", "添加双均线交叉策略", "添加超级趋势策略"] {
            assert!(h.has_text(&t(want)), "empty tester misses {want}");
        }
        h.click(&t("添加双均线交叉策略"));
        h.run();
        assert_eq!(kinds(&h), ["strat_ma_cross"]);
        for want in [
            "净利润", "胜率", "盈亏比", "最大回撤", "夏普比率", "总成交", "平均盈利", "平均亏损", "资金曲线与回撤", "成交明细",
            "回测区间", "最近30天", "最近60天", "最近180天", "最近1年", "开始日期", "结束日期", "应用到模拟盘", "参数设置", "导出 Excel",
        ] {
            assert!(h.has_text(&t(want)), "report misses {want}");
        }
        assert!(result(&mut h).total_trades >= 2);
        h.click(&t("最近30天"));
        h.run();
        let r = &h.app().m.strategy.range;
        assert!(r.preset == "30d" && !r.from.is_empty() && !r.to.is_empty());
        h.click(&t("最近1年"));
        h.run();
        assert_eq!(h.app().m.strategy.range.preset, "1y");
        let first = result(&mut h).trades[0].clone();
        h.click(&tf!("跳转到第 %d 笔交易", first.id));
        h.run();
        assert!(!h.app().strategy.open, "the row left the tester open");
        let c = h.app().m.active_cell();
        let n = c.live().len() as f32;
        let centre = n - 1.0 + c.view.offset - (c.plot_w / 2.0 - c.view.spacing / 2.0) / c.view.spacing;
        // Go's bound, unless the chart cannot scroll that far back
        assert!((centre - first.entry_bar as f32).abs() <= 2.5 || first.entry_bar < 100, "centre {centre}, entry {}", first.entry_bar);
    }

    #[test]
    fn a_supertrend_from_the_empty_tester() {
        let mut h = Harness::new();
        alt_b(&mut h);
        h.click(&t("添加超级趋势策略"));
        h.run();
        assert_eq!(kinds(&h), ["strat_supertrend"]);
        assert!(result(&mut h).total_trades >= 2);
        let res = result(&mut h);
        assert!(h.has_text(&tf!("回测 %s (%d笔)", format!("{:+.1}%", res.net_profit_pct), res.total_trades)), "no legend pill");
    }

    #[test]
    fn a_range_reruns_the_backtest_on_its_bars() {
        let mut m = Model::test();
        let day = 86_400_000;
        let bars: Vec<rb_market::Bar> = (0..500)
            .map(|i| {
                let p = 100.0 + (i as f64 / 7.0).sin() * 10.0;
                rb_market::Bar { t: 1_700_000_000_000 + i * day, o: p, h: p + 1.0, l: p - 1.0, c: p, v: 1.0, buy: 0.5 }
            })
            .collect();
        let c = m.c_mut().unwrap();
        c.interval = "1d".into();
        c.bars = std::sync::Arc::new(bars.clone());
        m.add_indicator("strat_ma_cross").unwrap();
        let entry = m.strategy_entries().remove(0);
        let (from, to) = m.strategy_range_bounds(&bars).unwrap();
        assert_eq!(m.strategy.range.preset, "1y");
        let year = m.strategy_ranged_result(&entry, from, to).unwrap();
        m.strategy.range.preset = "30d".into();
        let (from, to) = m.strategy_range_bounds(&bars).unwrap();
        let month = m.strategy_ranged_result(&entry, from, to).unwrap();
        assert!(month.total_trades < year.total_trades && month.equity_curve.len() < year.equity_curve.len());
        let r = &mut m.strategy.range;
        (r.preset, r.from, r.to) = ("custom".into(), "bad-date".into(), "2026-01-01".into());
        assert!(m.strategy_range_bounds(&bars).is_none());

        // a typed date is the zone's day, not UTC's
        let r = &mut m.strategy.range;
        (r.from, r.to) = ("2026-12-01".into(), "2026-12-01".into());
        let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        let (from, to) = m.strategy_range_in(&bars, &zone).unwrap();
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-30T16:00:00Z").unwrap().timestamp_millis();
        assert_eq!((from, to), (start, start + day - 1));
    }

    #[test]
    fn the_picker_adds_switches_and_applies_to_paper() {
        let mut h = Harness::new();
        alt_b(&mut h);
        h.click(&t("选择策略"));
        for want in ["strat_ma_cross", "strat_supertrend", "strat_trend"] {
            let name = t(&rb_core::indicator::kind_of(want).unwrap().name);
            assert!(h.has_text(&format!("{} · {name}", t("添加"))), "menu misses {want}");
        }
        let name = |k: &str| t(&rb_core::indicator::kind_of(k).unwrap().name);
        h.click(&format!("{} · {}", t("添加"), name("strat_trend")));
        h.run();
        assert_eq!(kinds(&h), ["strat_trend"]);
        assert_eq!(h.app().m.strategy.id, h.app().m.active_cell().indicators[0].id);
        assert!(h.has_text(&t("净利润")) && h.has_text(&t("成交明细")));

        h.app_mut().m.add_indicator("strat_ma_cross").unwrap();
        h.run();
        h.click(&tf!("策略：%s", name("strat_trend")));
        // on the chart already: listed by name, not as one to add
        h.click_last(&name("strat_ma_cross"));
        h.run();
        let id = h.app().m.active_cell().indicators[1].id;
        assert_eq!((h.app().m.strategy.id, kinds(&h).len()), (id, 2));
        h.click(&t("应用到模拟盘"));
        h.run();
        assert!(!h.app().strategy.open && h.app().m.strategy.auto.trade.dialog);
        assert_eq!(h.app().m.set.auto_trade.ind_id, id);
    }

    /// Go's TestTradingDialogsScrollAtSmallHeight, the strategy's half.
    #[test]
    fn the_footer_stays_in_a_low_window() {
        let mut h = Harness::sized(Model::test(), vec2(SIZE.x, 472.0));
        h.app_mut().m.add_indicator("strat_ma_cross").unwrap();
        h.app_mut().strategy.open = true;
        h.run();
        h.run();
        let footer = h.kit.query_all_by_label(&t("参数设置")).next().unwrap().rect();
        assert!(footer.max.y <= 472.0, "footer at {footer:?}");
        // the trades scroll above it rather than push it out
        assert!(footer.min.y > 300.0, "footer at {footer:?}");
    }

    /// The legend's backtest figure is clicked where it is, though hovering its
    /// row brings buttons up beside it.
    #[test]
    fn the_legends_backtest_figure_opens_the_tester() {
        let mut h = Harness::new();
        h.app_mut().m.add_indicator("strat_ma_cross").unwrap();
        h.run();
        let res = result(&mut h);
        h.click(&tf!("回测 %s (%d笔)", format!("{:+.1}%", res.net_profit_pct), res.total_trades));
        h.run();
        assert!(h.app().strategy.open && !h.app().m.active_cell().indicators[0].hidden);
    }
}
