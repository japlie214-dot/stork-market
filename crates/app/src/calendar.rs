//! The week's economic calendar (calendar.go).

use egui::{Align, Layout, ScrollArea};
use rb_core::{
    calendar::Impact,
    style::{clock_text, format_date, weekday},
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, EmptyState, icons, text, theme};

use crate::app::App;

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.cal.open {
        return;
    }
    let out = Dialog::new("calendar", t("财经日历")).width(720.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            for (name, high) in [("全部", false), ("高重要性", true)] {
                if ui.add(Button::new(t(name)).ghost().selected(app.m.cal.high_only == high)).clicked() {
                    app.m.cal.high_only = high;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!app.m.cal.loading, Button::new(t("刷新"))).clicked() {
                    app.m.refresh_calendar();
                }
                ui.label(text::rich(t("本周 · ForexFactory"), 12.0, 400, k.muted));
            });
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(Button::new(t("全部货币")).ghost().selected(app.m.cal.currency.is_empty())).clicked() {
                app.m.cal.currency.clear();
            }
            for c in app.m.cal.currencies() {
                if ui.add(Button::new(c.clone()).ghost().selected(app.m.cal.currency == c)).clicked() {
                    app.m.cal.currency = c;
                }
            }
        });
        ui.separator();
        let s = &app.m.cal;
        let events = s.shown_events();
        if s.loading && s.events.is_empty() {
            EmptyState::new(t("正在加载财经日历…")).icon(icons::CALENDAR).show(ui);
        } else if !s.err.is_empty() && s.events.is_empty() {
            EmptyState::new(t("财经日历加载失败")).icon(icons::CALENDAR).show(ui);
            ui.label(tf!("%s。检查网络后点「刷新」重试。", s.err));
        } else if events.is_empty() {
            EmptyState::new(t("没有符合筛选的事件")).icon(icons::CALENDAR).show(ui);
        } else {
            let zone = app.m.set.chart.loc();
            let (date_format, clock12) = (app.m.set.chart.date_format.clone(), app.m.set.chart.clock12);
            ScrollArea::vertical().id_salt("cal-list").max_height(440.0).auto_shrink([false, true]).show(ui, |ui| {
                let mut day = String::new();
                for e in &events {
                    let at = zone.at(e.at);
                    let date = format_date(at, &date_format);
                    if date != day {
                        day = date;
                        ui.label(text::rich(format!("{} {day}", weekday(at)), 12.0, 600, k.muted));
                    }
                    let dot = match e.impact {
                        Impact::High => k.down,
                        Impact::Medium => k.amber,
                        Impact::Low => k.amber.alpha(0.45),
                        Impact::None => k.muted.alpha(0.4),
                    };
                    let dash = |v: &str| if v.is_empty() { "—".to_string() } else { v.to_string() };
                    ui.horizontal(|ui| {
                        ui.label(text::rich(clock_text(at, clock12), 12.0, 400, k.muted));
                        ui.label(text::rich(e.currency.clone(), 12.0, 600, k.text));
                        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, dot.to32());
                        ui.label(text::rich(e.title.clone(), 13.0, if e.impact == Impact::High { 600 } else { 400 }, k.text));
                        if e.impact == Impact::High {
                            ui.label(text::rich(t("高|重要性"), 11.0, 600, k.down));
                        }
                    });
                    ui.label(text::rich(tf!("实际 %s · 预期 %s · 前值 %s", dash(&e.actual), dash(&e.forecast), dash(&e.previous)), 11.5, 400, k.muted));
                }
            });
        }
    });
    if out.close {
        app.m.cal.open = false;
    }
}
