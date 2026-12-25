//! Drawings on the chart: the column of tools, the bar of favorites, the
//! pointer and keys that make and move them, the selected drawing's bar, its
//! settings and the object tree. Painting is in drawings_paint.rs.
//! Owner: drawings.
//!
//! The frame calls every `pub fn` here.

use egui::{CursorIcon, Event, Id, Key, Modifiers, Order, Pos2, Rect, ScrollArea, Ui, scroll_area::ScrollBarVisibility, vec2};
use rb_core::{
    drawing::{DrawTool, Drawing, star_tool_of, star_tools},
    drawing_style::*,
    drawing_view::{DrawEvent, DrawKind},
    position::{account, is_position, ratio_text, risk_money, risk_pct},
    style::HexColor,
};
use rb_lang::{t, tf};
use rb_ui::{
    canvas::Canvas,
    kit::{Button, Color, ColorPicker, Icon, IconButton, MenuItem, NumberField, TextField, context_menu, icons, theme, widgets::color_picker::PanelEvent},
};

#[path = "drawings_dialog.rs"]
mod settings;

use rb_core::chart::{AXIS_W, TIME_H};

use crate::{
    app::App,
    chart::Frame,
    chart::input::{ChartEvent, Kind},
    drawings_paint as paints,
};

/// The column of tools on the left, and the strip it folds to.
pub const TOOLS_W: f32 = 52.0;
pub const TOOLS_FOLD_W: f32 = 14.0;
const TOOL_BTN: f32 = 34.0;
const TOOL_ICON: f32 = 22.0;
/// The top bar's right end: the picture, the watchlist, the settings, the
/// stream's state.
const TOP_RIGHT_W: f32 = 180.0;

#[derive(Debug, Default)]
pub struct DrawUi {}

/// The tool's icon.
pub(crate) fn tool_icon(kind: &str) -> Icon {
    match kind {
        "trend" => icons::TOOL_TREND,
        "ray" => icons::TOOL_RAY,
        "hline" => icons::TOOL_HLINE,
        "hray" => icons::TOOL_HRAY,
        "vline" => icons::TOOL_VLINE,
        "channel" => icons::TOOL_CHANNEL,
        "rect" => icons::TOOL_RECT,
        "rotrect" => icons::TOOL_ROTRECT,
        "circle" => icons::TOOL_CIRCLE,
        "ellipse" => icons::TOOL_ELLIPSE,
        "triangle" => icons::TOOL_TRIANGLE,
        "curve" => icons::TOOL_CURVE,
        "double_curve" => icons::TOOL_DOUBLE_CURVE,
        "fib" => icons::TOOL_FIB,
        "fib_channel" => icons::TOOL_FIB_CHANNEL,
        "gann_box" => icons::TOOL_GANN_BOX,
        "avwap" => icons::TOOL_AVWAP,
        "vprange" => icons::TOOL_VPRANGE,
        "range" => icons::TOOL_RANGE,
        "text" => icons::TOOL_TEXT,
        "long" => icons::TOOL_LONG,
        "short" => icons::TOOL_SHORT,
        "arrow_up" => icons::TOOL_ARROW_UP,
        "arrow_down" => icons::TOOL_ARROW_DOWN,
        "callout" => icons::TOOL_CALLOUT,
        "brush" => icons::TOOL_BRUSH,
        "path" => icons::TOOL_PATH,
        _ => icons::RULER,
    }
}

/// Takes up `kind`, or puts it down when it is in hand.
pub fn pick_tool(app: &mut App, kind: &str) {
    app.m.pick_tool(kind);
}

/// Stars a tool, or takes its star away. The bar keeps the column's order.
pub fn toggle_fav(app: &mut App, kind: &str) {
    let favs = &app.m.set.fav_tools;
    if favs.iter().any(|k| k == kind) {
        app.m.set.fav_tools.retain(|k| k != kind);
    } else {
        app.m.set.fav_tools = star_tools().filter(|t| t.kind == kind || favs.iter().any(|k| k == t.kind)).map(|t| t.kind.to_string()).collect();
        app.m.set.fav_bar = true;
    }
    app.m.save();
}

/// The groups of the column: its `more` menu's name, its tools.
const GROUPS: [(&str, &[&str]); 6] = [
    ("更多线条工具", &["trend", "ray", "hline", "hray", "vline"]),
    ("更多预测和测量工具", &["long", "short", "range", "avwap", "vprange"]),
    ("更多画笔工具", &["brush", "path"]),
    ("更多形状工具", &["rect", "rotrect", "circle", "ellipse", "triangle", "curve", "double_curve"]),
    ("更多斐波那契工具", &["fib", "fib_channel", "gann_box"]),
    ("更多文字工具", &["text", "callout", "arrow_up", "arrow_down"]),
];

fn star_item(app: &mut App, ui: &mut Ui, kind: &str) {
    let label = if app.m.set.fav_tools.iter().any(|k| k == kind) { "从常用工具栏移除" } else { "加入常用工具栏" };
    if ui.add(MenuItem::new(t(label))).clicked() {
        toggle_fav(app, kind);
    }
}

fn tool_button(app: &mut App, ui: &mut Ui, tl: DrawTool) -> egui::Response {
    let on = app.m.draw.tool == tl.kind;
    let r = ui.add(IconButton::new(tool_icon(tl.kind), t(tl.label)).on(on).size(TOOL_BTN).icon_size(TOOL_ICON));
    if r.clicked() {
        pick_tool(app, tl.kind);
    }
    star(app, ui, &r, tl.kind, tl.label);
    r
}

/// The star in a tool's corner, while the pointer is on it.
fn star(app: &mut App, ui: &mut Ui, over: &egui::Response, kind: &str, name: &str) {
    if !ui.rect_contains_pointer(over.rect) {
        return;
    }
    let on = app.m.set.fav_tools.iter().any(|k| k == kind);
    let label = format!("{} {}", t(if on { "从常用工具栏移除" } else { "加入常用工具栏" }), t(name));
    let corner = Rect::from_min_size(egui::pos2(over.rect.max.x - 8.0, over.rect.min.y - 1.0), vec2(12.0, 12.0));
    if ui.put(corner, IconButton::new(icons::STAR, label).on(on).size(12.0).icon_size(10.0)).clicked() {
        toggle_fav(app, kind);
    }
}

/// What each group's corner holds, by its index.
const GROUP_TIPS: [&str; 6] = [
    "趋势线、射线、水平线和垂直线",
    "盈亏比、价格区间、锚定 VWAP 和固定范围成交量分布",
    "画笔和路径",
    "矩形、旋转矩形、圆形、椭圆、三角形、曲线和双曲线",
    "斐波那契回撤、通道和江恩箱",
    "文字、标注和箭头",
];

/// A group's button: the tool taken up last, all of them in the menu under
/// its corner.
fn group_button(app: &mut App, ui: &mut Ui, group: usize) {
    let (more, tools) = GROUPS[group];
    let s = &app.m.set;
    let last = [&s.line_tool, &s.proj_tool, &s.brush_tool, &s.shape_tool, &s.fib_tool, &s.text_tool][group].clone();
    let kind = tools.iter().copied().find(|k| *k == last).unwrap_or(tools[0]);
    let Some(tl) = star_tool_of(kind) else { return };
    let r = tool_button(app, ui, tl);
    context_menu(&r, |ui| star_item(app, ui, kind));
    let corner = Rect::from_min_size(egui::pos2(r.rect.max.x - 3.0, r.rect.max.y - 12.0), vec2(10.0, 12.0));
    let m = ui.put(corner, IconButton::new(icons::MORE, t(more)).tooltip(t(GROUP_TIPS[group])).muted().size(10.0).icon_size(9.0));
    let popup = egui::Popup::menu(&m);
    popup.show(|ui| {
        ui.set_min_width(180.0);
        for k in tools {
            let Some(tl) = star_tool_of(k) else { continue };
            let row = ui.add(MenuItem::new(t(tl.label)).icon(tool_icon(k)));
            if row.clicked() && app.m.draw.tool != tl.kind {
                pick_tool(app, k);
            }
            context_menu(&row, |ui| star_item(app, ui, k));
        }
    });
}

pub fn tools_column(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let area = ui.max_rect();
    ui.painter().rect_filled(area, egui::CornerRadius { nw: 0, ne: 8, sw: 0, se: 0 }, k.bg.to32());
    let inner = Rect::from_min_max(area.min, egui::pos2(area.max.x, area.max.y - 28.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        egui::ScrollArea::vertical().id_salt("tools").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                ui.add_space(6.0);
                column(app, ui);
            });
        });
    });
    let fold = Rect::from_min_size(egui::pos2(area.min.x, area.max.y - 28.0), vec2(area.width(), 28.0));
    if ui.put(fold, IconButton::new(icons::FOLD_LEFT, t("画图工具栏：收起")).muted().size(24.0)).clicked() {
        app.m.set.draw_tools = false;
        app.m.save();
    }
}

fn column(app: &mut App, ui: &mut Ui) {
    let button = |ui: &mut Ui, icon: Icon, name: &str, on: bool| ui.add(IconButton::new(icon, t(name)).on(on).size(TOOL_BTN).icon_size(TOOL_ICON));
    let tipped = |ui: &mut Ui, icon: Icon, name: &str, on: bool, tip: String| ui.add(IconButton::new(icon, t(name)).tooltip(tip).on(on).size(TOOL_BTN).icon_size(TOOL_ICON));
    let tool = app.m.draw.tool.clone();
    if button(ui, icons::CURSOR, "光标", tool.is_empty()).clicked() {
        pick_tool(app, "");
    }
    separator(ui);
    group_button(app, ui, 0);
    if let Some(tl) = star_tool_of("channel") {
        let r = tool_button(app, ui, tl);
        context_menu(&r, |ui| star_item(app, ui, "channel"));
    }
    separator(ui);
    group_button(app, ui, 3);
    group_button(app, ui, 2);
    separator(ui);
    group_button(app, ui, 4);
    group_button(app, ui, 1);
    separator(ui);
    group_button(app, ui, 5);
    separator(ui);
    let r = button(ui, icons::RULER, "测量", tool == "measure").on_hover_text(t("测量（光标下按住 Shift 拖动也行）"));
    if r.clicked() {
        pick_tool(app, "measure");
    }
    star(app, ui, &r, "measure", "测量");
    context_menu(&r, |ui| star_item(app, ui, "measure"));
    separator(ui);
    let fav = if app.m.set.fav_bar { "常用工具栏：隐藏" } else { "常用工具栏：显示（工具上点 ☆ 加入）" };
    let r = tipped(ui, icons::STAR, "常用工具栏", app.m.set.fav_bar, format!("{}\n{}", t(fav), t("右键可固定到顶栏")));
    if r.clicked() {
        app.m.set.fav_bar = !app.m.set.fav_bar;
        app.m.save();
    }
    context_menu(&r, |ui| fav_place_item(app, ui));
    let (strong, magnet) = (app.m.set.strong_magnet, app.m.set.magnet);
    let mut tip = t(match (magnet, strong) {
        (true, true) => "强磁铁：总是吸到最近的开高低收",
        (true, false) => "弱磁铁：靠近时吸到开高低收",
        _ => "磁吸：关",
    });
    if magnet && app.m.set.snap_indicators {
        tip = format!("{tip}\n{}", t("吸附到指标：也吸到主图指标的值"));
    }
    tip = format!("{tip}\n{}", t("按住 ⌘ / Ctrl 临时切换磁吸"));
    let r = tipped(ui, if strong { icons::STRONG } else { icons::MAGNET }, "磁吸", magnet, tip);
    if r.clicked() {
        app.m.set.magnet = !app.m.set.magnet;
        app.m.save();
    }
    context_menu(&r, |ui| {
        for (label, want) in [("弱磁铁", false), ("强磁铁", true)] {
            let on = app.m.set.magnet && app.m.set.strong_magnet == want;
            if ui.add(MenuItem::new(t(label)).checked(on)).clicked() {
                (app.m.set.magnet, app.m.set.strong_magnet) = (true, want);
                app.m.save();
            }
        }
        ui.separator();
        if ui.add(MenuItem::new(t("吸附到指标")).checked(app.m.set.snap_indicators)).clicked() {
            app.m.set.snap_indicators = !app.m.set.snap_indicators;
            app.m.save();
        }
    });
    let stay = if app.m.set.stay_drawing { "保持绘图模式：开（画完接着画，Esc 退出）" } else { "保持绘图模式：关（画完一条回到光标）" };
    if tipped(ui, icons::STAY, "保持绘图模式", app.m.set.stay_drawing, t(stay)).clicked() {
        app.m.set.stay_drawing = !app.m.set.stay_drawing;
        app.m.save();
    }
    let lock = if app.m.set.lock_drawings { icons::LOCK } else { icons::UNLOCK };
    let locked = if app.m.set.lock_drawings { "锁定全部画线：开（都拖不动）" } else { "锁定全部画线：关" };
    if tipped(ui, lock, "锁定全部画线", app.m.set.lock_drawings, t(locked)).clicked() {
        app.m.set.lock_drawings = !app.m.set.lock_drawings;
        if app.m.set.lock_drawings && app.m.c().is_some_and(|c| c.drag == rb_core::cell::DRAG_DRAWING) {
            app.m.end_drawing_drag();
        }
        app.m.save();
    }
    let eye = if app.m.set.hide_drawings { icons::EYE_OFF } else { icons::EYE };
    if button(ui, eye, "隐藏画线", app.m.set.hide_drawings).clicked() {
        toggle_hidden(app);
    }
    let mut tree = t("对象树：图上的指标、画线和警报");
    if let Some(c) = rb_core::keys::COMMANDS.iter().find(|c| c.id == "tree") {
        let key = rb_core::keys::key_of(&app.m.set.keys, c);
        if !key.is_empty() {
            tree = tf!("%s（%s）", tree, rb_core::keys::key_text(key));
        }
    }
    if tipped(ui, icons::LAYERS, "对象树", app.m.draw.tree_open, tree).clicked() {
        app.m.draw.tree_open = !app.m.draw.tree_open;
    }
    trash(app, ui);
}

/// How long the bin stays armed after a first click, ms.
const TRASH_ARMED_MS: i64 = 3000;

/// The bin takes two clicks: the first arms it.
fn trash(app: &mut App, ui: &mut Ui) {
    let now = app.m.now();
    let armed = app.m.c().is_some_and(|c| c.draw.trash_armed != 0 && now - c.draw.trash_armed < TRASH_ARMED_MS);
    let r = ui.add(IconButton::new(icons::TRASH, t("删除全部画线")).on(armed).size(TOOL_BTN).icon_size(TOOL_ICON));
    let r = if armed {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        r.on_hover_text(t("再点一次，删除这个交易对的全部画线"))
    } else {
        r
    };
    if !r.clicked() {
        return;
    }
    let any = !app.m.drawings().is_empty();
    if armed {
        clear(app);
    }
    if let Some(c) = app.m.c_mut() {
        c.draw.trash_armed = if !armed && any { now } else { 0 };
    }
}

fn separator(ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(28.0, 7.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, k.line.to32()));
}

fn toggle_hidden(app: &mut App) {
    app.m.set.hide_drawings = !app.m.set.hide_drawings;
    if let Some(c) = app.m.c_mut() {
        c.draw.sel = 0;
        c.draw.creating = None;
    }
    app.m.save();
}

/// Removes every drawing of the chart's market, undoably.
pub fn clear(app: &mut App) {
    on_active(app, |app| app.m.clear_drawings());
}

pub fn undo(app: &mut App) {
    on_active(app, |app| app.m.undo_drawings());
}

pub fn redo(app: &mut App) {
    on_active(app, |app| app.m.redo_drawings());
}

fn on_active(app: &mut App, f: impl FnOnce(&mut App)) {
    let id = app.m.active_id();
    app.on(id, f);
}

/// Whether there is something to undo and to redo.
pub fn can_undo(app: &App) -> (bool, bool) {
    let c = app.m.active_cell();
    (!c.draw.undo.is_empty(), !c.draw.redo.is_empty())
}

/// What is drawn behind the bars.
pub fn paint_behind(app: &mut App, cv: &mut Canvas, f: &Frame) {
    paints::paint(app, cv, f, true);
}

/// The drawings over the bars, clipped to the candles' pane.
pub fn paint(app: &mut App, cv: &mut Canvas, f: &Frame) {
    paints::paint(app, cv, f, false);
}

/// The drawings' labels on the price and time axes.
pub fn paint_labels(app: &mut App, cv: &mut Canvas, f: &Frame) {
    paints::paint_labels(app, cv, f);
}

/// The measure across the chart, over the crosshair.
pub fn paint_measure(app: &mut App, cv: &mut Canvas, f: &Frame) {
    paints::paint_measure(app, cv, f);
}

/// The pointer on a chart, before the chart takes it; whether it was used.
pub fn chart_input(app: &mut App, _ui: &mut Ui, ev: ChartEvent, on_plot: bool) -> bool {
    let kind = match ev.kind {
        Kind::Press => DrawKind::Press,
        Kind::Move => DrawKind::Move,
        Kind::Release => DrawKind::Release,
        Kind::Cancel => DrawKind::Cancel,
    };
    if ev.kind == Kind::Press && ev.button == 1 {
        // the drawing the chart's menu is for
        let hit = on_plot.then(|| app.m.draw_mapper()).flatten().and_then(|m| app.m.hit_drawing(&m, ev.x, ev.y));
        app.m.draw.menu_drawing = hit.map_or(0, |(id, _)| id);
        if let (Some((id, _)), Some(c)) = (hit, app.m.c_mut()) {
            c.draw.sel = id;
        }
        return false;
    }
    let used = app.m.draw_input(
        DrawEvent { kind, x: ev.x, y: ev.y, button: ev.button, clicks: ev.clicks, cmd: ev.modifiers.command, shift: ev.modifiers.shift },
        on_plot,
    );
    if used {
        app.m.publish_ui();
    }
    used
}

/// The pointer's shape over a drawing, or with a tool in hand.
pub fn cursor(app: &mut App, at: Pos2) -> Option<CursorIcon> {
    if !app.m.draw.tool.is_empty() {
        return Some(CursorIcon::Crosshair);
    }
    let m = app.m.draw_mapper()?;
    let (id, grip) = app.m.hit_drawing(&m, at.x, at.y)?;
    if app.m.drawing_locked(app.m.drawing_by_id(id)?) {
        return Some(CursorIcon::PointingHand);
    }
    Some(if grip >= 0 { CursorIcon::Grab } else { CursorIcon::PointingHand })
}

/// Keys of one chart (typing a drawing's text).
pub fn cell_keys(_app: &mut App, _ui: &mut Ui) {}

/// The window's keys: 撤销, 重做, 复制, 粘贴, Delete, Enter, Esc. A field with
/// the focus takes them first.
pub fn keys(app: &mut App, ctx: &egui::Context) {
    if ctx.egui_wants_keyboard_input() || app.modal_open() {
        return;
    }
    on_active(app, |app| {
        let pressed = |m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
        let Some(c) = app.m.c() else { return };
        let (creating, sel, ruler, picking) = (c.draw.creating.is_some(), c.draw.sel != 0, c.ruler.state != Default::default(), c.replay.picking);
        if (creating || sel || ruler || !app.m.draw.tool.is_empty()) && !picking && !egui::Popup::is_any_open(ctx) && pressed(Modifiers::NONE, Key::Escape) {
            app.m.escape_drawing();
        }
        if creating && pressed(Modifiers::NONE, Key::Enter) {
            app.m.end_path();
        }
        if sel && (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace)) {
            app.m.delete_selected();
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::COMMAND, Key::Y) {
            app.m.redo_drawings();
        } else if pressed(Modifiers::COMMAND, Key::Z) {
            app.m.undo_drawings();
        }
        // egui turns Ctrl+C and Ctrl+V into events of their own.
        let (copy, paste) = ctx.input(|i| (i.events.iter().any(|e| matches!(e, Event::Copy)), i.events.iter().any(|e| matches!(e, Event::Paste(_)))));
        if (copy || pressed(Modifiers::COMMAND, Key::C)) && sel {
            app.m.copy_selected();
            // something to paste, or no paste event comes
            if let Some(d) = &app.m.draw.clip {
                let name = star_tool_of(&d.kind).map_or_else(String::new, |tl| t(tl.label));
                ctx.copy_text(name);
            }
        }
        if paste || pressed(Modifiers::COMMAND, Key::V) {
            app.m.paste_drawing();
        }
    });
}

/// Rows at the top of the chart's menu for the drawing right-clicked.
pub fn menu_items(app: &mut App, ui: &mut Ui) {
    let id = app.m.draw.menu_drawing;
    let Some(d) = app.m.drawing_by_id(id).cloned() else { return };
    if ui.add(MenuItem::new(t("画线设置")).icon(icons::GEAR)).clicked() {
        app.m.open_drawing(id);
    }
    if ui.add(MenuItem::new(t("复制画线")).icon(icons::COPY)).clicked() {
        app.m.duplicate_drawing(&d);
    }
    let lock = if d.locked { "解锁画线" } else { "锁定画线" };
    if ui.add(MenuItem::new(t(lock)).icon(icons::LOCK)).clicked() {
        app.m.change_drawing(id, "", false, |d| d.locked = !d.locked);
    }
    if ui.add(MenuItem::new(t("删除画线")).icon(icons::TRASH)).clicked() {
        app.m.delete_drawing(id);
    }
    rb_ui::kit::menu::separator(ui);
}

/// The chart's menu's drawing rows.
pub fn chart_menu_items(app: &mut App, ui: &mut Ui) {
    let (undoable, redoable) = can_undo(app);
    if ui.add_enabled(undoable, MenuItem::new(t("撤销画线")).shortcut("Ctrl+Z")).clicked() {
        undo(app);
    }
    if ui.add_enabled(redoable, MenuItem::new(t("重做画线")).shortcut("Ctrl+Y")).clicked() {
        redo(app);
    }
    if ui.add(MenuItem::new(t("隐藏画线")).checked(app.m.set.hide_drawings)).clicked() {
        toggle_hidden(app);
    }
    let n = app.m.drawings().len();
    if n > 0 && ui.add(MenuItem::new(tf!("删除全部画线（%d）", n))).clicked() {
        clear(app);
    }
    if ui.add(MenuItem::new(t("对象树…"))).clicked() {
        app.m.draw.tree_open = true;
    }
}

fn color32(c: HexColor, def: egui::Color32) -> egui::Color32 {
    if c.is_set() { crate::util::col(c.color()) } else { def }
}

fn kit_color(h: HexColor) -> Color {
    let c = h.color();
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn core_color(c: Color) -> rb_core::style::Color {
    rb_core::style::Color { r: c.r, g: c.g, b: c.b, a: c.a }
}

/// Where the colors the user added are lent to the wells, for a frame.
fn lent_colors() -> Id {
    Id::new("draw-colors")
}

/// Lends the added colors to the wells `add` shows, and keeps what they add.
pub(crate) fn with_colors(app: &mut App, ctx: &egui::Context, add: impl FnOnce(&mut App)) {
    let had: Vec<Color> = app.m.set.draw_colors.iter().map(|h| kit_color(*h)).collect();
    ctx.data_mut(|d| d.insert_temp(lent_colors(), had.clone()));
    add(app);
    let now: Vec<Color> = ctx.data(|d| d.get_temp(lent_colors())).unwrap_or_default();
    if now != had {
        app.m.set.draw_colors = now.into_iter().map(|c| HexColor::from(core_color(c))).collect();
        app.m.save();
    }
}

/// A well of the color in use, opening the picker.
pub(crate) fn color_control(ui: &mut Ui, name: String, now: HexColor) -> Option<HexColor> {
    let accent = theme::palette(ui.ctx()).accent;
    color_well(ui, name, now, accent, false)
}

/// As `color_control`, showing `def` while none is set; `pen` draws it as the
/// drawing bar's pen. The new color, once it is changed: cancelling a custom
/// mix gives an inherited color back unset.
pub(crate) fn color_well(ui: &mut Ui, name: String, now: HexColor, def: Color, pen: bool) -> Option<HexColor> {
    let shown = if now.is_set() { kit_color(now) } else { def };
    let mut color = shown;
    let before_id = Id::new(("color-before", &name));
    let mut custom: Vec<Color> = ui.data(|d| d.get_temp(lent_colors())).unwrap_or_default();
    let mut picker = ColorPicker::new(&mut color, name).custom(&mut custom);
    if pen {
        picker = picker.pen();
    }
    let (_, event) = picker.show_events(ui);
    ui.data_mut(|d| d.insert_temp(lent_colors(), custom));
    match event {
        PanelEvent::CustomOpened => {
            ui.data_mut(|d| d.insert_temp(before_id, now));
        }
        PanelEvent::CustomCancelled => return ui.data(|d| d.get_temp::<HexColor>(before_id)).filter(|&b| b != now),
        PanelEvent::None => {}
    }
    (color != shown).then(|| HexColor::from(core_color(color)))
}

/// The bar over the chart for the selected drawing.
fn selected_bar(app: &mut App, ctx: &egui::Context) {
    let Some(d) = app.m.selected_drawing().cloned() else { return };
    if app.m.set.hide_drawings || app.m.c().is_none_or(|c| c.draw.creating.is_some()) || !app.m.drawing_visible(&d) {
        if let Some(c) = app.m.c_mut() {
            c.draw.bar_for = 0;
        }
        return;
    }
    // another drawing, or the same one again: its edits make steps of their own
    if let Some(c) = app.m.c_mut()
        && c.draw.bar_for != d.id
    {
        (c.draw.bar_for, c.draw.last_edit) = (d.id, String::new());
    }
    let chart = app.m.cur; // the chart `on` switched to
    let Some(plot) = app.charts.frame(chart).map(|f| f.plot) else { return };
    let Some(tl) = star_tool_of(&d.kind) else { return };
    let id = d.id;
    // the lane the bar moves in: below the legend, clear of the time axis
    let lane = Rect::from_min_max(egui::pos2(plot.min.x, (plot.min.y + 58.0).min(plot.max.y)), egui::pos2(plot.max.x, plot.max.y - 12.0));
    let key = Id::new(("drawing-bar", chart));
    let size = ctx.data(|d| d.get_temp::<egui::Vec2>(key)).unwrap_or_else(|| vec2(440.0, 40.0));
    let room = vec2((lane.width() - size.x).max(0.0), (lane.height() - size.y).max(0.0));
    let spot = vec2(room.x * app.m.set.draw_bar_x as f32, room.y * app.m.set.draw_bar_y as f32);
    let at = egui::pos2(lane.min.x + spot.x, (lane.min.y + spot.y).min(lane.max.y - size.y).max(plot.min.y));
    let mut moved = egui::Vec2::ZERO;
    let mut dropped = false;
    let out = egui::Area::new(key).order(Order::Middle).fixed_pos(at).show(ctx, |ui| {
        ui.set_max_width((lane.width() - 14.0).max(80.0));
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                (moved, dropped) = grip(ui, "按住拖动工具栏");
                ui.label(t(tl.label));
                if d.kind != "range" && !is_position(&d.kind)
                    && let Some(c) = color_well(ui, t("画线颜色"), d.color, theme::palette(ui.ctx()).accent, true)
                {
                    app.m.change_drawing(id, &format!("color:{id}"), true, |d| d.color = c);
                }
                if matches!(d.kind.as_str(), "text" | "callout" | "arrow_up" | "arrow_down") {
                    let mut text = d.text.clone();
                    let field = Id::new(("drawing-text", id));
                    TextField::new(&mut text, t("文字内容")).width(150.0).id(field).show(ui);
                    // focused once the click that drew it is over: its release,
                    // on the chart, would take the focus back off the field
                    if app.m.c().is_some_and(|c| c.draw.edit_text) && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
                        ui.memory_mut(|m| m.request_focus(field));
                        ui.ctx().request_repaint();
                        if let Some(c) = app.m.c_mut() {
                            c.draw.edit_text = false;
                        }
                    }
                    if text != d.text {
                        app.m.change_drawing(id, &format!("text:{id}"), false, |d| d.text = text);
                    }
                    let (keys, size, tip): (&[&str], f64, &str) = if is_arrow(&d.kind) {
                        (&settings::ARROW_SIZES, arrow_size(&d), "箭头大小")
                    } else {
                        (&settings::TEXT_SIZES, text_size(&d), "文字大小")
                    };
                    if let Some(v) = settings::sizes(ui, tip, keys, size, 76.0) {
                        app.m.change_drawing(id, "", true, |d| d.size = v);
                    }
                } else if is_position(&d.kind) {
                    ui.label(ratio_text(&d));
                    position_fields(app, ui, &d);
                } else if d.kind != "range" {
                    let w = line_width(&d) as i64;
                    let r = ui.add(Button::new(format!("{w}px")).name(t("线宽")).ghost());
                    egui::Popup::menu(&r).show(|ui| {
                        for n in 1..=4 {
                            if ui.add(MenuItem::new(format!("{n}px"))).clicked() {
                                app.m.change_drawing(id, "", true, |d| d.width = f64::from(n));
                            }
                        }
                    });
                }
                if has_line_style(&d.kind) {
                    let r = ui.add(Button::new(t(LINE_STYLES[(d.style.max(0) as usize).min(LINE_STYLES.len() - 1)].label)).name(t("画线线型")).ghost());
                    egui::Popup::menu(&r).show(|ui| {
                        for (i, c) in LINE_STYLES.iter().enumerate() {
                            if ui.add(MenuItem::new(t(c.label)).checked(d.style == i as i64)).clicked() {
                                app.m.change_drawing(id, "", true, |d| d.style = i as i64);
                            }
                        }
                    });
                }
                if d.kind == "path" {
                    for (name, now, start) in [("起点", d.start_head.on(false), true), ("终点", d.end_head.on(true), false)] {
                        if let Some(on) = settings::endpoint(ui, name, start, now) {
                            app.m.change_drawing(id, "", true, |d| *(if start { &mut d.start_head } else { &mut d.end_head }) = Tri::of(on));
                        }
                    }
                }
                if matches!(d.kind.as_str(), "hline" | "hray") {
                    let mut price = d.pts[0].p;
                    let dec = app.m.chart_decimals(price).clamp(0, 12) as i32;
                    let field = NumberField::new(&mut price, t("价格")).step(10f64.powi(-dec)).range(-1e15..=1e15).decimals(dec as usize).width(130.0).no_buttons();
                    // leaving the field reads back what shows: not a change
                    let changed = ui.add_enabled(!app.m.drawing_locked(&d), field).changed();
                    if changed && (price - d.pts[0].p).abs() > 0.5 * 10f64.powi(-dec) {
                        app.m.change_drawing(id, &format!("price:{id}"), false, |d| d.pts[0].p = price);
                    }
                }
                if d.kind == "avwap" {
                    let keys: Vec<&str> = AVWAP_BANDS.iter().map(|o| o.key).collect();
                    let now = rb_lang::go::format_float(d.band_mult, 'f', -1);
                    if let Some(i) = settings::choice(ui, t("标准差倍数"), &keys, AVWAP_BANDS.iter().map(|o| t(o.label)).collect(), &now, 80.0) {
                        app.m.change_drawing(id, "", true, |d| d.band_mult = keys[i].parse().unwrap_or_default());
                    }
                }
                let button = |ui: &mut Ui, icon: Icon, name: &str, on: bool| ui.add(IconButton::new(icon, t(name)).on(on).size(28.0));
                if button(ui, icons::GEAR, "画线设置", false).clicked() {
                    app.m.open_drawing(id);
                }
                if button(ui, icons::COPY, "复制画线", false).clicked() {
                    app.m.duplicate_drawing(&d);
                }
                let (name, icon) = if d.locked { ("解锁画线", icons::LOCK) } else { ("锁定画线", icons::UNLOCK) };
                if button(ui, icon, name, d.locked).clicked() {
                    app.m.change_drawing(id, "", false, |d| d.locked = !d.locked);
                }
                if button(ui, icons::TRASH, "删除画线", false).clicked() {
                    app.m.delete_drawing(id);
                }
            });
        });
    });
    let got = out.response.rect.size();
    if got != size {
        ctx.data_mut(|d| d.insert_temp(key, got));
        ctx.request_repaint();
    }
    if moved != egui::Vec2::ZERO {
        let (x, y) = dropped_at(spot, moved, room);
        (app.m.set.draw_bar_x, app.m.set.draw_bar_y) = (x.unwrap_or(app.m.set.draw_bar_x), y.unwrap_or(app.m.set.draw_bar_y));
    }
    if dropped {
        app.m.save();
    }
}

/// The account and the risk that size the position the box reads out.
fn position_fields(app: &mut App, ui: &mut Ui, d: &Drawing) {
    let id = d.id;
    let free = !app.m.drawing_locked(d);
    ui.label(t("账户金额"));
    let mut v = account(d);
    if ui.add_enabled(free, NumberField::new(&mut v, t("账户金额")).step(100.0).range(1.0..=1e12).width(90.0).no_buttons()).changed() {
        app.m.change_drawing(id, &format!("account:{id}"), true, |d| d.account = v);
    }
    let (name, step, hi, mut v) = if d.risk_amt { ("风险金额", 10.0, 1e12, risk_money(d)) } else { ("风险", 0.5, 100.0, risk_pct(d)) };
    ui.label(t("风险"));
    if ui.add_enabled(free, NumberField::new(&mut v, t(name)).step(step).range(0.01..=hi).width(70.0).no_buttons()).changed() {
        app.m.change_drawing(id, &format!("risk:{id}"), true, |d| d.risk = v);
    }
}

/// Where the favorites bar of size `size` goes, from the charts' top left, and
/// the room it moves in. Near its top right, where the order book's panel
/// narrows the chart, it steps below the legend and leaves `fav_x`, `fav_y`.
pub(crate) fn fav_at(app: &App, size: egui::Vec2) -> (egui::Vec2, egui::Vec2) {
    let (s, area) = (&app.m.set, app.area);
    let room = vec2((area.width() - size.x - AXIS_W).max(0.0), (area.height() - size.y - TIME_H).max(0.0));
    let x = s.fav_x as f32 * room.x;
    let mut y = s.fav_y as f32 * room.y;
    if (s.order_book || s.gex) && s.fav_y <= 0.05 {
        for id in app.m.visible_cells() {
            let (Some(cell), Some(view)) = (app.m.cell(id), app.charts.cells.get(&id)) else { continue };
            let lb = cell.legend_box;
            let (lx, ly) = (lb.x + view.rect.min.x - area.min.x, lb.y + view.rect.min.y - area.min.y);
            if lb.w <= 0.0 || lb.h <= 0.0 || ly > 40.0 {
                continue;
            }
            if x < lx + lb.w + 8.0 && x + size.x > lx - 4.0 && y < ly + lb.h + 6.0 && y + size.y > ly {
                y = y.max(ly + lb.h + 6.0).min(room.y);
            }
        }
    }
    (vec2(x.round(), y.round()), room)
}

/// Whether the favorites bar shows, wherever it sits: switched on, with
/// tools, the drawings not hidden.
fn fav_on(app: &App) -> bool {
    let s = &app.m.set;
    s.fav_bar && !s.fav_tools.is_empty() && !s.hide_drawings
}

/// Moves the bar between the charts and the top bar.
fn fav_place_item(app: &mut App, ui: &mut Ui) {
    let label = if app.m.set.fav_top { "改为浮在图表上" } else { "固定到顶栏" };
    if ui.add(MenuItem::new(t(label))).clicked() {
        app.m.set.fav_top = !app.m.set.fav_top;
        app.m.save();
    }
}

fn fav_buttons(app: &mut App, ui: &mut Ui, size: f32, icon: f32) {
    for kind in app.m.set.fav_tools.clone() {
        let Some(tl) = star_tool_of(&kind) else { continue };
        let name = tf!("常用 %s", t(tl.label));
        let on = app.m.draw.tool == tl.kind;
        let r = ui.add(IconButton::new(tool_icon(tl.kind), name).tooltip(t(tl.label)).on(on).size(size).icon_size(icon));
        if r.clicked() {
            pick_tool(app, tl.kind);
        }
        context_menu(&r, |ui| {
            star_item(app, ui, tl.kind);
            fav_place_item(app, ui);
        });
    }
}

/// The bar kept in the top bar, after the drawings' undo and redo, while
/// `fav_top` says so.
pub fn fav_top(app: &mut App, ui: &mut Ui) {
    if !fav_on(app) || !app.m.set.fav_top {
        return;
    }
    ui.separator();
    // short of the bar's right end, whose own buttons stay there: the tools
    // past it scroll
    let room = (ui.max_rect().max.x - ui.cursor().min.x - TOP_RIGHT_W).max(30.0);
    let group = ui.scope(|ui| {
        ScrollArea::horizontal().id_salt("fav-top").max_width(room).scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                fav_buttons(app, ui, 28.0, 17.0);
            });
        });
    });
    group.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, t("常用工具栏")));
}

/// The bar of favorite tools, floating over the charts.
fn fav_bar(app: &mut App, ctx: &egui::Context) {
    let area = app.area;
    if !fav_on(app) || app.m.set.fav_top || !area.is_positive() || app.m.active_cell().bars.is_empty() {
        return;
    }
    let key = Id::new("fav-bar");
    let size = ctx.data(|d| d.get_temp(key)).unwrap_or_else(|| vec2(app.m.set.fav_tools.len() as f32 * 36.0 + 30.0, 40.0));
    let (spot, room) = fav_at(app, size);
    let mut moved = egui::Vec2::ZERO;
    let mut dropped = false;
    let out = egui::Area::new(key).order(Order::Middle).fixed_pos(area.min + spot).show(ctx, |ui| {
        let frame = egui::Frame::popup(ui.style()).inner_margin(3.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (r, by, let_go) = grip_response(ui, "拖动常用工具栏", egui::Sense::click_and_drag());
                (moved, dropped) = (by, let_go);
                context_menu(&r.on_hover_text(t("按住拖动，右键可固定到顶栏")), |ui| fav_place_item(app, ui));
                fav_buttons(app, ui, TOOL_BTN, TOOL_ICON);
            });
        });
        frame.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, t("常用工具栏")));
    });
    let got = out.response.rect.size();
    if got != size {
        ctx.data_mut(|d| d.insert_temp(key, got));
        ctx.request_repaint();
    }
    if moved != egui::Vec2::ZERO {
        let (x, y) = dropped_at(spot, moved, room);
        (app.m.set.fav_x, app.m.set.fav_y) = (x.unwrap_or(app.m.set.fav_x), y.unwrap_or(app.m.set.fav_y));
    }
    if dropped {
        app.m.save();
    }
}

/// The share of `room` a bar at `at` moved by `by` is at; `None` where there is
/// no room to move in.
fn dropped_at(at: egui::Vec2, by: egui::Vec2, room: egui::Vec2) -> (Option<f64>, Option<f64>) {
    let share = |v: f32, room: f32| (room > 0.0).then(|| f64::from((v / room).clamp(0.0, 1.0)));
    (share(at.x + by.x, room.x), share(at.y + by.y, room.y))
}

/// The dots a floating bar is dragged by: how far, and whether it was let go.
fn grip(ui: &mut Ui, name: &str) -> (egui::Vec2, bool) {
    let (_, by, let_go) = grip_response(ui, name, egui::Sense::drag());
    (by, let_go)
}

fn grip_response(ui: &mut Ui, name: &str, sense: egui::Sense) -> (egui::Response, egui::Vec2, bool) {
    let (r, grip) = ui.allocate_exact_size(vec2(14.0, 28.0), sense);
    grip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t(name)));
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "⋮", egui::FontId::proportional(16.0), ui.visuals().weak_text_color());
    let (by, let_go) = (grip.drag_delta(), grip.drag_stopped());
    (grip, by, let_go)
}

/// The dialog's change, live on the chart; kept or put back as it closes.
fn set_drawing(app: &mut App, id: i64, d: Drawing) {
    let mut ds = app.m.drawings().to_vec();
    if let Some(slot) = ds.iter_mut().find(|s| s.id == id) {
        *slot = d;
        app.m.set_drawings(ds);
    }
}

/// The favorites, the selected drawing's bar, its settings and the tree.
pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if !app.modal_open() {
        on_active(app, |app| fav_bar(app, ctx));
        for id in app.m.visible_cells() {
            app.on(id, |app| with_colors(app, ctx, |app| selected_bar(app, ctx)));
        }
    }
    on_active(app, |app| {
        with_colors(app, ctx, |app| settings::dialog(app, ctx));
        crate::objtree::dialog(app, ctx);
    });
}
