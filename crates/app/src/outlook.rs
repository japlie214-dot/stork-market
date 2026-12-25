//! Range and risk: where a price stands in its own past, how far it may move,
//! and how often it really did (rb_core::outlook).

use std::sync::Arc;

use egui::{Align, Align2, Layout, Rect, Sense, Stroke, Ui, pos2, vec2};
use rb_core::{
    outlook::{Band, CLOSED_NORMAL, Daily, HORIZONS, Moves, Report, SIGMAS, TOUCHED_NORMAL, YEARS},
    style::format_date,
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Checkbox, Column, Dialog, EmptyState, Segmented, Sort, Table, TextField, icons, table, text, theme};

use crate::{app::App, util::commas};

const LISTS: [(&str, &str); 3] = [("", "当前图表"), ("watch", "自选列表"), ("chains", "稳定币公链")];

/// A price in as many digits as say something: 1,834.25, 0.3071, 0.00168.
pub fn price(p: f64) -> String {
    let d = if p >= 10.0 { 2 } else if p >= 1.0 { 3 } else if p > 0.0 { (3 - p.log10().floor() as i32).clamp(4, 10) } else { 2 };
    commas(&format!("{p:.*}", d as usize))
}

fn pct(v: f64) -> String {
    format!("{:.0}%", v * 100.0)
}

fn signed(v: f64) -> String {
    format!("{}{:.1}%", if v < 0.0 { "−" } else { "+" }, v.abs() * 100.0)
}

pub fn sigmas(z: f64) -> String {
    format!("{}{:.2}σ", if z < 0.0 { "−" } else { "+" }, z.abs())
}

pub fn place(z: f64) -> String {
    t(match z {
        z if z >= 2.0 => "远高于平常",
        z if z >= 1.0 => "高于平常",
        z if z <= -2.0 => "远低于平常",
        z if z <= -1.0 => "低于平常",
        _ => "在平常区间内",
    })
}

/// BTC/USDT, and .P on a perpetual.
pub fn name(app: &App, sym: &str) -> String {
    app.m.order_book_symbol_name(sym)
}

/// The price as a dot on a line from two sigmas under its average to two over.
pub fn strip(ui: &Ui, rect: Rect, z: f64) {
    let k = theme::palette(ui.ctx());
    let p = ui.painter();
    let line = Rect::from_center_size(rect.center(), vec2(rect.width() - 10.0, 6.0));
    let x = |z: f64| line.center().x + (z.clamp(-2.5, 2.5) / 5.0) as f32 * line.width();
    p.rect_filled(line, 3.0, k.field.to32());
    p.rect_filled(Rect::from_x_y_ranges(x(-1.0)..=x(1.0), line.y_range()), 0.0, k.muted.alpha(0.35).to32());
    p.vline(x(0.0), line.y_range().expand(3.0), Stroke::new(1.0, k.muted.to32()));
    p.circle_filled(pos2(x(z), line.center().y), 4.5, if z.abs() >= 1.0 { k.amber } else { k.accent }.to32());
}

/// The band drawn wide, its five prices under it.
fn scale(ui: &mut Ui, b: &Band, now: f64) {
    let k = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
    let p = ui.painter();
    let reach = b.z.abs().max(2.0) + 0.6;
    let line = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top() + 24.0), pos2(rect.right() - 34.0, rect.top() + 34.0));
    let x = |z: f64| line.center().x + (z / reach / 2.0) as f32 * line.width();
    p.rect_filled(line, 5.0, k.field.to32());
    for (width, ink) in [(2.0, 0.18), (1.0, 0.3)] {
        p.rect_filled(Rect::from_x_y_ranges(x(-width)..=x(width), line.y_range()), 0.0, k.muted.alpha(ink).to32());
    }
    for step in -2..=2i32 {
        let z = f64::from(step);
        let (at, words) = (x(z), if step == 0 { t("平均") } else { format!("{}{}σ", if step < 0 { "−" } else { "+" }, step.abs()) });
        p.vline(at, line.y_range(), Stroke::new(1.0, k.muted.to32()));
        text::paint(p, pos2(at, line.bottom() + 5.0), Align2::CENTER_TOP, words, 11.0, 400, k.muted);
        // Two sigmas under a price that grew tenfold can be less than nothing.
        let value = if b.at(z) > 0.0 { price(b.at(z)) } else { "—".into() };
        text::paint(p, pos2(at, line.bottom() + 20.0), Align2::CENTER_TOP, value, 11.5, 500, k.text);
    }
    let at = x(b.z);
    let ink = if b.z.abs() >= 1.0 { k.amber } else { k.accent };
    p.circle_filled(pos2(at, line.center().y), 7.0, ink.to32());
    let side = if at < rect.left() + 60.0 { Align2::LEFT_BOTTOM } else if at > rect.right() - 60.0 { Align2::RIGHT_BOTTOM } else { Align2::CENTER_BOTTOM };
    text::paint(p, pos2(at, line.top() - 5.0), side, price(now), 12.5, 600, ink);
}

/// What came against what an unchanging volatility gives.
fn against(ui: &mut Ui, was: f64, normal: f64) {
    let k = theme::palette(ui.ctx());
    let ink = if was > normal * 1.15 { k.amber } else { k.text };
    // right to left: the grey one is said last but laid first
    ui.label(text::rich(tf!("理论 %s", pct(normal)), 11.5, 400, k.muted));
    ui.label(text::rich(pct(was), 12.5, 600, ink));
}

fn moves(app: &mut App, ui: &mut Ui, m: &Moves, now: f64) {
    let k = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(text::rich(tf!("未来 %d 天可能的波动", m.days), 14.0, 600, k.text));
        let words = tf!("年化波动率 %s，比过去 %s 的时候高", format!("{:.0}%", m.year), pct(m.calmer));
        ui.label(text::rich(words, 12.0, 400, k.muted));
    });
    let columns = [
        Column::new(t("幅度"), 60.0),
        Column::new(t("预期波动"), 130.0).right(),
        Column::new(t("价格区间"), 180.0).right().grow(1.0),
        Column::new(t("期末超出"), 135.0).right(),
        Column::new(t("期间触及"), 135.0).right(),
        Column::new(t("期末在上方 / 下方"), 130.0).right(),
    ];
    Table::new("outlook-moves", t("预期波动"), &columns).shrink().show(
        ui,
        SIGMAS.len(),
        |i| format!("±{}σ", SIGMAS[i]),
        |ui, i, col, _| {
            let (h, step) = (m.hits[i], SIGMAS[i]);
            let (low, high) = (m.price(now, -step), m.price(now, step));
            let s = match col {
                0 => format!("±{step}σ"),
                1 => format!("{} / {}", signed(low / now - 1.0), signed(high / now - 1.0)),
                2 => format!("{} – {}", price(low), price(high)),
                3 => return against(ui, h.closed, CLOSED_NORMAL[i]),
                4 => return against(ui, h.touched, TOUCHED_NORMAL[i]),
                _ => format!("{} / {}", pct(h.up), pct(h.down)),
            };
            table::cell(ui, &s, if col == 0 { 600 } else { 400 }, if col == 5 { k.muted } else { k.text }.to32());
        },
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(text::rich(t("实际风险"), 12.5, 400, k.muted));
        ui.label(text::rich(format!("{:.2}×", m.realized), 14.0, 600, if m.realized > 1.1 { k.amber } else { k.text }));
        let by = format!("{:.0}%", (m.realized - 1.0).abs() * 100.0);
        let words = match m.realized {
            r if r > 1.1 => tf!("实际波动比波动率显示的大 %s", by),
            r if r < 0.9 => tf!("实际波动比波动率显示的小 %s", by),
            _ => t("实际波动和波动率显示的差不多"),
        };
        ui.label(text::rich(words, 12.5, 400, k.text));
    });
    let held = |k: f64| (price(m.price(now, -k)), price(m.price(now, k)));
    let ((a, b), (c, d)) = (held(m.held[0]), held(m.held[1]));
    ui.label(text::rich(tf!("按过去的实际情况，68%% 的时候期末落在 %s – %s，95%% 的时候落在 %s – %s。", a, b, c, d), 12.5, 400, k.text));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(text::rich(t("会到这个价吗"), 12.5, 400, k.muted));
        TextField::new(&mut app.m.outlook.target, t("目标价")).hint(price(m.price(now, 1.0))).width(120.0).show(ui);
        let typed = app.m.outlook.target.trim().replace(',', "");
        if !typed.is_empty() {
            let words = match typed.parse::<f64>().ok().and_then(|p| m.reached(now, p)) {
                Some(share) => tf!("同样幅度的波动，过去 %d 天内有 %s 的时候到过", m.days, format!("{:.1}%", share * 100.0)),
                None => t("请填一个大于 0 的价格"),
            };
            ui.label(text::rich(words, 12.5, 600, k.text));
        }
    });
    if m.apart < 10 {
        ui.label(text::rich(tf!("历史太短：只有 %d 段互不重叠的时间，次数仅供参考。", m.apart), 12.0, 400, k.amber));
    }
}

/// One market in full; whether its chart was asked for.
fn detail(app: &mut App, ui: &mut Ui, sym: &str, listed: bool) -> bool {
    let k = theme::palette(ui.ctx());
    let title = name(app, sym);
    let report = app.m.outlook_of(sym);
    let mut open = false;
    ui.horizontal(|ui| {
        ui.label(text::rich(title, 16.0, 600, k.text));
        if let Some(Report { price: p, band: Some(b), .. }) = report.as_deref() {
            ui.label(text::rich(price(*p), 16.0, 500, k.text));
            ui.label(text::rich(format!("{} {}", place(b.z), sigmas(b.z)), 13.0, 600, if b.z.abs() >= 1.0 { k.amber } else { k.muted }));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if listed {
                open = ui.add(Button::new(t("打开图表"))).clicked();
            } else {
                let mut on = app.m.set.outlook.lines;
                if ui.add(Checkbox::new(&mut on, t("画在图表上"))).changed() {
                    app.m.set.outlook.lines = on;
                    app.m.save();
                }
            }
        });
    });
    let Some(report) = report else {
        match app.m.outlook.daily.get(sym) {
            Some((_, Daily::Failed(e))) => {
                ui.label(text::rich(tf!("%s。检查网络后点「刷新」重试。", e), 13.0, 400, k.down));
                if ui.add(Button::new(t("刷新")).icon(icons::REFRESH)).clicked() {
                    app.m.retry_daily();
                }
            }
            Some((_, Daily::Ready(_))) => _ = EmptyState::new(t("没有日线数据")).show(ui),
            _ => _ = EmptyState::new(t("正在读取日线…")).show(ui),
        }
        return open;
    };
    match &report.band {
        Some(b) => {
            scale(ui, b, report.price);
            let from = format_date(app.m.set.chart.loc().at(b.from), &app.m.set.chart.date_format);
            let mut words = tf!("%s 以来有 %s 的日子收在这个价格以下。", from, pct(b.below));
            if b.short {
                words = format!("{words} {}", t("它的历史没有所选的那么长。"));
            }
            ui.label(text::rich(words, 12.5, 400, k.text));
        }
        None => _ = ui.label(text::rich(t("历史太短，还算不出平常的价格区间。"), 12.5, 400, k.muted)),
    }
    ui.add_space(6.0);
    ui.separator();
    match &report.moves {
        Some(m) => moves(app, ui, m, report.price),
        None => _ = ui.label(text::rich(t("历史太短，还算不出波动。"), 12.5, 400, k.muted)),
    }
    open
}

fn table_of(app: &mut App, ui: &mut Ui, syms: &mut Vec<String>) {
    let k = theme::palette(ui.ctx());
    let mut rows: Vec<(String, Option<Arc<Report>>)> = syms.iter().map(|s| (s.clone(), app.m.outlook_of(s))).collect();
    if let Some(Sort { column, descending }) = app.tools.outlook_sort {
        let key = |r: &Option<Arc<Report>>| -> Option<f64> {
            let r = r.as_deref()?;
            match column {
                1 => Some(r.price),
                2 | 3 => r.band.map(|b| b.z),
                4 => r.moves.as_ref().map(|m| m.sigma),
                5 => r.moves.as_ref().map(|m| m.hits[0].closed),
                _ => r.moves.as_ref().map(|m| m.realized),
            }
        };
        rows.sort_by(|a, b| {
            if column == 0 {
                return if descending { b.0.cmp(&a.0) } else { a.0.cmp(&b.0) };
            }
            // what is not known yet stays below, whichever way
            match (key(&a.1), key(&b.1)) {
                (Some(x), Some(y)) => if descending { y.total_cmp(&x) } else { x.total_cmp(&y) },
                (x, y) => y.is_some().cmp(&x.is_some()),
            }
        });
        *syms = rows.iter().map(|r| r.0.clone()).collect();
    }
    let names: Vec<String> = rows.iter().map(|r| name(app, &r.0)).collect();
    let columns = [
        Column::new(t("品种"), 130.0).grow(1.0).sortable(),
        Column::new(t("现价"), 100.0).right().sortable(),
        Column::new(t("平常区间中的位置"), 170.0).right().sortable(),
        Column::new(t("离平均"), 80.0).right().sortable(),
        Column::new(tf!("%d 天预期波动", app.m.set.outlook.days()), 130.0).right().sortable(),
        Column::new(t("超出 1σ 的次数"), 120.0).right().sortable(),
        Column::new(t("实际风险"), 90.0).right().sortable(),
    ];
    let mut picked = syms.iter().position(|s| *s == app.m.outlook.picked);
    let mut sort = app.tools.outlook_sort;
    let daily = &app.m.outlook.daily;
    let shown = Table::new("outlook-table", t("价格区间与风险"), &columns).sort(&mut sort).selected(&mut picked).max_height(228.0).shrink().show(
        ui,
        rows.len(),
        |i| names[i].clone(),
        |ui, i, col, _| {
            let (sym, r) = &rows[i];
            let Some(r) = r.as_deref() else {
                let failed = matches!(daily.get(sym), Some((_, Daily::Failed(_) | Daily::Ready(_))));
                let s = match col {
                    0 => names[i].clone(),
                    1 if failed => t("没有数据"),
                    1 => t("加载中…"),
                    _ => String::new(),
                };
                table::cell(ui, &s, if col == 0 { 600 } else { 400 }, if col == 0 { k.text } else { k.muted }.to32());
                return;
            };
            let none = || ("—".to_string(), k.muted);
            let (s, ink) = match (col, r.band, &r.moves) {
                (0, ..) => (names[i].clone(), k.text),
                (1, ..) => (price(r.price), k.text),
                (2, Some(b), _) => return strip(ui, ui.max_rect().with_min_x(ui.max_rect().left() + 20.0), b.z),
                (3, Some(b), _) => (sigmas(b.z), if b.z.abs() >= 1.0 { k.amber } else { k.text }),
                (4, _, Some(m)) => (format!("±{:.1}%", (m.sigma.exp() - 1.0) * 100.0), k.text),
                (5, _, Some(m)) => (pct(m.hits[0].closed), if m.hits[0].closed > CLOSED_NORMAL[0] * 1.15 { k.amber } else { k.text }),
                (6, _, Some(m)) => (format!("{:.2}×", m.realized), if m.realized > 1.1 { k.amber } else { k.text }),
                _ => none(),
            };
            table::cell(ui, &s, if col == 0 { 600 } else { 400 }, ink.to32());
        },
    );
    app.tools.outlook_sort = sort;
    if let Some(i) = shown.list.clicked.or(picked) {
        app.m.outlook.picked = syms[i].clone();
    }
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.outlook.open {
        return;
    }
    let size = ctx.content_rect().size();
    let out = Dialog::new("outlook", t("价格区间与风险")).width((size.x - 80.0).min(960.0)).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            let labels = LISTS.map(|l| t(l.1));
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let mut at = LISTS.iter().position(|l| l.0 == app.m.set.outlook.list).unwrap_or(0);
            if Segmented::new(&mut at, &labels, "outlook-list").show(ui).changed() {
                app.m.set.outlook.list = LISTS[at].0.into();
                app.m.save();
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            {
                let pick = |ui: &mut Ui, all: &[i64], now: i64, words: &dyn Fn(i64) -> String, id: &str| {
                    let labels: Vec<String> = all.iter().map(|v| words(*v)).collect();
                    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                    let mut at = all.iter().position(|v| *v == now).unwrap_or(0);
                    Segmented::new(&mut at, &labels, id).show(ui).changed().then(|| all[at])
                };
                ui.label(text::rich(t("往后看"), 12.0, 400, k.muted));
                if let Some(v) = pick(ui, &HORIZONS, app.m.set.outlook.days(), &|v| tf!("%d 天", v), "outlook-days") {
                    app.m.set.outlook.days = Some(v);
                    app.m.save();
                }
                ui.add_space(12.0);
                ui.label(text::rich(t("对比过去"), 12.0, 400, k.muted));
                if let Some(v) = pick(ui, &YEARS, app.m.set.outlook.years(), &|v| tf!("%d 年", v), "outlook-years") {
                    app.m.set.outlook.years = Some(v);
                    app.m.save();
                }
            }
        });
        ui.add_space(6.0);
        let list = app.m.set.outlook.list.clone();
        let active = app.m.active_cell().symbol.clone();
        let (mut syms, mut left_out) = (vec![active.clone()], 0);
        match list.as_str() {
            "watch" => {
                let all = app.m.watched_symbols();
                syms = all.iter().filter(|s| app.m.asks_freely(s)).cloned().collect();
                left_out = all.len() - syms.len();
            }
            "chains" => {
                app.m.want_stables();
                syms = app.m.stables.data.iter().flat_map(|d| &d.chains).filter(|c| !c.market.is_empty()).take(10).map(|c| c.market.clone()).collect();
            }
            _ => {}
        }
        for s in &syms {
            app.m.want_daily(s);
        }
        let mut open = None;
        egui::ScrollArea::vertical().max_height((size.y - 190.0).max(200.0)).auto_shrink([false, true]).show(ui, |ui| {
            let sym = if list.is_empty() {
                active
            } else {
                if syms.is_empty() {
                    let words = match list.as_str() {
                        "watch" => t("自选列表为空，请先添加品种"),
                        _ if app.m.stables.loading => t("正在读取稳定币数据…"),
                        _ => tf!("稳定币数据没读到：%s", app.m.stables.err),
                    };
                    EmptyState::new(words).show(ui);
                    return;
                }
                table_of(app, ui, &mut syms);
                if left_out > 0 {
                    ui.label(text::rich(tf!("有 %d 个品种没有列出：它们的数据源每天有次数限制。打开它们的图表再看。", left_out), 12.0, 400, k.muted));
                }
                if !syms.contains(&app.m.outlook.picked) {
                    app.m.outlook.picked = syms[0].clone();
                }
                ui.add_space(10.0);
                app.m.outlook.picked.clone()
            };
            if detail(app, ui, &sym, !list.is_empty()) {
                open = Some(sym);
            }
            ui.add_space(8.0);
            let note = t("「平常」指所选年数内的日收盘价。波动率取最近 90 根日线；过去每一天都只用那天之前的数据来预期，再和之后的实际走势比较。这些只说明过去，不是买卖建议。");
            ui.add(egui::Label::new(text::rich(note, 12.0, 400, k.muted)).wrap());
        });
        open
    });
    if let Some(sym) = out.inner {
        app.m.outlook.open = false;
        let iv = app.m.active_cell().interval.clone();
        app.m.open_synced(&sym, &iv);
        app.m.watch_quotes();
    } else if out.close {
        app.m.outlook.open = false;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rb_core::{Model, outlook::{DAY, Daily}};
    use rb_lang::t;
    use rb_market::Bar;

    use crate::testing::Harness;

    /// 1,200 days that end on `last`, the price swinging about 100.
    pub fn days(now: i64, last: f64) -> Arc<Vec<Bar>> {
        let close = |i: i64| 100.0 + 10.0 * (i as f64 / 9.0).sin() + (i % 3) as f64;
        Arc::new((0..1200).map(|i| {
            let c = if i == 1199 { last } else { close(i) };
            Bar { t: now - (1200 - i) * DAY, o: c, h: c * 1.01, l: c * 0.99, c, v: 1.0, ..Default::default() }
        }).collect())
    }

    fn with(syms: &[(&str, f64)]) -> Harness {
        let mut m = Model::test();
        let now = m.now();
        for (s, last) in syms {
            m.outlook.daily.insert(s.to_string(), (now, Daily::Ready(days(now, *last))));
        }
        Harness::with(m)
    }

    #[test]
    fn the_window_places_the_price_and_answers_a_target() {
        let mut h = with(&[("BTCUSDT", 130.0)]);
        h.click(&t("工具"));
        h.click(&t("价格区间与风险"));
        assert!(h.app().m.outlook.open && h.has_text("130.00") && h.painted().iter().any(|p| p.starts_with("远高于平常 +")), "{:?}", h.painted());
        assert!(h.has_text("未来 30 天可能的波动") && h.has_text("±1.5σ"), "{:?}", h.painted());
        h.click("7 天");
        assert!(h.app().m.set.outlook.days == Some(7) && h.has_text("未来 7 天可能的波动"));
        h.app_mut().m.outlook.target = "1000".into();
        h.run();
        assert!(h.has_text("同样幅度的波动，过去 7 天内有 0.0% 的时候到过"), "{:?}", h.painted());
        h.app_mut().m.outlook.target = "abc".into();
        h.run();
        assert!(h.has_text("请填一个大于 0 的价格"));
        // what is drawn on the chart is switched here
        h.click("画在图表上");
        assert!(h.app().m.set.outlook.lines);
    }

    #[test]
    fn the_watchlist_is_ranked_and_a_row_shows_its_market() {
        let mut h = with(&[("BTCUSDT", 130.0), ("ETHUSDT", 70.0)]);
        h.app_mut().m.set.watch = vec!["BTCUSDT".into(), "ETHUSDT".into()];
        h.app_mut().m.open_outlook();
        h.run();
        h.click("自选列表");
        assert!(h.has_text("70.00") && h.app().m.outlook.picked == "BTCUSDT", "{:?}", h.painted());
        // the watchlist behind the window has one too
        h.click_last("ETH/USDT");
        assert_eq!(h.app().m.outlook.picked, "ETHUSDT");
        assert!(h.painted().iter().any(|p| p.starts_with("远低于平常 −")), "{:?}", h.painted());
        h.click("打开图表");
        assert!(!h.app().m.outlook.open && h.app().m.active_cell().symbol == "ETHUSDT");
    }

    #[test]
    fn prices_keep_the_digits_that_say_something() {
        for (p, want) in [(1834.25, "1,834.25"), (72.96, "72.96"), (2.9, "2.900"), (0.3071, "0.3071"), (0.00168, "0.001680"), (0.0000123, "0.00001230")] {
            assert_eq!(super::price(p), want);
        }
    }
}
