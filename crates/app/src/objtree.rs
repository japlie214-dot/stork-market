//! objtree.go: the object tree, as TradingView's: what is on the chart, by
//! kind. The indicators with an eye, their settings and a delete each; the
//! drawings, the topmost first, with an eye, a lock, their settings, a step up
//! or down the stack and a delete, a click on one selecting it on the chart;
//! and the market's alerts, with a pause and a delete. Changes to the drawings
//! can be undone as on the chart.

use egui::{Align2, Response, Ui, pos2, vec2};
use rb_core::{
    alerts::{ALERT_CONDS, PriceAlert},
    drawing::{Drawing, star_tool_of},
    drawing_style::{has_text, hidden_on},
    indicator::kind_of,
    style::clock_text,
};
use rb_lang::{t, tf};
use rb_ui::kit::{Dialog, Icon, IconButton, icons, text, theme};

use crate::{app::App, bars};

const ROW_H: f32 = 36.0;

/// A row's name and what it says, faint when what it is is hidden or paused,
/// with room for `buttons` at its end.
fn row(ui: &mut Ui, name: &str, icon: Icon, words: &str, sub: &str, faint: bool, chosen: bool, buttons: usize) -> (egui::Rect, Response) {
    let k = theme::palette(ui.ctx());
    let (rect, resp) = bars::row(ui, ROW_H, name, chosen);
    let ink = if faint { k.muted.alpha(0.7) } else { k.text };
    let muted = if faint { k.muted.alpha(0.6) } else { k.muted };
    icon.paint(ui.painter(), egui::Rect::from_center_size(pos2(rect.min.x + 14.0, rect.center().y), vec2(16.0, 16.0)), muted.to32());
    let p = ui.painter().with_clip_rect(rect.with_max_x(rect.max.x - buttons as f32 * 26.0 - 6.0));
    let end = text::paint(&p, pos2(rect.min.x + 30.0, rect.center().y), Align2::LEFT_CENTER, words, 13.0, 500, ink).max.x;
    text::paint(&p, pos2(end + 10.0, rect.center().y), Align2::LEFT_CENTER, sub, 12.0, 400, muted);
    (rect, resp)
}

/// The button `at` places from the row's end.
fn button(ui: &mut Ui, row: egui::Rect, at: usize, icon: Icon, name: &str, on: bool) -> bool {
    let r = egui::Rect::from_center_size(pos2(row.max.x - 14.0 - at as f32 * 26.0, row.center().y), vec2(24.0, 24.0));
    let b = IconButton::new(icon, t(name)).muted().size(24.0).icon_size(13.0);
    if on { ui.put(r, b).clicked() } else { ui.add_enabled_ui(false, |ui| ui.put(r, b)).inner.clicked() }
}

/// A kind's heading and its count, and what to do to have some when none.
fn section(ui: &mut Ui, name: &str, n: usize, empty: &str) {
    let k = theme::palette(ui.ctx());
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(text::rich(t(name), 13.0, 600, k.text));
        ui.label(text::rich(n.to_string(), 12.0, 400, k.muted));
    });
    if n == 0 {
        ui.add(egui::Label::new(text::rich(t(empty), 12.0, 400, k.muted)).wrap());
    }
}

fn indicators(app: &mut App, ui: &mut Ui) {
    let list = app.m.active_cell().indicators.clone();
    let iv = app.m.active_cell().interval.clone();
    section(ui, "指标", list.len(), "还没有指标。顶栏「指标」里添加");
    for ind in &list {
        let Some(kind) = kind_of(&ind.kind) else { continue };
        let name = format!("{} {}", kind.short, ind.param_text()).trim().to_string();
        let hidden = !ind.shows_on(&iv);
        ui.push_id(("tree-ind", ind.id), |ui| {
            let (rect, _) = row(ui, &name, icons::FX, &name, &t(&kind.name), hidden, false, 3);
            let (label, icon) = if hidden { ("显示指标", icons::EYE_OFF) } else { ("隐藏指标", icons::EYE) };
            if button(ui, rect, 2, icon, label, true) {
                if let Some(i) = app.m.c_mut().and_then(|c| c.indicators.iter_mut().find(|i| i.id == ind.id)) {
                    if i.hidden {
                        i.hidden = false;
                    } else if i.hidden_on_interval(&iv) {
                        i.hide_on.retain(|s| *s != iv);
                    } else {
                        i.hidden = true;
                    }
                }
                app.m.save();
            }
            if button(ui, rect, 1, icons::GEAR, "指标设置", true) {
                app.m.draw.tree_open = false;
                // indicators' own opener is private to it
                app.m.ind.before = ind.clone();
                (app.m.ind.edit, app.m.ind.tab, app.m.ind.editing, app.m.ind.dialog) = (ind.id, 0, true, true);
            }
            if button(ui, rect, 0, icons::TRASH, "删除指标", true) {
                app.m.remove_indicator(ind.id);
            }
        });
    }
}

/// What the tree says of `d` beside its name: its text, or where it is.
fn summary(app: &mut App, d: &Drawing) -> String {
    // The average the anchored VWAP is at, where the chart has bars for it.
    let vwap = match (d.kind.as_str(), d.pts.first()) {
        ("avwap", Some(first)) => {
            let (bars, _) = app.m.display_bars();
            rb_core::avwap::compute_anchored_vwap(&bars, first.t).and_then(|(_, pts)| pts.last().map(|p| p.vwap))
        }
        _ => None,
    };
    let at = |t: i64| app.m.set.chart.cross_time(t, app.m.interval_ms());
    let price = |p: f64| crate::util::comma_price(&app.m, &app.m.draw_symbol(), p);
    let Some(first) = d.pts.first() else { return String::new() };
    if !d.text.is_empty() && has_text(&d.kind) {
        let text = d.text.replace('\n', " ");
        return format!("“{}”", rb_core::app::shorten(&text, 28));
    }
    if let Some(v) = vwap {
        return format!("VWAP {}", price(v));
    }
    match d.kind.as_str() {
        "brush" => tf!("%d 个点", d.pts.len()),
        "vline" | "avwap" => at(first.t),
        _ => price(first.p),
    }
}

fn drawings(app: &mut App, ui: &mut Ui) {
    let ds = app.m.drawings().to_vec();
    let iv = app.m.active_cell().interval.clone();
    section(ui, "画线", ds.len(), "还没有画线。左边工具栏里选一个工具画");
    for (i, d) in ds.iter().enumerate().rev() {
        let Some(tool) = star_tool_of(&d.kind) else { continue };
        let id = d.id;
        let hidden = d.hidden || hidden_on(d, &iv);
        let sel = app.m.c().is_some_and(|c| c.draw.sel == id);
        ui.push_id(("tree-draw", id), |ui| {
            let name = tf!("在图表上选中%s", t(tool.label));
            let (rect, resp) = row(ui, &name, crate::drawings::tool_icon(&d.kind), &t(tool.label), &{ summary(app, d) }, hidden, sel, 6);
            // Changes the stack, what can be undone, the selection kept only
            // where it still shows.
            let change = |app: &mut App, f: &dyn Fn(&mut Vec<Drawing>)| {
                app.m.remember("");
                let mut now = app.m.drawings().to_vec();
                f(&mut now);
                let shown = now.iter().map(|d| (d.id, !d.hidden && !hidden_on(d, &iv))).collect::<Vec<_>>();
                app.m.set_drawings(now);
                if let Some(c) = app.m.c_mut()
                    && !shown.contains(&(c.draw.sel, true))
                {
                    c.draw.sel = 0;
                }
                app.m.save();
            };
            let mut acted = false;
            if button(ui, rect, 5, icons::UP, "上移", i + 1 < ds.len()) {
                change(app, &|ds| ds.swap(i, i + 1));
                acted = true;
            }
            if button(ui, rect, 4, icons::DOWN, "下移", i > 0) {
                change(app, &|ds| ds.swap(i, i - 1));
                acted = true;
            }
            let (label, icon) = if d.locked { ("解锁画线", icons::LOCK) } else { ("锁定画线", icons::UNLOCK) };
            if button(ui, rect, 3, icon, label, true) {
                change(app, &|ds| ds.iter_mut().filter(|x| x.id == id).for_each(|x| x.locked = !x.locked));
                acted = true;
            }
            let (label, icon) = if d.hidden { ("显示这条画线", icons::EYE_OFF) } else { ("隐藏这条画线", icons::EYE) };
            if button(ui, rect, 2, icon, label, true) {
                change(app, &|ds| ds.iter_mut().filter(|x| x.id == id).for_each(|x| x.hidden = !x.hidden));
                acted = true;
            }
            if button(ui, rect, 1, icons::GEAR, "画线设置", true) {
                app.m.draw.tree_open = false;
                app.m.open_drawing(id);
                acted = true;
            }
            if button(ui, rect, 0, icons::TRASH, "删除画线", true) {
                change(app, &|ds| ds.retain(|x| x.id != id));
                acted = true;
            }
            if resp.clicked() && !acted && !hidden {
                app.m.draw.tree_open = false;
                app.m.draw.tool.clear();
                if let Some(c) = app.m.c_mut() {
                    (c.draw.sel, c.draw.creating) = (id, None);
                    c.repaint_data();
                }
            }
        });
    }
}

/// The clock's time, and the date before it when not today.
fn when(app: &App, ms: i64) -> String {
    let st = &app.m.set.chart;
    let (at, now) = (st.loc().at(ms), st.loc().at(app.m.now()));
    let clock = clock_text(at, st.clock12);
    if at.date() == now.date() { clock } else { format!("{} {clock}", at.format("%m-%d")) }
}

fn alerts(app: &mut App, ui: &mut Ui) {
    let sym = app.m.active_cell().symbol.clone();
    let list: Vec<PriceAlert> = app.m.set.alerts.iter().rev().filter(|a| a.symbol == sym).cloned().collect();
    section(ui, "价格警报", list.len(), "这个品种还没有警报。价格轴上点 ⊕ 添加");
    for al in &list {
        let id = al.id;
        let cond = ALERT_CONDS.iter().find(|o| o.key == al.cond).map_or(String::new(), |o| t(o.label));
        let what = format!("{cond} {}", app.m.alert_level(al));
        let mut state = if al.active {
            t("监控中")
        } else if al.triggered_at > 0 {
            tf!("已触发 %s", when(app, al.triggered_at))
        } else {
            t("已暂停")
        };
        if !al.note.is_empty() {
            state += &format!(" · {}", al.note);
        }
        ui.push_id(("tree-alert", id), |ui| {
            let (rect, _) = row(ui, &what, icons::ALARM, &what, &state, !al.active, false, 2);
            let (label, icon) = if al.active { ("暂停这个警报", icons::PAUSE) } else { ("恢复这个警报", icons::PLAY) };
            if button(ui, rect, 1, icon, label, true) {
                app.m.change_alerts(|all| all.iter_mut().filter(|a| a.id == id).for_each(|a| a.active = !a.active));
            }
            if button(ui, rect, 0, icons::TRASH, "删除警报", true) {
                app.m.change_alerts(|all| all.retain(|a| a.id != id));
            }
        });
    }
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.draw.tree_open {
        return;
    }
    let out = Dialog::new("object-tree", t("对象树")).width(560.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let sym = app.m.active_cell().symbol.clone();
        let interval = rb_core::chart::interval_of(&app.m.active_cell().interval).map_or_else(String::new, |iv| iv.name());
        ui.label(text::rich(format!("{}{} · {interval}", app.m.names(&sym).0, app.m.after(&sym)), 12.0, 400, k.muted));
        let height = (ui.ctx().content_rect().height() - 140.0).min(560.0);
        egui::ScrollArea::vertical().id_salt("tree-rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            indicators(app, ui);
            drawings(app, ui);
            alerts(app, ui);
        });
    });
    if out.close {
        app.m.draw.tree_open = false;
    }
}
