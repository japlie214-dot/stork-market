//! The pointer on a chart: pans, the axis drag, the wheel's zoom easing in,
//! the lines between panes and their price axes, and the crosshair.
//!
//! Positions are from the chart's top left, as Go's events have them.

use egui::{CursorIcon, Event, MouseWheelUnit, PointerButton, Pos2, Response, Ui};
use rb_core::{
    Model,
    cell::{DRAG_AXIS, DRAG_CHART, DRAG_NONE, DRAG_PANE_AXIS, DRAG_SEP},
    chart::{GLIDE_TAU_MS, Glide, Prices, TIME_H},
    cell::CellId,
    layout::time_at,
    model::CrossPoint,
    view::{AXIS_DRAG, NOTCH, ZOOM_PER_NOTCH},
};

use super::{ChartUi, MIN_MAIN_H, MIN_PANE_H, PaneBox, SEP_GRIP, layout, reset_view};
use crate::app::App;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Press,
    Move,
    Release,
    Cancel,
}

#[derive(Debug, Clone, Copy)]
pub struct ChartEvent {
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    /// 0 the primary button, 1 the secondary, -1 none.
    pub button: i32,
    pub clicks: u32,
    pub modifiers: egui::Modifiers,
}

/// Feeds the frame's pointer to the chart.
pub fn handle(app: &mut App, ui: &mut Ui, index: usize, response: &Response, state: &mut ChartUi) {
    let id = app.m.cur;
    let rect = response.rect;
    let over = response.contains_pointer();
    let (pos, pressed, secondary, released, moved, down, modifiers) = ui.input(|i| {
        (
            i.pointer.latest_pos(),
            i.pointer.primary_pressed(),
            i.pointer.button_pressed(PointerButton::Secondary),
            i.pointer.primary_released(),
            i.pointer.delta() != egui::Vec2::ZERO,
            i.pointer.primary_down(),
            i.modifiers,
        )
    });
    let dragging = |m: &Model| m.c().is_some_and(|c| c.drag != DRAG_NONE);
    let rel = pos.map(|p| Pos2::new(p.x - rect.min.x, p.y - rect.min.y));
    state.hover = rel.filter(|_| over || dragging(&app.m));
    let Some(at) = rel else {
        find_cross(&mut app.m, None);
        return;
    };
    let event = |kind, button, clicks| ChartEvent { kind, x: at.x, y: at.y, button, clicks, modifiers };
    let view = app.m.c().map(|c| c.view);

    // a tap can press and let go within one frame: the button is up by now
    if over && pressed && (response.is_pointer_button_down_on() || response.clicked()) {
        app.m.set_active(index);
        state.press = Some(at);
        chart_input(app, ui, event(Kind::Press, 0, 1));
    }
    if response.double_clicked() {
        chart_input(app, ui, event(Kind::Press, 0, 2));
    }
    if over && secondary {
        app.m.set_active(index);
        state.menu_price = price_at(&app.m, at);
        if let Some(c) = app.m.c_mut() {
            c.legend_row.clear();
        }
        chart_input(app, ui, event(Kind::Press, 1, 1));
    }
    if moved && (over || dragging(&app.m)) {
        chart_input(app, ui, event(Kind::Move, if down { 0 } else { -1 }, 0));
    }
    if released && dragging(&app.m) {
        chart_input(app, ui, event(Kind::Release, 0, 1));
        state.press = None;
    } else if !down && !released && dragging(&app.m) {
        // let go somewhere we did not hear of
        chart_input(app, ui, event(Kind::Cancel, 0, 0));
    }

    if over {
        wheel_input(app, ui, at);
    }
    find_cross(&mut app.m, over.then_some(at));

    if glide_step(&mut app.m) {
        ui.ctx().request_repaint();
    }
    if app.m.cur == id && app.m.c().map(|c| c.view) != view {
        app.m.sync_time();
        app.m.sync_chart();
    }
}

/// The price at `at` over the candles.
fn price_at(m: &Model, at: Pos2) -> Option<f64> {
    let c = m.c()?;
    if at.x < 0.0 || at.y < 0.0 || at.x >= c.plot_w || at.y >= c.plot_h || c.shown.hi <= c.shown.lo {
        return None;
    }
    let p = c.shown.at(at.y, c.axis);
    let tick = m.tick(&c.symbol);
    Some(if tick > 0.0 { (p / tick).round() * tick } else { p })
}

fn wheel_input(app: &mut App, ui: &mut Ui, at: Pos2) {
    let events = ui.input(|i| i.events.clone());
    for e in events {
        match e {
            Event::MouseWheel { unit, delta, .. } => {
                // A notch is 99 points, as Windows scrolls 3 lines of 33.
                let (per, precise) = match unit {
                    MouseWheelUnit::Line => (NOTCH, false),
                    MouseWheelUnit::Page => (500.0, false),
                    MouseWheelUnit::Point => (1.0, true),
                };
                scroll(app, at, -delta.x * per, -delta.y * per, precise);
                ui.ctx().request_repaint();
            }
            Event::Zoom(f) if f > 0.0 && f != 1.0 => {
                if let Some(c) = app.m.c_mut() {
                    c.glide = Glide::default();
                }
                zoom_at(&mut app.m, at, f64::from(f));
                ui.ctx().request_repaint();
            }
            _ => {}
        }
    }
}

/// Go's `chartScroll`: `dy` positive is scrolling down, `dx` to the right.
pub fn scroll(app: &mut App, at: Pos2, dx: f32, dy: f32, precise: bool) -> bool {
    let sideways = dx.abs() > dy.abs();
    let f = f64::from(ZOOM_PER_NOTCH).powf(f64::from(-dy / NOTCH));
    let Some(c) = app.m.c() else { return false };
    let plot_w = c.plot_w;
    if at.x > plot_w || precise && !sideways {
        return zoom_at(&mut app.m, at, f);
    }
    let n = app.m.display_bars().0.len();
    if n == 0 || plot_w <= 0.0 {
        return false;
    }
    if precise {
        if let Some(c) = app.m.c_mut() {
            c.view.pan(-dx);
        }
        clamp(&mut app.m, n);
    } else if sideways {
        wheel(&mut app.m, 1.0, at.x, -dx);
    } else {
        wheel(&mut app.m, f, at.x, 0.0);
    }
    true
}

fn clamp(m: &mut Model, n: usize) {
    let Some(c) = m.c() else { return };
    let (mut v, w) = (c.view, c.plot_w);
    m.clamp_view(&mut v, w, n);
    if let Some(c) = m.c_mut() {
        c.view = v;
    }
}

/// A pinch or precise scroll scales bar spacing under the pointer, or the
/// inverse price range when over a price axis.
pub fn zoom_at(m: &mut Model, at: Pos2, f: f64) -> bool {
    let n = m.display_bars().0.len();
    let Some(c) = m.c() else { return false };
    let (plot_w, plot_h) = (c.plot_w, c.plot_h);
    if n == 0 || plot_w <= 0.0 {
        return false;
    }
    if at.x <= plot_w {
        let widest = m.widest();
        if let Some(c) = m.c_mut() {
            c.view.zoom(f as f32, at.x, plot_w, n, widest);
        }
        clamp(m, n);
    } else if at.y < plot_h {
        if !m.manual_scale() {
            return false;
        }
        if let Some(c) = m.c_mut() {
            let p = c.scale.at(at.y, c.axis);
            c.scale.zoom(1.0 / f, p, c.axis);
        }
    } else {
        let Some(pn) = pane_at(m, at.y) else { return false };
        let Some(c) = m.c_mut() else { return false };
        let ind = c.indicators[pn.idx].id;
        let pv = c.pane_views.entry(ind).or_default();
        if rb_core::app::hold_prices(&mut pv.scale, pv.shown) {
            let p = pv.scale.at(at.y - pn.y, pv.ax);
            pv.scale.zoom(1.0 / f, p, pv.ax);
        }
    }
    true
}

/// Eases in a mouse wheel's notch: a zoom by `f` around `x`, or a pan of `dx`,
/// added to what the glide has still to do unless the view moved since.
fn wheel(m: &mut Model, f: f64, x: f32, dx: f32) {
    let now = m.now();
    let Some(c) = m.c_mut() else { return };
    let view = c.view;
    let g = &mut c.glide;
    if !g.moving() || view != g.last {
        *g = Glide { at: now, ..Glide::default() };
    }
    (g.zoom, g.x, g.pan, g.last) = (g.zoom + f.ln(), x, g.pan + dx, view);
}

/// Moves the chart its glide's step, the charts synced to it too, and reports
/// whether there is more to come.
pub fn glide_step(m: &mut Model) -> bool {
    let now = m.now();
    let Some(c) = m.c() else { return false };
    if !c.glide.moving() {
        return false;
    }
    let (g, view, plot_w) = (c.glide, c.view, c.plot_w);
    let n = m.display_bars().0.len();
    if view != g.last || n == 0 || plot_w <= 0.0 {
        if let Some(c) = m.c_mut() {
            c.glide = Glide::default();
        }
        return false;
    }
    let mut k = 1.0 - (-((now - g.at).max(0) as f64) / GLIDE_TAU_MS as f64).exp();
    let done = (g.zoom * (1.0 - k)).abs() < 1e-3 && (f64::from(g.pan) * (1.0 - k)).abs() < 0.25;
    if done {
        k = 1.0;
    }
    let (dz, dp) = (g.zoom * k, g.pan * k as f32);
    let widest = m.widest();
    if let Some(c) = m.c_mut() {
        (c.glide.zoom, c.glide.pan, c.glide.at) = (g.zoom - dz, g.pan - dp, now);
        if dz != 0.0 {
            c.view.zoom(dz.exp() as f32, g.x, plot_w, n, widest);
        }
        c.view.pan(dp);
    }
    clamp(m, n);
    m.sync_time();
    m.sync_chart();
    let Some(c) = m.c_mut() else { return false };
    if done {
        c.glide = Glide::default();
        return false;
    }
    c.glide.last = c.view;
    true
}

/// The indicator's pane at `y` in the chart.
pub fn pane_at(m: &Model, y: f32) -> Option<PaneBox> {
    let h = m.c()?.box_h - TIME_H;
    layout(m, h).1.into_iter().find(|p| y >= p.y && y < p.y + p.h)
}

/// Which line between panes is at `y`, by the pane under it.
pub fn sep_at(m: &Model, y: f32) -> Option<usize> {
    let h = m.c()?.box_h - TIME_H;
    layout(m, h).1.iter().position(|p| (y - p.y).abs() <= SEP_GRIP)
}

/// Moves the top of pane `i` to `y`, the pane above it giving or taking the
/// room.
fn move_sep(m: &mut Model, i: usize, y: f32) {
    let Some(h) = m.c().map(|c| c.box_h - TIME_H) else { return };
    let (_, panes) = layout(m, h);
    if i >= panes.len() || h <= 0.0 {
        return;
    }
    let Some(c) = m.c_mut() else { return };
    for pn in &panes {
        // as laid out, should they have shrunk alike
        c.indicators[pn.idx].height = f64::from(pn.h / h);
    }
    let (top, least) = if i > 0 { (panes[i - 1].y, MIN_PANE_H) } else { (0.0, MIN_MAIN_H) };
    let bottom = panes[i].y + panes[i].h;
    let y = y.max(top + least).min(bottom - MIN_PANE_H);
    if i > 0 {
        c.indicators[panes[i - 1].idx].height = f64::from((y - top) / h);
    }
    c.indicators[panes[i].idx].height = f64::from((bottom - y) / h);
}

/// Drags the lines between panes, and scales a pane's prices on its price
/// axis; whether it took the event.
fn pane_input(m: &mut Model, ev: ChartEvent) -> bool {
    let Some(c) = m.c() else { return false };
    let (drag, plot_w, plot_h, box_h, sep, drag_y, drag_pane) = (c.drag, c.plot_w, c.plot_h, c.box_h, c.sep, c.drag_y, c.drag_pane);
    match ev.kind {
        Kind::Press => {
            if ev.button != 0 {
                return false;
            }
            if let Some(i) = sep_at(m, ev.y) {
                let y = layout(m, box_h - TIME_H).1[i].y;
                if let Some(c) = m.c_mut() {
                    // the line follows the pointer from where it took it
                    (c.drag, c.sep, c.drag_y) = (DRAG_SEP, i, ev.y - y);
                }
                return true;
            }
            if ev.x <= plot_w || ev.y < plot_h || ev.y >= box_h - TIME_H {
                return false;
            }
            let Some(pn) = pane_at(m, ev.y) else { return false };
            let Some(c) = m.c_mut() else { return false };
            let id = c.indicators[pn.idx].id;
            let pv = c.pane_views.entry(id).or_default();
            if ev.clicks >= 2 {
                pv.scale = Prices::default();
            } else if rb_core::app::hold_prices(&mut pv.scale, pv.shown) {
                (c.drag, c.drag_y, c.drag_pane) = (DRAG_PANE_AXIS, ev.y, id);
            }
            true
        }
        Kind::Move if drag == DRAG_SEP || drag == DRAG_PANE_AXIS => {
            if ev.button != 0 {
                if let Some(c) = m.c_mut() {
                    c.drag = DRAG_NONE;
                }
            } else if drag == DRAG_SEP {
                move_sep(m, sep, ev.y - drag_y);
            } else if let Some(c) = m.c_mut() {
                let dy = ev.y - drag_y;
                c.drag_y = ev.y;
                if let Some(pv) = c.pane_views.get_mut(&drag_pane) {
                    let ax = pv.ax;
                    let mid = pv.scale.at(ax.h * (ax.top + ax.bottom) / 2.0, ax);
                    pv.scale.zoom(f64::from(dy / AXIS_DRAG).exp(), mid, ax);
                }
            }
            true
        }
        Kind::Release | Kind::Cancel if drag == DRAG_SEP || drag == DRAG_PANE_AXIS => {
            if drag == DRAG_SEP {
                m.save();
            }
            if let Some(c) = m.c_mut() {
                c.drag = DRAG_NONE;
            }
            true
        }
        _ => false,
    }
}

/// Pans on a drag; over the price axis a drag up or down scales the prices,
/// which then stay put, the chart dragging them up and down too, until a
/// double click: on the axis that only fits them to the bars again, on the
/// chart it goes back to the newest bar as well.
pub fn chart_input(app: &mut App, ui: &mut Ui, ev: ChartEvent) -> bool {
    let n = app.m.display_bars().0.len();
    let Some(c) = app.m.c() else { return false };
    let (plot_w, plot_h, box_h) = (c.plot_w, c.plot_h, c.box_h);
    let (picking, manual) = (c.replay.picking, c.scale.manual);
    if n == 0 || plot_w <= 0.0 {
        return false;
    }
    let in_main = ev.y < plot_h;
    let on_axis = ev.x > plot_w;
    let corner = on_axis && ev.y >= box_h - TIME_H; // under the price axes, the switches'
    let pane_axis = on_axis && !in_main && !corner;
    // Picking the bar to replay from: a click anywhere over the bars.
    if picking && ev.kind == Kind::Press && ev.button == 0 && !on_axis && ev.y < box_h - TIME_H {
        crate::sim::pick_bar(app, ev.x, ev.y);
        return true;
    }
    if crate::sim::chart_input(app, ui, ev) || pane_input(&mut app.m, ev) || crate::drawings::chart_input(app, ui, ev, !on_axis && in_main) {
        return true;
    }
    let m = &mut app.m;
    match ev.kind {
        Kind::Press => {
            if ev.button != 0 || corner || pane_axis {
                return false;
            }
            if let Some(c) = m.c_mut() {
                c.glide = Glide::default(); // the chart taken in hand stops
            }
            if ev.clicks >= 2 {
                if on_axis {
                    if let Some(c) = m.c_mut() {
                        c.scale = Prices::default();
                    }
                } else if !crate::tools::open_intraday(app, ev.x, ev.y) {
                    reset_view(&mut app.m);
                }
                return true;
            }
            if on_axis && !m.manual_scale() {
                return false;
            }
            let pane = pane_at(m, ev.y);
            if let Some(c) = m.c_mut() {
                (c.drag, c.drag_x, c.drag_y) = (DRAG_CHART, ev.x, ev.y);
                c.drag_pane = pane.map_or(0, |p| c.indicators[p.idx].id);
                if on_axis {
                    c.drag = DRAG_AXIS;
                }
            }
        }
        Kind::Move => {
            let Some(c) = m.c_mut() else { return false };
            if c.drag == DRAG_NONE {
                return false;
            }
            if ev.button != 0 {
                c.drag = DRAG_NONE;
                return true;
            }
            let (dx, dy) = (ev.x - c.drag_x, ev.y - c.drag_y);
            (c.drag_x, c.drag_y) = (ev.x, ev.y);
            if c.drag == DRAG_AXIS {
                let ax = c.axis;
                let mid = c.scale.at(ax.h * (ax.top + ax.bottom) / 2.0, ax);
                c.scale.zoom(f64::from(dy / AXIS_DRAG).exp(), mid, ax);
                return true;
            }
            c.view.pan(dx);
            if c.drag_pane == 0 {
                if manual {
                    c.scale.pan(dy, c.axis);
                }
            } else if let Some(pv) = c.pane_views.get_mut(&c.drag_pane)
                && pv.scale.manual
            {
                pv.scale.pan(dy, pv.ax);
            }
        }
        Kind::Release | Kind::Cancel => {
            let Some(c) = m.c_mut() else { return false };
            if c.drag == DRAG_NONE {
                return false;
            }
            let chart = c.drag == DRAG_CHART;
            c.drag = DRAG_NONE;
            // not the end of a drag (the chart's own state is lent out here)
            let still = ui.input(|i| i.pointer.primary_clicked());
            if chart && ev.kind != Kind::Cancel && still && app.m.draw.tool.is_empty() && app.m.set.chart.click_intraday {
                crate::tools::open_intraday(app, ev.x, ev.y);
            }
        }
    }
    clamp(&mut app.m, n);
    true
}

/// The bar slot under the pointer at `x` and its time.
pub fn hover_slot(m: &mut Model, x: f32) -> (i64, i64) {
    let (bars, _) = m.display_bars();
    let n = bars.len();
    let Some(c) = m.c() else { return (0, 0) };
    if n == 0 {
        return (0, 0);
    }
    let (mut v, w) = (c.view, c.plot_w);
    m.clamp_view(&mut v, w, n);
    let slot = v.index(x, w, n).round() as i64;
    (slot, time_at(&bars, slot as f32, m.interval_ms()))
}

/// The bar the legend reads out: the one under the pointer, on this chart or,
/// synced, on another, else the newest.
pub fn legend_bar(m: &mut Model, hover: Option<Pos2>) -> i64 {
    let synced = m.synced_slot();
    let n = m.display_bars().0.len() as i64;
    if n == 0 {
        return -1;
    }
    if let Some(i) = synced
        && hover.is_none()
    {
        return i.clamp(0, n - 1);
    }
    let Some(c) = m.c() else { return n - 1 };
    match hover {
        Some(p) if p.x >= 0.0 && p.x < c.plot_w && p.y >= 0.0 && p.y < c.box_h - TIME_H => hover_slot(m, p.x).0.clamp(0, n - 1),
        _ => n - 1,
    }
}

/// Keeps where the crosshair is, for the other charts of the layout to show.
pub fn find_cross(m: &mut Model, hover: Option<Pos2>) {
    let cur: CellId = m.cur;
    if hover.is_none() && m.cross.from != Some(cur) {
        return;
    }
    m.cross = CrossPoint::default();
    let bar = legend_bar(m, hover);
    if let Some(c) = m.c_mut() {
        c.hovered_bar = bar;
    }
    let Some(p) = hover else { return };
    let n = m.display_bars().0.len();
    let Some(c) = m.c() else { return };
    if n == 0 || p.x >= c.plot_w || p.y >= c.box_h - TIME_H || p.x < 0.0 || p.y < 0.0 {
        return;
    }
    let mut price = f64::NAN;
    if p.y < c.plot_h {
        // At the middle of the pixel the crosshair's line is drawn at.
        let mut y = p.y;
        if c.dpi > 0.0 {
            y = rb_ui::canvas::mid_pixel(c.bounds.y + p.y, c.dpi) - c.bounds.y;
        }
        price = c.shown.at(y, c.axis);
    }
    let (_, t) = hover_slot(m, p.x);
    m.cross = CrossPoint { from: Some(cur), t, price };
}

/// The pointer's shape over the chart.
pub fn cursor(app: &mut App, ui: &mut Ui, state: &ChartUi) {
    let Some(p) = state.hover else { return };
    let Some(c) = app.m.c() else { return };
    let (drag, plot_w, box_h, empty) = (c.drag, c.plot_w, c.box_h, c.bars.is_empty());
    let moved = state.press.is_some_and(|q| (p.x - q.x).hypot(p.y - q.y) > 3.0);
    let cursor = if drag == DRAG_SEP || drag == DRAG_NONE && !empty && sep_at(&app.m, p.y).is_some() {
        CursorIcon::ResizeRow
    } else if drag == rb_core::cell::DRAG_DRAWING || drag == DRAG_CHART && moved {
        CursorIcon::Grabbing
    } else if drag == DRAG_AXIS || drag == DRAG_PANE_AXIS || !empty && p.x > plot_w && p.y < box_h - TIME_H {
        CursorIcon::ResizeVertical
    } else if empty || p.x > plot_w {
        CursorIcon::Default
    } else {
        crate::drawings::cursor(app, p).unwrap_or(CursorIcon::Crosshair)
    };
    ui.ctx().set_cursor_icon(cursor);
}

/// view_test.go and layout_test.go in the window: wheel, pinch, drag and the
/// buttons over a chart.
#[cfg(test)]
mod tests {
    use egui::{Event, Key, MouseWheelSource, MouseWheelUnit, Rect, TouchPhase, pos2, vec2};
    use rb_core::{chart::default_view, view::ZOOM_PER_NOTCH};

    use crate::testing::Harness;

    fn cell(h: &Harness) -> &rb_core::cell::Cell {
        h.app().m.active_cell()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn wheel(h: &mut Harness, unit: MouseWheelUnit, notches: f32) {
        h.kit.event(Event::MouseWheel { unit, delta: vec2(0.0, notches), modifiers: Default::default(), phase: TouchPhase::Move, source: MouseWheelSource::Unknown });
    }

    fn settle(h: &mut Harness) {
        for _ in 0..80 {
            if !cell(h).glide.moving() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(17));
            h.kit.step();
        }
        panic!("the glide never stops");
    }

    /// The middle of the zoom bar of a chart whose pane is `plot`.
    fn zoom_bar_at(plot: Rect) -> egui::Pos2 {
        pos2(plot.center().x, plot.max.y - 20.0)
    }

    #[test]
    fn a_tap_within_one_frame_draws() {
        let mut h = Harness::new();
        h.app_mut().m.pick_tool("hline");
        h.run();
        let pos = h.xy(300.0, 200.0);
        h.hover_at(pos);
        for pressed in [true, false] {
            h.kit.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        }
        h.run();
        assert_eq!(h.app().m.drawings().len(), 1);
    }

    #[test]
    fn a_drag_pans_by_the_bars_passed() {
        let mut h = Harness::new();
        let before = cell(&h).view.offset;
        let (a, b) = (h.xy(500.0, 300.0), h.xy(620.0, 300.0));
        h.drag(a, b);
        assert!(near(cell(&h).view.offset, before - 120.0 / cell(&h).view.spacing));
        assert_eq!(cell(&h).drag, rb_core::cell::DRAG_NONE);
    }

    #[test]
    fn a_notch_zooms_around_the_pointer_and_not_over_the_price_axis() {
        let mut h = Harness::new();
        let (n, w) = (cell(&h).bars.len(), cell(&h).plot_w);
        let at = cell(&h).view.index(400.0, w, n);
        h.wheel_at(h.xy(400.0, 300.0), -1.0);
        settle(&mut h);
        assert!(near(cell(&h).view.spacing, default_view().spacing / ZOOM_PER_NOTCH), "{}", cell(&h).view.spacing);
        assert!((cell(&h).view.index(400.0, w, n) - at).abs() < 1e-2);
        let spacing = cell(&h).view.spacing;
        h.wheel_at(h.xy(w + 20.0, 300.0), -1.0);
        settle(&mut h);
        assert_eq!(cell(&h).view.spacing, spacing);
    }

    #[test]
    fn a_wheel_notch_glides_and_a_touchpad_does_not() {
        let mut h = Harness::new();
        let at = h.xy(400.0, 200.0);
        h.hover_at(at);
        let s0 = cell(&h).view.spacing;
        wheel(&mut h, MouseWheelUnit::Line, 1.0);
        h.kit.step();
        assert!(cell(&h).glide.moving() && cell(&h).view.spacing < s0 * ZOOM_PER_NOTCH);
        settle(&mut h);
        assert!(near(cell(&h).view.spacing, s0 * ZOOM_PER_NOTCH), "{}", cell(&h).view.spacing);
        let s1 = cell(&h).view.spacing;
        wheel(&mut h, MouseWheelUnit::Point, 99.0);
        h.kit.step();
        assert!(!cell(&h).glide.moving() && near(cell(&h).view.spacing, s1 * ZOOM_PER_NOTCH), "{} from {s1}", cell(&h).view.spacing);
    }

    #[test]
    fn a_press_or_another_interval_stops_the_glide() {
        let mut h = Harness::new();
        let at = h.xy(400.0, 200.0);
        h.hover_at(at);
        let start = |h: &mut Harness| {
            wheel(h, MouseWheelUnit::Line, 1.0);
            h.kit.step();
            assert!(cell(h).glide.moving(), "no glide");
        };
        start(&mut h);
        h.click_at(at);
        let v = cell(&h).view;
        std::thread::sleep(std::time::Duration::from_millis(300));
        h.run();
        assert!(!cell(&h).glide.moving() && cell(&h).view == v, "pressed");
        start(&mut h);
        h.kit.event(Event::Zoom(1.1));
        h.kit.step();
        assert!(!cell(&h).glide.moving(), "pinched");
        start(&mut h);
        h.app_mut().m.open("BTCUSDT", "4h");
        h.run();
        assert!(!cell(&h).glide.moving(), "another interval kept the glide");
    }

    /// TestWheelGlideStops: the view moved under it, as the sync or a reset does
    #[test]
    fn a_view_moved_under_a_glide_stops_it() {
        let mut h = Harness::new();
        let at = h.xy(400.0, 200.0);
        h.hover_at(at);
        wheel(&mut h, MouseWheelUnit::Line, 1.0);
        h.kit.step();
        assert!(cell(&h).glide.moving(), "no glide");
        h.app_mut().m.c_mut().unwrap().view.pan(25.0);
        let v = cell(&h).view;
        std::thread::sleep(std::time::Duration::from_millis(100));
        h.run();
        assert!(!cell(&h).glide.moving() && cell(&h).view == v, "{:?} {:?}", cell(&h).view, v);
    }

    /// TestWheelGlides: the synced chart follows each step
    #[test]
    fn a_synced_chart_follows_a_glide_step_by_step() {
        let mut h = two_charts();
        h.app_mut().m.set.sync.time = true;
        let ids = h.app().m.cell_ids();
        h.app_mut().m.set_active(0);
        h.run();
        let plot = h.app().charts.frame(ids[0]).unwrap().plot;
        let at = plot.min + egui::vec2(plot.width() * 0.4, 200.0);
        h.hover_at(at);
        let view = |h: &Harness, i: usize| h.app().m.cells()[i].view;
        let (s0, n) = (view(&h, 0).spacing, h.app().m.cells()[0].bars.len());
        let under = view(&h, 0).index(at.x - plot.min.x, plot.width(), n);
        let settle = |h: &mut Harness, grow: bool| {
            let mut prev = view(h, 0).spacing;
            for _ in 0..100 {
                if !h.app().m.cells()[0].glide.moving() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(17));
                h.kit.step();
                let s = view(h, 0).spacing;
                assert!(if grow { s >= prev } else { s <= prev }, "a step went back: {s} after {prev}");
                assert_eq!(view(h, 1), view(h, 0), "the synced chart fell behind");
                prev = s;
            }
            panic!("the glide never stops");
        };
        wheel(&mut h, MouseWheelUnit::Line, 1.0);
        h.kit.step();
        settle(&mut h, true);
        assert!(near(view(&h, 0).spacing, s0 * ZOOM_PER_NOTCH), "{}", view(&h, 0).spacing);
        let now = view(&h, 0).index(at.x - plot.min.x, h.app().m.cells()[0].plot_w, n);
        assert!((now - under).abs() < 0.05, "the bar under the pointer moved from {under} to {now}");
        let s1 = view(&h, 0).spacing;
        wheel(&mut h, MouseWheelUnit::Line, -1.0);
        wheel(&mut h, MouseWheelUnit::Line, -1.0);
        h.kit.step();
        settle(&mut h, false);
        assert!(near(view(&h, 0).spacing, s1 / ZOOM_PER_NOTCH / ZOOM_PER_NOTCH), "two notches out: {}", view(&h, 0).spacing);
    }

    /// TestChartPinch
    #[test]
    fn a_pinch_on_one_of_two_charts_moves_the_other_only_when_time_is_synced() {
        let mut h = two_charts();
        h.app_mut().m.set.sync.time = false;
        h.run();
        let ids = h.app().m.cell_ids();
        let plot = h.app().charts.frame(ids[1]).unwrap().plot;
        let view = |h: &Harness, i: usize| h.app().m.cells()[i].view;
        let (x, n) = (plot.width() * 0.3, h.app().m.cells()[1].bars.len());
        h.hover_at(plot.min + egui::vec2(x, 200.0));
        let at = view(&h, 1).index(x, h.app().m.cells()[1].plot_w, n);
        let pinch = |h: &mut Harness, scale: f32| {
            let want = view(h, 1).spacing * scale;
            h.kit.event(Event::Zoom(scale));
            h.run();
            let c = &h.app().m.cells()[1];
            assert!(!c.glide.moving() && near(c.view.spacing, want), "pinch by {scale}: {} want {want}", c.view.spacing);
            let got = c.view.index(x, c.plot_w, n);
            assert!((got - at).abs() < 0.05, "pinch by {scale}: the bar under the fingers moved from {at} to {got}");
        };
        let before = view(&h, 0);
        pinch(&mut h, 1.5);
        assert_eq!(view(&h, 0), before, "time not synced, the first chart moved");
        h.app_mut().m.set.sync.time = true;
        pinch(&mut h, 0.8);
        assert_eq!(view(&h, 0), view(&h, 1), "time synced");
    }

    /// TestChartMenuLeavesToolsToTheTopBar
    #[test]
    fn the_chart_menu_leaves_the_tools_to_the_top_bar() {
        let mut h = Harness::new();
        let at = h.xy(300.0, 250.0);
        h.right_click_at(at);
        for gone in ["盘口深度", "技术扫描器…", "策略回测报告…", "交易笔记…"] {
            assert!(!h.has(&rb_lang::t(gone)), "the chart menu still has {gone}");
        }
        for kept in ["重置图表", "对比品种…", "撤销画线", "对象树…", "导出 CSV 数据…", "设置…"] {
            assert!(h.has(&rb_lang::t(kept)), "the chart menu lost {kept}");
        }
        h.key(egui::Key::Escape);
        h.click("工具");
        for tool in ["盘口深度", "技术扫描器", "策略回测", "交易笔记"] {
            assert!(h.has_text(&rb_lang::t(tool)), "no {tool} under 工具");
        }
    }

    #[test]
    fn a_pinch_on_the_price_axis_scales_the_prices_only() {
        let mut h = Harness::new();
        let (view, shown, ax, w) = (cell(&h).view, cell(&h).shown, cell(&h).axis, cell(&h).plot_w);
        let y = cell(&h).plot_h * 0.4;
        h.hover_at(h.xy(w + 30.0, y));
        h.kit.event(Event::Zoom(2.0));
        h.run();
        let c = cell(&h);
        assert_eq!(c.view, view);
        assert!(c.scale.manual && ((c.scale.hi - c.scale.lo) / (shown.hi - shown.lo) - 0.5).abs() < 1e-6);
        assert!((c.scale.at(y, c.axis) - shown.at(y, ax)).abs() <= 1e-6 * shown.at(y, ax).abs());
    }

    #[test]
    fn the_latest_button_shows_only_away_from_the_newest_bar() {
        let mut h = Harness::new();
        assert!(!h.has("回到最新"));
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().view.offset = -200.0;
        h.run();
        h.click("回到最新");
        assert_eq!(cell(&h).view.offset, default_view().offset);
        assert_eq!(cell(&h).drag, rb_core::cell::DRAG_NONE);
    }

    #[test]
    fn the_price_axis_zooms_drags_and_goes_back_to_auto() {
        let mut h = Harness::new();
        h.app_mut().m.set.chart.buttons = "always".into();
        h.run();
        let w = cell(&h).plot_w;
        let ax = |h: &Harness, y: f32| h.xy(w + 30.0, y);
        assert!(!cell(&h).scale.manual);
        let (shown, axis) = (cell(&h).shown, cell(&h).axis);
        let price = shown.at(300.0, axis);
        h.wheel_at(ax(&h, 300.0), -1.0);
        settle(&mut h);
        let rel = |got: f64, want: f64| (got - want).abs() <= want.abs() * 1e-6;
        let s = cell(&h).scale;
        assert!(s.manual && rel(s.hi - s.lo, (shown.hi - shown.lo) * f64::from(ZOOM_PER_NOTCH)), "{s:?} from {shown:?}");
        assert!(rel(s.at(300.0, cell(&h).axis), price));
        let span = s.hi - s.lo;
        h.drag(ax(&h, 300.0), ax(&h, 360.0));
        let s = cell(&h).scale;
        assert!(rel(s.hi - s.lo, span * (60.0 / f64::from(rb_core::view::AXIS_DRAG)).exp()), "dragged: {s:?}");
        let lo = s.lo;
        h.drag(h.xy(500.0, 300.0), h.xy(500.0, 340.0));
        assert!(cell(&h).scale.lo > lo, "a drag of the chart left the prices set by hand");
        h.click("自动");
        assert!(!cell(&h).scale.manual);
        h.click("自动");
        assert!(cell(&h).scale.manual, "自动 did not hold the prices");
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().view.offset = -40.0;
        h.kit.run_steps(30);
        h.double_click_at(ax(&h, 100.0));
        assert!(!cell(&h).scale.manual && cell(&h).view.offset == -40.0);
        h.wheel_at(ax(&h, 300.0), -1.0);
        settle(&mut h);
        h.app_mut().m.open("BTCUSDT", "4h");
        h.run();
        assert!(!cell(&h).scale.manual, "another bar size kept the prices set by hand");
    }

    #[test]
    fn the_chart_buttons_show_by_the_pointer_and_do_their_work() {
        let mut h = Harness::new();
        assert!(!h.has("放大图表"), "shown with the pointer off the chart");
        h.hover_at(h.xy(300.0, 300.0));
        assert!(!h.has("放大图表"), "shown with the pointer elsewhere");
        let at = zoom_bar_at(h.plot());
        h.hover_at(at);
        assert!(h.has("放大图表"));
        h.hover_at(at - vec2(0.0, 18.0));
        assert!(h.has("放大图表"), "hidden just above them");
        h.hover_at(at - vec2(0.0, 50.0));
        assert!(!h.has("放大图表"), "shown well above them");
        h.hover_at(at);
        let press = |h: &mut Harness, name: &str| {
            h.kit.run_steps(30);
            h.click(name);
            assert_eq!(cell(h).drag, rb_core::cell::DRAG_NONE, "after {name}");
        };
        press(&mut h, "放大图表");
        assert!(near(cell(&h).view.spacing, default_view().spacing * ZOOM_PER_NOTCH));
        press(&mut h, "缩小图表");
        assert!(near(cell(&h).view.spacing, default_view().spacing));
        let before = cell(&h).view.offset;
        press(&mut h, "向左滚动");
        assert!(near(cell(&h).view.offset, before - 1.0), "{} from {before}", cell(&h).view.offset);
        press(&mut h, "向右滚动");
        assert!(near(cell(&h).view.offset, before));
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().scale.manual = true;
        press(&mut h, "重置图表");
        assert!(cell(&h).view == default_view() && !cell(&h).scale.manual);
    }

    #[test]
    fn locked_edges_stop_a_drag_at_the_first_bar_and_the_newest() {
        let drag = |h: &mut Harness, dx: f32| {
            h.kit.run_steps(30);
            let a = h.xy(400.0, 300.0);
            h.drag(a, a + vec2(dx, 0.0));
        };
        let left_gap = |h: &Harness| {
            let c = cell(h);
            let mut v = c.view;
            h.app().m.clamp_view(&mut v, c.plot_w, c.bars.len());
            v.x(0, c.plot_w, c.bars.len()) - v.spacing / 2.0
        };
        let mut h = Harness::new();
        drag(&mut h, 8000.0);
        assert!(left_gap(&h) > 0.0, "unlocked, a drag stopped at the first bar");
        let mut h = Harness::new();
        h.app_mut().m.set.chart.lock_edges = true;
        drag(&mut h, -3000.0);
        assert!(cell(&h).view.offset <= h.app().m.home() + 1e-3, "{:?}", cell(&h).view);
        drag(&mut h, 8000.0);
        assert!(left_gap(&h) <= 0.01, "{} left empty before the first bar", left_gap(&h));
        let mut h = Harness::new();
        h.app_mut().m.set.chart.lock_edges = true;
        let id = h.app().m.active_id();
        let c = h.app_mut().m.cell_mut(id).unwrap();
        c.bars = std::sync::Arc::new(c.bars[c.bars.len() - 30..].to_vec());
        h.run();
        drag(&mut h, 2000.0);
        drag(&mut h, -2000.0);
        let g = left_gap(&h);
        assert!(g.abs() <= 0.01 && cell(&h).view.spacing >= default_view().spacing - 1e-3, "30 bars: gap {g}");
    }

    fn two_charts() -> Harness {
        let mut h = Harness::new();
        h.app_mut().m.set_layout("2h");
        let bars = h.app().m.cells()[0].bars.clone();
        let ids = h.app().m.cell_ids();
        let c = h.app_mut().m.cell_mut(ids[1]).unwrap();
        (c.bars, c.loading) = (bars, false);
        h.run();
        h
    }

    #[test]
    fn a_button_of_one_chart_of_two_works_on_that_chart() {
        let mut h = two_charts();
        h.app_mut().m.set_active(1);
        h.run();
        let ids = h.app().m.cell_ids();
        let plot = h.app().charts.frame(ids[0]).unwrap().plot;
        h.hover_at(zoom_bar_at(plot));
        h.click("放大图表");
        assert_eq!(h.app().m.active_id(), ids[0]);
        assert!(near(cell(&h).view.spacing, default_view().spacing * ZOOM_PER_NOTCH));
    }

    #[test]
    fn a_chart_of_several_maximizes_from_its_button_and_back() {
        let mut h = Harness::new();
        h.hover_at(h.xy(100.0, 100.0));
        assert!(!h.has("最大化这个图表"), "one chart has nothing to maximize");
        let mut h = two_charts();
        h.app_mut().m.set.fav_bar = false;
        let ids = h.app().m.cell_ids();
        let before = h.app().charts.cells[&ids[1]].rect;
        assert!(!h.has("最大化这个图表"), "shown with the pointer off the charts");
        h.hover_at(before.center());
        h.click("最大化这个图表");
        assert_eq!((h.app().m.maxed, h.app().m.active_id()), (Some(1), ids[1]));
        assert!(h.app().charts.cells[&ids[1]].rect.width() > before.width() * 1.8);
        h.hover_at(pos2(2.0, 2.0));
        h.click("还原布局"); // kept while maximized
        assert!(h.app().m.maxed.is_none());
        assert_eq!(h.app().charts.cells[&ids[1]].rect, before);
    }

    #[test]
    fn the_maximize_button_moves_out_from_under_the_favorites_bar() {
        let mut h = two_charts();
        h.app_mut().m.set.fav_tools = vec!["trend".into()];
        (h.app_mut().m.set.fav_bar, h.app_mut().m.set.fav_x, h.app_mut().m.set.fav_y) = (true, 1.0, 0.0);
        h.run();
        let ids = h.app().m.cell_ids();
        h.hover_at(h.app().charts.cells[&ids[1]].rect.center());
        let bar = h.kit.ctx.memory(|m| m.area_rect(egui::Id::new("fav-bar"))).expect("the favorites bar");
        let button = h.rect("最大化这个图表");
        assert!(!button.intersects(bar), "the button at {button:?}, the bar at {bar:?}");
    }

    #[test]
    fn delete_drops_the_market_clicked_in_the_watchlist() {
        let mut h = Harness::new();
        h.click("SOL/USDT");
        h.key(Key::Delete);
        assert!(!h.app().m.set.watch.iter().any(|s| s == "SOLUSDT"), "{:?}", h.app().m.set.watch);
    }
}

/// wave4_test.go and layout_test.go in the window: replay, the column's lock
/// and stay switches, and charts synced.
#[cfg(test)]
mod replay_and_sync_tests {
    use egui::{Key, Modifiers, pos2, vec2};
    use rb_core::settings::load_settings;
    use rb_lang::t;

    use crate::testing::Harness;

    fn cell(h: &Harness) -> &rb_core::cell::Cell {
        h.app().m.active_cell()
    }

    /// Where bar `i` stands across the window.
    fn bar_x(h: &Harness, i: usize) -> f32 {
        let c = cell(h);
        h.plot().min.x + c.view.x(i as i64, c.plot_w, c.bars.len())
    }

    #[test]
    fn replay_cuts_steps_plays_at_its_speed_and_cuts_again() {
        let mut h = Harness::new();
        let n = cell(&h).bars.len();
        let at = n - 80;
        h.click("回放");
        assert!(cell(&h).replay.picking && h.has_text("点击一根 K 线开始回放"));
        h.click_at(pos2(bar_x(&h, at), h.plot().min.y + 200.0));
        let c = cell(&h);
        assert!(c.replay.active && !c.replay.picking);
        assert_eq!((c.replay.cut, c.bars.len(), c.replay.full.len()), (at, at + 1, n));
        h.click("步进");
        h.click("步进");
        h.click("退一步");
        h.key_with(Modifiers::SHIFT, Key::ArrowRight);
        assert_eq!((cell(&h).replay.cut, cell(&h).bars.len()), (at + 2, at + 3));
        h.click("回放速度");
        h.click("10x");
        assert_eq!(h.app().m.set.replay_speed, 10.0);
        h.click("切到此处");
        assert!(cell(&h).replay.picking && cell(&h).replay.active);
        assert_eq!(cell(&h).bars.len(), n);
        let again = at - 30;
        h.click_at(pos2(bar_x(&h, again), h.plot().min.y + 200.0));
        assert_eq!((cell(&h).replay.cut, cell(&h).bars.len()), (again, again + 1));
        h.click("切到此处");
        h.key(Key::Escape);
        assert!(!cell(&h).replay.picking);
        assert_eq!((cell(&h).replay.cut, cell(&h).bars.len()), (again, again + 1));
        h.click("退出回放");
        assert!(!cell(&h).replay.active && cell(&h).bars.len() == n);
    }

    #[test]
    fn escape_leaves_the_picking_and_another_market_the_replay() {
        let mut h = Harness::new();
        let n = cell(&h).bars.len();
        h.click("回放");
        h.key(Key::Escape);
        let c = cell(&h);
        assert!(!c.replay.picking && !c.replay.active && c.bars.len() == n);
        h.click("回放");
        h.click_at(pos2(bar_x(&h, n - 40), h.plot().min.y + 100.0));
        assert!(cell(&h).replay.active);
        h.app_mut().m.open("ETHUSDT", "1h");
        h.run();
        assert!(!cell(&h).replay.active && cell(&h).replay.full.is_empty());
    }

    fn saved() -> (Harness, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut h = Harness::new();
        h.app_mut().m.file = dir.path().join("settings.json");
        (h.app_mut().m.set.magnet, h.app_mut().m.set.fav_bar) = (false, false);
        h.run();
        (h, dir)
    }

    fn hline(h: &mut Harness, x: f32, y: f32) {
        if h.app().m.draw.tool != "hline" {
            h.app_mut().m.pick_tool("hline");
        }
        h.kit.run_steps(30);
        let at = h.xy(x, y);
        h.click_at(at);
    }

    fn drag_price(h: &mut Harness, p: f64, dx: f32, dy: f32) {
        h.kit.run_steps(30);
        let y = h.app_mut().m.draw_mapper().unwrap().y(p);
        let a = h.xy(500.0, y);
        h.drag(a, a + vec2(dx, dy));
    }

    #[test]
    fn lock_all_holds_every_drawing_and_leaves_their_own_locks() {
        let (mut h, dir) = saved();
        hline(&mut h, 300.0, 200.0);
        hline(&mut h, 300.0, 400.0);
        let mut ds = h.app().m.drawings().to_vec();
        ds[1].locked = true;
        let (free, held) = (ds[0].pts[0].p, ds[1].pts[0].p);
        h.app_mut().m.set_drawings(ds);
        h.click("锁定全部画线");
        let offset = cell(&h).view.offset;
        drag_price(&mut h, free, -80.0, 60.0);
        assert_eq!(h.app().m.drawings()[0].pts[0].p, free);
        assert_ne!(cell(&h).view.offset, offset);
        assert!(load_settings(&dir.path().join("settings.json"), None).lock_drawings);
        h.click("锁定全部画线");
        let ds = h.app().m.drawings();
        assert!(ds[1].locked && !ds[0].locked);
        drag_price(&mut h, free, 0.0, 60.0);
        assert_ne!(h.app().m.drawings()[0].pts[0].p, free);
        drag_price(&mut h, held, 0.0, 60.0);
        assert_eq!(h.app().m.drawings()[1].pts[0].p, held);
    }

    #[test]
    fn staying_in_drawing_mode_keeps_the_tool_until_escape() {
        let (mut h, dir) = saved();
        let stays = || load_settings(&dir.path().join("settings.json"), None).stay_drawing;
        h.click("保持绘图模式");
        hline(&mut h, 300.0, 200.0);
        h.kit.run_steps(30);
        h.click_at(h.xy(300.0, 300.0));
        assert_eq!((h.app().m.drawings().len(), h.app().m.draw.tool.as_str()), (2, "hline"));
        h.key(Key::Escape);
        assert_eq!(h.app().m.draw.tool, "");
        assert!(stays());
        h.click("保持绘图模式");
        hline(&mut h, 300.0, 400.0);
        assert!(h.app().m.draw.tool.is_empty() && !stays());
    }

    /// Charts of a layout, each opened on its market with the test's bars
    /// spaced as its interval.
    fn layout(id: &str, markets: &[(&str, &str, i64)]) -> Harness {
        let mut h = Harness::new();
        let bars = h.app().m.cells()[0].bars.clone();
        let end = bars[bars.len() - 1].t;
        h.app_mut().m.set_layout(id);
        let ids = h.app().m.cell_ids();
        for (&id, &(sym, iv, ms)) in ids.iter().zip(markets) {
            h.app_mut().m.on(id, |m| {
                m.open(sym, iv);
                let c = m.c_mut().unwrap();
                let n = bars.len();
                let own = bars.iter().enumerate().map(|(i, b)| rb_market::Bar { t: end - (n - 1 - i) as i64 * ms, ..*b }).collect();
                (c.bars, c.loading, c.at_start) = (std::sync::Arc::new(own), false, true);
            });
        }
        h.run();
        h
    }

    #[test]
    fn the_crosshair_reaches_the_other_charts_at_its_time() {
        let mut h = layout("3v", &[("BTCUSDT", "15m", 900_000), ("ETHUSDT", "1d", 86_400_000)]);
        let ids = h.app().m.cell_ids();
        let first = h.app().charts.frame(ids[0]).unwrap().plot;
        let w = h.app().m.cells()[0].plot_w;
        h.hover_at(pos2(first.min.x + w - 80.0, first.min.y + 60.0));
        assert!(h.app().m.cross.from == Some(ids[0]) && !h.app().m.cross.price.is_nan());
        let t = h.app().m.cross.t;
        let slot = h.app_mut().m.on(ids[1], |m| {
            let i = m.synced_slot()?;
            let c = m.c().unwrap();
            Some((c.bars[i as usize].t, m.interval_ms()))
        });
        let (at, iv) = slot.flatten().expect("no crosshair on the second chart");
        assert!(at <= t && at + iv > t, "{at} for {t}");
        h.app_mut().m.set.sync.crosshair = false;
        assert!(h.app_mut().m.on(ids[1], |m| m.synced_slot()).flatten().is_none());
        h.hover_at(pos2(first.max.x + 100.0, 5.0));
        assert!(h.app().m.cross.from.is_none(), "a crosshair with the pointer off the charts");
    }

    #[test]
    fn synced_time_moves_the_charts_together() {
        let mut h = layout("3h", &[("BTCUSDT", "1h", 3_600_000), ("ETHUSDT", "1h", 3_600_000), ("ETHUSDT", "5m", 300_000)]);
        h.app_mut().m.set.sync.time = true;
        let ids = h.app().m.cell_ids();
        h.app_mut().m.set_active(0);
        let plot = h.app().charts.frame(ids[0]).unwrap().plot;
        let a = plot.min + vec2(100.0, 100.0);
        h.drag(a, a + vec2(160.0, 0.0));
        let views = |h: &Harness| h.app().m.cells().iter().map(|c| c.view).collect::<Vec<_>>();
        let v = views(&h);
        assert!(v[0].offset < -5.0, "the drag did not pan: {v:?}");
        assert_eq!(v[1], v[0]);
        let edge = |h: &Harness, i: usize| {
            let c = &h.app().m.cells()[i];
            let ms = c.bars[1].t - c.bars[0].t;
            rb_core::layout::time_at(&c.bars, c.view.right(c.bars.len()), ms)
        };
        assert!((edge(&h, 2) - edge(&h, 0)).abs() <= 300_000, "{} {}", edge(&h, 2), edge(&h, 0));
        assert_eq!(v[2].spacing, rb_core::chart::default_view().spacing);
        h.app_mut().m.set.sync.time = false;
        let offset = views(&h)[1].offset;
        h.kit.run_steps(30);
        h.drag(a, a + vec2(100.0, 0.0));
        assert_eq!(views(&h)[1].offset, offset);
    }

    /// TestCrosshairPastNewestBar, without its pixel checks of the line and
    /// the time's box: past the newest bar the crosshair's time goes on a
    /// bar's length a slot while the legend reads the newest, and a synced
    /// chart has the same slot.
    #[test]
    fn the_crosshair_goes_on_past_the_newest_bar() {
        let mut h = layout("2v", &[("BTCUSDT", "1h", 3_600_000), ("BTCUSDT", "1h", 3_600_000)]);
        let ids = h.app().m.cell_ids();
        for &id in &ids {
            h.app_mut().m.on(id, |m| m.c_mut().unwrap().view.offset = 40.0);
        }
        h.run();
        let (n, last) = {
            let bars = &h.app().m.cells()[0].bars;
            (bars.len() as i64, bars[bars.len() - 1].t)
        };
        let x = h.app_mut().m.on(ids[0], |m| {
            let c = m.c().unwrap();
            let (mut v, w, x0) = (c.view, c.plot_w, c.bounds.x);
            m.clamp_view(&mut v, w, n as usize);
            x0 + v.x(n + 20, w, n as usize)
        });
        let y = h.app().m.cells()[0].bounds.y + 120.0;
        h.hover_at(pos2(x.unwrap(), y));
        assert_eq!((h.app().m.cross.from, h.app().m.cross.t), (Some(ids[0]), last + 21 * 3_600_000));
        assert_eq!(h.app().m.cells()[0].hovered_bar, n - 1, "the legend");
        let other = h.app_mut().m.on(ids[1], |m| (m.synced_slot(), super::legend_bar(m, None)));
        assert_eq!(other, Some((Some(n + 20), n - 1)));
    }

    /// TestSyncedPriceIsTheOneDrawn: the price the other charts get is the one
    /// at the middle of the pixel the line is drawn at.
    #[test]
    fn the_synced_price_is_the_one_drawn() {
        let mut h = layout("2v", &[("BTCUSDT", "5m", 300_000), ("BTCUSDT", "5m", 300_000)]);
        let id = h.app().m.cell_ids()[0];
        let c = &h.app().m.cells()[0];
        let (x, y) = (c.bounds.x + c.plot_w - 80.0, c.bounds.y + 60.3); // off the middle of any pixel
        h.hover_at(pos2(x, y));
        let (cross, raw, drawn) = h
            .app_mut()
            .m
            .on(id, |m| {
                let c = m.c().unwrap();
                let mid = rb_ui::canvas::mid_pixel(y, c.dpi);
                (m.cross.price, c.shown.at(y - c.bounds.y, c.axis), c.shown.at(mid - c.bounds.y, c.axis))
            })
            .unwrap();
        assert!(cross == drawn && cross != raw, "synced {cross}, drawn {drawn}, under the pointer {raw}");
    }

    /// TestOneFavBarForTheLayout: four charts have one bar of favorites and
    /// one notice; a chart's maximize button keeps clear of the bar.
    #[test]
    fn a_layout_has_one_favorites_bar() {
        use egui_kittest::kittest::Queryable;
        let mut h = layout("4", &[("BTCUSDT", "1h", 3_600_000), ("ETHUSDT", "1h", 3_600_000), ("SOLUSDT", "1h", 3_600_000), ("XRPUSDT", "1h", 3_600_000)]);
        h.app_mut().m.say("文件夹里来了一个指标");
        h.run();
        let count = |h: &Harness, s: &str| h.kit.query_all_by_label(s).count();
        assert_eq!(count(&h, &t("拖动常用工具栏")), 1, "bars of favorites");
        // as many as over one chart
        let mut one = Harness::new();
        one.app_mut().m.say("文件夹里来了一个指标");
        one.run();
        assert_eq!(count(&h, "文件夹里来了一个指标"), count(&one, "文件夹里来了一个指标"), "notices");
        let ids = h.app().m.cell_ids();
        let chart = h.app().charts.cells[&ids[1]].rect; // top right: the bar is over it
        let grip = h.rect(&t("拖动常用工具栏"));
        h.hover_at(chart.min + vec2(100.0, 150.0));
        let button = h.rect(&t("最大化这个图表"));
        assert!(!button.intersects(grip) && button.max.x > chart.max.x - 130.0, "button {button:?}, bar {grip:?}");
        h.app_mut().m.set.fav_bar = false;
        h.run();
        h.hover_at(chart.min + vec2(100.0, 151.0));
        let plot = h.app().charts.frame(ids[1]).unwrap().plot;
        assert_eq!(h.rect(&t("最大化这个图表")).min.y, plot.min.y + 6.0, "with no bar");
    }
}
