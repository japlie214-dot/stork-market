//! The price alerts' dialog (alerts.go).

use egui::{Align, Layout, ScrollArea, Ui};
use rb_core::{
    alerts::{ALERT_CONDS, ALERT_EXPIRIES, ALERT_PLACEHOLDERS, PriceAlert},
    chart::interval_of,
    indicator::kind_of,
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Checkbox, Dialog, IconButton, Segmented, Select, TextField, icons, text, theme};

use crate::app::App;

/// When an alert fired, in the chart's zone: 14:05 today, 12-01 14:05 before.
fn when(app: &App, ms: i64) -> String {
    let zone = app.m.set.chart.loc();
    let (at, now) = (zone.at(ms), zone.at(app.m.now()));
    at.format(if at.date() == now.date() { "%H:%M" } else { "%m-%d %H:%M" }).to_string()
}

fn label(ui: &mut Ui, s: &str) {
    let k = theme::palette(ui.ctx());
    let w = if rb_lang::is_english() { 70.0 } else { 36.0 };
    ui.allocate_ui_with_layout(egui::vec2(w, 30.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        ui.label(text::rich(t(s), 12.0, 400, k.muted));
    });
}

fn segments(ui: &mut Ui, keys: &[&str], labels: &[&str], value: &mut String, name: &str) {
    let labels: Vec<String> = labels.iter().map(|l| t(l)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let mut at = keys.iter().position(|k| k == value).unwrap_or(0);
    if Segmented::new(&mut at, &labels, name).show(ui).changed() {
        *value = keys[at].into();
    }
}

fn form(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let sym = app.m.alerts.form.symbol.clone();
    let (base, _) = app.m.names(&sym);
    let after = app.m.after(&sym);
    let quote = app.m.quotes.get(&sym).map(|q| crate::util::comma_price(&app.m, &sym, q.last));
    let edited = app.m.set.alerts.iter().find(|a| a.id == app.m.alerts.form.edit_id).cloned();
    if edited.is_none() {
        app.m.alerts.form.edit_id = 0;
    }
    let editing = edited.is_some();
    let targets = app.m.alert_targets(&sym);
    if !targets.iter().any(|o| o.0 == app.m.alerts.form.target) {
        app.m.alerts.form.target = "price".into();
    }
    let target = app.m.alerts.form.target.clone();
    let (is_cond, threshold, liq) = match &edited {
        Some(a) => (a.cond == "cond" || a.cond == "call", !a.ind_kind.is_empty() || a.cond == "liq", a.cond == "liq"),
        None => (target.starts_with("cond:") || target.starts_with("call:"), target != "price", target == "liq"),
    };
    let keep_until = edited.as_ref().filter(|a| a.expires_at > 0).map(|a| tf!("到 %s 为止", when(app, a.expires_at)));
    let mut picked = None;
    let mut submit = false;
    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
    ui.horizontal(|ui| {
        label(ui, "品种");
        ui.label(text::rich(base, 14.0, 600, k.text));
        ui.label(text::rich(after, 12.0, 400, k.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(a) = &edited {
                let what = if a.cond == "liq" {
                    t("大额爆仓")
                } else if a.ind_label.is_empty() {
                    t("最新价")
                } else {
                    a.ind_label.clone()
                };
                ui.label(text::rich(what, 13.0, 400, k.text));
                ui.label(text::rich(t("监控"), 12.0, 400, k.muted));
            } else if targets.len() > 1 {
                let names: Vec<String> = targets.iter().map(|o| o.1.clone()).collect();
                let mut at = targets.iter().position(|o| o.0 == target).unwrap_or(0);
                if ui.add(Select::new(&mut at, &names, t("监控对象")).width(210.0)).changed() {
                    picked = Some(targets[at].0.clone());
                }
                ui.label(text::rich(t("监控"), 12.0, 400, k.muted));
            } else if let Some(q) = quote {
                ui.label(text::rich(tf!("现价 %s", q), 12.0, 400, k.muted));
            }
        });
    });
    let f = &mut app.m.alerts.form;
    ui.horizontal(|ui| {
        label(ui, "条件");
        if is_cond {
            ui.label(t("满足警报条件"));
        } else if liq {
            ui.label(t("单笔爆仓金额不小于阈值（币安每秒只推一笔）"));
        } else {
            let keys: Vec<&str> = ALERT_CONDS[..3].iter().map(|o| o.key).collect();
            let names: Vec<&str> = ALERT_CONDS[..3].iter().map(|o| o.label).collect();
            segments(ui, &keys, &names, &mut f.cond, "alert-cond");
        }
    });
    ui.horizontal(|ui| {
        label(ui, "触发");
        let mut mode = String::from(if f.repeat { "every" } else { "once" });
        segments(ui, &["once", "every"], &["仅一次", "每次"], &mut mode, "alert-mode");
        f.repeat = mode == "every";
    });
    ui.horizontal(|ui| {
        if !is_cond {
            let name = if threshold { "阈值" } else { "价格" };
            label(ui, name);
            let mut field = TextField::new(&mut f.price, t(name)).width(150.0);
            if std::mem::take(&mut f.focus) {
                field = field.autofocus();
            }
            let out = field.show(ui);
            submit |= out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        label(ui, "过期");
        let mut keys: Vec<&str> = ALERT_EXPIRIES.iter().map(|o| o.key).collect();
        let mut names: Vec<String> = ALERT_EXPIRIES.iter().map(|o| t(o.label)).collect();
        if f.expiry == "keep" {
            keys.push("keep");
            names.push(keep_until.clone().unwrap_or_else(|| t("保持原样")));
        }
        let mut at = keys.iter().position(|k| *k == f.expiry).unwrap_or(0);
        if ui.add(Select::new(&mut at, &names, t("过期时间")).width(150.0)).changed() {
            f.expiry = keys[at].into();
        }
    });
    ui.horizontal(|ui| {
        label(ui, "消息");
        let mut field = TextField::new(&mut f.note, t("消息")).hint(t("留空则用默认的警报文字")).rows(2).width(ui.available_width());
        if is_cond && std::mem::take(&mut f.focus) {
            field = field.autofocus();
        }
        field.show(ui);
    });
    ui.label(text::rich(tf!("可用占位符：%s", ALERT_PLACEHOLDERS), 11.0, 400, k.muted));
    ui.horizontal(|ui| {
        label(ui, "通知");
        let (mut toast, mut desktop) = (!f.no_toast, !f.no_desktop);
        ui.add(Checkbox::new(&mut toast, t("弹出提示")));
        ui.add(Checkbox::new(&mut desktop, t("桌面通知")));
        (f.no_toast, f.no_desktop) = (!toast, !desktop);
        ui.add(Checkbox::new(&mut f.hook, "Webhook"));
        if f.hook {
            TextField::new(&mut f.webhook, t("Webhook 地址")).hint("https://").width(ui.available_width()).show(ui);
        }
    });
    let err = f.err.clone();
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label(text::rich(err, 12.0, 400, k.down));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            submit |= ui.add(Button::new(t(if editing { "保存警报" } else { "创建警报" })).primary()).clicked();
            cancel = editing && ui.add(Button::new(t("取消编辑"))).clicked();
        });
    });
    if let Some(target) = picked {
        app.m.pick_alert_target(&target);
    }
    if submit {
        app.m.submit_alert();
    } else if cancel {
        app.m.open_alerts(0.0);
    }
}

fn row(app: &mut App, ui: &mut Ui, al: &PriceAlert) {
    let k = theme::palette(ui.ctx());
    let name = app.m.alert_name(&al.symbol);
    let cond = ALERT_CONDS.iter().find(|o| o.key == al.cond).map_or(String::new(), |o| t(o.label));
    let what = if al.ind_kind.is_empty() {
        format!("{cond} {}", app.m.alert_level(al))
    } else if al.cond == "cond" || al.cond == "call" {
        al.ind_label.clone()
    } else {
        let value = kind_of(&al.ind_kind).map_or_else(|| rb_lang::go::format_float(al.price, 'f', -1), |k| app.m.alert_value_text(&k, al.price));
        format!("{} {cond} {value}", al.ind_label)
    };
    let mut sub = t(if al.once { "仅一次" } else { "每次" });
    if let Some(iv) = interval_of(&al.interval) {
        sub = format!("{} · {sub}", iv.name());
    }
    if al.expires_at > 0 {
        sub += &format!(" · {}", tf!("到 %s 为止", when(app, al.expires_at)));
    }
    if !al.webhook_err.is_empty() {
        sub += &format!(" · {}", tf!("Webhook 失败：%s", al.webhook_err));
    } else if !al.webhook.is_empty() {
        sub += " · Webhook";
    }
    if !al.note.is_empty() {
        sub += &format!(" · {}", al.note.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    let expired = al.expired(app.m.now());
    let (state, color) = if !al.active && al.triggered_at > 0 && (al.once || !expired) {
        (tf!("已触发 %s", when(app, al.triggered_at)), k.amber)
    } else if expired {
        (t("已过期"), k.muted)
    } else if !al.active {
        (t("已暂停"), k.muted)
    } else {
        (t("监控中"), k.accent)
    };
    ui.horizontal(|ui| {
        ui.set_min_height(40.0);
        if ui.add(Button::new(name.clone()).ghost().name(tf!("在图表上显示%s", name)).min_width(120.0)).clicked() {
            let iv = if al.interval.is_empty() { app.m.active_cell().interval.clone() } else { al.interval.clone() };
            app.m.alerts.open = false;
            app.m.open_synced(&al.symbol, &iv);
            app.m.watch_quotes();
        }
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 260.0).max(80.0));
            ui.add(egui::Label::new(text::rich(what, 13.0, 600, k.text)).truncate());
            ui.add(egui::Label::new(text::rich(sub, 11.0, 400, k.muted)).truncate());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(IconButton::new(icons::TRASH, t("删除警报")).muted().tooltip(t("删除警报"))).clicked() {
                app.m.delete_alert(al.id);
            }
            let pause = t(if al.active { "暂停" } else { "恢复" });
            if ui.add(Button::new(pause.clone()).ghost().name(tf!("%s这个警报", pause))).clicked() {
                app.m.toggle_alert(al.id);
            }
            if ui.add(Button::new(t("编辑")).ghost().name(t("编辑这个警报"))).clicked() {
                app.m.edit_alert(al.id);
            }
            ui.label(text::rich(state, 11.0, 600, color));
        });
    });
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.alerts.open {
        return;
    }
    let out = Dialog::new("alerts", t("价格警报")).width(660.0).stays_on_outside_click().show(ctx, |ui| {
        form(app, ui);
        ui.separator();
        let mut scope = String::from(if app.m.set.alerts_every { "all" } else { "here" });
        ui.horizontal(|ui| {
            segments(ui, &["here", "all"], &["当前品种", "全部"], &mut scope, "alert-filter");
            let k = theme::palette(ui.ctx());
            let n = app.m.active_alert_count();
            ui.label(text::rich(tf!("%d 个监控中", n), 12.0, 400, k.muted));
        });
        if (scope == "all") != app.m.set.alerts_every {
            app.m.set.alerts_every = scope == "all";
            app.m.save();
        }
        let every = app.m.set.alerts_every;
        let sym = app.m.alerts.form.symbol.clone();
        let shown: Vec<PriceAlert> = app.m.set.alerts.iter().rev().filter(|a| every || a.symbol == sym).cloned().collect();
        if shown.is_empty() {
            ui.label(t("还没有警报。在价格轴上点 ⊕，或在上面填好价格创建一个"));
        }
        ScrollArea::vertical().id_salt("alert-rows").max_height(220.0).show(ui, |ui| {
            for al in &shown {
                row(app, ui, al);
            }
        });
    });
    if out.close {
        app.m.alerts.open = false;
    }
}

#[cfg(test)]
mod tests {
    use rb_core::alerts::ALERT_PLACEHOLDERS;
    use rb_lang::tf;

    use crate::testing::Harness;

    #[test]
    fn an_alert_is_made_listed_and_deleted() {
        let mut h = Harness::new();
        h.click("警报");
        h.click("创建警报");
        assert_eq!(h.app().m.set.alerts.len(), 1);
        h.click("删除警报");
        assert!(h.app().m.set.alerts.is_empty());
    }

    /// alerts_test.go's dialog: a message, a webhook and an expiry, a webhook
    /// that is no web address refused; 编辑 changes it.
    #[test]
    fn message_webhook_and_edit() {
        let mut h = Harness::new();
        h.click("警报");
        assert!(h.has_text(&tf!("可用占位符：%s", ALERT_PLACEHOLDERS)));
        h.click("弹出提示");
        h.click("Webhook");
        let f = &mut h.app_mut().m.alerts.form;
        (f.price, f.note, f.webhook) = ("90000".into(), "{{ticker}} up".into(), "ftp://example.com/hook".into());
        h.click("创建警报");
        assert!(h.app().m.set.alerts.is_empty() && h.has_text("Webhook 地址要是 http:// 或 https:// 开头的网址"));
        h.app_mut().m.alerts.form.webhook = " https://example.com/hook ".into();
        h.app_mut().m.alerts.form.expiry = "7d".into();
        h.click("创建警报");
        let al = h.app().m.set.alerts[0].clone();
        assert!(al.note == "{{ticker}} up" && al.webhook == "https://example.com/hook" && al.no_toast && !al.no_desktop && al.expires_at > 0);
        h.click("编辑这个警报");
        assert!(h.app().m.alerts.form.edit_id == al.id && h.app().m.alerts.form.expiry == "keep" && h.has("保存警报"));
        h.click("Webhook");
        h.app_mut().m.alerts.form.price = "91000".into();
        h.app_mut().m.alerts.form.note = "changed".into();
        h.click("保存警报");
        let got = &h.app().m.set.alerts[0];
        assert!(h.app().m.set.alerts.len() == 1 && got.price == 91000.0 && got.note == "changed" && got.webhook.is_empty() && got.expires_at == al.expires_at);
    }

    /// The indicators' plots are offered, and their alert lets go of its
    /// values when deleted (TestDeleteIndicatorAlertReleasesState).
    #[test]
    fn an_indicator_is_watched_from_the_dialog() {
        let mut h = Harness::new();
        h.app_mut().m.add_indicator("ma").unwrap();
        h.click("警报");
        h.click("监控对象");
        let (key, name) = h.app().m.alert_targets("BTCUSDT")[1].clone();
        h.click(&name);
        assert_eq!(h.app().m.alerts.form.target, key);
        assert!(h.has_text("阈值"));
        h.click("创建警报");
        let al = h.app().m.set.alerts[0].clone();
        assert!(al.ind_kind == "ma" && al.ind_label == name, "{al:?}");
        assert!(h.app().m.alerts.ind_seen.contains_key(&al.id));
        h.click("删除警报");
        let a = &h.app().m.alerts;
        assert!(a.ind_seen.is_empty() && a.ind_prev.is_empty() && a.ind_series.is_empty());
    }

    /// liqs_test.go's 大额爆仓, from the dialog.
    #[test]
    fn a_large_liquidation_from_the_dialog() {
        let mut h = Harness::new();
        h.app_mut().m.open("BTCUSDT.P", "1h");
        h.app_mut().m.open_alerts(100.0);
        h.run();
        h.app_mut().m.pick_alert_target("liq");
        h.run();
        assert!(h.has_text("单笔爆仓金额不小于阈值（币安每秒只推一笔）"));
        assert_eq!(h.app().m.alerts.form.price, "250000");
        h.click("创建警报");
        let al = &h.app().m.set.alerts[0];
        assert!(al.cond == "liq" && al.price == 250_000.0);
    }
}
