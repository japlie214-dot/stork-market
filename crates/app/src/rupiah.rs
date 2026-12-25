//! What rupiah buys the most of now (rb_core::rupiah).

use egui::{Align, Layout};
use rb_core::{
    rupiah::{FEE_RUPIAH, FEE_USDT, compare, parse_amount},
    style::clock_text,
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Column, Dialog, EmptyState, Table, TextField, icons, table, text, theme};

use crate::{app::App, util::commas};

const PRESETS: [f64; 4] = [1e6, 1e7, 1e8, 1e9];

fn rupiah(v: f64) -> String {
    format!("Rp{}", commas(&format!("{v:.0}")))
}

fn coins(coin: &str, v: f64) -> String {
    format!("{} {coin}", commas(&if coin.starts_with("USD") { format!("{v:.2}") } else { format!("{v:.8}") }))
}

fn way(via_usdt: bool) -> String {
    t(if via_usdt { "先买 USDT" } else { "直接买" })
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.rupiah.open {
        return;
    }
    let width = (ctx.content_rect().width() - 80.0).min(780.0);
    let out = Dialog::new("rupiah", t("印尼盾比价")).width(width).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            ui.label(text::rich(t("金额"), 12.5, 400, k.muted));
            let typed = TextField::new(&mut app.m.rupiah.amount, t("印尼盾金额")).hint("10.000.000").width(170.0).suffix("IDR").autofocus().show(ui);
            if typed.response.changed()
                && let Some(a) = parse_amount(&app.m.rupiah.amount)
            {
                app.m.set.rupiah.amount = Some(a);
                app.m.save();
            }
            for p in PRESETS {
                let chosen = parse_amount(&app.m.rupiah.amount) == Some(p);
                if ui.add(Button::new(rupiah(p)).ghost().selected(chosen)).clicked() {
                    app.m.rupiah.amount = format!("{p:.0}");
                    app.m.set.rupiah.amount = Some(p);
                    app.m.save();
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let fees = tf!("手续费已含税：印尼盾买 %s，USDT 买 %s", format!("{FEE_RUPIAH}%"), format!("{FEE_USDT}%"));
            ui.label(text::rich(fees, 12.0, 400, k.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!app.m.rupiah.loading, Button::new(t("刷新")).icon(icons::REFRESH)).clicked() {
                    app.m.watch_rupiah();
                }
                if app.m.rupiah.at > 0 && !app.m.rupiah.books.is_empty() {
                    let at = clock_text(app.m.set.chart.loc().at(app.m.rupiah.at), app.m.set.chart.clock12);
                    ui.label(text::rich(tf!("盘口时间 %s", at), 12.0, 400, k.muted));
                }
            });
        });
        ui.add_space(8.0);
        let Some(amount) = parse_amount(&app.m.rupiah.amount) else {
            ui.label(text::rich(t("金额看不懂。请写成 10000000、10.000.000 或 10 jt。"), 13.0, 400, k.down));
            return None;
        };
        if app.m.rupiah.books.is_empty() {
            if app.m.rupiah.loading {
                EmptyState::new(t("正在读取盘口…")).show(ui);
            } else {
                EmptyState::new(t("盘口读取失败")).show(ui);
                ui.label(tf!("%s。检查网络后点「刷新」重试。", app.m.rupiah.err));
            }
            return None;
        }
        let offers = compare(&app.m.rupiah.books, amount);
        let top = offers[0].best().copied();
        if let Some(w) = top {
            ui.label(text::rich(tf!("现在 %s 最划算：%s（%s）", offers[0].coin, coins(offers[0].coin, w.gets), way(w.via_usdt)), 15.0, 600, k.text));
            ui.add_space(6.0);
        }
        let columns = [
            Column::new(t("币种"), 70.0),
            Column::new(t("到手数量"), 150.0).right().grow(1.0),
            Column::new(t("折合印尼盾"), 130.0).right(),
            Column::new(t("比最划算少"), 120.0).right(),
            Column::new(t("怎么买"), 110.0).right(),
            Column::new(t("换另一种买法"), 130.0).right(),
        ];
        let shown = Table::new("rupiah-table", t("印尼盾比价"), &columns).shrink().show(
            ui,
            offers.len(),
            |i| tf!("打开 %s 图表", format!("{}IDR", offers[i].coin)),
            |ui, i, col, _| {
                let o = &offers[i];
                let best = o.best();
                let less = |v: f64| if v < 0.5 { "—".to_string() } else { format!("−{}", rupiah(v)) };
                let (s, color) = match (col, best) {
                    (0, _) => (o.coin.to_string(), k.text),
                    (1, None) => (t("盘口不够深或没读到"), k.muted),
                    (_, None) => (String::new(), k.muted),
                    (1, Some(w)) => (coins(o.coin, w.gets), k.text),
                    (2, Some(w)) => (rupiah(w.worth), k.text),
                    (3, Some(w)) => (top.map_or(String::new(), |t| less(t.worth - w.worth)), k.muted),
                    (4, Some(w)) => (way(w.via_usdt), k.text),
                    (_, Some(w)) => (o.ways.get(1).map_or("—".into(), |other| less(w.worth - other.worth)), k.muted),
                };
                table::cell(ui, &s, if col == 0 || i == 0 && col == 1 { 600 } else { 400 }, color.to32());
            },
        );
        ui.add_space(6.0);
        if !app.m.rupiah.err.is_empty() {
            ui.label(text::rich(tf!("有盘口没读到，相关的买法没有列出：%s", app.m.rupiah.err), 12.0, 400, k.down));
        }
        let note = t("Binance 盘口，Tokocrypto 用的是同一个盘口。已按吃单逐档计算并扣除手续费，折合价按美元盘口中间价。只比较，不下单。");
        ui.add(egui::Label::new(text::rich(note, 12.0, 400, k.muted)).wrap());
        shown.list.clicked.map(|i| format!("{}IDR", offers[i].coin))
    });
    if let Some(sym) = out.inner {
        app.m.close_rupiah();
        let iv = app.m.active_cell().interval.clone();
        app.m.open_synced(&sym, &iv);
        app.m.watch_quotes();
    } else if out.close {
        app.m.close_rupiah();
    }
}

#[cfg(test)]
mod tests {
    use rb_core::Model;
    use rb_lang::t;
    use rb_market::{DepthLevel, OrderBook};

    use crate::testing::Harness;

    /// The window ranks the coins, says an unclear amount is one, and opens the
    /// chart of the row clicked.
    #[test]
    fn the_window_ranks_what_rupiah_buys() {
        let mut h = Harness::with(Model::test());
        h.click(&t("工具"));
        h.click(&t("印尼盾比价"));
        assert!(h.app().m.rupiah.open && h.has_text(&t("正在读取盘口…")), "{:?}", h.painted());
        let level = |price, qty| vec![DepthLevel { price, qty, total: qty }];
        for (sym, price) in [
            ("USDTIDR", 1e4), ("USDCIDR", 1.01e4), ("BTCIDR", 5.1e8), ("ETHIDR", 1.99e7), ("USDCUSDT", 1.0), ("BTCUSDT", 5e4), ("ETHUSDT", 2e3),
        ] {
            let book = OrderBook { bids: level(price, 1e6), asks: level(price, 1e6), ..Default::default() };
            h.app_mut().m.rupiah.books.insert(sym.to_string(), book);
        }
        h.run();
        for words in ["现在 ETH 最划算：0.50139598 ETH（直接买）", "997.78 USDT", "Rp10,027,920"] {
            assert!(h.has_text(words), "{words}: {:?}", h.painted());
        }
        h.click("Rp100,000,000");
        assert_eq!(h.app().m.set.rupiah.amount, Some(1e8));
        assert!(h.has_text("9,977.78 USDT"), "{:?}", h.painted());
        h.app_mut().m.rupiah.amount = "10.5".into();
        h.run();
        assert!(h.has_text(&t("金额看不懂。请写成 10000000、10.000.000 或 10 jt。")));
        h.app_mut().m.rupiah.amount = "10jt".into();
        h.run();
        h.click("打开 ETHIDR 图表");
        assert!(!h.app().m.rupiah.open);
        assert_eq!(h.app().m.active_cell().symbol, "ETHIDR");
    }
}
