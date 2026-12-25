//! The technical screener's window (screener.go).

use egui::{Align, Layout};
use rb_core::screener::{SCREENER_COLS, SCREENER_FILTERS, SCREENER_INTERVALS, ScreenerRating, ScreenerRow, matches_screener_filter};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Column, Dialog, Segmented, Sort, Table, footer, icons, table, text, theme};

use crate::app::App;

fn num(v: f64, f: impl FnOnce(f64) -> String) -> String {
    if v.is_nan() { "—".into() } else { f(v) }
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.screener.open {
        return;
    }
    let width = (ctx.content_rect().width() - 80.0).min(860.0);
    let out = Dialog::new("screener", t("技术扫描器")).width(width).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let mut rescan = false;
        ui.horizontal(|ui| {
            let mut iv = SCREENER_INTERVALS.iter().position(|i| *i == app.m.set.screener.interval).unwrap_or(2);
            if Segmented::new(&mut iv, &SCREENER_INTERVALS, "screener-interval").show(ui).changed() {
                app.m.set.screener.interval = SCREENER_INTERVALS[iv].into();
                app.m.save();
                rescan = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                rescan |= ui.add(Button::new(t("刷新")).icon(icons::REFRESH)).clicked();
                let all = &app.m.screener.rows;
                let done = all.iter().filter(|r| !r.loading).count();
                ui.label(text::rich(tf!("已扫描 %d/%d", done, all.len()), 12.0, 400, k.muted));
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for o in SCREENER_FILTERS {
                let count = app.m.screener.rows.iter().filter(|r| matches_screener_filter(r, o.key)).count();
                let words = if count > 0 || o.key.is_empty() { format!("{}  {count}", t(o.label)) } else { t(o.label) };
                let chosen = app.m.set.screener.filter == o.key;
                if ui.add(Button::new(words).name(t(o.label)).ghost().selected(chosen)).clicked() && !chosen {
                    app.m.set.screener.filter = o.key.into();
                    app.m.save();
                }
            }
        });
        ui.add_space(6.0);
        if rescan {
            app.m.run_screener();
        }
        let columns: Vec<Column> = SCREENER_COLS
            .iter()
            .map(|&(_, label, w, align)| {
                let c = if w == 0.0 { Column::new(t(label), 120.0).grow(1.0) } else { Column::new(t(label), w) };
                match align {
                    1.. => c.right().sortable(),
                    0 => Column { align: Align::Center, ..c }.sortable(),
                    _ => c.sortable(),
                }
            })
            .collect();
        let rows: Vec<ScreenerRow> = app.m.screener_visible_rows();
        let was = SCREENER_COLS.iter().position(|c| c.0 == app.m.set.screener.sort_col).map(|column| Sort { column, descending: app.m.set.screener.sort_desc });
        let mut sort = was;
        let names: Vec<(String, String)> = rows.iter().map(|r| {
            let (base, quote) = app.m.names(&r.symbol);
            (base, quote)
        }).collect();
        let shown = Table::new("screener-table", t("技术扫描器"), &columns).sort(&mut sort).max_height(420.0).show(
            ui,
            rows.len(),
            |i| {
                let sym = &rows[i].symbol;
                let mut name = format!("{}{}", names[i].0, rb_core::app::suffix(&names[i].1));
                if rb_market::is_perp(sym) {
                    name += ".P";
                }
                let tag = rb_core::app::exchange_tag(sym);
                if !tag.is_empty() {
                    name = format!("{name} {tag}");
                }
                tf!("切换到 %s", name)
            },
            |ui, i, col, _| {
                let r = &rows[i];
                let dir = |v: f64| if v > 0.0 { k.up } else if v < 0.0 { k.down } else { k.muted };
                let (s, color) = match SCREENER_COLS[col].0 {
                    "sym" => (format!("{}{}", names[i].0, rb_core::app::suffix(&names[i].1)), k.text),
                    _ if r.loading => (if col == 1 { t("加载中…") } else { String::new() }, k.muted),
                    _ if !r.err.is_empty() => (if col == 1 { t("扫描失败") } else { String::new() }, k.down),
                    "last" => (num(r.last, |v| crate::util::comma_price(&app.m, &r.symbol, v)), k.text),
                    "chg" => (num(r.change_pct, |v| format!("{v:+.2}%")), dir(r.change_pct)),
                    "rsi" => (num(r.rsi, |v| format!("{v:.1}")), if r.rsi < 30.0 { k.up } else if r.rsi > 70.0 { k.down } else { k.text }),
                    "macd" => match r.macd_cross {
                        1 => (t("金叉"), k.up),
                        -1 => (t("死叉"), k.down),
                        _ if r.macd_hist > 0.0 => (t("多头"), k.up),
                        _ if r.macd_hist < 0.0 => (t("空头"), k.down),
                        _ => ("—".into(), k.muted),
                    },
                    "ema" => match r.ema_trend {
                        2.. => (t("多头排列"), k.up),
                        ..=-2 => (t("空头排列"), k.down),
                        _ => (t("震荡|趋势"), k.muted),
                    },
                    "rvol" => (num(r.rvol, |v| format!("{v:.1}x")), if r.rvol >= 1.5 { k.amber } else { k.text }),
                    _ => match r.rating {
                        ScreenerRating::StrongBuy => (t("强烈买入"), k.up),
                        ScreenerRating::Buy => (t("买入"), k.up),
                        ScreenerRating::Sell => (t("卖出"), k.down),
                        ScreenerRating::StrongSell => (t("强烈卖出"), k.down),
                        ScreenerRating::Neutral => (t("中性"), k.muted),
                    },
                };
                // the badges' columns are centered
                if SCREENER_COLS[col].3 == 0 {
                    ui.centered_and_justified(|ui| ui.label(text::rich(&s, 12.5, 400, color)));
                } else {
                    table::cell(ui, &s, if col == 0 { 600 } else { 400 }, color.to32());
                }
            },
        );
        // A click on a column's name turns its order, as Go does.
        if sort != was {
            let col = sort.or(was).map_or(7, |s| s.column);
            app.m.toggle_screener_sort(SCREENER_COLS[col].0);
        }
        if rows.is_empty() {
            let words = if app.m.screener.rows.is_empty() { "自选列表为空，请先添加品种" } else { "当前筛选条件下没有匹配的品种" };
            ui.vertical_centered(|ui| ui.label(text::rich(t(words), 13.0, 400, k.muted)));
        }
        let mut close = false;
        footer(
            ui,
            |ui| {
                ui.label(text::rich(t("点击任意一行切换到对应品种与周期"), 12.0, 400, k.muted));
            },
            |ui| close = ui.add(Button::new(t("关闭")).primary()).clicked(),
        );
        (shown.list.clicked.map(|i| rows[i].symbol.clone()), close)
    });
    let (picked, closed) = out.inner;
    if let Some(sym) = picked {
        app.m.close_screener();
        let iv = app.m.set.screener.interval.clone();
        app.m.open_synced(&sym, &iv);
        app.m.watch_quotes();
    } else if out.close || closed {
        app.m.close_screener();
    }
}

#[cfg(test)]
#[path = "screener_tests.rs"]
mod tests;
