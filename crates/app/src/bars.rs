//! The tab strip, the top bar, the bottom bar, the chart's settings and the
//! boxes they open (the typed bar size, 转到日期). Owner: bars.
//!
//! The frame calls every `pub fn` here.

use egui::{Align, Layout, Rect, Response, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rb_core::{
    bottombar::RANGE_PRESETS,
    layout::{LAYOUT_KINDS, Split, has_sessions, layout_of},
    style::{CHART_TYPES, TIME_ZONES, clock_seconds_text},
    tabs::{TAB_HEIGHT, TAB_MIN_WIDTH},
    timeframes::{IV_DAYS, IV_UNITS, IvNew, stock_code},
};
use rb_lang::{t, tf};
use rb_market as market;
use rb_ui::kit::{
    Button, Calendar, Checkbox, Dialog, Icon, IconButton, MenuItem, Segmented, Span, TextField, calendar, footer, icons, menu, popover,
    text, theme,
};

use crate::{app::App, util};

#[derive(Debug, Default)]
pub struct BarsUi {
    /// The bar size typed over the chart.
    pub typed: String,
    typed_open: bool,
    /// The new-tab key was pressed: the strip's + opens its menu.
    pub tab_menu: bool,
    /// The layout menu's 新标签页 shows its two ways to start.
    tabs_sub: bool,
    /// The name being typed to keep the layout by, and whether its field takes
    /// the keyboard.
    ws_name: Option<String>,
    ws_focus: bool,
}

/// The tabs, in the window's title bar.
pub fn tab_strip(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let n = app.m.tabs.len();
    let room = (ui.available_width() - 80.0).max(0.0);
    let width = (app.m.set.chart.tab_width_or_default() as f32).min(room / n as f32).max(TAB_MIN_WIDTH);
    let shown = app.m.tab_index();
    let top = ui.max_rect().max.y - TAB_HEIGHT;
    let mut x = ui.max_rect().min.x;
    let mut tabs: Vec<Response> = Vec::with_capacity(n);
    let (mut close, mut pick) = (None, None);
    for i in 0..n {
        let label = app.m.tab_label(i);
        let rect = Rect::from_min_size(pos2(x, top), vec2(width, TAB_HEIGHT));
        x += width;
        let resp = ui.interact(rect, ui.scope_id().with(("tab", i)), Sense::click_and_drag());
        let name = tf!("显示标签 %s", label);
        resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Tab, true, i == shown, &name));
        if i == shown {
            ui.painter().rect_filled(rect, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, k.bg.to32());
        } else if resp.hovered() {
            ui.painter().rect_filled(rect.shrink2(vec2(2.0, 3.0)), 6.0, k.hover.to32());
        }
        let sym = app.m.tab_symbol(i);
        let (last, chg) = app.m.tab_move(i);
        let clip = Rect::from_min_max(rect.min + vec2(12.0, 0.0), rect.max - vec2(if n > 1 { 28.0 } else { 8.0 }, 4.0));
        let painter = ui.painter_at(clip);
        let y = rect.center().y - 2.0;
        let mut left = clip.min.x;
        if sym.is_empty() {
            let layout = if i == shown { app.m.set.layout.clone() } else { app.m.tabs[i].settings.layout.clone() };
            draw_split(&painter, Rect::from_min_size(pos2(left, y - 7.0), vec2(18.0, 14.0)), &layout_of(&layout).0, k.muted.to32());
        } else {
            crate::symicon::paint(app, ui, pos2(left + 9.0, y), 18.0, &sym);
        }
        left += 26.0;
        let mut at = text::paint(&painter, pos2(left, y), egui::Align2::LEFT_CENTER, &label, 13.0, 600, k.text).max.x;
        if let Some(last) = last {
            let price = util::comma_price(&app.m, &sym, last);
            at = text::paint(&painter, pos2(at + 8.0, y), egui::Align2::LEFT_CENTER, &price, 12.0, 400, k.text).max.x;
        }
        if let Some(chg) = chg {
            text::paint(&painter, pos2(at + 6.0, y), egui::Align2::LEFT_CENTER, format!("{:+.2}%", chg * 100.0), 12.0, 400, k.move_color(chg));
        }
        if n > 1 {
            let r = Rect::from_center_size(pos2(rect.max.x - 16.0, y), vec2(18.0, 18.0));
            if ui.put(r, IconButton::new(icons::CLOSE, tf!("关闭标签 %s", label)).muted().size(18.0).icon_size(10.0)).clicked() {
                close = Some(i);
            }
        }
        if resp.clicked() {
            pick = Some(i);
        }
        if resp.middle_clicked() && n > 1 {
            close = Some(i);
        }
        tabs.push(resp.on_hover_text(t("点击换品种，拖动调整顺序，中键关闭")));
    }
    let add = Rect::from_min_size(pos2(x + 6.0, top + 4.0), vec2(26.0, 26.0));
    tab_add_button(app, ui, add);
    let id = ui.scope_id().with("tab-order");
    if let Some((from, to)) = rb_ui::kit::reorder(ui, id, rb_ui::kit::Axis::Row, &tabs) {
        app.m.move_tab(from, to);
    } else if let Some(i) = close {
        app.m.close_tab(i);
    } else if let Some(i) = pick {
        if i == shown {
            app.m.open_symbol_for_tab(i);
        } else {
            app.m.show_tab(i);
        }
    }
}

/// The + beside the last tab: it asks what the new tab starts as, 全新图表 at
/// once or one of the saved layouts, and the market comes after that answer.
fn tab_add_button(app: &mut App, ui: &mut Ui, rect: Rect) {
    let add = ui.put(rect, IconButton::new(icons::PLUS, t("新建标签")).muted().size(26.0).icon_size(14.0));
    if std::mem::take(&mut app.bars.tab_menu) {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&add));
    }
    popover(&add, &t("标签页"), 286.0, |ui| tab_add_menu(app, ui));
}

/// What a new tab starts as: a blank chart, 快速创建 with the tab shown's
/// layout and charts, or those of a layout the user saved. The market is asked
/// next, either way.
fn tab_add_menu(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
    tab_start_items(app, ui);
    menu::separator(ui);
    ui.label(text::rich(t("用保存的布局新建"), 12.0, 400, k.muted));
    if app.m.set.workspaces.is_empty() {
        ui.label(text::rich(t("还没有保存的布局"), 11.0, 400, k.muted));
        return;
    }
    let mut picked = None;
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for w in &app.m.set.workspaces {
            let (rect, resp) = row(ui, 32.0, &tf!("用布局 %s 新建", w.name), false);
            layout_icon(ui, rect, &w.layout, k.muted);
            text::paint(ui.painter(), pos2(rect.min.x + 44.0, rect.center().y), egui::Align2::LEFT_CENTER, &w.name, 13.0, 400, k.text);
            if resp.clicked() {
                picked = Some(w.clone());
            }
        }
    });
    if let Some(w) = picked {
        ui.close();
        app.m.tab_add_as(&w);
    }
}

/// 全新空白图表 and 快速创建, in the strip's + and in the layout menu.
fn tab_start_items(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let shown = app.m.set.layout.clone();
    for (label, sub, layout, blank) in [("全新空白图表", "默认空白图表，随后选品种", String::new(), true), ("快速创建", "沿用当前标签的布局和图表", shown, false)] {
        let (rect, resp) = row(ui, 40.0, &t(label), false);
        layout_icon(ui, rect, &layout, k.muted);
        text::paint(ui.painter(), pos2(rect.min.x + 44.0, rect.min.y + 13.0), egui::Align2::LEFT_CENTER, t(label), 13.0, 400, k.text);
        text::paint(ui.painter(), pos2(rect.min.x + 44.0, rect.min.y + 29.0), egui::Align2::LEFT_CENTER, t(sub), 11.0, 400, k.muted);
        if resp.on_hover_text(t(sub)).clicked() {
            ui.close();
            app.bars.tabs_sub = false;
            if blank {
                app.m.tab_add_blank();
            } else {
                app.m.tab_add();
            }
        }
    }
}

/// A row of a panel, clickable over its whole width, named `name`.
pub(crate) fn row(ui: &mut Ui, height: f32, name: &str, chosen: bool) -> (Rect, Response) {
    let k = theme::palette(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, ui.is_enabled(), chosen, name));
    if chosen || resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, if chosen { k.chosen } else { k.hover }.to32());
    }
    (rect, resp)
}

/// The layout drawn small at the left of a row.
fn layout_icon(ui: &Ui, row: Rect, layout: &str, color: rb_ui::kit::Color) {
    let at = Rect::from_min_size(pos2(row.min.x + 10.0, row.center().y - 9.0), vec2(24.0, 18.0));
    draw_split(ui.painter(), at, &layout_of(layout).0, color.to32());
}

/// The layout menu's tabs, under the sync: 新标签页 asks first how the tab
/// starts, as the strip's + does, and the tabs under it switch.
fn tabs_menu(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(text::rich(t("标签页"), 12.0, 400, k.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Button::new(t("新标签页")).ghost().tooltip(t("点开选空白或沿用当前标签"))).clicked() {
                app.bars.tabs_sub = !app.bars.tabs_sub;
            }
        });
    });
    if app.bars.tabs_sub {
        tab_start_items(app, ui);
    }
    let shown = app.m.tab_index();
    let mut pick = None;
    for i in 0..app.m.tabs.len() {
        let name = app.m.tab_label(i);
        let chosen = i == shown;
        // the strip's own tab is named 显示标签 too
        let (rect, resp) = row(ui, 30.0, &tf!("显示标签 %s", name), chosen);
        let layout = if chosen { app.m.set.layout.clone() } else { app.m.tabs[i].settings.layout.clone() };
        layout_icon(ui, rect, &layout, if chosen { k.accent } else { k.muted });
        text::paint(ui.painter(), pos2(rect.min.x + 44.0, rect.center().y), egui::Align2::LEFT_CENTER, &name, 13.0, 400, k.text);
        if resp.clicked() && !chosen {
            pick = Some(i);
        }
    }
    if let Some(i) = pick {
        ui.close();
        app.m.show_tab(i);
    }
}

fn divider(ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), egui::Stroke::new(1.0, k.line.to32()));
}

/// The top bar: the market, the bar sizes, the chart's type, indicators,
/// alerts, replay, tools, layouts, undo and redo; on the right the snapshot,
/// the watchlist's place, the settings and the stream's state.
pub fn top_bar(app: &mut App, ui: &mut Ui) {
    let area = ui.max_rect();
    let k = theme::palette(ui.ctx());
    ui.painter().rect_filled(area, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, k.bg.to32());
    // The words of 指标, 警报 and 回放 fold away on a narrow window.
    let words = area.width() >= 1180.0;
    let mut left = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(6.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = 2.0;
    let used = {
        let ui = &mut left;
        headline(app, ui);
        divider(ui);
        interval_bar(app, ui);
        divider(ui);
        chart_type(app, ui);
        divider(ui);
        sessions(app, ui);
        let word = |w: &str| if words { t(w) } else { String::new() };
        if ui.add(Button::new(word("指标")).name(t("指标")).ghost().icon(icons::FX).tooltip(t("指标"))).clicked() {
            crate::indicators::open_list(app);
        }
        crate::templates::button(app, ui);
        if ui.add(Button::new(word("警报")).name(t("警报")).ghost().icon(icons::ALARM).tooltip(t("价格警报"))).clicked() {
            crate::tools::open_alerts(app, None);
        }
        let replay = app.m.active_cell();
        let on = replay.replay.active || replay.replay.picking;
        if ui.add(Button::new(word("回放")).name(t("回放")).ghost().icon(icons::REPLAY).selected(on)).clicked() {
            crate::sim::toggle_replay(app);
        }
        let tools = ui.add(IconButton::new(icons::TOOLS, t("工具")).tooltip(t("工具")));
        menu::menu(&tools, &t("工具"), |ui| {
            crate::tools::menu(app, ui);
            if ui.add(MenuItem::new(t("导出 CSV 数据…")).icon(icons::CSV)).clicked() {
                export_csv(app);
            }
            if ui.add(MenuItem::new(t("本地 AI / API")).icon(icons::API)).clicked() {
                open_settings(app, "本地接口");
            }
        });
        layout_button(app, ui);
        if ui.add(Button::new(word("公司资料")).name(t("公司资料")).ghost().icon(icons::ABOUT).tooltip(t("公司资料（SEC EDGAR）"))).clicked() {
            crate::company::toggle(app, ui.ctx());
        }
        let (undoable, redoable) = crate::drawings::can_undo(app);
        if ui.add_enabled(undoable, IconButton::new(icons::UNDO, t("撤销画线")).muted()).clicked() {
            crate::drawings::undo(app);
        }
        if ui.add_enabled(redoable, IconButton::new(icons::REDO, t("重做画线")).muted()).clicked() {
            crate::drawings::redo(app);
        }
        crate::drawings::fav_top(app, ui);
        ui.min_rect().max.x
    };
    let rest = Rect::from_min_max(pos2(used, area.min.y), area.max);
    if rest.width() > 0.0 {
        rb_ui::kit::window::drag_area(ui, rest);
    }
    let mut right = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(8.0, 0.0))).layout(Layout::right_to_left(Align::Center)).id_salt("bar-right"));
    right.spacing_mut().item_spacing.x = 4.0;
    stream_status(app, &mut right);
    if right.add(IconButton::new(icons::GEAR, t("图表设置")).muted()).clicked() {
        open_settings(app, "");
    }
    watch_place(app, &mut right);
    let shot = right.add(IconButton::new(icons::CAMERA, t("图表截图")).muted());
    menu::menu(&shot, &t("图表截图"), |ui| {
        if ui.add(MenuItem::new(t("复制图表图片")).icon(icons::COPY)).clicked() {
            crate::settings_view::picture(app, true);
        }
        if ui.add(MenuItem::new(t("保存图表图片…")).icon(icons::SAVE)).clicked() {
            crate::settings_view::picture(app, false);
        }
        if ui.add(MenuItem::new(t("导出 CSV 数据…")).icon(icons::CSV)).clicked() {
            export_csv(app);
        }
    });
}

/// The market shown, the + that compares another and the star that watches it.
fn headline(app: &mut App, ui: &mut Ui) {
    let sym = app.m.active_cell().symbol.clone();
    let (base, _) = app.m.names(&sym);
    let name = if base.is_empty() { t("选择品种") } else { base };
    if !sym.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
        crate::symicon::paint(app, ui, r.center(), 20.0, &sym);
    }
    if ui.add(Button::new(name).name(t("切换品种")).ghost().weight(700).chevron().tooltip(t("切换品种"))).clicked() {
        app.m.open_sym_search("");
    }
    let compared = !app.m.active_cell().compares.is_empty();
    if ui.add(IconButton::new(icons::COMPARE, t("对比")).on(compared).size(24.0).tooltip(t("对比或叠加品种"))).clicked() {
        crate::watch::open_compare_search(app);
    }
    let watched = app.m.watched(&sym);
    let (label, icon) = if watched { ("将当前品种移出自选", icons::STAR_FILL) } else { ("将当前品种加入自选", icons::STAR) };
    let mut star = IconButton::new(icon, t(label)).muted().size(24.0);
    if watched {
        star = star.color(theme::palette(ui.ctx()).amber.to32());
    }
    if ui.add(star).clicked() && !sym.is_empty() {
        crate::watch::toggle(app, &sym);
    }
}

/// Shows the charts' market in bars of `key`.
pub fn pick_interval(app: &mut App, key: &str) {
    let sym = app.m.active_cell().symbol.clone();
    if !sym.is_empty() {
        app.m.open_synced(&sym, key);
    }
}

fn interval_bar(app: &mut App, ui: &mut Ui) {
    let current = app.m.active_cell().interval.clone();
    let mut pick = None;
    for o in app.m.chart_intervals() {
        if o.key != current && !app.m.set.fav_intervals.contains(&o.key) {
            continue;
        }
        let name = o.name();
        let chip = Button::new(name.clone()).name(tf!("顶栏周期 %s", name)).ghost().selected(o.key == current).weight(if o.key == current { 600 } else { 400 });
        if ui.add(chip).clicked() {
            pick = Some(o.key.clone());
        }
    }
    let more = ui.add(IconButton::new(icons::CHEVRON, t("切换周期")).muted().size(22.0).icon_size(10.0));
    if more.clicked() {
        app.m.iv_new = IvNew { unit: IV_DAYS, ..Default::default() };
    }
    egui::Popup::from_toggle_button_response(&more)
        .id(egui::Id::unique("interval-menu"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(t("周期"))
        .frame(egui::Frame::popup(ui.style()).inner_margin(12))
        .width(212.0)
        .gap(4.0)
        .show(|ui| {
            ui.set_width(212.0);
            interval_menu(app, ui);
        });
    if let Some(key) = pick {
        pick_interval(app, &key);
    }
}

/// Every bar size by minutes, hours and days, each with its star and, for the
/// user's own, its ×; at the foot, a new one of a number and a unit.
fn interval_menu(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
    let current = app.m.active_cell().interval.clone();
    let room = (ui.ctx().content_rect().height() - 230.0).max(120.0);
    let mut pick = None;
    egui::ScrollArea::vertical().id_salt("iv-list").max_height(room).show(ui, |ui| {
        let mut group = "";
        for o in app.m.chart_intervals() {
            if o.group != group {
                group = o.group;
                menu::header(ui, &t(group));
            }
            let name = o.name();
            let chosen = o.key == current;
            let (rect, resp) = row(ui, 28.0, &name, chosen);
            text::paint(ui.painter(), pos2(rect.min.x + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, &name, 13.0, 400, if chosen { k.accent } else { k.text });
            let at = |x: f32| Rect::from_center_size(pos2(rect.max.x - x, rect.center().y), vec2(24.0, 24.0));
            let starred = app.m.set.fav_intervals.contains(&o.key);
            let (label, icon) = if starred { (tf!("把%s从顶栏移除", name), icons::STAR_FILL) } else { (tf!("把%s放到顶栏", name), icons::STAR) };
            let mut star = IconButton::new(icon, label).muted().size(24.0).icon_size(14.0);
            if starred {
                star = star.color(k.amber.to32());
            }
            let star = ui.put(at(if o.custom() { 42.0 } else { 14.0 }), star);
            let drop = o.custom().then(|| ui.put(at(14.0), IconButton::new(icons::CLOSE, tf!("删除自定义周期%s", name)).muted().size(24.0).icon_size(10.0)));
            if star.clicked() {
                app.m.star_interval(&o.key, !starred);
            } else if drop.is_some_and(|d| d.clicked()) {
                app.m.drop_interval(&o.key);
            } else if resp.clicked() {
                pick = Some(o.key.clone());
            }
        }
    });
    if let Some(key) = pick {
        ui.close();
        if key != current {
            pick_interval(app, &key);
        }
    }
    menu::separator(ui);
    ui.label(text::rich(t("添加自定义周期"), 11.0, 400, k.muted));
    ui.horizontal(|ui| {
        for (i, u) in IV_UNITS.iter().enumerate() {
            if ui.add(Button::new(t(u.label)).selected(app.m.iv_new.unit == i).min_width(36.0)).clicked() {
                app.m.iv_new.unit = i;
            }
        }
    });
    let mut submit = false;
    ui.horizontal(|ui| {
        let width = ui.available_width() - 60.0;
        submit = TextField::new(&mut app.m.iv_new.n, t("周期数量")).hint(t("如 2")).width(width).show(ui).submitted;
        submit |= ui.add(Button::new(t("添加")).name(t("添加周期"))).clicked();
    });
    if submit && app.m.new_interval() {
        ui.close();
    }
    if !app.m.iv_new.err.is_empty() {
        ui.label(text::rich(&app.m.iv_new.err, 11.5, 400, k.down));
    }
}

fn type_icon(key: &str) -> Icon {
    match key {
        "hollow" => icons::CHART_HOLLOW,
        "heikin" => icons::CHART_HEIKIN,
        "renko" => icons::CHART_RENKO,
        "bars" => icons::CHART_BARS,
        "line" => icons::CHART_LINE,
        "area" => icons::CHART_AREA,
        "baseline" => icons::CHART_BASELINE,
        "footprint" => icons::CHART_FOOTPRINT,
        _ => icons::CANDLE,
    }
}

fn chart_type(app: &mut App, ui: &mut Ui) {
    let kind = app.m.set.chart.kind.clone();
    let button = ui.add(IconButton::new(type_icon(&kind), t("图表类型")));
    menu::menu(&button, &t("图表类型"), |ui| {
        let sym = app.m.active_cell().symbol.clone();
        let has_trades = app.m.trades_of(&sym).is_some();
        for o in CHART_TYPES {
            let off = o.key == "footprint" && !has_trades;
            let item = MenuItem::new(t(o.label)).icon(type_icon(o.key)).checked(kind == o.key && !off);
            if ui.add_enabled(!off, item).on_disabled_hover_text(t("足迹图目前只支持币安现货和永续")).clicked() {
                app.m.set.chart.kind = o.key.into();
                app.m.save();
            }
        }
    });
}

/// ETH and RTH, for a US stock or a CME future.
fn sessions(app: &mut App, ui: &mut Ui) {
    let sym = app.m.active_cell().symbol.clone();
    if !has_sessions(&sym) {
        return;
    }
    let stock = market::is_us_stock(&sym);
    let rth = if stock { !app.m.set.stocks_eth } else { app.m.set.futures_rth };
    let daily = app.m.interval_ms() >= 86_400_000;
    let [eth_tip, rth_tip] = session_tips(stock);
    for (label, want, tip) in [("ETH", false, eth_tip), ("RTH", true, rth_tip)] {
        let b = ui.add_enabled(!daily, Button::new(label).ghost().selected(rth == want));
        let b = b.on_hover_text(tip).on_disabled_hover_text(t("日线和周线不分时段，两种都一样"));
        if b.clicked() && rth != want {
            if stock {
                app.m.set.stocks_eth = !want;
                app.m.reopen(market::is_us_stock);
            } else {
                app.m.set.futures_rth = want;
                app.m.reopen(|s| s.starts_with("CME:"));
            }
            app.m.save();
        }
    }
    divider(ui);
}

/// What ETH and RTH stand for, the regular hours told in this computer's time
/// too.
fn session_tips(stock: bool) -> [String; 2] {
    use chrono::TimeZone as _;
    let day = chrono::Utc::now().with_timezone(&chrono_tz::America::New_York).date_naive();
    let local = |minutes: i64| {
        let open = day.and_hms_opt(9, 30, 0).and_then(|d| chrono_tz::America::New_York.from_local_datetime(&d).earliest());
        open.map_or_else(String::new, |open| {
            let at = |d: chrono::DateTime<chrono_tz::Tz>| d.with_timezone(&chrono::Local).format("%H:%M").to_string();
            format!("{}–{}", at(open), at(open + chrono::Duration::minutes(minutes)))
        })
    };
    if stock {
        [
            t("延长时段：加上纽约时间 4:00–9:30 的盘前和 16:00–20:00 的盘后，盘前盘后底色不同（雅虎没有 20:00 到 4:00 的夜盘）"),
            tf!("常规时段：纽约时间 9:30–16:00（你这里 %s）", local(390)),
        ]
    } else {
        [t("全时段：CME 电子盘整个交易时段，纽约时间 18:00 到第二天 17:00"), tf!("常规时段：纽约时间 9:30–16:15（你这里 %s），和 TradingView 的 RTH 一样", local(405))]
    }
}

/// A layout drawn small, each chart a block.
fn draw_split(p: &egui::Painter, r: Rect, sp: &Split, color: egui::Color32) {
    if sp.kids.is_empty() {
        p.rect_stroke(r.shrink(0.5), 1.0, egui::Stroke::new(1.5, color), egui::StrokeKind::Inside);
        return;
    }
    const GAP: f32 = 1.5;
    let n = sp.kids.len() as f32;
    for (i, kid) in sp.kids.iter().enumerate() {
        let i = i as f32;
        let cell = if sp.across {
            let w = (r.width() - GAP * (n - 1.0)) / n;
            Rect::from_min_size(pos2(r.min.x + i * (w + GAP), r.min.y), vec2(w, r.height()))
        } else {
            let h = (r.height() - GAP * (n - 1.0)) / n;
            Rect::from_min_size(pos2(r.min.x, r.min.y + i * (h + GAP)), vec2(r.width(), h))
        };
        draw_split(p, cell, kid, color);
    }
}

fn layout_button(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let id = app.m.layout_id();
    let name = t("选择布局");
    let (rect, button) = ui.allocate_exact_size(vec2(40.0, 28.0), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
    if button.hovered() {
        ui.painter().rect_filled(rect, 4.0, k.hover.to32());
    }
    draw_split(ui.painter(), Rect::from_center_size(rect.center(), vec2(24.0, 18.0)), &layout_of(&id).0, k.text.to32());
    let button = button.on_hover_text(t("选择布局：一个窗口看多个图表"));
    popover(&button, &name, 420.0, |ui| {
        let k = theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        for (n, kinds) in LAYOUT_KINDS.iter().enumerate() {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 28.0), Sense::hover());
                text::paint(ui.painter(), r.center(), egui::Align2::CENTER_CENTER, (n + 1).to_string(), 12.0, 400, k.muted);
                for &(key, _) in kinds.iter() {
                    let chosen = key == id;
                    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 28.0), Sense::click());
                    let label = tf!("布局 %s", key);
                    resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, chosen, &label));
                    if chosen || resp.hovered() {
                        ui.painter().rect_filled(r, 4.0, if chosen { k.chosen } else { k.hover }.to32());
                    }
                    let color = if chosen { k.accent } else { k.muted };
                    draw_split(ui.painter(), Rect::from_center_size(r.center(), vec2(24.0, 18.0)), &layout_of(key).0, color.to32());
                    if resp.clicked() {
                        ui.close();
                        if !chosen {
                            app.m.set_layout(key);
                        }
                    }
                }
            });
        }
        menu::separator(ui);
        ui.label(text::rich(t("同步（其他图表跟着当前图表）"), 12.0, 400, k.muted));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let mut sync = app.m.set.sync;
            let symbol = ui.add(Checkbox::new(&mut sync.symbol, t("品种"))).changed();
            let interval = ui.add(Checkbox::new(&mut sync.interval, t("周期|同步"))).changed();
            let cross = ui.add(Checkbox::new(&mut sync.crosshair, t("十字线"))).changed();
            let time = ui.add(Checkbox::new(&mut sync.time, t("时间"))).changed();
            if symbol || interval || cross || time {
                app.m.set.sync = sync;
                app.m.save();
                if symbol && sync.symbol {
                    app.m.sync_charts(true, false);
                }
                if interval && sync.interval {
                    app.m.sync_charts(false, true);
                }
                if time && sync.time {
                    let id = app.m.active_id();
                    app.m.on(id, rb_core::Model::sync_time);
                }
            }
        });
        menu::separator(ui);
        tabs_menu(app, ui);
        saved_layouts(app, ui);
    });
}

/// The layouts kept: a click shows one, the + beside it opens a new tab with
/// it, and 保存当前布局 names the one shown to keep.
fn saved_layouts(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    menu::separator(ui);
    ui.horizontal(|ui| {
        ui.label(text::rich(t("保存的布局"), 12.0, 400, k.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.bars.ws_name.is_none()
                && ui.add(Button::new(t("保存当前布局")).ghost().name(t("把现在的布局和每个图表存下来"))).clicked()
            {
                // The one opened last, to save it again as it is now; else a new one.
                let mut name = app.m.set.workspace.clone();
                if name.is_empty() {
                    name = tf!("我的布局 %d", app.m.set.workspaces.len() + 1);
                }
                app.bars.ws_name = Some(name);
                app.bars.ws_focus = true;
            }
        });
    });
    if let Some(mut name) = app.bars.ws_name.take() {
        let taken = app.m.set.workspaces.iter().any(|w| w.name == name.trim());
        match name_row(ui, &mut name, std::mem::take(&mut app.bars.ws_focus), "布局名称", taken) {
            Some(true) => app.m.save_workspace(&name),
            Some(false) => {}
            None => app.bars.ws_name = Some(name),
        }
    }
    if app.m.set.workspaces.is_empty() && app.bars.ws_name.is_none() {
        ui.label(text::rich(t("存下布局、每个图表的品种、周期和指标，以后一点就回来。"), 12.0, 400, k.muted));
    }
    let list: Vec<(String, String)> = app.m.set.workspaces.iter().map(|w| (w.name.clone(), w.layout.clone())).collect();
    let current = app.m.set.workspace.clone();
    egui::ScrollArea::vertical().id_salt("saved-layouts").max_height(180.0).show(ui, |ui| {
        for (name, layout) in list {
            let chosen = name == current;
            let (rect, resp) = row(ui, 32.0, &tf!("打开布局 %s", &name), chosen);
            layout_icon(ui, rect, &layout, if chosen { k.accent } else { k.muted });
            let clip = ui.painter().with_clip_rect(rect.with_max_x(rect.max.x - 68.0));
            text::paint(&clip, pos2(rect.min.x + 44.0, rect.center().y), egui::Align2::LEFT_CENTER, &name, 13.0, 400, k.text);
            // The + and the × sit at the row's end, however long the name.
            let button = |x: f32| Rect::from_center_size(pos2(rect.max.x - x, rect.center().y), vec2(24.0, 24.0));
            let add = ui.put(button(50.0), IconButton::new(icons::PLUS, tf!("用布局 %s 新建", &name)).muted().size(24.0).icon_size(12.0));
            let del = ui.put(button(18.0), IconButton::new(icons::TRASH, tf!("删除布局 %s", &name)).muted().size(24.0).icon_size(13.0));
            if add.clicked() {
                ui.close();
                if let Some(w) = app.m.set.workspaces.iter().find(|w| w.name == name).cloned() {
                    app.m.tab_add_as(&w);
                }
            } else if del.clicked() {
                app.m.delete_workspace(&name);
            } else if resp.clicked() {
                ui.close();
                app.m.restore_workspace(&name, false);
            }
        }
    });
}

/// A name being typed for what is kept, with 保存 and 取消: Enter keeps it. A
/// name taken already is saved over, and the button says 覆盖. `Some(true)` to
/// keep it, `Some(false)` to give up.
pub(crate) fn name_row(ui: &mut Ui, name: &mut String, focus: bool, label: &str, taken: bool) -> Option<bool> {
    let mut done = None;
    ui.horizontal(|ui| {
        let mut field = TextField::new(name, t(label)).width((ui.available_width() - 120.0).max(80.0));
        if focus {
            field = field.autofocus();
        }
        let submitted = field.show(ui).submitted;
        let keep = ui.add_enabled(!name.trim().is_empty(), Button::new(if taken { t("覆盖") } else { t("保存") }).primary());
        if (submitted || keep.clicked()) && !name.trim().is_empty() {
            done = Some(true);
        } else if ui.add(Button::new(t("取消")).ghost()).clicked() {
            done = Some(false);
        }
    });
    done
}

fn watch_place(app: &mut App, ui: &mut Ui) {
    let place = app.m.set.chart.watchlist.clone();
    let icon = match place.as_str() {
        "bottom" => icons::WATCH_BOTTOM,
        "hidden" => icons::WATCH_HIDDEN,
        _ => icons::WATCH_RIGHT,
    };
    let button = ui.add(IconButton::new(icon, t("自选列表的位置")).muted().tooltip(t("自选列表：放在右边、下方，或者隐藏")));
    menu::menu(&button, &t("自选列表的位置"), |ui| {
        for o in rb_core::style::WATCH_PLACES {
            if ui.add(MenuItem::new(tf!("自选列表：%s", t(o.label))).checked(place == o.key)).clicked() {
                app.m.set.chart.watchlist = o.key.into();
                app.m.save();
            }
        }
    });
}

/// Where the chart's prices stand: 连接中, 实时, 重连中, 延迟, 回放中.
pub fn stream_state(app: &App) -> (String, rb_ui::kit::Color) {
    let k = theme_colors(app);
    let c = app.m.active_cell();
    if c.replay.active {
        return (t("回放中"), k.amber); // never to be taken for the market as it is
    }
    let delay = app.m.feed_meta(&c.symbol).delay;
    if !c.err.is_empty() {
        (t("加载失败"), k.down)
    } else if c.stream == rb_core::cell::LIVE && !delay.is_zero() {
        (tf!("延迟 %d 分钟", delay.as_secs() / 60), k.amber)
    } else if c.stream == rb_core::cell::LIVE {
        (t("实时"), rb_ui::kit::palette_for(app.dark).up)
    } else if c.stream == rb_core::cell::RECONNECTING {
        (t("重连中"), k.amber)
    } else {
        (t("连接中"), k.muted)
    }
}

fn theme_colors(app: &App) -> rb_ui::kit::Palette {
    rb_ui::kit::palette_for(app.dark)
}

fn stream_status(app: &mut App, ui: &mut Ui) {
    let (words, color) = stream_state(app);
    let k = theme::palette(ui.ctx());
    let tip = format!("{words} · {}", app.m.feed_tip(&app.m.active_cell().symbol));
    ui.label(text::rich(&words, 12.0, 400, k.muted)).on_hover_text(&tip);
    let (r, dot) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, color.to32());
    dot.on_hover_text(tip);
}

/// The range presets, 转到日期 and the clock.
pub fn bottom_bar(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0.0, k.bg.to32());
    ui.painter().hline(area.x_range(), area.min.y + 0.5, egui::Stroke::new(1.0, k.line.to32()));
    let mut row = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(6.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    row.spacing_mut().item_spacing.x = 2.0;
    if !app.m.set.draw_tools && row.add(IconButton::new(icons::FOLD_RIGHT, t("画图工具栏：展开")).muted().size(20.0).icon_size(10.0)).clicked() {
        app.m.set.draw_tools = true;
        app.m.save();
    }
    for (key, label, _) in RANGE_PRESETS {
        if row.add(Button::new(t(label)).ghost().height(22.0)).clicked() {
            app.m.pick_range(key);
        }
    }
    divider(&mut row);
    if row.add(IconButton::new(icons::CALENDAR, t("转到日期")).muted().size(24.0).icon_size(15.0)).clicked() {
        app.m.goto.open = true;
    }
    let zone = app.m.set.chart.zone.clone();
    let now = app.m.set.chart.loc().at(app.m.now());
    let zone_name = rb_core::style::Style::label(&TIME_ZONES, &zone);
    let offset = (now.and_utc().timestamp() - app.m.now().div_euclid(1000) + 30).div_euclid(60);
    let words = format!("{} {}", clock_seconds_text(now, app.m.set.chart.clock12), zone_label(offset));
    let mut right = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(10.0, 0.0))).layout(Layout::right_to_left(Align::Center)).id_salt("clock"));
    let clock = right.add(Button::new(words).name(t("时区")).ghost().height(22.0).tooltip(tf!("时区：%s", zone_name)));
    menu::menu(&clock, &t("时区"), |ui| {
        for o in TIME_ZONES {
            if ui.add(MenuItem::new(t(o.label)).checked(zone == o.key)).clicked() {
                app.m.set.chart.zone = o.key.into();
                app.m.save();
            }
        }
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000 - app.m.now().rem_euclid(1000) as u64));
}

/// Opens the box that switches the bar size, with the digit typed over the
/// chart.
pub fn open_interval_quick(app: &mut App, digit: &str) {
    app.m.iv_quick.open = true;
    app.bars.typed = digit.into();
    app.bars.typed_open = false;
}

/// Opens the settings, at `page` ("" the first).
pub fn open_settings(app: &mut App, page: &str) {
    crate::settings_view::open(app, page);
}

/// Writes the chart's bars as CSV where the user picks.
pub fn export_csv(app: &mut App) {
    crate::settings_view::export_csv(app);
}

/// The box a digit typed over the chart opens: what is typed shows the bar
/// size it reads as, Enter switches to it, one the menu lacks kept in it.
fn interval_quick(app: &mut App, ctx: &egui::Context) {
    if !app.m.iv_quick.open {
        return;
    }
    let out = Dialog::new("interval-quick", t("切换周期")).width(260.0).show(ctx, |ui| {
        let first = !app.bars.typed_open;
        app.bars.typed_open = true;
        let field = TextField::new(&mut app.bars.typed, t("周期")).hint("5、240、2d").width(ui.available_width()).autofocus().show(ui);
        if first {
            // the cursor after the digit already typed
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.response.id) {
                let end = egui::text::CCursor::new(app.bars.typed.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), field.response.id);
            }
        }
        let typed = app.bars.typed.trim().to_string();
        let parsed = rb_core::chart::parse_interval(&typed);
        let has = parsed.as_ref().is_some_and(|iv| app.m.has_bars(&iv.key));
        let k = theme::palette(ui.ctx());
        ui.horizontal(|ui| match &parsed {
            Some(_) if !has => {
                ui.label(text::rich(t("这个品种没有秒级 K 线"), 12.0, 400, k.muted));
            }
            Some(iv) => {
                ui.label(text::rich(iv.name(), 13.0, 600, k.accent));
                let known = rb_core::chart::intervals_with(&app.m.set.custom_intervals).iter().any(|o| o.key == iv.key);
                ui.label(text::rich(t(if known { "回车切换" } else { "回车切换，并加进周期菜单" }), 12.0, 400, k.muted));
            }
            None if !typed.is_empty() => {
                ui.label(text::rich(t("没有这个周期"), 12.0, 400, k.muted));
            }
            None => {
                ui.label(" ");
            }
        });
        let enter = field.submitted || ui.input(|i| i.key_pressed(egui::Key::Enter));
        enter.then_some(parsed).flatten().filter(|_| has)
    });
    if stock_code(app.bars.typed.trim()) {
        app.m.iv_quick.open = false;
        let code = app.bars.typed.trim().to_string();
        app.m.open_sym_search(&code);
    } else if let Some(iv) = out.inner {
        app.m.iv_quick.open = false;
        app.m.add_interval(&iv.key);
        if iv.key != app.m.active_cell().interval {
            pick_interval(app, &iv.key);
        }
    } else if out.close {
        app.m.iv_quick.open = false;
    }
}

/// Choosing when: a day to go to, or a stretch of time to fill the chart with.
fn goto_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.goto.open {
        return;
    }
    let first = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default();
    let zone = app.m.set.chart.loc();
    let width = if app.m.goto.mode == 1 { 458.0 } else { calendar::CALENDAR_W + 40.0 };
    let out = Dialog::new("goto", t("转到日期")).width(width).show(ctx, |ui| {
        let mode = &mut app.m.goto.mode;
        Segmented::new(mode, &[&t("某一天"), &t("一段时间")], &t("时间")).width(ui.available_width()).show(ui);
        ui.add_space(8.0);
        if *mode == 1 {
            let mut span = Span::default();
            let mut presets = calendar::usual_spans(calendar::today());
            presets.retain(|(_, s)| s.from.is_some());
            return calendar::span_panel(ui, "goto-span", &mut span, &presets, first).then_some((span, None));
        }
        let (clicked, enter) = calendar::day_panel(ui, "goto-day", &mut app.m.goto.text, None, first);
        if !app.m.goto.err.is_empty() {
            let k = theme::palette(ui.ctx());
            ui.label(text::rich(&app.m.goto.err, 12.0, 400, k.down));
        }
        let mut go = enter;
        footer(ui, |_| {}, |ui| go |= ui.add(Button::new(t("确认")).primary()).clicked());
        if let Some(day) = clicked {
            return Some((Span { from: Some(day), to: None }, Some(day.and_time(chrono::NaiveTime::MIN))));
        }
        if !go {
            return None;
        }
        // The time of day may follow the day.
        let words = app.m.goto.text.trim();
        let (day, time) = words.rsplit_once(' ').filter(|(_, time)| time.contains(':')).unwrap_or((words, ""));
        let time = if time.is_empty() { Some(chrono::NaiveTime::MIN) } else { chrono::NaiveTime::parse_from_str(time, "%H:%M").ok() };
        let at = calendar::parse_day(day).zip(time).map(|(d, time)| d.and_time(time));
        if at.is_none() {
            app.m.goto.err = t("日期要写成 2026-12-02，或带上时间 2026-12-02 09:30");
        }
        at.map(|at| (Span::default(), Some(at)))
    });
    if let Some((span, day)) = out.inner {
        match (day, span.from) {
            (Some(at), _) => app.m.go_to_day(zone.ms(at)),
            (None, Some(from)) => {
                let end = span.to.and_then(|d| d.succ_opt()).map(|d| zone.ms(d.and_time(chrono::NaiveTime::MIN)) - 1);
                app.m.show_span(zone.ms(from.and_time(chrono::NaiveTime::MIN)), end.unwrap_or_else(|| app.m.now()));
            }
            _ => {}
        }
        (app.m.goto.open, app.m.goto.err) = (false, String::new());
        app.m.goto.text.clear();
    } else if out.close {
        (app.m.goto.open, app.m.goto.err) = (false, String::new());
    }
    if !app.m.goto.open {
        Calendar::forget(ctx, "goto-day");
        Calendar::forget(ctx, "goto-span");
    }
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    interval_quick(app, ctx);
    goto_dialog(app, ctx);
}

/// The clock's zone as UTC+8, from its offset in minutes.
fn zone_label(minutes: i64) -> String {
    if minutes == 0 {
        return "UTC".into();
    }
    let (sign, off) = if minutes < 0 { ('-', -minutes) } else { ('+', minutes) };
    match off % 60 {
        0 => format!("UTC{sign}{}", off / 60),
        m => format!("UTC{sign}{}:{m:02}", off / 60),
    }
}

#[cfg(test)]
mod when_tests {
    use crate::testing::Harness;
    use chrono::Datelike;

    #[test]
    fn a_day_is_clicked_or_typed() {
        let mut h = Harness::new();
        let zone = h.app().m.set.chart.loc();
        let gone = |h: &Harness| h.app().m.c().map(|c| c.goto_at).unwrap_or_default();
        // Bars on their way: the day waits for them.
        let wait = |h: &mut Harness| {
            if let Some(c) = h.app_mut().m.c_mut() {
                c.loading = true;
            }
        };
        wait(&mut h);
        h.app_mut().m.goto.open = true;
        h.run();
        h.type_text("5 Mar 2024");
        // Its month is shown as it is typed: the day beside it is a click away.
        h.click("2024-03-06");
        assert!(!h.app().m.goto.open);
        assert_eq!(zone.at(gone(&h)).date().to_string(), "2024-03-06");
        wait(&mut h);
        h.app_mut().m.goto.open = true;
        h.run();
        h.type_text("2024-03-05 09:30");
        h.key(egui::Key::Enter);
        assert_eq!(zone.at(gone(&h)).to_string(), "2024-03-05 09:30:00");
        h.app_mut().m.goto.open = true;
        h.run();
        h.type_text("5/3/2024");
        h.key(egui::Key::Enter);
        assert!(h.app().m.goto.open && !h.app().m.goto.err.is_empty(), "May or March: asked, not guessed");
    }

    #[test]
    fn a_year_fills_the_chart() {
        let mut h = Harness::new();
        (h.app_mut().m.goto.open, h.app_mut().m.goto.mode) = (true, 1);
        h.run();
        let year = chrono::Local::now().year() - 2;
        h.click(&year.to_string());
        assert!(!h.app().m.goto.open);
        let c = h.app().m.c().unwrap();
        let zone = h.app().m.set.chart.loc();
        let (from, to) = c.pending_span.unwrap();
        assert_eq!((zone.at(from).date().to_string(), zone.at(to).date().to_string()), (format!("{year}-01-01"), format!("{year}-12-31")));
        assert_eq!(c.interval, "1d");
    }
}
