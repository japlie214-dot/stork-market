//! Price alerts, notes, news, the economic calendar, the screener, the market
//! map and a day's minutes. Owner: tools.
//!
//! The frame calls every `pub fn` here.

use egui::Ui;
use rb_core::keys::{COMMANDS, key_of, key_text};
use rb_lang::t;
use rb_ui::kit::icons;

use crate::app::App;

#[derive(Default)]
pub struct ToolsUi {
    /// The minutes of a day open over the chart.
    pub intra: Option<rb_core::intraday::Intraday>,
    /// The column range and risk is ordered by.
    pub outlook_sort: Option<rb_ui::kit::Sort>,
    /// Which of the numbers of chains is shown.
    pub stables_shown: usize,
}

/// The prices of the alerts watching `sym`.
pub fn alert_levels(app: &App, sym: &str) -> Vec<f64> {
    app.m.set.alerts.iter().filter(|a| a.active && a.symbol == sym && a.cond != "liq" && a.ind_kind.is_empty()).map(|a| a.price).collect()
}

/// Opens the alerts' dialog, with `price` to set one at.
pub fn open_alerts(app: &mut App, price: Option<f64>) {
    app.m.open_alerts(price.unwrap_or(0.0));
}

/// Opens the minutes of the day whose column is at `x`, on a chart of days;
/// whether it did.
pub fn open_intraday(app: &mut App, x: f32, y: f32) -> bool {
    crate::intraday_view::open(app, x, y)
}

/// The tools' menu of the top bar.
pub fn menu(app: &mut App, ui: &mut Ui) {
    use rb_ui::kit::MenuItem;
    // the key that runs a command now, as the settings bind it
    let keys = app.m.set.keys.clone();
    let keyed = |item: MenuItem, id: &str| match COMMANDS.iter().find(|c| c.id == id).map(|c| key_of(&keys, c)) {
        Some(key) if !key.is_empty() => item.shortcut(key_text(key)),
        _ => item,
    };
    if ui.add(keyed(MenuItem::new(t("盘口深度")).checked(app.m.set.order_book), "order-book")).clicked() {
        crate::flow::toggle_book(app);
    }
    if ui.add(MenuItem::new(t("期权 Gamma（GEX）")).checked(app.m.set.gex)).clicked() {
        app.m.toggle_gex();
    }
    if ui.add(MenuItem::new(t("模拟交易")).checked(app.m.set.paper.on)).clicked() {
        app.m.toggle_paper();
    }
    let items: [(&str, rb_ui::kit::Icon, &str); 9] = [
        ("技术扫描器", icons::SCREENER, "screener"),
        ("市场热力图", icons::MARKET_MAP, "market-map"),
        ("价格区间与风险", icons::RULER, ""),
        ("稳定币", icons::LAYERS, ""),
        ("印尼盾比价", icons::SWITCH, ""),
        ("交易笔记", icons::NOTES, "notes"),
        ("品种新闻", icons::NEWS, ""),
        ("财经日历", icons::CALENDAR, ""),
        ("策略回测", icons::SCREENER, "strategy"),
    ];
    for (label, icon, id) in items {
        if ui.add(keyed(MenuItem::new(t(label)).icon(icon), id)).clicked() {
            match label {
                "价格区间与风险" => app.m.open_outlook(),
                "稳定币" => app.m.open_stables(),
                "印尼盾比价" => app.m.open_rupiah(),
                "交易笔记" => app.m.open_notes(),
                "技术扫描器" => app.m.open_screener(),
                "市场热力图" => app.m.open_market_map(),
                "品种新闻" => app.m.open_news(),
                "财经日历" => app.m.open_calendar(),
                "策略回测" => app.strategy.open = true,
                _ => {}
            }
        }
    }
    if ui.add(MenuItem::new(t("分享图表…")).icon(icons::SHARE)).clicked() {
        app.m.open_share();
    }
}

/// Says, until they save, that the settings did not (Go's noticeBar).
fn save_failed(app: &App, ctx: &egui::Context) {
    if app.m.save_err.is_empty() {
        return;
    }
    let text = rb_lang::tf!("设置没存上，正在重试；现在关掉会丢掉刚才的改动：%s", app.m.save_err.clone());
    egui::Area::new(egui::Id::new("save-failed"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -86.0])
        .show(ctx, |ui| {
            let down = ui.visuals().error_fg_color;
            egui::Frame::popup(ui.style()).stroke(egui::Stroke::new(1.0, down)).show(ui, |ui| {
                ui.set_max_width(640.0);
                ui.add(egui::Label::new(text).wrap());
            });
        });
}

/// view.go's noticeBar: what came into the indicators folder, or went wrong
/// with a script, above the time axis for a few seconds each; 去改 opens the
/// script's editor.
fn notices(app: &mut App, ctx: &egui::Context) {
    const STAY_MS: i64 = 8_000;
    let now = app.m.now();
    app.m.custom.notices.retain(|n| now - n.at <= STAY_MS);
    if app.m.custom.notices.is_empty() {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    let (mut close, mut edit) = (None, None);
    egui::Area::new(egui::Id::new("notices"))
        .order(egui::Order::Foreground)
        // above the replay's and the simulator's buttons at the chart's foot
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(app.area.center().x, app.area.bottom() - 140.0))
        .show(ctx, |ui| {
            for (i, n) in app.m.custom.notices.iter().enumerate() {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_max_width(640.0);
                        ui.add(egui::Label::new(n.text.clone()).truncate());
                        if !n.edit.is_empty() && ui.button(rb_lang::t("去改")).clicked() {
                            edit = Some(n.edit.clone());
                        }
                        let x = rb_ui::kit::IconButton::new(rb_ui::kit::icons::CLOSE, rb_lang::t("关闭提示")).muted().size(22.0);
                        if ui.add(x).clicked() {
                            close = Some(i);
                        }
                    });
                });
            }
        });
    if let Some(i) = close {
        app.m.custom.notices.remove(i);
    }
    if let Some(key) = edit {
        app.m.open_editor(&key, "");
    }
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    save_failed(app, ctx);
    notices(app, ctx);
    crate::intraday_view::dialog(app, ctx);
    crate::alerts::dialog(app, ctx);
    crate::notes::dialog(app, ctx);
    crate::share::dialog(app, ctx);
    crate::screener::dialog(app, ctx);
    crate::rupiah::dialog(app, ctx);
    crate::stables::dialog(app, ctx);
    crate::outlook::dialog(app, ctx);
    crate::news::dialog(app, ctx);
    crate::calendar::dialog(app, ctx);
    crate::marketmap::dialog(app, ctx);
    crate::strategy::dialog(app, ctx);
}

#[cfg(test)]
mod key_tests {
    use crate::testing::Harness;

    #[test]
    fn settings_that_do_not_save_are_told_until_they_do() {
        let mut model = rb_core::Model::test();
        model.save_err = "disk full".into();
        let mut h = Harness::with(model);
        let told = |h: &Harness| h.painted().iter().any(|w| w.contains("disk full"));
        assert!(told(&h), "{:?}", h.painted());
        h.app_mut().m.save_err.clear();
        h.run();
        assert!(!told(&h));
    }

    /// The tools' menu writes each command's key as it is bound now.
    #[test]
    fn the_tools_menu_shows_shortcuts() {
        let mut model = rb_core::Model::test();
        model.set.keys.insert("notes".into(), "Alt+J".into());
        let mut h = Harness::with(model);
        h.click(&rb_lang::t("工具"));
        let words = h.painted();
        for key in ["Alt+D", "Alt+S", "Alt+H", "Alt+J", "Alt+B"] {
            assert!(words.iter().any(|w| w == key), "{key}: {words:?}");
        }
    }
}
