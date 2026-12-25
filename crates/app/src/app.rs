//! The window: `App` is the model and what only the screen knows. A frame
//! takes what background work sent, the keys, then draws the tab strip, the
//! top bar, the tools, the charts, the bands and panels, the bottom bar and
//! the dialogs.
//!
//! `App` derefs to the model, so `app.foo()` reads as `a.foo()` did in Go.

use std::ops::{Deref, DerefMut};

use egui::{Key, Modifiers, Rect, Ui, UiBuilder, pos2, vec2};
use rb_core::{
    CellId, Model,
    bottombar::BOTTOM_BAR_H,
    keys::{COMMANDS, CmdId},
    layout::{SPLIT_GAP, Split, layout_of},
    style::zoomed,
    view::{CHART_MIN_H, PANEL_GAP, TITLE_BAR_HEIGHT, WATCH_MIN_H},
};
use rb_ui::kit::{ChartColors, Color, Ink, Palette, Toasts, chart_palette, theme, window};

use crate::{bars, chart, company, drawings, flow, indicators, settings_view, sim, strategy, symicon, templates, tools, watch};

pub struct App {
    pub m: Model,
    /// The tokio runtime background work runs on; none in most tests.
    pub runtime: Option<tokio::runtime::Handle>,
    /// Whether the window is in the dark theme, as this frame draws it.
    pub dark: bool,
    pub bars: bars::BarsUi,
    pub watch: watch::WatchUi,
    pub ind_ui: indicators::IndUi,
    pub draw_ui: drawings::DrawUi,
    pub tools: tools::ToolsUi,
    pub strategy: strategy::StrategyUi,
    pub sim: sim::SimUi,
    pub flow: flow::FlowUi,
    pub templates: templates::TemplateUi,
    pub icons: symicon::IconUi,
    pub company: company::CompanyUi,
    /// A dialog of any kind was up as the frame began.
    pub dialog_up: bool,
    pub settings_ui: settings_view::SettingsUi,
    pub charts: chart::Charts,
    /// How the panes of the chart being painted laid their values out.
    pub pane_scales: Vec<chart::PaneScale>,
    pub toasts: Toasts,
    /// When the day opens and extended prices were last asked for, Unix ms.
    quotes_asked: i64,
    /// The charts' area as the last frame had it.
    pub area: Rect,
}

impl Deref for App {
    type Target = Model;
    fn deref(&self) -> &Model {
        &self.m
    }
}

impl DerefMut for App {
    fn deref_mut(&mut self) -> &mut Model {
        &mut self.m
    }
}

/// The chrome's palette: the theme's, its up and down as the chart's style has
/// them.
fn kit_palette(dark: bool, st: &rb_core::style::Style) -> Palette {
    let c = |h: rb_core::style::HexColor| h.is_set().then(|| Color::from_rgba8(h.r, h.g, h.b, h.a));
    let colors = ChartColors {
        up: c(st.up),
        down: c(st.down),
        background: c(st.background),
        border_up: c(st.border_up),
        border_down: c(st.border_down),
        ink: Ink::from_key(&st.ink),
        ink_up: c(st.ink_up),
        ink_down: c(st.ink_down),
    };
    chart_palette(dark, &colors)
}

impl App {
    pub fn new(m: Model) -> App {
        App {
            m,
            runtime: None,
            dark: true,
            bars: Default::default(),
            watch: Default::default(),
            ind_ui: Default::default(),
            draw_ui: Default::default(),
            tools: Default::default(),
            strategy: Default::default(),
            sim: Default::default(),
            flow: Default::default(),
            templates: Default::default(),
            icons: Default::default(),
            company: Default::default(),
            dialog_up: false,
            settings_ui: Default::default(),
            charts: Default::default(),
            pane_scales: Vec::new(),
            toasts: Toasts::default(),
            quotes_asked: 0,
            area: Rect::NOTHING,
        }
    }

    /// Runs `f` with cell `id` as the model's cell, as [`Model::on`] does.
    pub fn on<R>(&mut self, id: CellId, f: impl FnOnce(&mut App) -> R) -> Option<R> {
        self.m.cell(id)?;
        let (was, active) = (self.m.cur, self.m.active_id());
        self.m.cur = id;
        let r = f(self);
        self.m.cur = if was == active || self.m.cell(was).is_none() { self.m.active_id() } else { was };
        Some(r)
    }

    /// Whether a dialog has the keys.
    pub fn modal_open(&self) -> bool {
        let m = &self.m;
        self.dialog_up
            || m.settings_dialog.dialog
            || m.ind.list
            || m.ind.dialog
            || m.draw.draw_dialog
            || m.draw.tree_open
            || m.search.open
            || m.iv_quick.open
            || m.alerts.open
            || m.notes.open
            || m.screener.open
            || m.news.open
            || m.cal.open
            || m.mkt.open
            || m.goto.open
            || m.share.open
            || self.tools.intra.is_some()
            || self.settings_ui.offer.is_some()
    }

    /// Draws a frame of the whole window.
    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.dialog_up = ctx.memory(|m| m.top_modal_layer().is_some());
        self.m.drain();
        let now = self.m.now();
        if now - self.quotes_asked >= 60_000 {
            self.quotes_asked = now;
            self.m.refresh_quote_context();
        }
        let st = &self.m.set.chart;
        self.dark = match st.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => ctx.system_theme() != Some(egui::Theme::Light),
        };
        let k = kit_palette(self.dark, st);
        let zoom = if st.zoom > 0.0 { st.zoom as f32 } else { 1.0 };
        if (ctx.zoom_factor() - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        theme::apply(&ctx, &k);
        let k = theme::palette(&ctx);
        self.keys(&ctx);

        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, k.strip.to32());
        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
        window::title_bar(ui, theme::TAB_BAR_H, |ui| bars::tab_strip(self, ui));

        let top = all.min.y + theme::TAB_BAR_H;
        let toolbar = Rect::from_min_size(pos2(all.min.x, top), vec2(all.width(), TITLE_BAR_HEIGHT));
        self.region(ui, "top-bar", toolbar, bars::top_bar);
        let body = Rect::from_min_max(pos2(all.min.x, toolbar.max.y + PANEL_GAP), all.max);
        self.body(ui, body);

        self.dialogs(&ctx);
        self.toasts.show(&ctx);
        window::resize_borders(&ctx);
        window::border(&ctx);
    }

    /// A part of the window: its own ids, clipped to `rect`.
    fn region(&mut self, ui: &mut Ui, name: &str, rect: Rect, build: impl FnOnce(&mut App, &mut Ui)) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(name.to_owned()));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        build(self, &mut child);
    }

    fn body(&mut self, ui: &mut Ui, body: Rect) {
        let mut middle = body;
        if self.m.set.draw_tools {
            let tools = Rect::from_min_size(middle.min, vec2(drawings::TOOLS_W, middle.height()));
            middle.min.x = tools.max.x + PANEL_GAP;
            self.region(ui, "tools", tools, drawings::tools_column);
        }
        if self.m.set.chart.watchlist.is_empty() {
            let w = watch::width(self, body.width());
            let column = Rect::from_min_max(pos2(middle.max.x - w, middle.min.y), middle.max);
            middle.max.x = column.min.x - PANEL_GAP;
            self.region(ui, "watch", column, watch::column);
        }
        for name in flow::panels(self).into_iter().rev() {
            let panel = Rect::from_min_max(pos2(middle.max.x - flow::panel_width(name), middle.min.y), middle.max);
            middle.max.x = panel.min.x - PANEL_GAP;
            self.region(ui, name, panel, |app, ui| flow::panel(app, ui, name));
        }
        if self.m.set.chart.watchlist == "bottom" {
            let h = (self.m.set.chart.watch_h as f32).min(middle.height() - CHART_MIN_H).max(WATCH_MIN_H);
            let h = if self.m.set.chart.watch_folded { rb_core::view::WATCH_FOLD_W } else { h };
            let band = Rect::from_min_max(pos2(middle.min.x, middle.max.y - h), middle.max);
            middle.max.y = band.min.y;
            self.region(ui, "watch-band", band, watch::band);
        }
        let bottom = Rect::from_min_max(pos2(middle.min.x, middle.max.y - BOTTOM_BAR_H), middle.max);
        middle.max.y = bottom.min.y;
        self.region(ui, "bottom-bar", bottom, bars::bottom_bar);
        self.charts(ui, middle);
    }

    /// The layout's charts, or the one maximized.
    fn charts(&mut self, ui: &mut Ui, area: Rect) {
        self.area = area;
        let k = theme::palette(ui.ctx());
        ui.painter().rect_filled(area, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, k.bg.to32());
        let (root, n) = layout_of(&self.m.set.layout);
        let n = n.min(self.m.cells().len());
        let ids = self.m.cell_ids();
        self.charts.cells.retain(|id, _| self.m.cell(*id).is_some());
        match self.m.maxed {
            Some(i) if i < n => chart::show(self, ui, ids[i], i, area.shrink(1.0)),
            _ => {
                self.m.maxed = None;
                self.split(ui, &root, area.shrink(1.0), &ids, n);
            }
        }
        // The active chart of several is framed.
        if n > 1
            && self.m.maxed.is_none()
            && let Some(c) = self.charts.cells.get(&self.m.active_id())
        {
            ui.painter().rect_stroke(c.rect, 0.0, egui::Stroke::new(1.0, k.accent.to32()), egui::StrokeKind::Inside);
        }
    }

    /// A part of the layout in `rect`, with the lines between its charts,
    /// which drag.
    fn split(&mut self, ui: &mut Ui, sp: &Split, rect: Rect, ids: &[CellId], n: usize) {
        if sp.kids.is_empty() {
            if sp.chart < n {
                chart::show(self, ui, ids[sp.chart], sp.chart, rect);
            }
            return;
        }
        let k = theme::palette(ui.ctx());
        let length = if sp.across { rect.width() } else { rect.height() };
        let room = length - (sp.kids.len() - 1) as f32 * SPLIT_GAP;
        let sizes = self.m.split_sizes(sp);
        let sum: f64 = sizes.iter().sum();
        let mut at = if sp.across { rect.min.x } else { rect.min.y };
        for (i, kid) in sp.kids.iter().enumerate() {
            if i > 0 {
                let line = if sp.across {
                    Rect::from_min_size(pos2(at, rect.min.y), vec2(SPLIT_GAP, rect.height()))
                } else {
                    Rect::from_min_size(pos2(rect.min.x, at), vec2(rect.width(), SPLIT_GAP))
                };
                at += SPLIT_GAP;
                let resp = ui.interact(line, ui.scope_id().with(("splitter", sp.node, i - 1)), egui::Sense::click_and_drag());
                let name = format!("splitter-{}-{}", sp.node, i - 1);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Splitter, true, &name));
                let cursor = if sp.across { egui::CursorIcon::ResizeColumn } else { egui::CursorIcon::ResizeRow };
                let resp = resp.on_hover_cursor(cursor);
                if resp.hovered() || resp.dragged() {
                    ui.painter().rect_filled(line, 0.0, k.accent.alpha(0.6).to32());
                } else {
                    let stroke = egui::Stroke::new(1.0 / ui.ctx().pixels_per_point(), k.line.to32());
                    if sp.across {
                        ui.painter().vline(line.center().x, line.y_range(), stroke);
                    } else {
                        ui.painter().hline(line.x_range(), line.center().y, stroke);
                    }
                }
                if resp.double_clicked() {
                    self.m.set_split(sp, None);
                    self.m.save();
                } else if resp.dragged() {
                    let d = resp.drag_delta();
                    self.m.drag_split(sp, i - 1, if sp.across { d.x } else { d.y }, room);
                }
                if resp.drag_stopped() {
                    self.m.save();
                }
            }
            let share = (sizes[i] / sum) as f32 * room;
            let part = if sp.across {
                Rect::from_min_size(pos2(at, rect.min.y), vec2(share, rect.height()))
            } else {
                Rect::from_min_size(pos2(rect.min.x, at), vec2(rect.width(), share))
            };
            at += share;
            self.split(ui, kid, part, ids, n);
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        watch::dialogs(self, ctx);
        bars::dialogs(self, ctx);
        indicators::dialogs(self, ctx);
        drawings::dialogs(self, ctx);
        tools::dialogs(self, ctx);
        sim::dialogs(self, ctx);
        flow::dialogs(self, ctx);
        company::show(self, ctx);
        settings_view::dialogs(self, ctx);
    }

    /// The window's keys (keys.go).
    fn keys(&mut self, ctx: &egui::Context) {
        let pressed = |m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
        // The key that opened the company window closes it.
        if self.company.open && pressed(Modifiers::ALT, Key::F) {
            company::toggle(self, ctx);
            return;
        }
        if ctx.egui_wants_keyboard_input() || self.modal_open() {
            return;
        }
        let zoom = if pressed(Modifiers::COMMAND, Key::Equals) || pressed(Modifiers::COMMAND, Key::Plus) {
            Some(1)
        } else if pressed(Modifiers::COMMAND, Key::Minus) {
            Some(-1)
        } else {
            pressed(Modifiers::COMMAND, Key::Num0).then_some(0)
        };
        if let Some(dir) = zoom {
            self.m.set.chart.zoom = zoomed(self.m.set.chart.zoom, dir);
            self.m.save();
            return;
        }
        for c in COMMANDS {
            let key = self.m.set.keys.get(c.id).map_or(c.def, String::as_str);
            if let Some((m, key)) = accelerator(key)
                && pressed(m, key)
            {
                self.command(c.cmd);
                return;
            }
        }
        if pressed(Modifiers::ALT, Key::F) {
            company::toggle(self, ctx);
            return;
        }
        if pressed(Modifiers::ALT, Key::R) {
            let id = self.m.active_id();
            self.m.on(id, chart::reset_view);
            return;
        }
        let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        for (i, key) in digits.into_iter().enumerate() {
            if pressed(Modifiers::COMMAND, key) {
                let n = self.m.tabs.len();
                self.m.show_tab(if i == 8 { n - 1 } else { i });
                return;
            }
        }
        sim::keys(self, ctx);
        drawings::keys(self, ctx);
        // Not from a drawing being drawn, selected or dragged.
        let c = self.m.active_cell();
        if c.draw.sel != 0 || c.draw.creating.is_some() || c.drag != rb_core::cell::DRAG_NONE {
            return;
        }
        if pressed(Modifiers::SHIFT, Key::Space) || pressed(Modifiers::NONE, Key::ArrowUp) {
            watch::step(self, -1);
        } else if pressed(Modifiers::NONE, Key::Space) || pressed(Modifiers::NONE, Key::ArrowDown) {
            watch::step(self, 1);
        }
        // A letter or 0 typed opens the search with it, a digit 1 to 9 the box
        // switching the bar size.
        let typed = ctx.input(|i| {
            if i.modifiers.command || i.modifiers.alt {
                return None;
            }
            i.events.iter().find_map(|e| match e {
                egui::Event::Text(s) if s.chars().all(|c| c.is_ascii_alphanumeric()) && !s.is_empty() => Some(s.clone()),
                _ => None,
            })
        });
        let Some(typed) = typed else { return };
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
        if typed.starts_with(|c: char| ('1'..='9').contains(&c)) {
            bars::open_interval_quick(self, &typed);
        } else {
            self.m.open_sym_search(&typed);
        }
    }

    fn command(&mut self, cmd: CmdId) {
        match cmd {
            CmdId::Search => self.m.open_sym_search(""),
            CmdId::NewTab => self.bars.tab_menu = true,
            CmdId::Alerts => tools::open_alerts(self, None),
            CmdId::OrderBook => flow::toggle_book(self),
            CmdId::Strategy => self.strategy.open = true,
            CmdId::Goto => self.m.goto.open = true,
            CmdId::Notes => self.m.open_notes(),
            CmdId::MarketMap => self.m.open_market_map(),
            CmdId::Tree => self.m.draw.tree_open = true,
            CmdId::Screener => self.m.open_screener(),
            CmdId::Watch => {
                let sym = self.m.active_cell().symbol.clone();
                if !sym.is_empty() {
                    watch::toggle(self, &sym);
                }
            }
        }
    }

    /// What the window is called.
    pub fn title(&self) -> String {
        let sym = &self.m.active_cell().symbol;
        if sym.is_empty() {
            return "Stork Market".into();
        }
        format!("{} · Stork Market", self.m.names(sym).0 + &self.m.after(sym))
    }
}

/// A key as settings.json has it, "Cmd+K" or "Alt+A"; `Cmd` is Ctrl but on
/// macOS.
fn accelerator(s: &str) -> Option<(Modifiers, Key)> {
    let mut mods = Modifiers::NONE;
    let mut key = None;
    for part in s.split('+') {
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "ctrl" | "cmdorctrl" => mods |= Modifiers::COMMAND,
            "alt" | "option" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            _ => key = Key::from_name(part),
        }
    }
    key.map(|k| (mods, k))
}
