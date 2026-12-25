//! A chart of the layout (view.go's `chart`, draw.go's `drawChart`): the
//! candles' pane and the indicators' under it, the price and time axes, the
//! crosshair, the legend, the pointer's part and what sits on top. Other
//! features paint and take the pointer through their own modules, given the
//! [`Frame`] the chart was laid out as.

pub mod input;
pub mod legend;
pub mod marks;
mod ranges;
mod targets;
pub mod paint;
pub mod ticks;
#[cfg(test)]
mod pane_tests;
#[cfg(test)]
mod math_tests;

use std::{collections::HashMap, sync::Arc};

use egui::{Id, Pos2, Rect, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rb_core::{
    CellId, Model,
    chart::{AXIS_W, Axis, Prices, TIME_H, View, format_price},
    geom,
    pane::PaneView,
    style::{Palette, chart_palette},
};
use rb_lang::{t, tf};
use rb_market::{self as market, Bar};
use rb_ui::{
    canvas::Canvas,
    kit::{Button, context_menu, icons, text},
};

use crate::{app::App, util};

/// What the candles' pane keeps at least, and an indicator's.
pub const MIN_MAIN_H: f32 = 120.0;
pub const MIN_PANE_H: f32 = 40.0;
/// Points either side of a line between panes that take the pointer.
pub const SEP_GRIP: f32 = 4.0;

/// An indicator's pane as laid out: the indicator by its place, and where,
/// from the chart's top.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaneBox {
    pub idx: usize,
    pub y: f32,
    pub h: f32,
}

/// How an indicator's pane lays its values out, for its crosshair's label.
#[derive(Debug, Clone, Default)]
pub struct PaneScale {
    pub view: PaneView,
    /// Decimals, negative the chart's.
    pub precision: i64,
}

/// The candles' pane's height and the panes under it, in a chart `h` high
/// over its time axis.
pub fn layout(m: &Model, h: f32) -> (f32, Vec<PaneBox>) {
    let mut panes = Vec::new();
    let mut want = 0.0_f32;
    let Some(c) = m.c() else { return (h, panes) };
    for (i, ind) in c.indicators.iter().enumerate() {
        if ind.hidden_on_interval(&c.interval) {
            continue;
        }
        if rb_core::indicator::kind_of(&ind.kind).is_some_and(|k| k.pane) {
            want += ind.height as f32 * h;
            panes.push(PaneBox { idx: i, y: 0.0, h: 0.0 });
        }
    }
    if panes.is_empty() {
        return (h, panes);
    }
    let room = (h - MIN_MAIN_H).max(h / 2.0);
    let f = if want > room { room / want } else { 1.0 };
    let mut y = h;
    for pn in panes.iter_mut().rev() {
        let ph = c.indicators[pn.idx].height as f32 * h * f;
        y -= ph;
        (pn.y, pn.h) = (y, ph);
    }
    (y, panes)
}

/// The chart as the frame laid it out, in the window's points, for what
/// paints on it and what takes the pointer there.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The whole chart, its axes too.
    pub rect: Rect,
    /// The candles' pane.
    pub plot: Rect,
    pub panes: Vec<PaneBox>,
    /// The bars as the chart type has them.
    pub bars: Arc<Vec<Bar>>,
    /// Renko's brick size, 0 for other types.
    pub brick: f64,
    /// The view as clamped to the plot, and the bars in sight.
    pub view: View,
    pub from: usize,
    pub to: usize,
    pub scale: Prices,
    pub axis: Axis,
    pub iv_ms: i64,
    /// A candle's body's width, and a device pixel.
    pub bw: f32,
    pub px: f32,
    pub decimals: i64,
    /// On a percent scale prices read as the move from this one.
    pub ref_price: f64,
    pub percent: bool,
    pub palette: Palette,
    /// The pointer over the chart.
    pub pointer: Option<Pos2>,
}

impl Frame {
    /// The middle of bar `i`.
    pub fn x(&self, i: i64) -> f32 {
        self.plot.min.x + self.view.x(i, self.plot.width(), self.bars.len())
    }
    pub fn y(&self, price: f64) -> f32 {
        self.plot.min.y + self.scale.y(price, self.axis)
    }
    pub fn price_at(&self, y: f32) -> f64 {
        self.scale.at(y - self.plot.min.y, self.axis)
    }
    pub fn price_text(&self, price: f64) -> String {
        if self.percent {
            return pct_text((price / self.ref_price - 1.0) * 100.0, 2);
        }
        format_price(price, self.decimals)
    }
}

pub fn pct_text(v: f64, d: i64) -> String {
    if v.abs() < 0.5 * 10f64.powi(-d as i32) {
        return format_price(0.0, d) + "%";
    }
    rb_core::chart::format_signed(v, d) + "%"
}

/// The chart's palette in the window's theme.
pub fn palette(app: &App) -> Palette {
    chart_palette(app.dark, &app.m.set.chart)
}

/// The window's part of a chart.
#[derive(Debug)]
pub struct ChartUi {
    /// Where the chart was drawn, with bars or without.
    pub rect: Rect,
    pub frame: Option<Frame>,
    /// The pointer over the chart, from its top left.
    pub hover: Option<Pos2>,
    /// Where a press on the chart was, from its top left.
    pub press: Option<Pos2>,
    /// The price and the drawing under the last right click.
    pub menu_price: Option<f64>,
}
impl Default for ChartUi {
    fn default() -> Self {
        ChartUi { rect: Rect::NOTHING, frame: None, hover: None, press: None, menu_price: None }
    }
}


#[derive(Debug, Default)]
pub struct Charts {
    pub cells: HashMap<CellId, ChartUi>,
}

impl Charts {
    pub fn frame(&self, id: CellId) -> Option<&Frame> {
        self.cells.get(&id)?.frame.as_ref()
    }
}

/// Goes back to the newest bar at the default zoom, the prices fitted, the
/// panes' too.
pub fn reset_view(m: &mut Model) {
    let home = m.home();
    if let Some(c) = m.c_mut() {
        c.view = View { spacing: rb_core::chart::default_view().spacing, offset: home };
        c.scale = Prices::default();
        for pv in c.pane_views.values_mut() {
            pv.scale = Prices::default();
        }
    }
    m.sync_time();
}

/// The name a chart is found by: 图表, and its number with more than one.
pub fn chart_name(index: usize, of: usize) -> String {
    if of > 1 { format!("{} {}", t("图表"), index + 1) } else { t("图表") }
}

/// Builds chart `id`, the `index`th of the layout, in `rect`. `app.m.cur` is
/// that cell while it runs.
pub fn show(app: &mut App, ui: &mut Ui, id: CellId, index: usize, rect: Rect) {
    app.on(id, |app| {
        let mut state = app.charts.cells.remove(&id).unwrap_or_default();
        cell(app, ui, id, index, rect, &mut state);
        app.charts.cells.insert(id, state);
    });
}

fn cell(app: &mut App, ui: &mut Ui, id: CellId, index: usize, rect: Rect, state: &mut ChartUi) {
    let ppp = ui.ctx().pixels_per_point();
    let plot_w = rect.width() - AXIS_W;
    let Some(c) = app.m.c_mut() else { return };
    let resized = c.plot_w != plot_w || !c.built;
    c.plot_w = plot_w;
    c.dpi = ppp;
    c.box_h = rect.height();
    c.bounds = geom::Rect::new(rect.min.x, rect.min.y, rect.width(), rect.height());
    c.built = true;
    if resized {
        app.m.seek_pending();
        app.m.sync_chart();
    }

    // the prices refit on another scale
    if let Some(c) = app.m.c()
        && c.scale_mode != app.m.set.chart.scale
    {
        let mode = app.m.set.chart.scale.clone();
        if let Some(c) = app.m.c_mut() {
            (c.scale_mode, c.scale) = (mode, Prices::default());
            c.repaint_data();
        }
    }
    // more or less room on the right: a chart resting there follows it
    let home = app.m.home();
    if let Some(c) = app.m.c_mut()
        && c.home_shown != home
    {
        if c.view.offset == c.home_shown {
            c.view.offset = home;
            c.repaint_data();
        }
        c.home_shown = home;
    }

    let count = app.m.shown_cells();
    let response = ui.interact(rect, Id::unique(("chart", id.0)), Sense::click_and_drag());
    let name = chart_name(index, count);
    response.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Canvas, true, &name));
    input::handle(app, ui, index, &response, state);
    crate::drawings::cell_keys(app, ui);

    let mut frame = None;
    let mut cv = Canvas::new(ui.painter_at(rect));
    paint::base(app, &mut cv, rect, state.hover, &mut frame);
    if let Some(f) = &frame {
        paint::crosshair(app, &mut cv, f);
    }
    drop(cv);
    state.frame = frame;
    state.rect = rect;

    if response.contains_pointer() {
        input::cursor(app, ui, state);
    }
    let mut over = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("chart-over", id.0)));
    over.set_clip_rect(rect);
    targets::show(app, &mut over, state.frame.as_ref());
    ranges::show(app, &mut over, state.frame.as_ref());
    marks::show(app, &mut over, state.frame.as_ref());
    overlays(app, &mut over, state);
    chart_menu(app, &response, state);
}

/// The messages, the button to the newest bar, the zoom bar and the price
/// scale's switches, and the legend.
fn overlays(app: &mut App, ui: &mut Ui, state: &mut ChartUi) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let rect = ui.max_rect();
    let plot = Rect::from_min_max(rect.min, pos2(rect.max.x - AXIS_W, rect.max.y - TIME_H));
    let Some(c) = app.m.c() else { return };
    let (empty, err, older, offset, manual) = (c.bars.is_empty(), c.err.clone(), c.older, c.view.offset, c.scale.manual);
    let (sym, iv) = (c.symbol.clone(), c.interval.clone());

    if empty {
        let mut middle = ui.new_child(UiBuilder::new().max_rect(plot).layout(egui::Layout::top_down(egui::Align::Center)));
        middle.add_space((plot.height() / 2.0 - 40.0).max(0.0));
        if !err.is_empty() {
            middle.label(text::rich(t("K 线没加载上"), 15.0, 600, k.text));
            middle.add_space(6.0);
            middle.label(text::rich(&err, 12.0, 400, k.muted));
            middle.add_space(6.0);
            if middle.add(Button::new(t("重试")).primary()).clicked() {
                app.m.open(&sym, &iv);
            }
            if market::is_cn_future(&sym) && middle.add(Button::new(t("填写快期账号"))).clicked() {
                crate::bars::open_settings(app, "数据源");
            }
        } else if !sym.is_empty() {
            let (base, _) = app.m.names(&sym);
            let name = base + &app.m.after(&sym);
            middle.spinner();
            middle.add_space(6.0);
            middle.label(text::rich(tf!("正在加载 %s …", name), 13.0, 400, k.muted));
        }
    } else {
        if offset < -1.0 {
            let r = Rect::from_min_size(pos2(plot.max.x - 110.0, plot.max.y - 42.0), vec2(96.0, 28.0));
            if ui.put(r, Button::new(t("回到最新")).icon(icons::LATEST)).clicked() {
                let home = app.m.home();
                if let Some(c) = app.m.c_mut() {
                    c.view.offset = home;
                    c.repaint_data();
                }
                app.m.sync_time();
            }
        }
        zoom_bar(app, ui, plot, state);
        maximize_button(app, ui, plot, state);
        scale_buttons(app, ui, rect, state, manual);
        legend::show(app, ui);
        crate::sim::cell_overlay(app, ui, plot);
    }
    if older {
        ui.painter().text(
            pos2(rect.min.x + 14.0, plot.max.y - 10.0),
            egui::Align2::LEFT_BOTTOM,
            t("正在加载更早的 K 线…"),
            text::font(12.0, 400),
            k.muted.to32(),
        );
    }
}

/// Over a chart of several, while the pointer is on it, the button maximizing
/// it; on a maximized one, the button bringing back the layout. It moves below
/// the favorites bar where that lies over it.
fn maximize_button(app: &mut App, ui: &mut Ui, plot: Rect, state: &ChartUi) {
    let maxed = app.m.maxed.is_some();
    if (app.m.shown_cells() < 2 && !maxed) || (!maxed && state.hover.is_none()) {
        return;
    }
    let mut r = Rect::from_min_size(pos2(plot.max.x - 30.0, plot.min.y + 6.0), vec2(24.0, 24.0));
    let favorites = app.m.set.fav_bar.then(|| ui.ctx().memory(|m| m.area_rect(egui::Id::new("fav-bar")))).flatten();
    if let Some(f) = favorites.filter(|f| f.intersects(r)) {
        r = r.translate(vec2(0.0, f.max.y + 6.0 - r.min.y));
    }
    let name = t(if maxed { "还原布局" } else { "最大化这个图表" });
    let resp = ui.interact(r, ui.scope_id().with("maximize"), Sense::click()).on_hover_text(&name);
    resp.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
    let k = rb_ui::kit::theme::palette(ui.ctx());
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, k.hover.to32());
    }
    let icon = if maxed { icons::RESTORE } else { icons::MAXIMIZE };
    icon.paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), k.muted.to32());
    if resp.clicked() {
        let cur = app.m.cur;
        if let Some(i) = app.m.cells().iter().position(|c| c.id == cur) {
            app.m.maximize(i);
        }
    }
}

/// Chips 20 square, two pairs 5 apart and the pairs 10 apart, centred 10 over
/// the time axis.
const ZOOM_CHIP: f32 = 20.0;
const ZOOM_PAIR: f32 = 5.0;
const ZOOM_GAP: f32 = 10.0;
const ZOOM_BAR_W: f32 = 5.0 * ZOOM_CHIP + 2.0 * ZOOM_PAIR + 2.0 * ZOOM_GAP;
/// How far around the bar the pointer still brings it out.
const ZOOM_BAR_SLACK: f32 = 12.0;

/// Zoom out and in around the middle of the plot, a scroll a bar either way
/// and back to the newest at the default zoom. It shows while the pointer is
/// on it and the ring around it, and not otherwise.
fn zoom_bar(app: &mut App, ui: &mut Ui, plot: Rect, state: &ChartUi) {
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let bar = Rect::from_min_size(pos2(plot.min.x + (plot.width() - ZOOM_BAR_W) / 2.0, plot.max.y - 10.0 - ZOOM_CHIP), vec2(ZOOM_BAR_W, ZOOM_CHIP));
    let origin = ui.max_rect().min;
    let near = plot.width() >= ZOOM_BAR_W + 8.0 && state.hover.is_some_and(|p| bar.expand(ZOOM_BAR_SLACK).contains(origin + p.to_vec2()));
    let buttons = [("缩小图表", icons::MINUS), ("放大图表", icons::PLUS), ("向左滚动", icons::SCROLL_LEFT), ("向右滚动", icons::SCROLL_RIGHT), ("重置图表", icons::RESET)];
    let mut x = bar.min.x;
    for (i, (label, icon)) in buttons.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, bar.min.y), vec2(ZOOM_CHIP, ZOOM_CHIP));
        x += ZOOM_CHIP + if i == 0 || i == 2 { ZOOM_PAIR } else { ZOOM_GAP };
        if !near {
            continue;
        }
        let name = t(label);
        let resp = ui.interact(r, ui.scope_id().with(("zoom", i)), Sense::click()).on_hover_text(&name);
        resp.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
        let bg = if resp.hovered() { k.chip.mix(k.text, 0.1) } else { k.chip };
        ui.painter().rect_filled(r, 3.0, bg.to32());
        icon.paint(ui.painter(), Rect::from_center_size(r.center(), vec2(13.0, 13.0)), k.text.to32());
        if !resp.clicked() {
            continue;
        }
        let n = app.m.display_bars().0.len();
        if n == 0 {
            continue;
        }
        let widest = app.m.widest();
        if i == 4 {
            reset_view(&mut app.m);
        } else if let Some(c) = app.m.c_mut() {
            let w = c.plot_w;
            match i {
                0 => c.view.zoom(1.0 / rb_core::view::ZOOM_PER_NOTCH, w / 2.0, w, n, widest),
                1 => c.view.zoom(rb_core::view::ZOOM_PER_NOTCH, w / 2.0, w, n, widest),
                2 => c.view.pan(c.view.spacing),
                _ => c.view.pan(-c.view.spacing),
            }
        }
        let Some(c) = app.m.c() else { return };
        let (mut v, w) = (c.view, c.plot_w);
        app.m.clamp_view(&mut v, w, n);
        if let Some(c) = app.m.c_mut() {
            c.view = v;
        }
        app.m.sync_time();
        ui.ctx().request_repaint();
    }
}

/// TradingView's A and L in the corner under the price axis: 自动 fits the
/// prices to the bars in sight or holds them, 对数 switches the log scale.
fn scale_buttons(app: &mut App, ui: &mut Ui, rect: Rect, state: &ChartUi, manual: bool) {
    let mode = app.m.set.chart.buttons.clone();
    if mode == "never" {
        return;
    }
    let k = rb_ui::kit::theme::palette(ui.ctx());
    let area = Rect::from_min_size(pos2(rect.max.x - AXIS_W + 3.0, rect.max.y - TIME_H + (TIME_H - 20.0) / 2.0), vec2(AXIS_W - 6.0, 20.0));
    let near = state.hover.is_some_and(|p| p.x > rect.width() - AXIS_W);
    let shown = mode == "always" || near;
    let w = (area.width() - 2.0) / 2.0;
    let buttons = [("自动", "价格轴跟着 K 线自动缩放", !manual), ("对数", "对数坐标", app.m.set.chart.scale == "log")];
    for (i, (label, tip, on)) in buttons.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(area.min.x + i as f32 * (w + 2.0), area.min.y), vec2(w, 20.0));
        let name = t(label);
        let resp = ui.interact(r, ui.scope_id().with(("corner", i)), Sense::click()).on_hover_text(t(tip));
        resp.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, true, on, &name));
        if shown || resp.hovered() {
            let (ink, bg) = if on { (k.accent, Some(k.chosen)) } else { (k.muted, resp.hovered().then_some(k.hover)) };
            if let Some(bg) = bg {
                ui.painter().rect_filled(r, 4.0, bg.to32());
            }
            text::paint(ui.painter(), r.center(), egui::Align2::CENTER_CENTER, &name, 12.0, 500, ink);
        }
        if !resp.clicked() {
            continue;
        }
        if i == 0 {
            if manual {
                if let Some(c) = app.m.c_mut() {
                    c.scale = Prices::default();
                }
            } else {
                app.m.manual_scale();
            }
            app.m.publish_ui();
        } else {
            let next = if app.m.set.chart.scale == "log" { "" } else { "log" };
            set_scale(&mut app.m, next);
        }
        ui.ctx().request_repaint();
    }
}

/// Picks the price scale: "", "percent" or "log".
pub fn set_scale(m: &mut Model, scale: &str) {
    m.set.chart.scale = scale.into();
    if let Some(c) = m.c_mut() {
        c.compare_auto_pct = false;
    }
    m.save();
}

/// The chart's right-click menu.
fn chart_menu(app: &mut App, response: &egui::Response, state: &mut ChartUi) {
    let price = state.menu_price;
    context_menu(response, |ui| {
        use rb_ui::kit::{MenuItem, menu};
        crate::drawings::menu_items(app, ui);
        let sym = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
        let shown = price.map(|p| util::comma_price(&app.m, &sym, p));
        if let (Some(p), Some(shown)) = (price, &shown)
            && ui.add(MenuItem::new(tf!("复制价格 %s", shown))).clicked()
        {
            let s = util::price_text(&app.m, &sym, p);
            app.m.host.copy_text(&s);
        }
        if ui.add(MenuItem::new(t("重置图表"))).clicked() {
            reset_view(&mut app.m);
        }
        if ui.add(MenuItem::new(t("对比品种…"))).clicked() {
            crate::watch::open_compare_search(app);
        }
        if let (Some(p), Some(shown)) = (price, &shown)
            && ui.add(MenuItem::new(tf!("在 %s 添加警报…", shown))).clicked()
        {
            crate::tools::open_alerts(app, Some(p));
        }
        if app.m.cells().len() > 1 && app.m.shown_cells() > 1 {
            let label = if app.m.maxed.is_some() { "还原布局" } else { "最大化这个图表" };
            if ui.add(MenuItem::new(t(label))).clicked() {
                let cur = app.m.cur;
                if let Some(i) = app.m.cells().iter().position(|c| c.id == cur) {
                    app.m.maximize(i);
                }
            }
        }
        menu::separator(ui);
        let manual = app.m.c().is_some_and(|c| c.scale.manual);
        if ui.add(MenuItem::new(t("自动缩放价格")).checked(!manual)).clicked() {
            if manual {
                if let Some(c) = app.m.c_mut() {
                    c.scale = Prices::default();
                }
            } else {
                app.m.manual_scale();
            }
        }
        let only = app.m.set.chart.price_only;
        if ui.add(MenuItem::new(t("仅缩放 K 线")).checked(only)).clicked() {
            app.m.set.chart.price_only = !only;
            app.m.save();
        }
        for o in rb_core::style::SCALE_MODES {
            let label = tf!("%s坐标", t(o.label));
            if ui.add(MenuItem::new(label).checked(app.m.set.chart.scale == o.key)).clicked() {
                set_scale(&mut app.m, o.key);
            }
        }
        menu::separator(ui);
        crate::drawings::chart_menu_items(app, ui);
        if ui.add(MenuItem::new(t("导出 CSV 数据…"))).clicked() {
            crate::bars::export_csv(app);
        }
        menu::separator(ui);
        if ui.add(MenuItem::new(t("设置…"))).clicked() {
            crate::bars::open_settings(app, "");
        }
    });
}
