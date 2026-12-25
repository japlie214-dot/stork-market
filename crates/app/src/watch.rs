//! The watchlist, right of the charts or in a band under them, and the symbol
//! search. Owner: watchlist.
//!
//! The frame calls every `pub fn` here.

use egui::{Align, Layout, Rect, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rb_core::app_lists::HitGroup;
use rb_core::symsearch::{search_venues, section_label, symbol_exchange};
use rb_core::view::{CHART_MIN_W, DETAIL_MAX_H, DETAIL_MIN_H, SortBy, WATCH_FOLD_W, WATCH_MAX_W, WATCH_MIN_H, WATCH_MIN_W};
use rb_core::watchcols::{COL_MAX_W, COL_MIN_W, WATCH_COLUMNS, WatchColPref};
use rb_core::watchlist::{FLAG_COLORS, NAMINGS, WatchRow, flag_color_of};
use rb_lang::{t, tf};
use rb_market as market;
use rb_ui::kit::{Button, Dialog, IconButton, MenuItem, TextField, context_menu, icons, text, theme};
use rb_ui::kit::menu::{menu, separator, submenu};

use crate::{app::App, util};

const ROW_H: f32 = 40.0;
/// The room right of the numbers, where a hovered row's button to remove it is.
const REMOVE_PAD: f32 = 22.0;
/// How many hits the search shows.
const HITS: usize = 100;
const HEAD_H: f32 = 30.0;

#[derive(Debug, Default)]
pub struct WatchUi {
    /// The search's text as typed, and the row the keys are on.
    pub query: String,
    pub at: usize,
    opened: bool,
    /// The row or heading being dragged, as its place in the list.
    drag: Option<usize>,
}

/// The column's width, as wide as the window lets it be.
pub fn width(app: &App, window_w: f32) -> f32 {
    let st = &app.m.set.chart;
    if st.watch_folded {
        return WATCH_FOLD_W;
    }
    let most = (window_w - CHART_MIN_W).clamp(WATCH_MIN_W, WATCH_MAX_W);
    (st.watch_w as f32).clamp(WATCH_MIN_W, most)
}

/// Adds `sym` to the watchlist shown, or takes it out.
pub fn toggle(app: &mut App, sym: &str) {
    let base = app.m.names(sym).0;
    if app.m.watched(sym) {
        app.m.unwatch(sym);
        app.m.say(&tf!("已把 %s 移出自选", base));
    } else {
        app.m.watch(sym);
        app.m.say(&tf!("已把 %s 加入自选", base));
    }
}

/// Shows the market `by` rows down the watchlist as it shows, around from the
/// bottom to the top: -1 for the one above.
pub fn step(app: &mut App, by: isize) {
    let list: Vec<String> = app.m.watch_rows().into_iter().filter(|r| !r.sym.is_empty()).map(|r| r.sym).collect();
    if list.is_empty() {
        return;
    }
    let cur = app.m.active_cell();
    let (sym, iv) = (cur.symbol.clone(), cur.interval.clone());
    let at = list.iter().position(|s| *s == sym);
    let next = match at {
        Some(i) => (i as isize + by).rem_euclid(list.len() as isize) as usize,
        None if by > 0 => 0,
        None => list.len() - 1,
    };
    app.m.watch_ui.reveal = list[next].clone();
    app.m.open_synced(&list[next], &iv);
}

fn open(app: &mut App, sym: &str) {
    let iv = app.m.active_cell().interval.clone();
    app.m.open_synced(sym, &iv);
    app.m.watch_quotes();
}

/// The columns of numbers a row `w` wide shows: where the market's name would
/// have too little, the move in price goes, then turnover, then Ext.
fn columns(app: &App, w: f32) -> Vec<(&'static str, &'static str, f32)> {
    let us = app.m.watched_symbols().iter().any(|s| market::is_us_stock(s));
    let mut cols: Vec<_> = WATCH_COLUMNS
        .iter()
        .filter_map(|c| {
            let pref = app.m.set.watch_cols.iter().find(|p| p.key == c.key);
            if pref.map_or(c.hidden, |p| p.hidden) || (c.key == "ext" && !us) {
                return None;
            }
            let w = pref.filter(|p| p.w > 0.0).map_or(c.w, |p| p.w as f32);
            Some((c.key, c.label, w))
        })
        .collect();
    for drop in ["chg", "vol", "ext"] {
        let left = cols.iter().fold(w - 12.0 - REMOVE_PAD, |left, c| left - c.2 - 6.0);
        if left >= rb_core::watchcols::SYM_MIN_W {
            break;
        }
        cols.retain(|c| c.0 != drop);
    }
    cols
}

fn columns_menu(app: &mut App, ui: &mut Ui) {
    for c in WATCH_COLUMNS {
        let hidden = app.m.set.watch_cols.iter().find(|p| p.key == c.key).map_or(c.hidden, |p| p.hidden);
        if ui.add(MenuItem::new(t(c.label)).checked(!hidden).keep_open()).clicked() {
            column_pref(app, c.key).hidden = !hidden;
            app.m.save();
        }
    }
    separator(ui);
    if ui.add_enabled(!app.m.set.watch_cols.is_empty(), MenuItem::new(t("恢复默认的列和列宽"))).clicked() {
        app.m.set.watch_cols.clear();
        app.m.save();
    }
}

/// What the settings say of column `key`, kept from now on.
fn column_pref<'a>(app: &'a mut App, key: &str) -> &'a mut WatchColPref {
    let prefs = &mut app.m.set.watch_cols;
    let at = prefs.iter().position(|p| p.key == key).unwrap_or_else(|| {
        let hidden = WATCH_COLUMNS.iter().any(|c| c.key == key && c.hidden);
        prefs.push(WatchColPref { key: key.into(), hidden, w: 0.0 });
        prefs.len() - 1
    });
    &mut prefs[at]
}

/// The edge left of a column's name, dragged to make the column wider or
/// narrower; a double click gives it its own width.
fn grip(app: &mut App, ui: &mut Ui, key: &str, label: &str, w: f32, r: Rect) {
    let resp = ui.interact(r, ui.scope_id().with(("grip", key)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeColumn);
    let name = tf!("拖动调整「%s」列宽", t(label));
    resp.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Splitter, true, &name));
    if resp.hovered() || resp.dragged() {
        let k = theme::palette(ui.ctx());
        ui.painter().rect_filled(Rect::from_center_size(r.center(), vec2(2.0, 16.0)), 1.0, k.accent.to32().gamma_multiply(0.6));
    }
    if resp.double_clicked() {
        column_pref(app, key).w = 0.0;
        app.m.save();
    } else if resp.dragged() && resp.drag_delta().x != 0.0 {
        let to = (w - resp.drag_delta().x).clamp(COL_MIN_W, COL_MAX_W);
        column_pref(app, key).w = f64::from(to);
    }
    if resp.drag_stopped() {
        app.m.save();
    }
}

/// The columns' names: a click sorts by one, again the other way, a third
/// takes the order dragged back.
fn head(app: &mut App, ui: &mut Ui, cols: &[(&'static str, &'static str, f32)]) {
    let k = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let sort = app.m.set.watch_sort.clone();
    let mut cell = |app: &mut App, ui: &mut Ui, key: &str, label: &str, r: Rect, align: egui::Align2| {
        let resp = ui.interact(r, ui.scope_id().with(("sort", key)), Sense::click());
        let name = t(label);
        resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, sort.col == key, &name));
        let mark = match (sort.col == key, sort.desc) {
            (false, _) => "",
            (true, false) => " ↑",
            (true, true) => " ↓",
        };
        let at = if align == egui::Align2::LEFT_CENTER { r.left_center() } else { r.right_center() };
        let ink = if resp.hovered() || sort.col == key { k.text } else { k.muted };
        // the names' column goes unnamed until pointed at or sorted by
        if key != "sym" || resp.hovered() || sort.col == key {
            text::paint(ui.painter(), at, align, format!("{name}{mark}"), 11.0, 400, ink);
        }
        if resp.clicked() {
            app.m.set.watch_sort = if sort.col != key {
                SortBy { col: key.into(), desc: key != "sym" }
            } else if sort.desc == (key != "sym") {
                SortBy { col: key.into(), desc: !sort.desc }
            } else {
                SortBy::default()
            };
            app.m.save();
            app.m.refresh_watch();
        }
        context_menu(&resp, |ui| columns_menu(app, ui));
    };
    let mut right = rect.max.x - REMOVE_PAD;
    for &(key, label, w) in cols.iter().rev() {
        cell(app, ui, key, label, Rect::from_min_max(pos2(right - w, rect.min.y), pos2(right, rect.max.y)), egui::Align2::RIGHT_CENTER);
        grip(app, ui, key, label, w, Rect::from_min_max(pos2(right - w - 6.0, rect.min.y), pos2(right - w, rect.max.y)));
        right -= w + 6.0;
    }
    cell(app, ui, "sym", "品种", Rect::from_min_max(pos2(rect.min.x + 12.0, rect.min.y), pos2(right.min(rect.min.x + 90.0), rect.max.y)), egui::Align2::LEFT_CENTER);
}

/// What a column reads for `sym`, and its color.
fn value(app: &App, sym: &str, key: &str, k: &rb_ui::kit::Palette) -> (String, rb_ui::kit::Color) {
    let none = ("—".to_string(), k.muted);
    if key == "ext" {
        return match app.m.watch_ext.quotes.get(sym).filter(|e| e.base > 0.0) {
            Some(e) => (format!("{:+.2}%", e.change() * 100.0), k.move_color(e.change())),
            None => none,
        };
    }
    let Some(q) = app.m.quotes.get(sym) else { return none };
    let chg = app.m.change(sym, q);
    match (key, chg) {
        ("last", _) => (util::comma_price(&app.m, sym, q.last), k.text),
        ("chg", Some(c)) => {
            let d = q.last - q.last / (1.0 + c);
            let sign = if d > 0.0 { "+" } else { "" };
            (format!("{sign}{}", util::comma_price(&app.m, sym, d)), k.move_color(c))
        }
        ("pct", Some(c)) => (format!("{:+.2}%", c * 100.0), k.move_color(c)),
        ("vol", _) if q.quote_volume > 0.0 => (rb_core::chart::format_volume(q.quote_volume), k.text),
        _ => none,
    }
}

fn flag_menu(app: &mut App, ui: &mut Ui, sym: &str) {
    let now = app.m.set.flags.get(sym).cloned().unwrap_or_default();
    for f in FLAG_COLORS {
        if ui.add(MenuItem::new(t(f.label)).checked(now == f.key)).clicked() {
            app.m.set_flag(sym, f.key);
        }
    }
    if ui.add_enabled(!now.is_empty(), MenuItem::new(t("清除旗标"))).clicked() {
        app.m.set_flag(sym, "");
    }
}

/// The row's flag, on its left edge: in its color while the market wears one,
/// a click taking it off; faint while the pointer is on a row without, a
/// click putting the red one on.
fn flag_ribbon(app: &mut App, ui: &mut Ui, sym: &str, row: Rect) {
    let flag = app.m.set.flags.get(sym).and_then(|f| flag_color_of(f));
    if flag.is_none() && !ui.rect_contains_pointer(row) {
        return;
    }
    let area = Rect::from_min_size(pos2(row.min.x, row.center().y - 10.0), vec2(14.0, 20.0));
    let resp = ui.interact(area, ui.scope_id().with(("flag", sym)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let name = flag.map_or_else(|| t("加红旗"), |f| tf!("清除%s", t(f.label)));
    resp.widget_info(|| WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    let color = match flag {
        Some(f) => egui::Color32::from_rgb(f.color.r, f.color.g, f.color.b),
        None if resp.hovered() => {
            let red = FLAG_COLORS[0].color;
            egui::Color32::from_rgb(red.r, red.g, red.b).gamma_multiply(0.75)
        }
        None => theme::palette(ui.ctx()).muted.to32().gamma_multiply(0.5),
    };
    icons::FLAG.paint(ui.painter(), Rect::from_center_size(area.center(), vec2(10.0, 14.0)), color);
    if rb_ui::kit::widgets::tooltip::tooltip(resp, &name).clicked() {
        app.m.set_flag(sym, if flag.is_some() { "" } else { FLAG_COLORS[0].key });
    }
}

/// The dot in the session's color before a US stock's pre-market or
/// after-hours move, saying the price when pointed at.
fn session_dot(app: &App, ui: &mut Ui, sym: &str, said: Rect) {
    let Some(e) = app.m.watch_ext.quotes.get(sym).filter(|e| e.base > 0.0) else { return };
    let at = pos2(said.min.x - 7.0, said.center().y);
    ui.painter().circle_filled(at, 3.0, util::col(crate::chartkinds::session_color(e.session)));
    let session = crate::chartkinds::session_name(e.session);
    let dot = ui.interact(Rect::from_center_size(at, vec2(8.0, 8.0)), ui.scope_id().with(("ext", sym)), Sense::hover());
    dot.widget_info(|| WidgetInfo::labeled(egui::WidgetType::Label, true, &session));
    dot.on_hover_text(format!("{session} {}", util::comma_price(&app.m, sym, e.price)));
}

/// A market's name and numbers, clickable and draggable.
fn row(app: &mut App, ui: &mut Ui, sym: &str, rect: Rect) -> egui::Response {
    let k = theme::palette(ui.ctx());
    let base = app.m.names(sym).0;
    let after = app.m.after(sym);
    let tag = rb_core::app::exchange_tag(sym);
    // a listed market's name, or a coin's exchange, goes under the symbol
    let (head, sub) = if market::is_listed(sym) { (String::new(), after.trim().to_string()) } else { (after.clone(), tag.to_string()) };
    let shown = app.m.active_cell().symbol == sym;
    let resp = ui.interact(rect, ui.scope_id().with(("watch", sym)), Sense::click_and_drag());
    let name = if tag.is_empty() { format!("{base}{after}") } else { format!("{base}{after}  {tag}") };
    resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, shown, &name));
    if app.m.watch_ui.reveal == sym {
        app.m.watch_ui.reveal.clear();
        ui.scroll_to_rect(rect, None);
    }
    if shown || resp.hovered() {
        ui.painter().rect_filled(rect.shrink2(vec2(4.0, 1.0)), 4.0, if shown { k.sel } else { k.hover }.to32());
    }
    crate::symicon::paint(app, ui, pos2(rect.min.x + 28.0, rect.center().y), 24.0, sym);
    flag_ribbon(app, ui, sym, rect);
    let cols = columns(app, rect.width());
    let mut right = rect.max.x - REMOVE_PAD;
    for &(key, _, w) in cols.iter().rev() {
        let (s, c) = value(app, sym, key, &k);
        let said = text::paint(ui.painter(), pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, s, 13.0, 500, c);
        if key == "ext" {
            session_dot(app, ui, sym, said);
        }
        right -= w + 6.0;
    }
    let names = ui.painter().with_clip_rect(Rect::from_min_max(rect.min, pos2(right.max(rect.min.x + 60.0), rect.max.y)));
    let left = rect.min.x + 48.0;
    let top = if sub.is_empty() { rect.center().y } else { rect.min.y + 13.0 };
    let said = text::paint(&names, pos2(left, top), egui::Align2::LEFT_CENTER, &base, 14.0, 600, k.text);
    let mut x = said.max.x + 2.0;
    if !head.is_empty() {
        x = text::paint(&names, pos2(x, top), egui::Align2::LEFT_CENTER, &head, 12.0, 400, k.muted).max.x + 4.0;
    }
    if !app.m.feed_meta(sym).delay.is_zero() {
        // TradingView's D, high beside the name
        text::paint(&names, pos2(x, top - 3.0), egui::Align2::LEFT_CENTER, "D", 9.0, 700, egui::Color32::from_rgb(0xf7, 0x93, 0x1a));
    }
    if !sub.is_empty() {
        text::paint(&names, pos2(left, rect.min.y + 28.0), egui::Align2::LEFT_CENTER, &sub, 11.0, 400, k.muted);
    }
    if resp.clicked() {
        open(app, sym);
    }
    if ui.rect_contains_pointer(rect) {
        let r = Rect::from_center_size(pos2(rect.max.x - REMOVE_PAD / 2.0, rect.center().y), vec2(18.0, 18.0));
        // interact, not put: a widget placed would move the rows under it
        let remove = ui.interact(r, ui.scope_id().with(("remove", sym)), Sense::click());
        let name = tf!("移出自选 %s", base);
        remove.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
        if remove.hovered() {
            ui.painter().rect_filled(r, 4.0, k.chip.to32());
        }
        icons::CLOSE.paint(ui.painter(), Rect::from_center_size(r.center(), vec2(10.0, 10.0)), k.muted.to32());
        if remove.on_hover_text(&name).clicked() {
            app.m.unwatch(sym);
        }
    }
    context_menu(&resp, |ui| {
        submenu(ui, &t("旗标"), Some(icons::FLAG_LINE), |ui| flag_menu(app, ui, sym));
        let groups: Vec<(String, bool)> = app.m.deck().map(|d| d.groups.iter().map(|g| (g.name.clone(), g.symbols.iter().any(|s| s == sym))).collect()).unwrap_or_default();
        if groups.len() > 1 {
            submenu(ui, &t("移到分区"), None, |ui| {
                for (name, inside) in &groups {
                    if ui.add_enabled(!inside, MenuItem::new(name.clone()).checked(*inside)).clicked() {
                        app.m.move_to(sym, name, None);
                    }
                }
            });
        }
        if ui.add(MenuItem::new(t("移出自选")).icon(icons::TRASH).danger()).clicked() {
            app.m.unwatch(sym);
        }
    });
    resp
}

/// A section's heading: a click folds it, a drag moves it.
fn heading(app: &mut App, ui: &mut Ui, r: &WatchRow, rect: Rect) -> egui::Response {
    let k = theme::palette(ui.ctx());
    let folded = app.m.folded_list_mut().contains(&r.sec.key);
    let resp = ui.interact(rect, ui.scope_id().with(("sec", &r.sec.key)), Sense::click_and_drag());
    let label = t(&r.sec.label);
    resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, !folded, &label));
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, k.hover.to32());
    }
    let p = ui.painter();
    let chevron = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(12.0, 12.0));
    if folded { icons::CHEVRON } else { icons::MORE_CHEVRON }.paint(p, chevron, k.muted);
    text::paint(p, pos2(rect.min.x + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, format!("{label}  {}", r.n), 12.0, 600, k.muted);
    let resp = resp.on_hover_text(if folded { t("点一下展开，拖动标题可以调换分区的顺序") } else { t("点一下收起，拖动标题可以调换分区的顺序") });
    if resp.clicked() {
        app.m.fold(&r.sec.key);
    }
    let groups = app.m.deck().map(|d| d.groups.len());
    if let Some(n) = groups {
        context_menu(&resp, |ui| {
            if ui.add(MenuItem::new(t("重命名分区…"))).clicked() {
                app.m.start_naming("group-rename", &r.sec.key);
            }
            if ui.add_enabled(n >= 2, MenuItem::new(t("删除分区"))).clicked() {
                app.m.delete_group(&r.sec.key);
            }
        });
    }
    resp
}

/// Delete or Backspace, the last press having been on the rows, takes the
/// market shown off the list.
fn unwatch_key(app: &mut App, ui: &mut Ui, rows: Rect) {
    let id = egui::Id::new("watch-rows-focus");
    let (pressed, at) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.interact_pos()));
    if pressed && let Some(at) = at {
        ui.data_mut(|d| d.insert_temp(id, rows.contains(at)));
    }
    if !ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) || ui.ctx().egui_wants_keyboard_input() || app.modal_open() {
        return;
    }
    let delete = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace));
    let sym = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
    if delete && app.m.watched(&sym) {
        app.m.unwatch(&sym);
    }
}

/// The watchlist's rows, sections folded and dragged.
fn list(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let rows = app.m.watch_rows();
    ui.spacing_mut().item_spacing.y = 0.0;
    if rows.is_empty() {
        ui.add_space(16.0);
        let why = if app.m.set.flag_filter.is_empty() { "在上面搜索币、期货或美股，点一下就会加进来" } else { "没有带这种旗标的品种：右键一行，或点它左边，给它加上旗标" };
        ui.add(egui::Label::new(text::rich(t(why), 12.0, 400, k.muted)).wrap());
        return;
    }
    let mut rects = Vec::with_capacity(rows.len());
    let mut dropped = false;
    for (i, r) in rows.iter().enumerate() {
        let h = if r.sym.is_empty() { HEAD_H } else { ROW_H };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        rects.push(rect);
        let resp = if r.sym.is_empty() { heading(app, ui, r, rect) } else { row(app, ui, &r.sym, rect) };
        if resp.drag_started() {
            app.watch.drag = Some(i);
        }
        dropped |= resp.drag_stopped();
    }
    let Some(from) = app.watch.drag.filter(|&f| f < rows.len()) else { return };
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
    let to = rects.iter().position(|r| at.y < r.center().y).unwrap_or(rows.len());
    let y = rects.get(to).map_or_else(|| rects[rects.len() - 1].max.y, |r| r.min.y);
    ui.painter().hline(rects[0].x_range(), y, egui::Stroke::new(2.0, k.accent.to32()));
    if dropped {
        app.watch.drag = None;
        if rows[from].sym.is_empty() {
            if let Some(over) = rows.get(to.min(rows.len() - 1)) {
                app.m.move_section(&rows[from].sec.key, &over.sec.key);
            }
        } else {
            app.m.move_watch(&rows, from, to);
        }
    }
}

/// The lists to show, and what to do with the one shown.
fn deck_menu(app: &mut App, ui: &mut Ui) {
    let active = app.m.deck().map(|d| d.name.clone());
    if ui.add(MenuItem::new(t("默认自选")).checked(active.is_none())).clicked() {
        app.m.show_deck("");
    }
    let names: Vec<String> = app.m.set.watch_decks.iter().map(|d| d.name.clone()).collect();
    for name in &names {
        if ui.add(MenuItem::new(name.clone()).checked(active.as_ref() == Some(name))).clicked() {
            app.m.show_deck(name);
        }
    }
    separator(ui);
    if ui.add(MenuItem::new(t("新建自定义列表…"))).clicked() {
        app.m.start_naming("deck", "");
    }
    if ui.add(MenuItem::new(t("复制当前为自定义列表"))).clicked() {
        app.m.copy_deck();
    }
    if ui.add(MenuItem::new(t("从文件导入品种…"))).on_hover_text(t("加到当前列表。代码用换行、逗号或空格隔开，TradingView 导出的列表也行")).clicked() {
        app.m.import_watch_file();
    }
    if ui.add(MenuItem::new(t("导出品种到文件…"))).on_hover_text(t("按 TradingView 的格式写出当前列表，能再导入")).clicked() {
        app.m.export_watch_file();
    }
    if let Some(name) = active {
        if ui.add(MenuItem::new(t("添加分区…"))).clicked() {
            app.m.start_naming("group", "");
        }
        if ui.add(MenuItem::new(t("重命名列表…"))).clicked() {
            app.m.start_naming("deck-rename", &name);
        }
        if ui.add(MenuItem::new(t("删除列表")).danger()).clicked() {
            app.m.delete_deck(&name);
        }
    }
}

/// The bar a list's or a section's name is typed in.
fn naming(app: &mut App, ui: &mut Ui) {
    let what = app.m.watch_ui.naming.what.clone();
    let Some(&(_, ask)) = NAMINGS.iter().find(|n| n.0 == what) else { return };
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let w = (ui.available_width() - 110.0).max(60.0);
        let field = TextField::new(&mut app.m.watch_ui.naming.text, t(ask)).hint(t(ask)).width(w).autofocus().show(ui);
        let enter = field.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add(Button::new(t("确定")).primary()).clicked() || enter {
            app.m.commit_name();
        } else if ui.add(Button::new(t("取消")).ghost()).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.m.watch_ui.naming = Default::default();
        }
    });
}

/// What came in about the chart's market besides its price.
fn stats(app: &App, sym: &str, from: f64, moved: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let c = app.m.active_cell();
    if market::is_perp(sym) && c.funding_of == sym {
        out.push((t("标记价格"), util::comma_price(&app.m, sym, c.funding.mark)));
        out.push((t("资金费率"), format!("{:+.4}%", c.funding.rate * 100.0)));
    }
    if moved && from > 0.0 {
        let name = if market::is_listed(sym) { "昨收" } else { "今日开盘" };
        out.push((t(name), util::comma_price(&app.m, sym, from)));
    }
    if let Some(q) = app.m.quotes.get(sym)
        && !market::is_listed(sym)
        && q.quote_volume > 0.0
    {
        let quote = app.m.names(sym).1;
        out.push((t("24 小时成交额"), format!("{} {quote}", rb_core::chart::format_volume(q.quote_volume)).trim().into()));
    }
    out.truncate(4);
    out
}


/// The chart's market under the watchlist: its price, its move and what else
/// came in about it.
fn detail(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let area = ui.max_rect();
    ui.painter().hline(area.x_range(), area.min.y + 0.5, egui::Stroke::new(1.0, k.line.to32()));
    let sym = app.m.active_cell().symbol.clone();
    let (base, quote) = app.m.names(&sym);
    let open = app.m.set.chart.watch_detail;
    let head = Rect::from_min_size(area.min, vec2(area.width(), 40.0));
    let p = ui.painter();
    text::paint(p, pos2(head.min.x + 14.0, head.center().y), egui::Align2::LEFT_CENTER, &base, 15.0, 700, k.text);
    let label = if open { t("收起商品详情") } else { t("展开商品详情") };
    let at = Rect::from_center_size(pos2(head.max.x - 21.0, head.center().y), vec2(26.0, 26.0));
    let icon = if open { icons::MORE_CHEVRON } else { icons::CHEVRON };
    if ui.put(at, IconButton::new(icon, label).muted().size(26.0).icon_size(12.0)).clicked() {
        app.m.set.chart.watch_detail = !open;
        app.m.save();
    }
    if !open {
        return;
    }
    let mut body = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(area.min.x + 14.0, head.max.y), area.max - vec2(14.0, 4.0))));
    body.set_clip_rect(area.intersect(ui.clip_rect()));
    let ui = &mut body;
    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
    let what = if market::is_listed(&sym) { app.m.after(&sym).trim().to_string() } else { format!("{base}{}{quote}", if quote.is_empty() { "" } else { "/" }) };
    let desc = format!("{what} · {}", app.m.venue(&sym));
    ui.add(egui::Label::new(text::rich(desc.trim_start_matches(" · "), 12.0, 400, k.muted)).truncate());
    let price = app.m.last_price();
    ui.horizontal(|ui| {
        if !price.ok {
            ui.label(text::rich("—", 24.0, 700, k.muted));
            return;
        }
        ui.label(text::rich(util::comma_price(&app.m, &sym, price.last), 24.0, 700, k.text));
        if price.moved && price.from > 0.0 {
            let d = price.last - price.from;
            let sign = if d > 0.0 { "+" } else { "" };
            let chg = price.last / price.from - 1.0;
            let s = format!("{sign}{}  {:+.2}%", util::comma_price(&app.m, &sym, d), chg * 100.0);
            ui.label(text::rich(s, 13.0, 600, k.move_color(chg)));
        }
    });
    if let Some(e) = app.m.ext_quote(&sym) {
        let name = if e.session == market::Session::Pre { t("盘前") } else { t("盘后") };
        let s = format!("{name} {}  {:+.2}%", util::comma_price(&app.m, &sym, e.price), e.change() * 100.0);
        ui.label(text::rich(s, 12.0, 500, k.move_color(e.change())));
    }
    let stats = stats(app, &sym, price.from, price.moved);
    egui::Grid::new("watch-stats").num_columns(2).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
        for (name, v) in stats {
            ui.label(text::rich(name, 11.5, 400, k.muted));
            ui.label(text::rich(v, 13.0, 500, k.text));
            ui.end_row();
        }
    });
}

/// The list's bar: its name and menu, the search, the flag filter, the columns
/// and, on the column, the button folding it away.
fn bar(app: &mut App, ui: &mut Ui, fold: bool) {
    let k = theme::palette(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let name = app.m.deck().map_or_else(|| t("默认自选"), |d| d.name.clone());
        let lists = ui.add(Button::new(name).ghost().chevron().weight(600).name(t("切换自选列表")));
        menu(&lists, &t("切换自选列表"), |ui| deck_menu(app, ui));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            if fold && ui.add(IconButton::new(icons::FOLD_RIGHT, t("折叠自选列表")).muted().size(26.0)).clicked() {
                app.m.set.chart.watch_folded = true;
                app.m.save();
            }
            let cols = ui.add(IconButton::new(icons::COLUMNS, t("自选列表的列")).tooltip(t("选择显示的列")).muted().size(26.0));
            menu(&cols, &t("自选列表的列"), |ui| columns_menu(app, ui));
            let on = !app.m.set.flag_filter.is_empty();
            let filter = ui.add(IconButton::new(icons::FLAG_LINE, t("按旗标筛选")).muted().on(on).size(26.0));
            menu(&filter, &t("按旗标筛选"), |ui| {
                let all = [("", "显示全部"), ("any", "所有带旗标的")];
                for (key, label) in all.into_iter().chain(FLAG_COLORS.iter().map(|f| (f.key, f.label))) {
                    if ui.add(MenuItem::new(t(label)).checked(app.m.set.flag_filter == key)).clicked() {
                        app.m.set.flag_filter = key.into();
                        app.m.save();
                        app.m.refresh_watch();
                    }
                }
            });
            if ui.add(IconButton::new(icons::SEARCH, t("打开品种搜索")).tooltip(t("搜索品种")).muted().size(26.0)).clicked() {
                app.m.open_sym_search("");
            }
        });
    });
    ui.add_space(6.0);
}

/// The button of a folded watchlist, or on the band's top edge; its chevron
/// points where the list goes.
fn fold_button(app: &mut App, ui: &mut Ui, at: Rect, turn: i16) {
    let k = theme::palette(ui.ctx());
    let folded = app.m.set.chart.watch_folded;
    let resp = ui.interact(at, ui.scope_id().with("watch-fold"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let name = t(if folded { "打开自选列表" } else { "折叠自选列表" });
    resp.widget_info(|| WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    if resp.hovered() {
        ui.painter().rect_filled(at, 4.0, k.hover.to32());
    }
    icons::CHEVRON.rotated(turn).paint(ui.painter(), Rect::from_center_size(at.center(), vec2(10.0, 10.0)), k.muted.to32());
    if resp.on_hover_text(&name).clicked() {
        app.m.set.chart.watch_folded = !folded;
        app.m.save();
    }
}

/// The column right of the charts.
pub fn column(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let area = ui.max_rect();
    ui.painter().rect_filled(area, egui::CornerRadius { nw: 8, ne: 0, sw: 0, se: 0 }, k.bg.to32());
    if app.m.set.chart.watch_folded {
        let at = Rect::from_min_size(area.min + vec2(0.0, 4.0), vec2(WATCH_FOLD_W, 40.0));
        fold_button(app, ui, at, 180);
        return;
    }
    // What the columns and the detail need, asked a minute apart.
    app.m.ask_watch_ext();
    let cur = app.m.active_cell().symbol.clone();
    app.m.ask_extended(&cur);
    bar(app, ui, true);
    naming(app, ui);
    let cols = columns(app, ui.available_width());
    head(app, ui, &cols);
    let room = ui.available_rect_before_wrap();
    let want = if app.m.set.chart.watch_detail { app.m.set.chart.watch_detail_h as f32 } else { 40.0 };
    let h = want.min(room.height() - 120.0).max(0.0);
    let top = Rect::from_min_max(room.min, pos2(room.max.x, room.max.y - h));
    let mut rows = ui.new_child(UiBuilder::new().max_rect(top).id_salt("watch-rows"));
    rows.set_clip_rect(top.intersect(ui.clip_rect()));
    ScrollArea::vertical().id_salt("watchlist").auto_shrink([false, false]).show(&mut rows, |ui| list(app, ui));
    unwatch_key(app, ui, top);
    if h >= 40.0 {
        let bottom = Rect::from_min_max(pos2(room.min.x, top.max.y), room.max);
        let mut child = ui.new_child(UiBuilder::new().max_rect(bottom).id_salt("watch-detail"));
        child.set_clip_rect(bottom.intersect(ui.clip_rect()));
        detail(app, &mut child);
        // Last, over what it covers: the top edge, dragged.
        if app.m.set.chart.watch_detail {
            let edge = Rect::from_min_size(bottom.min, vec2(bottom.width(), 5.0));
            let grip = ui.interact(edge, ui.scope_id().with("detail-grip"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
            grip.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Splitter, true, t("拖动调整商品详情的高度")));
            if grip.hovered() || grip.dragged() {
                ui.painter().rect_filled(Rect::from_min_size(edge.min, vec2(edge.width(), 3.0)), 0.0, k.accent.alpha(0.6).to32());
            }
            if grip.dragged() {
                let most = DETAIL_MAX_H.min(room.height() - 120.0).max(DETAIL_MIN_H);
                app.m.set.chart.watch_detail_h = f64::from((h - grip.drag_delta().y).clamp(DETAIL_MIN_H, most));
            }
            if grip.drag_stopped() {
                app.m.save();
            }
        }
    }
    // Drags by its left edge; laid over the rows, whose scrolling would take it.
    let edge = Rect::from_min_max(area.min, pos2(area.min.x + 5.0, area.max.y));
    let grip = ui.interact(edge, ui.scope_id().with("watch-edge"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    grip.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Splitter, true, t("拖动调整自选列表的宽度")));
    if grip.dragged() {
        let w = f64::from(area.width() - grip.drag_delta().x);
        app.m.set.chart.watch_w = w.clamp(f64::from(WATCH_MIN_W), f64::from(WATCH_MAX_W));
    }
    if grip.drag_stopped() {
        app.m.save();
    }
}

/// The watchlist in a band under the charts: its bar, then each section's
/// markets in as many columns as fit. It folds down to a strip.
pub fn band(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0.0, k.bg.to32());
    ui.painter().hline(area.x_range(), area.min.y + 0.5, egui::Stroke::new(1.0, k.line.to32()));
    let button = Rect::from_center_size(pos2(area.center().x, area.min.y + WATCH_FOLD_W / 2.0), vec2(40.0, WATCH_FOLD_W));
    if app.m.set.chart.watch_folded {
        fold_button(app, ui, button, -90);
        return;
    }
    app.m.ask_watch_ext();
    ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
    bar(app, ui, false);
    naming(app, ui);
    let rows = app.m.watch_rows();
    let cols = ((area.width() / rb_core::view::WATCH_CELL_W) as usize).max(1);
    let w = area.width() / cols as f32;
    ScrollArea::vertical().id_salt("watchband").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if rows.is_empty() {
            list(app, ui);
            return;
        }
        let mut at = 0;
        while at < rows.len() {
            if rows[at].sym.is_empty() {
                let (rect, _) = ui.allocate_exact_size(vec2(area.width(), HEAD_H), Sense::hover());
                heading(app, ui, &rows[at], rect);
                at += 1;
                continue;
            }
            let line: Vec<&WatchRow> = rows[at..].iter().take(cols).take_while(|r| !r.sym.is_empty()).collect();
            let (rect, _) = ui.allocate_exact_size(vec2(area.width(), ROW_H), Sense::hover());
            for (i, r) in line.iter().enumerate() {
                let cell = Rect::from_min_size(pos2(rect.min.x + i as f32 * w, rect.min.y), vec2(w, ROW_H));
                row(app, ui, &r.sym, cell);
            }
            at += line.len();
        }
    });
    // Last, over the bar: the top edge drags it higher, its button folds it.
    let edge = Rect::from_min_size(area.min, vec2(area.width(), 5.0));
    let grip = ui.interact(edge, ui.scope_id().with("watch-grip"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
    grip.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Splitter, true, t("拖动调整自选列表的高度")));
    if grip.hovered() || grip.dragged() {
        ui.painter().rect_filled(Rect::from_min_size(edge.min, vec2(edge.width(), 3.0)), 0.0, k.accent.alpha(0.6).to32());
    }
    if grip.dragged() {
        let most = (ui.ctx().content_rect().height() - 200.0).max(WATCH_MIN_H);
        app.m.set.chart.watch_h = f64::from((area.height() - grip.drag_delta().y).clamp(WATCH_MIN_H, most));
    }
    if grip.drag_stopped() {
        app.m.save();
    }
    fold_button(app, ui, button, 90);
}

/// Opens the search to add a market to the chart's comparison.
pub fn open_compare_search(app: &mut App) {
    app.m.open_sym_search("");
    app.m.search.compare = true;
}

/// Where `sym` trades, by the name the exchange filter gives it.
fn venue_name(app: &App, sym: &str) -> String {
    let ex = symbol_exchange(sym);
    match search_venues().into_iter().find(|v| v.key == ex) {
        Some(v) => t(&v.label),
        None => app.m.venue(sym),
    }
}

/// What `sym` is, for its row in the search.
fn kind_tag(app: &App, sym: &str) -> String {
    let x = market::instrument_of(sym).unwrap_or_default();
    if market::is_perp(sym) {
        app.m.perp_kind(sym)
    } else if x.index {
        t("指数")
    } else if x.future {
        t("期货")
    } else if x.fx {
        t("外汇")
    } else if market::is_listed(sym) {
        t("股票")
    } else {
        t("现货")
    }
}

/// The categories as grey pills and the exchange menu: what is picked is kept
/// in the settings.
fn filters(app: &mut App, ui: &mut Ui, query: &str) {
    let mut kinds: Vec<String> = app.m.found_for(query).groups.iter().map(|g| g.sec.key.clone()).collect();
    let order = |k: &String| rb_core::watchlist::SECTIONS.iter().position(|s| s.0 == k).unwrap_or(usize::MAX);
    kinds.sort_by_key(order);
    let picked = app.m.set.search_kind.clone();
    if !picked.is_empty() && !kinds.contains(&picked) {
        kinds.push(picked.clone());
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let all = std::iter::once((String::new(), t("全部")));
        for (key, label) in all.chain(kinds.iter().map(|k| (k.clone(), t(&section_label(k))))) {
            if ui.add(Button::new(label).selected(picked == key)).clicked() {
                app.m.set.search_kind = key;
                app.watch.at = 0;
                app.m.save();
            }
        }
        let exchange = app.m.set.search_exchange.clone();
        let venues = search_venues();
        let shown = venues.iter().find(|v| v.key == exchange).map_or_else(|| t("全部"), |v| t(&v.label));
        let button = ui.add(Button::new(tf!("交易所：%s", shown)).chevron().name(t("选择交易所")));
        menu(&button, &t("选择交易所"), |ui| {
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                let all = std::iter::once((String::new(), t("全部")));
                let kind = app.m.set.search_kind.clone();
                let fit = venues.iter().filter(|v| kind.is_empty() || v.kinds.split(' ').any(|k| k == kind));
                for (key, label) in all.chain(fit.map(|v| (v.key.clone(), t(&v.label)))) {
                    if ui.add(MenuItem::new(label).checked(exchange == key)).clicked() {
                        app.m.set.search_exchange = key;
                        app.watch.at = 0;
                        app.m.save();
                    }
                }
            });
        });
    });
}

/// A line of the search's list: a section's name, or a market.
enum Line {
    Head(String),
    Hit(String),
}

fn lines(groups: &[HitGroup]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut left = HITS;
    for g in groups {
        if left == 0 {
            break;
        }
        // one section does not crowd the others out
        let n = g.hits.len().min(left).min(if groups.len() > 1 { 50 } else { HITS });
        out.push(Line::Head(t(&g.sec.label)));
        out.extend(g.hits[..n].iter().map(|h| Line::Hit(h.symbol.clone())));
        left -= n;
    }
    out
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if !app.m.search.open {
        app.watch.opened = false;
        return;
    }
    if !app.watch.opened {
        app.watch.opened = true;
        app.watch.query = app.m.search.query.clone();
        app.watch.at = 0;
        app.m.search_us(&app.watch.query);
        app.m.search_zh(&app.watch.query);
    }
    let title = if app.m.search.compare { t("对比或叠加品种") } else { t("搜索品种") };
    let out = Dialog::new("symbol-search", title).width(580.0).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        let field = TextField::search(&mut app.watch.query, t("搜索品种"))
            .hint(t("代码、拼音或中文：PEPE、NQ、英伟达"))
            .width(ui.available_width())
            .autofocus()
            .show(ui);
        if field.response.changed() || app.m.search.query != app.watch.query {
            app.watch.at = 0;
            app.m.set_search_query(&app.watch.query);
            app.m.search_us(&app.watch.query);
            app.m.search_zh(&app.watch.query);
        }
        ui.add_space(8.0);
        let query = app.watch.query.clone();
        filters(app, ui, &query);
        let mut groups = app.m.search_groups(&query);
        // a code typed that nothing knows still opens
        let q = query.trim().to_uppercase();
        if groups.is_empty() && !q.is_empty() {
            groups.push(HitGroup { sec: Default::default(), hits: vec![market::Ticker { symbol: q, ..Default::default() }] });
        }
        let lines = lines(&groups);
        let hits: Vec<&str> = lines.iter().filter_map(|l| if let Line::Hit(s) = l { Some(s.as_str()) } else { None }).collect();
        let (up, down, enter) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter)));
        app.watch.at = (app.watch.at + usize::from(down)).saturating_sub(usize::from(up)).min(hits.len().saturating_sub(1));
        let mut pick = enter.then(|| hits.get(app.watch.at).map(|s| s.to_string())).flatten();
        ui.add_space(8.0);
        ScrollArea::vertical().id_salt("hits").max_height(360.0).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut n = 0;
            for line in &lines {
                let sym = match line {
                    Line::Head(label) => {
                        if !label.is_empty() {
                            ui.add_space(6.0);
                            ui.label(text::rich(label.clone(), 12.0, 600, k.muted));
                        }
                        continue;
                    }
                    Line::Hit(sym) => sym,
                };
                let on = n == app.watch.at;
                n += 1;
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                if on && (up || down) {
                    ui.scroll_to_rect(rect, None);
                }
                let star = Rect::from_center_size(pos2(rect.max.x - 18.0, rect.center().y), vec2(26.0, 26.0));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let resp = ui.interact(rect.with_max_x(star.min.x - 2.0), ui.scope_id().with(("hit", sym)), Sense::click());
                let name = tf!("%s · %s", market::code(sym), app.m.venue(sym));
                resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, on, &name));
                if on || resp.hovered() {
                    ui.painter().rect_filled(rect, 4.0, k.hover.to32());
                }
                crate::symicon::paint(app, ui, pos2(rect.min.x + 18.0, rect.center().y), 22.0, sym);
                let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 0.0)).with_min_x(rect.min.x + 36.0).with_max_x(star.min.x - 8.0)).layout(Layout::left_to_right(Align::Center)));
                child.set_clip_rect(rect.intersect(ui.clip_rect()));
                child.label(text::rich(market::code(sym), 14.0, 600, k.text));
                child.label(text::rich(kind_tag(app, sym), 11.0, 500, k.muted));
                child.add(egui::Label::new(text::rich(app.m.after(sym), 12.0, 400, k.muted)).truncate());
                let venue = venue_name(app, sym);
                text::paint(ui.painter(), pos2(star.min.x - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, venue, 12.0, 400, k.text);
                let watched = app.m.watched(sym);
                let (icon, label) = if watched { (icons::STAR_FILL, t("移出自选")) } else { (icons::STAR, t("加入自选")) };
                if ui.put(star, IconButton::new(icon, tf!("%s %s", label, market::code(sym))).tooltip(label.clone()).muted().on(watched).size(26.0)).clicked() {
                    toggle(app, sym);
                }
                if resp.clicked() {
                    pick = Some(sym.clone());
                }
            }
        });
        pick
    });
    if let Some(sym) = out.inner {
        app.m.choose(&sym);
        app.m.watch_quotes();
    } else if out.close {
        app.m.search.open = false;
        app.m.search.compare = false;
        app.m.search.pend_tab = None;
        app.m.clear_search();
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::Harness;

    #[test]
    fn a_section_folds_by_its_heading() {
        let mut h = Harness::new();
        let sym = h.app().m.watch_rows()[1].sym.clone();
        let key = h.app().m.watch_rows()[0].sec.clone();
        assert!(!sym.is_empty());
        let before = h.app().m.watch_rows().len();
        h.click(&rb_lang::t(&key.label));
        assert!(h.app().m.set.folded.contains(&key.key));
        assert!(h.app().m.watch_rows().len() < before);
    }

    #[test]
    fn the_search_adds_and_removes() {
        let mut h = Harness::new();
        h.app_mut().m.open_sym_search("PEPEFD");
        h.run();
        h.click("加入自选 PEPEFDUSD");
        assert!(h.app().m.watched("PEPEFDUSD"));
        h.click("移出自选 PEPEFDUSD");
        assert!(!h.app().m.watched("PEPEFDUSD"));
    }

    #[test]
    fn a_list_of_the_users_own() {
        let mut h = Harness::new();
        h.click("切换自选列表");
        h.click("复制当前为自定义列表");
        assert!(h.app().m.deck().is_some());
        assert!(h.has("切换自选列表"));
    }
}

#[cfg(test)]
#[path = "watchext_tests.rs"]
mod watchext_tests;
