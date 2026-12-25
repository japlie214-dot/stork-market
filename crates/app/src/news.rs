//! The news of the chart's market (news.go).

use egui::{Align, Layout, ScrollArea};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, EmptyState, icons, text, theme};

use crate::app::App;

/// How long ago `at` was, the date past a day.
fn ago(app: &App, at: i64) -> String {
    let d = app.m.now() - at;
    if d < 60_000 {
        t("刚刚")
    } else if d < 3_600_000 {
        tf!("%d 分钟前", d / 60_000)
    } else if d < 86_400_000 {
        tf!("%d 小时前", d / 3_600_000)
    } else {
        app.m.set.chart.loc().at(at).format("%Y-%m-%d %H:%M").to_string()
    }
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.news.open {
        return;
    }
    let out = Dialog::new("news", t("品种新闻")).width(640.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let sym = app.m.active_cell().symbol.clone();
        ui.horizontal(|ui| {
            ui.label(text::rich(app.m.alert_name(&sym), 14.0, 600, k.text));
            ui.label(text::rich(format!("Yahoo Finance · {}", app.m.news.query), 12.0, 400, k.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!app.m.news.loading, Button::new(t("刷新"))).clicked() {
                    app.m.refresh_news(true);
                }
            });
        });
        // One of the watchlist's markets shows it on the chart, and its news.
        ui.horizontal_wrapped(|ui| {
            for other in app.m.watched_symbols().into_iter().take(10) {
                let name = app.m.alert_name(&other);
                if ui.add(Button::new(name.clone()).ghost().selected(other == sym).name(tf!("切换到 %s", name))).clicked() {
                    let iv = app.m.active_cell().interval.clone();
                    app.m.open_synced(&other, &iv);
                    app.m.watch_quotes();
                    app.m.refresh_news(false);
                }
            }
        });
        ui.separator();
        let s = &app.m.news;
        if s.loading {
            EmptyState::new(t("正在加载新闻…")).icon(icons::NEWS).show(ui);
        } else if !s.err.is_empty() {
            EmptyState::new(t("新闻加载失败")).icon(icons::NEWS).show(ui);
            ui.label(tf!("%s。检查网络后点「刷新」重试。", s.err));
        } else if s.items.is_empty() {
            EmptyState::new(tf!("暂时没有 %s 的相关新闻", app.m.alert_name(&sym))).icon(icons::NEWS).show(ui);
        } else {
            let items = s.items.clone();
            ScrollArea::vertical().id_salt("news-list").max_height(440.0).auto_shrink([false, true]).show(ui, |ui| {
                for n in &items {
                    if ui.link(text::rich(n.title.clone(), 13.5, 500, k.text)).clicked() {
                        app.m.host.open_url(&n.link);
                    }
                    ui.label(text::rich(format!("{}  {}", n.publisher, ago(app, n.at)), 11.5, 400, k.muted));
                    ui.separator();
                }
            });
        }
    });
    if out.close {
        app.m.news.open = false;
    }
}
