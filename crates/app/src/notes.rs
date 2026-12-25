//! The trade journal's dialog (notes.go).

use egui::{Align, Layout, ScrollArea};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, EmptyState, IconButton, Segmented, TextField, icons, text, theme};

use crate::app::App;

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.notes.open {
        return;
    }
    let sym = app.m.active_cell().symbol.clone();
    let out = Dialog::new("notes", t("交易笔记")).width(640.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let (base, _) = app.m.names(&sym);
        let counts = (app.m.set.notes.get(&sym).map_or(0, Vec::len), app.m.set.notes.values().map(Vec::len).sum::<usize>());
        ui.horizontal(|ui| {
            ui.label(text::rich(base, 14.0, 600, k.text));
            ui.label(text::rich(app.m.after(&sym), 12.0, 400, k.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let names = [format!("{} {}", t("当前品种"), counts.0), format!("{} {}", t("全部品种"), counts.1)];
                let names = [names[0].as_str(), names[1].as_str()];
                let mut at = usize::from(app.m.set.notes_all);
                if Segmented::new(&mut at, &names, "notes-filter").show(ui).changed() {
                    app.m.set.notes_all = at == 1;
                    app.m.save();
                }
            });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let mut field = TextField::new(&mut app.m.notes.input, t("笔记内容")).hint(t("记录交易思路、入场理由或复盘…")).width((ui.available_width() - 110.0).max(100.0));
            if std::mem::take(&mut app.m.notes.focus) {
                field = field.autofocus();
            }
            let entered = field.show(ui).response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(Button::new(t("添加笔记")).primary()).clicked() || entered {
                let typed = app.m.notes.input.clone();
                if app.m.add_note(&sym, &typed, "").is_some() {
                    app.m.notes.input.clear();
                }
            }
        });
        ui.separator();
        let all = app.m.set.notes_all;
        let entries = app.m.sorted_notes(all, &sym);
        if entries.is_empty() {
            EmptyState::new(t("还没有交易笔记")).icon(icons::NOTES).show(ui);
            ui.label(t("在上方输入思路并按回车保存，会自动记录当前价格与周期"));
        }
        ScrollArea::vertical().id_salt("notes-list").max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
            for e in &entries {
                ui.horizontal(|ui| {
                    if all {
                        let name = app.m.alert_name(&e.sym);
                        if ui.add(Button::new(name.clone()).ghost().name(tf!("切换到 %s", name))).clicked() {
                            app.m.notes.open = false;
                            let iv = app.m.active_cell().interval.clone();
                            app.m.open_synced(&e.sym, &iv);
                            app.m.watch_quotes();
                        }
                    }
                    let at = app.m.set.chart.loc().at(e.note.created_at);
                    let mut meta = at.format("%Y-%m-%d %H:%M").to_string();
                    if let Some(iv) = rb_core::chart::interval_of(&e.note.interval) {
                        meta += &format!(" · {}", iv.name());
                    }
                    if e.note.price > 0.0 {
                        meta += &format!(" · @ {}", crate::util::comma_price(&app.m, &e.sym, e.note.price));
                    }
                    if e.note.author == "agent" {
                        meta += " · AI";
                    }
                    ui.label(text::rich(meta, 11.5, 400, k.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(IconButton::new(icons::TRASH, t("删除笔记")).muted().tooltip(t("删除笔记"))).clicked() {
                            app.m.delete_note(&e.sym, e.note.id);
                        }
                    });
                });
                ui.label(text::rich(e.note.text.clone(), 13.0, 400, k.text));
                ui.separator();
            }
        });
    });
    if out.close {
        app.m.notes.open = false;
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{Harness, SIZE};
    use egui_kittest::kittest::Queryable;
    use egui::{Pos2, vec2};

    /// TestDialogHeaderDragsTheDialog
    #[test]
    fn a_dialogs_header_drags_it_within_the_window_and_it_opens_centred_again() {
        let mut h = Harness::new();
        let close_of = |h: &Harness| -> Pos2 {
            // the dialog's ×, not the window's
            h.kit.query_all_by_label(&rb_lang::t("关闭")).map(|n| n.rect()).find(|r| r.width() < 40.0).map(|r| r.center()).expect("no × on the dialog")
        };
        let open = |h: &mut Harness| -> Pos2 {
            h.app_mut().m.notes.open = true;
            h.run();
            h.run();
            close_of(h)
        };
        // the header beside the close button
        let drag = |h: &mut Harness, by: egui::Vec2| -> Pos2 {
            let from = close_of(h) - vec2(200.0, 0.0);
            h.drag(from, from + by);
            h.run();
            close_of(h)
        };
        let start = open(&mut h);
        let view = h.app().m.active_cell().view;
        let moved = drag(&mut h, vec2(-150.0, 60.0));
        assert!((moved - start - vec2(-150.0, 60.0)).length() < 1.0, "{start:?} -> {moved:?}");
        assert!(h.app().m.active_cell().view == view && h.app().m.notes.open, "the chart moved or the dialog closed");
        h.click_at(close_of(&h));
        assert!(!h.app().m.notes.open);
        h.run();
        assert_eq!(open(&mut h), start, "reopened centred");
        // held within the window: a dialog 640 wide has its × 26 in from its right
        let far = drag(&mut h, vec2(-600.0, -270.0));
        assert!((far.x - (640.0 - 26.0)).abs() < 3.0 && (far.y - 26.0).abs() < 3.0, "past the top left: {far:?}");
        let low = drag(&mut h, vec2(700.0, 500.0));
        assert!((low.x - (SIZE.x - 26.0)).abs() < 3.0 && low.y < SIZE.y - 100.0 && low.y > start.y, "past the bottom right: {low:?}");
    }
}
