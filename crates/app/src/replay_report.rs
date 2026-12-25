//! replay_trade.go's paperReportDialog: the paper account's report, its
//! numbers, its equity curve and its trades; the replay's while replaying,
//! else the live one's.

use egui::{Rect, Sense, Ui, pos2, vec2};
use rb_core::{
    paper::{PaperAccount, PaperStats},
    paper_live::{PAPER_KINDS, exit_text, leverage_text, position_side_text, side_text},
    replay_trade::{format_signed_usd, format_usd, format_whole_usd},
    xlsx::{self, XlsxCell as Cell, XlsxSheet},
};
use rb_lang::{t, tf};
use rb_ui::{
    canvas::{Align, BandPoint, Canvas, LineStyle, with_alpha},
    kit::{self, Button, Color, Dialog, footer, text},
};

use crate::{app::App, chart::pct_text, util::comma_price};
use rb_core::host::FileKind;

/// A trade's row.
const ROW: f32 = 32.0;
/// The columns of the trades: #, market, side, entry, exit, return, gain.
const COLUMNS: [(&str, f32); 7] = [("#", 40.0), ("品种", 110.0), ("方向", 96.0), ("开仓价", 100.0), ("平仓价", 100.0), ("收益率", 80.0), ("净盈亏", 100.0)];

/// Builds the report of `acct`, `id` "replay-report" the replay's; whether it
/// was closed.
pub fn show(app: &mut App, ctx: &egui::Context, acct: &PaperAccount, id: &str, title: String) -> bool {
    let live = id != "replay-report";
    let chart = app.m.c().map_or_else(String::new, |c| c.symbol.clone());
    // The account is valued with the chart's market at `price`, the replay's
    // being "".
    let (valued, price) = if live { (chart.clone(), app.m.paper_mark()) } else { (String::new(), acct.marks.get("").copied().unwrap_or(0.0)) };
    let st = acct.stats(&valued, price);
    let name = |app: &App, sym: &str| {
        let (base, quote) = app.m.names(sym);
        format!("{base}{}", rb_core::app::suffix(&quote))
    };
    let mut reset = false;
    let mut export = false;
    let height = (ctx.content_rect().height() - 48.0).min(640.0);
    let out = Dialog::new(id, title).width(680.0).show(ctx, |ui| {
        let k = kit::theme::palette(ui.ctx());
        let mut sub = tf!("初始资金 %s · 杠杆 %s · 手续费 %s", format_whole_usd(st.initial), leverage_text(acct.leverage), "0.04%");
        if live {
            // the live account trades many markets
            let iv = app.m.c().and_then(|c| rb_core::chart::interval_of(&c.interval)).map(|i| i.name()).unwrap_or_default();
            sub = format!("{} · {iv} · {sub}", name(app, &chart));
        }
        ui.label(text::rich(sub, 12.0, 400, k.muted));
        ui.separator();
        // the header and the footer take 140 of the dialog
        egui::ScrollArea::vertical().max_height(height - 140.0).min_scrolled_height(height - 140.0).auto_shrink([false, false]).show(ui, |ui| {
            current_position(app, ui, acct, &chart, &valued, price, &st);
            cards(ui, acct, &st);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(text::rich(t("资金曲线"), 12.5, 600, k.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(text::rich(tf!("基准 %s", format_whole_usd(st.initial)), 11.5, 400, k.muted)));
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::hover());
            ui.painter().rect_filled(r, 8.0, k.field.to32());
            equity_curve(ui, r, &st);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(text::rich(t("成交记录"), 12.5, 600, k.text));
                ui.label(text::rich(acct.trades.len().to_string(), 12.0, 400, k.muted));
            });
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            cells(ui, head, COLUMNS.map(|(w, _)| (if w == "#" { w.to_string() } else { t(w) }, k.muted)), 11.5);
            if acct.trades.is_empty() {
                let empty = if live { "点「买入」或「卖出」即可记录模拟成交" } else { "回放时点「买入」或「卖出」即可记录模拟成交" };
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(text::rich(t(empty), 12.5, 400, k.muted));
                    ui.add_space(24.0);
                });
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            // Only the rows that show are made, so a report of 20,000 trades
            // costs as much as one of 50.
            let width = ui.available_width();
            let (all, _) = ui.allocate_exact_size(vec2(width, ROW * acct.trades.len() as f32), Sense::hover());
            let clip = ui.clip_rect();
            let first = ((clip.min.y - all.min.y) / ROW).floor().max(0.0) as usize;
            let last = (((clip.max.y - all.min.y) / ROW).ceil().max(0.0) as usize).min(acct.trades.len());
            for n in first..last {
                let tr = &acct.trades[n];
                let at = Rect::from_min_size(pos2(all.min.x, all.min.y + n as f32 * ROW), vec2(width, ROW));
                // the replay's trades are of the chart's market
                let sym = if !tr.symbol.is_empty() { tr.symbol.as_str() } else { chart.as_str() };
                let market = if tr.symbol.is_empty() && live { "—".to_string() } else { name(app, sym) };
                let mut side = if tr.side < 0 { t("空") } else { t("多") };
                let why = exit_text(tr.why);
                if !why.is_empty() {
                    side = format!("{side} {why}");
                }
                let side_color = if tr.side < 0 { k.down } else { k.up };
                let gain = if tr.pnl < 0.0 { k.down } else { k.up };
                let row = [
                    (tr.id.to_string(), k.muted),
                    (market, k.text),
                    (side, side_color),
                    (comma_price(&app.m, sym, tr.entry), k.text),
                    (comma_price(&app.m, sym, tr.exit), k.text),
                    (pct_text(tr.return_pct, 2), gain),
                    (format_signed_usd(tr.pnl), gain),
                ];
                cells(ui, at, row, 12.0);
                ui.painter().hline(at.x_range(), at.max.y, egui::Stroke::new(1.0, k.line.to32().gamma_multiply(0.5)));
            }
        });
        let mut close = false;
        footer(
            ui,
            |ui| {
                reset = ui.add(Button::new(t("重置模拟账户"))).clicked();
                export = ui.add(Button::new(t("导出 Excel")).name(t("把模拟交易记录导出为 Excel 文件"))).clicked();
            },
            |ui| close = ui.add(Button::new(t("关闭")).primary()).clicked(),
        );
        close
    });
    if export {
        export_excel(app, acct, &chart, live);
    }
    if reset {
        if live {
            app.m.set.paper.acct.reset();
            app.m.save();
        } else if let Some(cell) = app.sim.report
            && let Some(c) = app.m.cell_mut(cell)
        {
            c.replay.sim.reset();
        }
        app.m.publish_ui();
    }
    out.close || out.inner
}

/// Saves the account's records as a workbook where the user picks.
fn export_excel(app: &mut App, acct: &PaperAccount, chart: &str, live: bool) {
    let last = app.m.c().and_then(|c| c.bars.last()).map_or(0.0, |b| b.c);
    let (valued, price) = if live { (chart, app.m.paper_mark()) } else { ("", last) };
    let st = acct.stats(valued, price);
    let label = if live { "paper" } else { "replay" };
    let at = chrono::DateTime::from_timestamp_millis(app.m.now()).unwrap_or_default().with_timezone(&chrono::Local);
    let name = format!("{label}-trades-{}.xlsx", at.format("%Y%m%d-%H%M%S"));
    let saved = xlsx::build(&sheets(acct, chart, live, &st)).and_then(|data| app.m.host.save_file(FileKind::Xlsx, &name, &data));
    match saved {
        Err(e) => app.m.say(&tf!("Excel 没导出上：%s", e.to_string())),
        Ok(path) if !path.is_empty() => app.m.say(&tf!("已导出 Excel：%s", path)),
        Ok(_) => {}
    }
}

fn words(row: &[&str]) -> Vec<Cell> {
    row.iter().map(|w| Cell::Text(t(w))).collect()
}

fn time(ms: i64) -> Cell {
    let at = chrono::DateTime::from_timestamp_millis(ms).filter(|_| ms > 0);
    Cell::Text(at.map_or_else(String::new, |at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()))
}

/// The workbook of a simulated account: the live one's positions and orders
/// each in its market, the replay's in `chart`'s.
fn sheets(acct: &PaperAccount, chart: &str, live: bool, st: &PaperStats) -> Vec<XlsxSheet> {
    use Cell::{Number as N, Text};
    let market = |sym: &str| Text(if sym.is_empty() { chart.into() } else { sym.into() });
    let sheet = |name: &str, rows| XlsxSheet { name: t(name), rows };

    let mut summary = vec![words(&["指标", "数值"])];
    if !live {
        summary.push(vec![Text(t("品种")), Text(chart.into())]);
    }
    summary.extend(
        [
            ("初始资金", st.initial),
            ("当前权益", st.equity),
            ("现金", st.cash),
            ("已实现盈亏", st.realized_pnl),
            ("未实现盈亏", st.unrealized),
            ("净盈亏", st.net_pnl),
            ("净收益率 %", st.net_pct),
            ("交易笔数", st.total_trades as f64),
            ("盈利笔数", st.wins as f64),
            ("亏损笔数", st.losses as f64),
            ("胜率 %", st.win_rate),
            ("盈亏比", st.profit_factor),
            ("最大回撤 %", st.max_drawdown),
        ]
        .map(|(name, v)| vec![Text(t(name)), N(v)]),
    );

    let mut trades = vec![words(&["序号", "品种", "方向", "数量", "开仓时间", "平仓时间", "开仓价", "平仓价", "手续费", "盈亏", "收益率 %", "平仓原因"])];
    for tr in &acct.trades {
        // a trade from before they kept their market: the replay's is the chart's
        let sym = match () {
            _ if !tr.symbol.is_empty() => tr.symbol.as_str(),
            _ if !live && !chart.is_empty() => chart,
            _ => "—",
        };
        let side = t(if tr.side < 0 { "空" } else { "多" });
        trades.push(vec![N(tr.id as f64), Text(sym.into()), Text(side), N(tr.qty), time(tr.entry_time), time(tr.exit_time), N(tr.entry), N(tr.exit), N(tr.fee), N(tr.pnl), N(tr.return_pct), Text(exit_text(tr.why))]);
    }

    let mut orders = vec![words(&["订单 ID", "品种", "类型", "方向", "数量", "价格", "下单时间"])];
    for o in &acct.orders {
        let kind = t(PAPER_KINDS[(1 + o.kind.0 as usize).min(2)]);
        orders.push(vec![N(o.id as f64), market(&o.symbol), Text(kind), Text(side_text(o.side)), N(o.qty), N(o.price), time(o.placed)]);
    }

    let mut positions = vec![words(&["品种", "方向", "数量", "开仓价", "手续费", "开仓时间", "止损", "止盈"])];
    for p in &acct.positions {
        positions.push(vec![market(&p.symbol), Text(position_side_text(p.side)), N(p.qty), N(p.entry), N(p.fee), time(p.time), N(p.sl), N(p.tp)]);
    }
    if acct.positions.is_empty() {
        positions.push(vec![Text("—".into()), Text(t("空仓")), N(0.0), N(0.0), N(0.0), time(0), N(0.0), N(0.0)]);
    }

    let mut curve = vec![words(&["序号", "权益"])];
    curve.extend(acct.curve.iter().enumerate().map(|(i, &v)| vec![N(i as f64), N(v)]));

    vec![sheet("绩效摘要", summary), sheet("成交明细", trades), sheet("当前挂单", orders), sheet("当前持仓", positions), sheet("权益曲线", curve)]
}

/// A row of the trades' table, each word in its column.
fn cells(ui: &mut Ui, r: Rect, words: [(String, Color); 7], size: f32) {
    let scale = r.width() / COLUMNS.iter().map(|c| c.1).sum::<f32>();
    let mut x = r.min.x;
    for ((word, color), (_, w)) in words.into_iter().zip(COLUMNS) {
        let at = Rect::from_min_size(pos2(x, r.min.y), vec2(w * scale, r.height()));
        ui.put(at, egui::Label::new(text::rich(word, size, 400, color)).truncate().halign(egui::Align::Min));
        x += w * scale;
    }
}

fn current_position(app: &App, ui: &mut Ui, acct: &PaperAccount, chart: &str, valued: &str, price: f64, st: &PaperStats) {
    let k = kit::theme::palette(ui.ctx());
    ui.label(text::rich(t("当前持仓"), 12.5, 600, k.text));
    ui.label(text::rich(tf!("账户余额 %s · 当前权益 %s", format_usd(st.cash), format_usd(st.equity)), 12.0, 400, k.muted));
    if acct.positions.is_empty() {
        ui.label(text::rich(t("暂无当前持仓"), 12.0, 400, k.muted));
    }
    for p in &acct.positions {
        let sym = if p.symbol.is_empty() { chart } else { &p.symbol };
        let now = acct.mark_of(p, valued, price);
        let (base, quote) = app.m.names(sym);
        let gain = p.gain(now);
        let stop = |v: f64| if v > 0.0 { comma_price(&app.m, sym, v) } else { t("不设") };
        egui::Frame::new().fill(k.field.to32()).corner_radius(8).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let held = tf!("%s · %s · 持仓数量 %s", format!("{base}{}", rb_core::app::suffix(&quote)), position_side_text(p.side), rb_lang::go::format_float(p.qty, 'f', -1));
            ui.label(text::rich(held, 12.0, 600, k.text));
            ui.label(text::rich(tf!("开仓价 %s · 当前价 %s", comma_price(&app.m, sym, p.entry), comma_price(&app.m, sym, now)), 12.0, 400, k.text));
            let color = if gain < 0.0 { k.down } else { k.up };
            ui.label(text::rich(tf!("持仓未实现盈亏 %s", format_signed_usd(gain)), 13.0, 600, color));
            ui.label(text::rich(tf!("止损 %s · 止盈 %s", stop(p.sl), stop(p.tp)), 12.0, 400, k.muted));
        });
    }
}

fn cards(ui: &mut Ui, acct: &PaperAccount, st: &PaperStats) {
    let k = kit::theme::palette(ui.ctx());
    let win = if st.total_trades > 0 { format!("{:.1}%", st.win_rate) } else { "—".into() };
    let (factor, factor_note) = if st.total_trades == 0 {
        ("—".to_string(), String::new())
    } else if st.losses == 0 && st.wins > 0 {
        ("∞".to_string(), t("无亏损"))
    } else {
        (format!("{:.2}", st.profit_factor), String::new())
    };
    let (drawdown, drawdown_color) = if st.max_drawdown >= 0.005 { (format!("-{:.2}%", st.max_drawdown), k.down) } else { ("0.00%".into(), k.text) };
    let moved = if st.net_pnl < 0.0 { k.down } else { k.up };
    let held = if acct.positions.is_empty() { t("空仓") } else { t("持仓中") };
    let rows = [
        [
            (t("模拟权益"), format_usd(st.equity), tf!("可用 %s", format_usd(st.cash)), k.text, k.muted),
            (t("净盈亏"), format_signed_usd(st.net_pnl), pct_text(st.net_pct, 2), moved, moved),
            (t("胜率"), win, tf!("%d胜 / %d负", st.wins, st.losses), k.text, k.muted),
        ],
        [
            (t("盈亏比"), factor, factor_note, k.text, k.muted),
            (t("最大回撤"), drawdown, String::new(), drawdown_color, k.muted),
            (t("成交笔数"), st.total_trades.to_string(), held, k.text, k.muted),
        ],
    ];
    for row in rows {
        ui.columns(3, |cols| {
            for (ui, (title, value, note, color, note_color)) in cols.iter_mut().zip(row) {
                egui::Frame::new().fill(k.field.to32()).corner_radius(8).inner_margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(52.0);
                    ui.label(text::rich(title, 11.5, 400, k.muted));
                    ui.label(text::rich(value, 16.0, 700, color));
                    if !note.is_empty() {
                        ui.label(text::rich(note, 11.5, 400, note_color));
                    }
                });
            }
        });
    }
}

/// The account's equity trade by trade, filled under, over its initial
/// capital's dashed line.
fn equity_curve(ui: &Ui, r: Rect, st: &PaperStats) {
    let k = kit::theme::palette(ui.ctx());
    let initial = [st.initial];
    let curve: &[f64] = if st.equity_curve.is_empty() { &initial } else { &st.equity_curve };
    let area = Rect::from_min_max(r.min + vec2(12.0, 14.0), r.max - vec2(72.0, 14.0));
    let (mut lo, mut hi) = curve.iter().fold((st.initial, st.initial), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let least = (st.initial * 0.005).max(10.0);
    if hi - lo < least {
        let mid = (lo + hi) / 2.0;
        (lo, hi) = (mid - least / 2.0, mid + least / 2.0);
    } else {
        let pad = (hi - lo) * 0.12;
        (lo, hi) = (lo - pad, hi + pad);
    }
    let y = |v: f64| area.min.y + ((hi - v) / (hi - lo)) as f32 * area.height();
    let color = if st.net_pnl < 0.0 { k.down } else { k.up }.to32();
    let mut cv = Canvas::new(ui.painter_at(r.intersect(ui.clip_rect())));
    let px = cv.px();
    let start = cv.mid(y(st.initial));
    cv.dash(pos2(area.min.x, start), pos2(area.max.x, start), px, with_alpha(k.muted.to32(), 0.55), LineStyle::Dashed);
    let mut points: Vec<_> = curve.iter().enumerate().map(|(i, &v)| pos2(area.min.x + area.width() * i as f32 / (curve.len() - 1).max(1) as f32, y(v))).collect();
    if points.len() == 1 {
        points.push(pos2(area.max.x, points[0].y));
    }
    cv.band(points.iter().map(|p| BandPoint { x: p.x, top: p.y, bottom: area.max.y, color: with_alpha(color, 0.14) }));
    cv.polyline(&points, 2.0, color, LineStyle::Solid);
    if curve.len() > 1 && curve.len() <= 32 {
        for &p in &points[1..] {
            cv.circle(p, 2.5, color);
        }
    }
    let end = points[points.len() - 1];
    cv.circle(end, 4.0, k.field.to32());
    cv.circle(end, 3.0, color);
    let last = curve[curve.len() - 1];
    let at = y(last).max(area.min.y + 8.0).min(area.max.y - 8.0);
    let small = text::font(10.5, 400);
    let right = r.max.x - 8.0;
    if (at - area.min.y).abs() > 15.0 {
        cv.label(right, area.min.y + 2.0, &format_whole_usd(hi), &small, k.muted.to32(), Align::End);
    }
    if (at - area.max.y).abs() > 15.0 {
        cv.label(right, area.max.y - 2.0, &format_whole_usd(lo), &small, k.muted.to32(), Align::End);
    }
    cv.label(right, at, &format_whole_usd(last), &text::font(11.0, 600), color, Align::End);
}

#[cfg(test)]
mod tests {
    use rb_core::{
        Model,
        paper::{EXIT_STOP, ORDER_STOP, PaperOrder, PaperTrade},
    };

    use super::*;
    use crate::testing::Harness;

    fn account() -> PaperAccount {
        let mut acct = rb_core::paper::new_paper_account(10_000.0, 10.0);
        acct.trades = vec![
            // from before trades kept their market
            PaperTrade { id: 1, side: 1, qty: 0.1, entry: 100.0, exit: 120.0, pnl: 2.0, entry_time: 1_700_000_000_000, exit_time: 1_700_003_600_000, ..Default::default() },
            PaperTrade { id: 2, symbol: "ETHUSDT".into(), side: -1, qty: 2.0, entry: 3000.0, exit: 3100.0, pnl: -200.0, why: EXIT_STOP, ..Default::default() },
        ];
        acct.orders = vec![PaperOrder { id: 3, symbol: "ETHUSDT".into(), kind: ORDER_STOP, side: -1, qty: 1.0, price: 2900.0, placed: 1_700_014_400_000 }];
        acct
    }

    fn word(c: &Cell) -> String {
        match c {
            Cell::Text(s) => s.clone(),
            Cell::Number(v) => v.to_string(),
            Cell::Bool(v) => v.to_string(),
            Cell::Empty => String::new(),
        }
    }

    /// TestPaperReportExportExcelButton
    #[test]
    fn the_reports_export_button_saves_the_accounts_workbook() {
        let mut m = Model::test();
        m.set.paper.acct = account();
        m.set.paper.acct.report_open = true;
        let mut h = Harness::with(m);
        h.host.log.lock().save_path = "C:/tmp/trades.xlsx".into();
        h.click(&t("把模拟交易记录导出为 Excel 文件"));
        let (kind, name, data) = h.host.log.lock().saved.pop().expect("nothing saved");
        assert_eq!(kind, FileKind::Xlsx);
        assert!(name.starts_with("paper-trades-") && name.ends_with(".xlsx"), "{name}");
        let parts = data.windows(4).filter(|w| w == b"PK\x01\x02").count();
        assert_eq!((&data[..2], parts), (&b"PK"[..], 10));
    }

    #[test]
    fn a_workbooks_rows_say_each_trades_market_side_and_why() {
        let acct = account();
        let st = acct.stats("BTCUSDT", 100.0);
        let all = sheets(&acct, "BTCUSDT", true, &st);
        let row = |sheet: usize, row: usize| all[sheet].rows[row].iter().map(word).collect::<Vec<_>>();
        assert_eq!((row(1, 1)[1].as_str(), row(1, 2)[1].as_str()), ("—", "ETHUSDT"));
        assert_eq!((row(1, 2)[2].as_str(), row(1, 2)[3].as_str(), row(1, 2)[11].as_str()), ("空", "2", "止损"));
        assert_eq!(row(2, 1)[1..5], ["ETHUSDT", "触发单", "卖", "1"]);
        // the replay's are of the chart's market
        assert_eq!(sheets(&acct, "BTCUSDT", false, &st)[1].rows[1][1], Cell::Text("BTCUSDT".into()));
    }

    /// Nothing in an exported workbook is left in Chinese in English.
    #[test]
    fn an_english_workbook_has_no_chinese() {
        let _lang = rb_lang::scoped("en");
        let acct = account();
        let st = acct.stats("BTCUSDT", 100.0);
        for sh in sheets(&acct, "BTCUSDT", true, &st) {
            let words = sh.rows.iter().flatten().map(word).chain([sh.name.clone()]);
            for w in words {
                assert!(!w.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{}: {w:?}", sh.name);
            }
        }
    }
}
