//! Stablecoins by chain, and whether each keeps its peg (rb_core::stables).

use egui::{Align, Layout};
use rb_core::{
    chart::format_volume,
    stables::{Chain, OFF_PEG, root_weights},
    style::clock_text,
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Column, Dialog, EmptyState, Segmented, Table, icons, table, text, theme};

use crate::{app::App, outlook};

const SHOWN: [usize; 3] = [5, 10, 20];

fn dollars(v: f64) -> String {
    format!("${}", format_volume(v))
}

fn change(v: Option<f64>) -> String {
    v.map_or("—".into(), |v| format!("{}{:.1}%", if v < 0.0 { "−" } else { "+" }, v.abs()))
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.stables.open {
        return;
    }
    let width = (ctx.content_rect().width() - 80.0).min(1080.0);
    let out = Dialog::new("stables", t("稳定币")).width(width).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let move_ink = |v: Option<f64>| match v {
            Some(v) if v > 0.05 => k.up,
            Some(v) if v < -0.05 => k.down,
            _ => k.muted,
        };
        let Some(data) = app.m.stables.data.clone() else {
            if app.m.stables.loading {
                EmptyState::new(t("正在读取稳定币数据…")).show(ui);
            } else {
                EmptyState::new(t("稳定币数据没读到")).show(ui);
                ui.label(tf!("%s。检查网络后点「刷新」重试。", app.m.stables.err));
                if ui.add(Button::new(t("刷新")).icon(icons::REFRESH)).clicked() {
                    app.m.refresh_stables();
                }
            }
            return None;
        };
        ui.horizontal(|ui| {
            ui.label(text::rich(dollars(data.total), 20.0, 600, k.text));
            ui.label(text::rich(tf!("30 天 %s", change(data.month)), 13.0, 600, move_ink(data.month)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!app.m.stables.loading, Button::new(t("刷新")).icon(icons::REFRESH)).clicked() {
                    app.m.refresh_stables();
                }
                let at = clock_text(app.m.set.chart.loc().at(app.m.stables.at), app.m.set.chart.clock12);
                ui.label(text::rich(tf!("DefiLlama · %s", at), 12.0, 400, k.muted));
                let labels = SHOWN.map(|n| tf!("前 %d", n));
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                Segmented::new(&mut app.tools.stables_shown, &labels, "stables-shown").show(ui);
            });
        });
        ui.add_space(6.0);
        // Whether the big ones are worth a dollar.
        let off: Vec<_> = data.coins.iter().take(20).filter(|c| c.off.abs() >= OFF_PEG).collect();
        ui.horizontal_wrapped(|ui| {
            for c in data.coins.iter().take(8) {
                let loose = c.off.abs() >= OFF_PEG;
                let words = format!("{} ${:.4}", c.symbol, c.price);
                ui.label(text::rich(words, 12.5, if loose { 600 } else { 400 }, if loose { k.amber } else { k.text }))
                    .on_hover_text(tf!("%s：流通 %s，30 天 %s", c.name, dollars(c.supply), change(c.month)));
                ui.add_space(8.0);
            }
        });
        let words = if off.is_empty() {
            tf!("最大的 20 种都在 1 美元上下 %s%% 以内。", OFF_PEG.to_string())
        } else {
            let names = off.iter().map(|c| format!("{} {}", c.symbol, change(Some(c.off)))).collect::<Vec<_>>().join(", ");
            tf!("偏离 1 美元超过 %s%%：%s", OFF_PEG.to_string(), names)
        };
        ui.label(text::rich(words, 12.0, 400, if off.is_empty() { k.muted } else { k.amber }));
        ui.add_space(8.0);
        let rows: Vec<Chain> = data.chains.iter().take(SHOWN[app.tools.stables_shown.min(2)]).cloned().collect();
        let weights = root_weights(&rows);
        let mut reports = Vec::new();
        for c in &rows {
            app.m.want_daily(&c.market);
            reports.push(app.m.outlook_of(&c.market));
        }
        let coin = |c: &Chain| if c.market.is_empty() { String::new() } else { app.m.names(&c.market).0 };
        let columns = [
            Column::new(t("公链"), 100.0).grow(1.0),
            Column::new(t("稳定币"), 85.0).right(),
            Column::new(t("占比"), 60.0).right(),
            Column::new(t("7 天"), 65.0).right(),
            Column::new(t("30 天"), 65.0).right(),
            Column::new(t("主要是"), 160.0).right(),
            Column::new(t("一年收入"), 85.0).right(),
            Column::new(t("代币价格"), 130.0).right(),
            Column::new(t("平常区间中的位置"), 170.0).right(),
            Column::new(t("指数权重"), 80.0).right(),
        ];
        let shown = Table::new("stables-table", t("稳定币"), &columns).max_height(420.0).shrink().show(
            ui,
            rows.len(),
            |i| if rows[i].market.is_empty() { tf!("%s，没有自己的代币", rows[i].name) } else { tf!("看 %s 的价格区间", rows[i].name) },
            |ui, i, col, _| {
                let c = &rows[i];
                let (s, ink) = match col {
                    0 => (c.name.clone(), k.text),
                    1 => (dollars(c.float), k.text),
                    2 => (format!("{:.1}%", c.share), k.text),
                    3 => (change(c.week), move_ink(c.week)),
                    4 => (change(c.month), move_ink(c.month)),
                    5 => (c.mix.iter().take(2).map(|m| format!("{} {:.0}%", m.0, m.1 * 100.0)).collect::<Vec<_>>().join(", "), k.muted),
                    6 => (c.year.map_or("—".into(), dollars), k.text),
                    7 if c.market.is_empty() => (t("没有代币"), k.muted),
                    7 => (reports[i].as_ref().map_or(coin(c), |r| format!("{} ${}", coin(c), outlook::price(r.price))), k.text),
                    8 => {
                        if let Some(b) = reports[i].as_ref().and_then(|r| r.band) {
                            outlook::strip(ui, ui.max_rect().with_min_x(ui.max_rect().left() + 20.0), b.z);
                        }
                        return;
                    }
                    _ => (weights[i].map_or("—".into(), |w| format!("{w:.1}%")), k.text),
                };
                table::cell(ui, &s, if col == 0 { 600 } else { 400 }, ink.to32());
            },
        );
        ui.add_space(6.0);
        if !app.m.stables.err.is_empty() {
            ui.label(text::rich(tf!("这次没读到新数据，显示的是上次的：%s", app.m.stables.err), 12.0, 400, k.down));
        }
        if !app.m.stables.revenue_err.is_empty() {
            ui.label(text::rich(tf!("公链收入没读到：%s", app.m.stables.revenue_err), 12.0, 400, k.down));
        }
        let note = t("点一行看这条链的代币的价格区间和风险。收入是公链自己留下的部分，Hyperliquid 含它的交易所。指数权重按稳定币数量的平方根分给列出的、有自己代币的公链，这样最大的一条不会盖过其他的。");
        ui.add(egui::Label::new(text::rich(note, 12.0, 400, k.muted)).wrap());
        shown.list.clicked.map(|i| rows[i].market.clone()).filter(|m| !m.is_empty())
    });
    if let Some(market) = out.inner {
        app.m.stables.open = false;
        app.m.set.outlook.list = "chains".into();
        app.m.save();
        app.m.outlook.picked = market;
        app.m.open_outlook();
    } else if out.close {
        app.m.stables.open = false;
    }
}

#[cfg(test)]
mod tests {
    use rb_core::{Model, stables::{Chain, Coin, Stables}};
    use rb_lang::t;

    use crate::testing::Harness;

    #[test]
    fn the_window_lists_chains_and_opens_their_coin() {
        let mut m = Model::test();
        m.stables.at = m.now();
        let chain = |name: &str, market: &str, float: f64| Chain {
            name: name.into(), market: market.into(), float, share: float / 1.3e9, month: Some(-3.0), mix: vec![("USDT".into(), 0.98)], year: Some(55e6), ..Default::default()
        };
        m.stables.data = Some(Stables {
            total: 130e9,
            month: Some(0.4),
            chains: vec![chain("Ethereum", "ETHUSDT", 100e9), chain("Tron", "TRXUSDT", 25e9), chain("Base", "", 5e9)],
            coins: vec![Coin { symbol: "USDT".into(), price: 0.9993, off: -0.07, ..Default::default() }, Coin { symbol: "USDX".into(), price: 0.98, off: -2.0, ..Default::default() }],
        });
        let mut h = Harness::with(m);
        h.click(&t("工具"));
        h.click(&t("稳定币"));
        for words in ["$130.00B", "30 天 +0.4%", "USDT $0.9993", "偏离 1 美元超过 0.5%：USDX −2.0%", "$100.00B", "USDT 98%", "66.7%", "没有代币"] {
            assert!(h.has_text(words), "{words}: {:?}", h.painted());
        }
        h.click("Base，没有自己的代币");
        assert!(h.app().m.stables.open, "there is no price to show");
        h.click("看 Tron 的价格区间");
        assert!(h.app().m.outlook.open && !h.app().m.stables.open);
        assert_eq!(h.app().m.outlook.picked, "TRXUSDT");
    }
}
