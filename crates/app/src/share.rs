//! share.go's dialog, 分享图表: what a snapshot holds, copy it as a link or
//! export it as a file, and open either.

use egui::Sense;
use rb_core::chart::interval_of;
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, TextField, text, theme};

use crate::app::App;

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.share.open {
        return;
    }
    let out = Dialog::new("share", t("分享图表")).width(560.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let sn = app.m.share_snapshot();
        let iv = interval_of(&sn.interval).map_or_else(|| sn.interval.clone(), |iv| iv.name());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::hover());
            crate::symicon::paint(app, ui, r.center(), 20.0, &sn.symbol);
            ui.label(text::rich(app.m.alert_name(&sn.symbol), 14.0, 600, k.text));
            ui.label(text::rich(iv, 12.0, 400, k.muted));
            ui.label(text::rich(tf!("%d 个指标 · %d 个画线 · %d 条笔记", sn.indicators.len(), sn.drawings.len(), sn.notes.len()), 12.0, 400, k.muted));
        });
        ui.add_space(6.0);
        ui.label(text::rich(t("快照只含品种、周期、图表类型、指标（及其用到的自定义 Pine 源码）、画线和笔记，不含任何账户、密码或 API Key。"), 12.0, 400, k.muted));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add(Button::new(t("复制分享链接")).primary()).clicked() {
                app.m.copy_share_link();
            }
            if ui.add(Button::new(t("导出快照文件…"))).clicked() {
                app.m.export_snapshot();
            }
            if ui.add(Button::new(t("导入快照文件…"))).clicked() {
                app.m.import_snapshot();
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 100.0).max(100.0);
            let field = TextField::new(&mut app.m.share.link, t("粘贴分享链接")).hint("openbar://chart/v1/…").width(width);
            let entered = field.show(ui).response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(Button::new(t("打开链接"))).clicked() || entered {
                app.m.open_share_link();
            }
        });
        if !app.m.share.message.is_empty() {
            let color = if app.m.share.failed { k.down } else { k.up };
            ui.add_space(6.0);
            ui.add(egui::Label::new(text::rich(app.m.share.message.clone(), 12.0, 400, color)).wrap());
        }
    });
    if out.close {
        app.m.share.open = false;
    }
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
