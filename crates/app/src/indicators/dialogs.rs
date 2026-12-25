//! The list to add indicators from, and the settings of one on the chart
//! (indicator_view.go).

use std::sync::Arc;

use egui::{Color32, Id, Ui};
use rb_core::{
    indicator::{
        CATEGORIES, IndKind, Indicator, MAX_OFFSET, PARAM_BOOL, PARAM_CHOICE, PARAM_COLOR, PARAM_FIXED, PARAM_NUM_CHOICE, PLOT_HIST,
        PLOT_LINE, ParamDef, SOURCES, built_in_kinds, format_float, kind_of,
    },
    indicator_view::{IND_PAGE_ALL, IND_PAGE_FAV, IND_PAGE_MINE, IND_PAGE_TPL, IND_TABS, PRECISION_OPTS},
    script_draw,
    style::HexColor,
};
use rb_lang::{t, tf};
use rb_pine as pine;
use rb_ui::kit::{
    Button, Checkbox, Color, Dialog, IconButton, NumberField, Segmented, Select, TextField, footer, icons, text,
};

use crate::app::App;

pub(super) fn open_settings(app: &mut App, id: i64) {
    let Some(ind) = app.m.c().and_then(|c| c.indicators.iter().find(|i| i.id == id)).cloned() else { return };
    app.m.ind.before = ind;
    app.m.ind.edit = id;
    app.m.ind.tab = 0;
    app.m.ind.editing = true;
    app.m.ind.dialog = true;
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if app.m.ind.list {
        list(app, ctx);
    }
    if app.m.ind.dialog {
        // the colors the user added are lent to its wells
        crate::drawings::with_colors(app, ctx, |app| settings(app, ctx));
    }
    super::editor::show(app, ctx);
}

/// The kinds whose names hold `query`, all for none: those built in, then
/// the user's.
pub(super) fn search_kinds(mine: &[Arc<IndKind>], query: &str) -> Vec<Arc<IndKind>> {
    let q = query.trim().to_lowercase();
    let found = |k: &IndKind| {
        q.is_empty()
            || format!("{} {} {} {} {} {}", k.key, k.short, k.name, k.alias, k.category, t(&k.name)).to_lowercase().contains(&q)
    };
    built_in_kinds().iter().chain(mine).filter(|k| found(k)).cloned().collect()
}

/// The kinds the list shows for `page` and `query`, in the order of the
/// categories; a query searches them all, the user's among them.
fn hits(app: &App, mine: &[Arc<IndKind>], page: &str, query: &str) -> Vec<Arc<IndKind>> {
    let q = query.trim().to_lowercase();
    if q.is_empty() && page == IND_PAGE_MINE {
        return mine.to_vec();
    }
    let all = search_kinds(mine, &q);
    let on_page = |k: &IndKind| match page {
        IND_PAGE_FAV => app.m.set.fav_kinds.contains(&k.key),
        // the user's are on their own page
        IND_PAGE_ALL => k.category != CATEGORIES[0],
        _ => k.category == page,
    };
    CATEGORIES
        .iter()
        .flat_map(|cat| all.iter().filter(|k| k.category == *cat && (!q.is_empty() || on_page(k))).cloned())
        .collect()
}

/// The name and description the list shows: built-ins their short title and
/// title, the user's scripts the file's name and the script's title.
fn list_name(kind: &IndKind) -> (String, String) {
    if kind.custom.is_empty() {
        return (kind.short.clone(), t(&kind.name));
    }
    let stem = std::path::Path::new(&kind.custom).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (if stem.is_empty() { kind.short.clone() } else { stem }, kind.name.clone())
}

/// Stars `key`, or takes its star off.
fn toggle_fav(app: &mut App, key: &str) {
    let favs = &mut app.m.set.fav_kinds;
    match favs.iter().position(|k| k == key) {
        Some(i) => {
            favs.remove(i);
        }
        None => favs.push(key.to_string()),
    }
    app.m.save();
}

fn list(app: &mut App, ctx: &egui::Context) {
    let mut query = std::mem::take(&mut app.m.ind.query);
    let focus = std::mem::take(&mut app.m.ind.focus);
    if app.m.ind.page.is_empty() {
        app.m.ind.page = if app.m.set.fav_kinds.is_empty() { IND_PAGE_ALL } else { IND_PAGE_FAV }.into();
    }
    let mut page = app.m.ind.page.clone();
    let mine = app.m.my_scripts();
    let (mut add, mut fav, mut del, mut edit) = (None, None, None, None);
    let (mut new, mut paste, mut link, mut folder) = (false, false, false, false);
    let out = Dialog::new("indicators", t("指标")).width(720.0).show(ctx, |ui| {
        let k = rb_ui::kit::theme::palette(ui.ctx());
        let mut field = TextField::search(&mut query, t("搜索指标")).width(680.0).id(Id::unique("indicator-search"));
        if focus {
            field = field.autofocus();
        }
        // The row Enter adds: the arrows move it; a new page or search starts
        // at the first the market can have.
        let searched = Id::unique("indicator-search");
        let cursor = Id::unique("indicator-cursor");
        let (seen, mut idx): (String, usize) = ui.data(|d| d.get_temp(cursor)).unwrap_or_default();
        let step = if ui.memory(|m| m.has_focus(searched)) {
            ui.input_mut(|i| {
                i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) as isize
                    - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) as isize
            })
        } else {
            0
        };
        // Esc closes the list at once, as in Go, not clearing what was typed first.
        let escaped = page != IND_PAGE_TPL && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let typed = field.show(ui);
        let now = hits(app, &mine, &page, &query);
        let at = format!("{page}\0{query}");
        if seen != at {
            idx = now.iter().position(|k| k.live.is_none_or(|l| l.status(&app.m).1)).unwrap_or(0);
        }
        let len = now.len().max(1) as isize;
        idx = (idx.min(now.len().saturating_sub(1)) as isize + step).rem_euclid(len) as usize;
        if typed.submitted {
            if let Some(k) = now.get(idx).filter(|k| k.live.is_none_or(|l| l.status(&app.m).1)) {
                add = Some(k.key.clone());
            }
            typed.response.request_focus();
        }
        ui.data_mut(|d| d.insert_temp(cursor, (at, idx)));
        let searching = !query.trim().is_empty();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(130.0);
                egui::ScrollArea::vertical().id_salt("ind-nav").max_height(420.0).show(ui, |ui| {
                    for p in [IND_PAGE_FAV, IND_PAGE_MINE, IND_PAGE_TPL, IND_PAGE_ALL].into_iter().chain(CATEGORIES.into_iter().skip(1)) {
                        if ui.add(Button::new(t(p)).ghost().selected(page == p && !searching).min_width(120.0)).clicked() {
                            page = p.to_string();
                            query.clear();
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                let found = hits(app, &mine, &page, &query);
                let own = page == IND_PAGE_MINE && !searching;
                if own {
                    ui.horizontal(|ui| {
                        ui.label(text::rich(t("我的脚本"), 15.0, 600, k.text));
                        ui.label(text::rich("Pine Script", 13.0, 400, k.muted));
                    });
                    ui.horizontal_wrapped(|ui| {
                        paste = ui.add(Button::new(t("从剪贴板导入"))).clicked();
                        link = ui.add(Button::new(t("从 URL / Gist 导入…"))).clicked();
                        folder = ui.add(Button::new(t("打开文件夹"))).clicked();
                        new = ui.add(Button::new(t("新建")).primary().name(t("新建指标"))).clicked();
                    });
                }
                if page == IND_PAGE_TPL && !searching {
                    egui::ScrollArea::vertical().id_salt("ind-tpl").max_height(420.0).auto_shrink([false, true]).show(ui, |ui| crate::templates::section(app, ui));
                    return;
                }
                egui::ScrollArea::vertical().id_salt("ind-kinds").max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                    if found.is_empty() {
                        let note = match page.as_str() {
                            _ if searching => tf!("没有找到「%s」", query.trim()),
                            IND_PAGE_FAV => t("点指标前面的 ☆ 收藏，常用的就都在这里。"),
                            IND_PAGE_MINE => t("还没有自己的指标：新建一个，或者从 TradingView 复制 Pine 脚本后点「从剪贴板导入」。"),
                            _ => t("此页没有指标。"),
                        };
                        ui.label(text::rich(note, 13.0, 400, k.muted));
                    }
                    let mut category = "";
                    for (row_at, kind) in found.iter().enumerate() {
                        let chosen = row_at == idx && searching;
                        if page == IND_PAGE_ALL && !searching && kind.category != category {
                            category = kind.category.as_str();
                            ui.add_space(8.0);
                            ui.label(text::rich(t(category), 12.0, 600, k.muted));
                        }
                        let name = if kind.custom.is_empty() { t(&kind.name) } else { kind.name.clone() };
                        let words = if kind.short == name { name.clone() } else { format!("{}  ·  {name}", t(&kind.short)) };
                        let (listed, desc) = list_name(kind);
                        let count = app.m.c().map_or(0, |c| c.indicators.iter().filter(|i| i.kind == kind.key).count());
                        let (hint, ok) = kind.live.map_or((String::new(), true), |l| l.status(&app.m));
                        ui.push_id(&kind.key, |ui| {
                            ui.horizontal(|ui| {
                                let starred = app.m.set.fav_kinds.contains(&kind.key);
                                let (icon, label) =
                                    if starred { (icons::STAR_FILL, tf!("取消收藏 %s", listed)) } else { (icons::STAR, tf!("收藏 %s", listed)) };
                                let mut star = IconButton::new(icon, label).size(20.0).icon_size(13.0);
                                star = if starred { star.color(Color32::from_rgb(0xf0, 0xb9, 0x0b)) } else { star.muted() };
                                if ui.add(star).clicked() {
                                    fav = Some(kind.key.clone());
                                }
                                let label = tf!("添加 %s", listed);
                                let row = if own {
                                    // the file name on top, the script's title or its error beneath
                                    ui.vertical(|ui| {
                                        // a long name stops short of where it draws and the buttons
                                        let short = crate::chart::legend::shorten(&listed, 44);
                                        let row = ui.add_enabled(ok, Button::new(short).ghost().selected(chosen).name(label)).on_hover_text(listed.clone());
                                        let (sub, color) = match () {
                                            _ if !kind.broken.is_empty() => (kind.broken.clone(), k.down),
                                            _ if !ok => (if desc.is_empty() { hint.clone() } else { format!("{desc} · {hint}") }, k.muted),
                                            _ => (desc.clone(), k.muted),
                                        };
                                        if !sub.is_empty() && sub != listed {
                                            ui.horizontal(|ui| {
                                                ui.add_space(12.0);
                                                ui.add(egui::Label::new(text::rich(&sub, 12.0, 400, color)).truncate()).on_hover_text(sub);
                                            });
                                        }
                                        row
                                    })
                                    .inner
                                } else {
                                    ui.add_enabled(ok, Button::new(words).ghost().selected(chosen).name(label))
                                };
                                if chosen && step != 0 {
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    add = Some(kind.key.clone());
                                }
                                if !own && !kind.broken.is_empty() {
                                    ui.label(text::rich(&kind.broken, 12.0, 400, k.down));
                                } else if !own && !ok {
                                    // greyed: the market cannot have it, and why
                                    ui.add(egui::Label::new(text::rich(&hint, 12.0, 400, k.muted)).truncate()).on_hover_text(hint.clone());
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !kind.custom.is_empty() {
                                        let pen = IconButton::new(icons::EDIT, tf!("编辑 %s", listed)).muted().size(18.0).icon_size(12.0);
                                        if ui.add(pen).clicked() {
                                            edit = Some(kind.key.clone());
                                        }
                                    }
                                    if count > 0 {
                                        let gone = IconButton::new(icons::CLOSE, tf!("删除 %s", listed)).muted().size(18.0).icon_size(11.0);
                                        if ui.add(gone).clicked() {
                                            del = app.m.c().and_then(|c| c.indicators.iter().rev().find(|i| i.kind == kind.key)).map(|i| i.id);
                                        }
                                        ui.label(text::rich(tf!("已添加 %d", count), 12.0, 400, k.accent));
                                    }
                                    ui.label(text::rich(t(if kind.pane { "副图" } else { "主图" }), 12.0, 400, k.muted));
                                });
                            });
                        });
                    }
                });
            });
        });
        let mut close = false;
        footer(ui, |_| {}, |ui| close = ui.add(Button::new(t("关闭"))).clicked());
        close || escaped
    });
    app.m.ind.query = query;
    app.m.ind.page = page;
    if let Some(key) = fav {
        toggle_fav(app, &key);
    }
    if let Some(key) = add {
        // a broken script opens to be put right
        match kind_of(&key) {
            Some(k) if !k.broken.is_empty() => app.m.open_editor(&key, ""),
            _ => {
                app.m.add_indicator(&key);
            }
        }
    }
    if let Some(key) = edit {
        app.m.open_editor(&key, "");
    }
    if new {
        app.m.open_editor("", rb_core::script_editor::new_script());
    }
    if paste {
        app.m.import_clipboard();
    }
    if link {
        app.m.open_script_import();
    }
    if folder && let Some(dir) = app.m.indicators_dir() {
        let _ = std::fs::create_dir_all(&dir);
        rb_core::custom::write_readme(&dir);
        app.m.host.open_path(&dir);
    }
    if let Some(id) = del {
        app.m.remove_indicator(id);
    }
    if out.close || out.inner {
        app.m.ind.list = false;
        app.m.ind.page.clear();
    }
}

/// A color well showing `h`, else `def`; picking sets `h`.
fn well(ui: &mut Ui, h: &mut HexColor, def: (u8, u8, u8, u8), name: String) {
    if let Some(picked) = crate::drawings::color_well(ui, name, *h, Color::from_rgba8(def.0, def.1, def.2, def.3), false) {
        *h = picked;
    }
}

fn hex(s: &str) -> (u8, u8, u8, u8) {
    let c = HexColor::parse(s).unwrap_or_default().color();
    (c.r, c.g, c.b, c.a)
}

/// A dropdown of `(value, label)` options over the value `v`.
fn choose(ui: &mut Ui, v: &mut String, opts: &[(String, String)], name: String, width: f32) {
    let labels: Vec<String> = opts.iter().map(|o| t(&o.1)).collect();
    let mut at = opts.iter().position(|o| o.0 == *v).unwrap_or(0);
    if ui.add(Select::new(&mut at, &labels, name).width(width)).changed()
        && let Some(o) = opts.get(at)
    {
        v.clone_from(&o.0);
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|o| (o.0.to_string(), o.1.to_string())).collect()
}

/// The places of the parameters as the settings lay them out: a line each, or
/// those of one inline in a group on one; the text inputs not set left out.
fn param_lines(params: &[ParamDef]) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for (j, pd) in params.iter().enumerate() {
        if pd.kind == PARAM_FIXED {
            continue;
        }
        if let Some(line) = lines.last_mut()
            && !pd.inline.is_empty()
            && params[line[0]].inline == pd.inline
            && params[line[0]].group == pd.group
        {
            line.push(j);
            continue;
        }
        lines.push(vec![j]);
    }
    lines
}

fn param_control(ui: &mut Ui, kind: &IndKind, ind: &mut Indicator, j: usize, width: f32) {
    let pd = &kind.params[j];
    let name = t(&pd.name);
    let label = if name.is_empty() { format!("{} {}", kind.short, tf!("参数 %d", j + 1)) } else { format!("{} {name}", kind.short) };
    let Some(v) = ind.params.get_mut(j) else { return };
    match pd.kind {
        PARAM_BOOL => {
            let mut on = *v != 0.0;
            ui.add(Checkbox::new(&mut on, name).name(label));
            *v = f64::from(u8::from(on));
        }
        PARAM_CHOICE | PARAM_NUM_CHOICE => {
            let mut chosen = if pd.kind == PARAM_CHOICE { (*v as i64).to_string() } else { format_float(*v) };
            choose(ui, &mut chosen, &pd.opts, label, width);
            if let Ok(n) = chosen.parse() {
                *v = n;
            }
        }
        PARAM_COLOR => {
            if let Some((r, g, b, a)) = pine::unpack(*v) {
                let now = HexColor { r, g, b, a, set: true };
                if let Some(c) = crate::drawings::color_well(ui, label, now, Color::from_rgba8(r, g, b, a), false) {
                    *v = pine::pack(c.r, c.g, c.b, c.a);
                }
            }
        }
        _ => {
            ui.add(NumberField::new(v, label).step(pd.step).range(pd.lo..=pd.hi).width(width.min(130.0)));
        }
    }
    if !pd.tip.is_empty() {
        let words = if pd.name.is_empty() { t("说明") } else { tf!("%s 说明", t(&pd.name)) };
        let icon = ui.add(egui::Label::new("ⓘ").sense(egui::Sense::hover()).extend()).on_hover_text(t(&pd.tip));
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &words));
    }
}

fn heading(ui: &mut Ui, words: &str) {
    ui.add_space(8.0);
    let muted = rb_ui::kit::theme::palette(ui.ctx()).muted;
    ui.label(text::rich(words, 12.0, 600, muted));
}

/// 输入: the kind's inputs in their groups, then the source it is worked out
/// from and the bars it is drawn shifted.
fn inputs_page(ui: &mut Ui, kind: &IndKind, ind: &mut Indicator) {
    let mut group: Option<&str> = None;
    let lines = param_lines(&kind.params);
    for line in &lines {
        let first = &kind.params[line[0]];
        if group != Some(first.group.as_str()) {
            heading(ui, &if first.group.is_empty() { t("参数") } else { t(&first.group) });
            group = Some(&first.group);
        }
        ui.horizontal_wrapped(|ui| {
            // a check box carries its name
            let name = if first.kind == PARAM_BOOL { String::new() } else { t(&first.name) };
            if !(first.kind == PARAM_BOOL && line.len() == 1) {
                ui.add_sized([150.0, 24.0], egui::Label::new(name).halign(egui::Align::Min));
            }
            for (n, &j) in line.iter().enumerate() {
                let pd = &kind.params[j];
                if n > 0 && !pd.name.is_empty() && pd.kind != PARAM_BOOL {
                    ui.label(t(&pd.name));
                }
                param_control(ui, kind, ind, j, if line.len() == 1 { 170.0 } else { 100.0 });
            }
        });
    }
    if kind.source || kind.offset {
        heading(ui, &t("数据"));
    }
    if kind.source {
        ui.horizontal(|ui| {
            ui.add_sized([150.0, 24.0], egui::Label::new(t("源")).halign(egui::Align::Min));
            let opts: Vec<_> = SOURCES.iter().map(|o| (o.key.to_string(), o.label.to_string())).collect();
            choose(ui, &mut ind.source, &opts, tf!("%s 源", kind.short), 170.0);
        });
    }
    if kind.offset {
        ui.horizontal(|ui| {
            ui.add_sized([150.0, 24.0], egui::Label::new(t("偏移")).halign(egui::Align::Min));
            ui.add(NumberField::new(&mut ind.offset, tf!("%s 偏移", kind.short)).step(1.0).range(-MAX_OFFSET..=MAX_OFFSET).width(130.0));
            ui.label(t("根K线"));
        });
    }
    if lines.is_empty() && !kind.source && !kind.offset {
        ui.label(t("此指标没有可调参数。"));
    }
}

fn show_box(ui: &mut Ui, on: &mut bool, title: &str) {
    ui.add_sized([170.0, 24.0], |ui: &mut Ui| ui.add(Checkbox::new(on, title).name(tf!("显示 %s", title))));
}

fn width_row(ui: &mut Ui, ind: &mut Indicator, j: usize, title: &str) {
    if let Some(w) = ind.widths.get_mut(j) {
        let mut at = (*w as usize).clamp(1, 4) - 1;
        if Segmented::new(&mut at, &["1", "2", "3", "4"], &format!("{title} {}", t("线宽"))).show(ui).changed() {
            *w = (at + 1) as f64;
        }
    }
}

/// The layers a script draws: (key, name).
fn object_rows(sc: &pine::Script) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for (used, key, name) in [
        (sc.has_boxes, "boxes", "框"),
        (sc.has_labels, "labels", "窗格标签"),
        (sc.has_lines, "lines", "线"),
        (sc.has_tables, "tables", "表格"),
        (sc.has_polylines, "polylines", "多段线"),
        (sc.has_line_fills, "linefills", "线间填充"),
    ] {
        if used {
            rows.push((key.to_string(), t(name)));
        }
    }
    let titled = |title: &str, or: String| if title.is_empty() { or } else { t(title) };
    for (j, h) in sc.hlines.iter().enumerate() {
        rows.push((format!("hline:{j}"), titled(&h.title, tf!("水平线 %d", j + 1))));
    }
    for (j, f) in sc.fills.iter().enumerate().filter(|f| !f.1.hidden) {
        rows.push((format!("fill:{j}"), titled(&f.title, tf!("填充 %d", j + 1))));
    }
    for (j, b) in sc.bgs.iter().enumerate() {
        rows.push((format!("bg:{j}"), titled(&b.title, tf!("背景 %d", j + 1))));
    }
    for (j, b) in sc.barcolors.iter().enumerate() {
        rows.push((format!("barcolor:{j}"), titled(&b.title, tf!("K 线颜色 %d", j + 1))));
    }
    rows
}

/// 样式: each plot's show switch, colors, width and line style, a script's
/// shapes and drawing objects, then its outputs' precision and status line.
fn style_page(ui: &mut Ui, app: &App, kind: &IndKind, ind: &mut Indicator) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let sc = kind.script.as_deref();
    let series = app.m.c().and_then(|c| c.series.get(&ind.id)).filter(|s| s.vm.as_ref().is_some_and(|v| v.err.is_none()));
    let muted = k.muted.to32().to_srgba_unmultiplied();
    let muted = (muted[0], muted[1], muted[2], muted[3]);
    let mut rows = 0;
    for (j, p) in kind.plots.iter().enumerate() {
        if p.hidden || j >= ind.colors.len() {
            continue;
        }
        rows += 1;
        let title = t(p.name.split('|').next().unwrap_or_default());
        ui.push_id(("plot", j), |ui| {
            ui.horizontal(|ui| {
                let mut on = !ind.plot_hidden(kind, j);
                show_box(ui, &mut on, &title);
                ind.set_plot_hidden(kind.plots.len(), j, !on);
                // A script's plot drawn as bars, circles or crosses has no line style.
                let stroked = sc.and_then(|s| s.plots.get(j)).is_none_or(|p| {
                    use pine::*;
                    [STYLE_LINE, STYLE_LINE_BR, STYLE_STEP, STYLE_STEP_BR, STYLE_AREA, STYLE_AREA_BR].contains(&p.style)
                });
                let line_style = |ui: &mut Ui, ind: &mut Indicator| {
                    if !stroked {
                        return;
                    }
                    let mut v = ind.line_style(j).to_string();
                    choose(ui, &mut v, &pairs(&[("0", "实线"), ("1", "虚线"), ("2", "点线")]), tf!("%s线型", title), 90.0);
                    ind.set_line_style(kind.plots.len(), j, v.parse().unwrap_or(0));
                };
                if p.dynamic {
                    ui.label(text::rich(t("颜色随脚本"), 12.0, 400, k.muted));
                    width_row(ui, ind, j, &title);
                    line_style(ui, ind);
                } else if p.style != PLOT_LINE && sc.is_none() {
                    let (up, down) = if p.style == PLOT_HIST { ("零轴上方", "零轴下方") } else { ("上涨", "下跌") };
                    well(ui, &mut ind.colors[j], hex(&p.color), format!("{title}{}{}", t(up), t("颜色")));
                    if let Some(h) = ind.downs.get_mut(j) {
                        well(ui, h, hex(&p.down), format!("{title}{}{}", t(down), t("颜色")));
                    }
                } else {
                    well(ui, &mut ind.colors[j], hex(&p.color), tf!("%s线色", title));
                    width_row(ui, ind, j, &title);
                    line_style(ui, ind);
                }
            });
        });
    }
    if let Some(sc) = sc {
        for (j, sh) in sc.shapes.iter().enumerate() {
            rows += 1;
            let title = if sh.title.is_empty() { tf!("标记 %d", j + 1) } else { t(&sh.title) };
            ui.push_id(("shape", j), |ui| {
                ui.horizontal(|ui| {
                    let key = format!("shape:{j}");
                    let mut on = !ind.item_hidden(&key);
                    show_box(ui, &mut on, &title);
                    ind.set_item_hidden(&key, !on);
                    if !sh.arrow {
                        let mut v = (ind.shape_loc(j, sh) + 1).to_string();
                        let locs = pairs(&[("1", "Bar上方"), ("2", "Bar下方"), ("3", "列上"), ("4", "列下"), ("5", "绝对位置")]);
                        let before = v.clone();
                        choose(ui, &mut v, &locs, tf!("%s位置", title), 120.0);
                        if v != before {
                            ind.set_shape_loc(j, v.parse::<i64>().unwrap_or(1) - 1);
                        }
                    }
                    let mut h = ind.shape_colors.get(j).copied().unwrap_or_default();
                    let def = if sh.color == 0 { muted } else { sh.color.to_be_bytes().into() };
                    let before = h;
                    well(ui, &mut h, def, format!("{title}{}", t("颜色")));
                    if h != before {
                        ind.set_shape_color(j, h);
                    }
                });
            });
        }
        let objects = object_rows(sc);
        if !objects.is_empty() {
            heading(ui, &t("图形对象"));
        }
        for (key, name) in objects {
            rows += 1;
            ui.push_id(&key, |ui| {
                ui.horizontal(|ui| {
                    let mut on = !ind.item_hidden(&key);
                    show_box(ui, &mut on, &name);
                    ind.set_item_hidden(&key, !on);
                    let mut color_well = |ui: &mut Ui, key: &str, label: String| {
                        let def = series.and_then(|s| script_draw::drawing_object_color(&s.objects, s.vm.as_ref()?, key)).unwrap_or(muted);
                        let mut h = ind.draw_color(key).unwrap_or_default();
                        let before = h;
                        well(ui, &mut h, def, label);
                        if h != before {
                            ind.set_draw_color(key, h);
                        }
                    };
                    color_well(ui, &key, format!("{name}{}", t("颜色")));
                    if key == "polylines" && series.is_some_and(|s| s.objects.polylines.iter().any(|p| script_draw::solid(p.fill_color).is_some())) {
                        color_well(ui, "polylines-fill", format!("{name}{}", t("填充颜色")));
                    }
                });
            });
        }
    }
    if rows == 0 {
        ui.label(t("此指标没有可调样式。"));
    }
    heading(ui, &t("输出值"));
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 24.0], egui::Label::new(t("精确度")).halign(egui::Align::Min));
        let mut v = if ind.precision > 0 { (ind.precision - 1).to_string() } else { String::new() };
        let opts: Vec<_> = PRECISION_OPTS.iter().map(|o| (o.key.to_string(), o.label.to_string())).collect();
        choose(ui, &mut v, &opts, t("精确度"), 170.0);
        ind.precision = v.parse::<i64>().map_or(0, |n| n + 1);
    });
    let mut labels = !ind.no_labels;
    ui.add(Checkbox::new(&mut labels, t("价格坐标上的标签")));
    ind.no_labels = !labels;
    let mut values = !ind.no_status_values;
    ui.add(Checkbox::new(&mut values, t("状态行中的值")));
    ind.no_status_values = !values;
    if !kind.params.is_empty() || kind.source || kind.offset {
        heading(ui, &t("输入值"));
        ui.horizontal(|ui| {
            ui.add_sized([150.0, 24.0], egui::Label::new(t("状态行中的输入")).halign(egui::Align::Min));
            let modes = pairs(&[("", "跟随全局"), ("show", "始终显示"), ("hide", "始终隐藏")]);
            choose(ui, &mut ind.legend_inputs, &modes, t("状态行中的输入"), 170.0);
        });
    }
    if (!kind.pane || sc.is_some_and(|s| s.force_overlay)) && kind.key != "vpvr" {
        let mut scaled = !ind.no_scale;
        ui.add(Checkbox::new(&mut scaled, t("参与价格轴自动缩放")));
        ind.no_scale = !scaled;
    }
}

/// 可见范围: the bar sizes it shows on.
fn visibility_page(ui: &mut Ui, custom: &[String], kind: &IndKind, ind: &mut Indicator) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    ui.label(text::rich(t("在这些周期上显示："), 13.0, 600, k.text));
    let ivs = rb_core::chart::intervals_with(custom);
    egui::Grid::new("indicator-intervals").num_columns(3).min_col_width(110.0).show(ui, |ui| {
        for (n, iv) in ivs.iter().enumerate() {
            let mut on = !ind.hidden_on_interval(&iv.key);
            let name = iv.name();
            if ui.add(Checkbox::new(&mut on, name.clone()).name(tf!("%s %s 显示", kind.short, name))).changed() {
                ind.hide_on.retain(|h| *h != iv.key);
                if !on {
                    ind.hide_on.push(iv.key.clone());
                }
            }
            if n % 3 == 2 {
                ui.end_row();
            }
        }
    });
    ui.label(text::rich(t("在没勾的周期上看不到它，也点不到它。"), 12.0, 400, k.muted));
}

fn can_alert(kind: &IndKind) -> bool {
    if !kind.broken.is_empty() || kind.key == "vpvr" || kind.live.is_some() {
        return false;
    }
    kind.script.as_ref().is_some_and(|s| !s.alerts.is_empty() || s.has_alert_call) || kind.plots.iter().any(|p| !p.hidden)
}

/// The backtest's figures on the chart's bars as the indicator is set now:
/// those of the chart's own run, not another.
fn live_figures(ui: &mut Ui, app: &App, id: i64) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let Some(vm) = app.m.c().and_then(|c| c.series.get(&id)).and_then(|s| s.vm.as_ref()) else { return };
    ui.separator();
    if let Some(e) = &vm.err {
        ui.label(text::rich(tf!("运行出错：%s", e.to_string()), 12.0, 400, k.down));
        return;
    }
    let Some(res) = &vm.strategy else { return };
    let count = rb_core::strategy_view::StrategyFigure { title: t("交易次数"), value: res.total_trades.to_string(), ..Default::default() };
    let figures: Vec<_> = rb_core::strategy_view::strategy_figures(res).into_iter().chain([count]).collect();
    let ink = |tone| match tone {
        1 => k.up,
        -1 => k.down,
        2 => k.muted,
        _ => k.text,
    };
    ui.columns(figures.len(), |cols| {
        for (ui, f) in cols.iter_mut().zip(&figures) {
            ui.label(text::rich(&f.title, 11.0, 400, k.muted));
            ui.label(text::rich(&f.value, 13.0, 600, ink(f.ink)));
            if !f.note.is_empty() {
                ui.label(text::rich(&f.note, 11.0, 400, ink(f.note_ink)));
            }
        }
    });
}

fn settings(app: &mut App, ctx: &egui::Context) {
    let id = app.m.ind.edit;
    let found = app.m.c().and_then(|c| c.indicators.iter().find(|i| i.id == id)).cloned();
    let Some((mut ind, kind)) = found.and_then(|i| Some((i.clone(), kind_of(&i.kind)?))) else {
        (app.m.ind.dialog, app.m.ind.editing) = (false, false);
        return;
    };
    let old = ind.clone();
    let title = format!("{} · {}", kind.short, if kind.custom.is_empty() { t(&kind.name) } else { kind.name.clone() });
    let mut tab = app.m.ind.tab.min(IND_TABS.len() - 1);
    let custom_intervals = app.m.set.custom_intervals.clone();
    let strategy = kind.broken.is_empty() && kind.script.as_ref().is_some_and(|s| s.is_strategy);
    if strategy {
        app.m.update_series(&ind);
    }
    let said_id = Id::unique(("strategy-inputs-said", id));
    let mut said: String = ctx.data(|d| d.get_temp(said_id)).unwrap_or_default();
    let (mut import, mut export, mut code, mut alert) = (false, false, false, false);
    let out = Dialog::new("indicator-settings", title).width(540.0).show(ctx, |ui| {
        let tabs: Vec<String> = IND_TABS.iter().map(|s| t(s)).collect();
        let tabs: Vec<&str> = tabs.iter().map(String::as_str).collect();
        ui.horizontal(|ui| {
            Segmented::new(&mut tab, &tabs, &t("指标设置")).show(ui);
            if strategy && tab == 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    export = ui.add(Button::new(t("导出 CSV"))).on_hover_text(t("把现在的参数存成 CSV 文件")).clicked();
                    import = ui.add(Button::new(t("导入 CSV"))).on_hover_text(t("从 CSV 文件填入参数")).clicked();
                });
            }
        });
        if tab == 0 && !said.is_empty() {
            egui::ScrollArea::vertical().id_salt("inputs-said").max_height(60.0).show(ui, |ui| {
                ui.label(text::rich(&said, 12.0, 400, rb_ui::kit::theme::palette(ui.ctx()).text));
            });
        }
        let height = (ui.ctx().content_rect().height() - 220.0).clamp(120.0, 440.0);
        egui::ScrollArea::vertical().id_salt(("ind-settings", tab)).max_height(height).auto_shrink([false, true]).show(ui, |ui| match tab {
            0 => inputs_page(ui, &kind, &mut ind),
            1 => style_page(ui, app, &kind, &mut ind),
            _ => visibility_page(ui, &custom_intervals, &kind, &mut ind),
        });
        if strategy {
            live_figures(ui, app, id);
        }
        let (mut ok, mut cancel, mut reset) = (false, false, false);
        footer(
            ui,
            |ui| {
                reset = ui.add(Button::new(t("恢复默认"))).clicked();
                if can_alert(&kind) {
                    alert = ui.add(Button::new(t("添加警报"))).clicked();
                }
                if !kind.custom.is_empty() {
                    code = ui.add(Button::new(t("编辑代码"))).clicked();
                }
            },
            |ui| {
                ok = ui.add(Button::new(t("确认")).primary()).clicked();
                cancel = ui.add(Button::new(t("取消"))).clicked();
            },
        );
        (ok, cancel, reset)
    });
    app.m.ind.tab = tab;
    let (mut ok, cancel, reset) = out.inner;
    if export {
        let words = app.m.export_strategy_inputs(&kind, &ind);
        if !words.is_empty() {
            said = words;
        }
    }
    if import {
        let words = app.m.import_strategy_inputs(&kind, &mut ind);
        if !words.is_empty() {
            said = words;
        }
    }
    ok |= code || alert; // 编辑代码 and 添加警报 keep what was set
    if reset {
        ind = Indicator { id: ind.id, kind: ind.kind.clone(), hidden: ind.hidden, height: ind.height, ..Default::default() };
        ind.fix();
    }
    if cancel || (out.close && !ok) {
        ind = app.m.ind.before.clone();
    }
    let close = ok || cancel || out.close;
    if ind != old
        && let Some(i) = app.m.c_mut().and_then(|c| c.indicators.iter_mut().find(|i| i.id == id))
    {
        *i = ind;
    }
    ctx.data_mut(|d| d.insert_temp(said_id, if close { String::new() } else { said }));
    if close {
        (app.m.ind.dialog, app.m.ind.editing) = (false, false);
        app.m.save();
        if code {
            app.m.open_editor(&kind.key, "");
        }
        if alert {
            app.m.open_indicator_alert(id);
        }
    }
}
