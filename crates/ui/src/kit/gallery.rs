//! Every part of the kit on one window: what `rustbar` shows until the app
//! is there, and what `--example gallery` shows after.
//!
//! `--shots <dir>` saves `gallery-dark.png`, `gallery-light.png` and the
//! open menu, dialog and color picker to `<dir>` and exits; `--zoom 1.5`
//! draws at that scale, `--light` starts light.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{
    Align, Align2, Layout, Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2, ViewportCommand, pos2,
    vec2,
};

use super::color::Color;
use super::palette::{Palette, palette_for};
use super::theme::{self, SMALL, TAB_BAR_H, TEXT};
use super::widgets::badge::{Tone, badge, status};
use super::widgets::button::{Button, IconButton};
use super::widgets::checkbox::Checkbox;
use super::widgets::color_picker::ColorPicker;
use super::widgets::dialog::{Dialog, footer};
use super::widgets::field::{NumberField, TextField};
use super::widgets::list::List;
use super::widgets::menu::{self, MenuItem};
use super::widgets::reorder::{self, Axis};
use super::widgets::segmented::Segmented;
use super::widgets::select::Select;
use super::widgets::slider::Slider;
use super::widgets::splitter::Splitter;
use super::widgets::states::{EmptyState, skeleton_rows, spinner};
use super::widgets::table::{self, Column, Sort, Table};
use super::widgets::tabs::tabs;
use super::widgets::toast::{ToastKind, Toasts};
use super::widgets::tooltip::{popover, surface_frame};
use super::{icons, text, window};

const SYMBOLS: [(&str, f64, f64); 9] = [
    ("BTC/USDT", 80076.68, 1.24),
    ("ETH/USDT", 2318.55, -1.47),
    ("SOL/USDT", 101.06, 2.31),
    ("BNB/USDT", 740.24, -0.64),
    ("XRP/USDT", 1.2866, 0.85),
    ("DOGE/USDT", 0.07692, -0.25),
    ("AAPL", 241.11, 0.42),
    ("腾讯控股", 512.50, -0.19),
    ("贵州茅台", 1688.00, 1.11),
];

/// What the gallery's controls hold.
pub struct Gallery {
    pub dark: bool,
    pub checks: [bool; 3],
    pub interval: usize,
    pub page: usize,
    pub mode: usize,
    pub name: String,
    pub query: String,
    pub risk: f64,
    pub opacity: f64,
    pub color: Color,
    pub custom: Vec<Color>,
    pub sort: Option<Sort>,
    pub row: Option<usize>,
    pub item: Option<usize>,
    pub side: f32,
    pub order: Vec<&'static str>,
    pub toasts: Toasts,
    pub dialog: bool,
    pub pressed: String,
    options: Vec<String>,
    /// Ids the screenshot run clicks.
    marks: std::collections::HashMap<&'static str, egui::Id>,
}

impl Default for Gallery {
    fn default() -> Self {
        Gallery {
            dark: true,
            checks: [true, false, true],
            interval: 3,
            page: 0,
            mode: 0,
            name: String::new(),
            query: String::new(),
            risk: 1.0,
            opacity: 62.0,
            color: Color::hex(0x2962ff),
            custom: vec![Color::hex(0x7ad1ff), Color::hex(0xffd166)],
            sort: None,
            row: Some(0),
            item: Some(2),
            side: 150.0,
            order: vec!["Trend line", "Ray", "Rectangle", "Fib retracement"],
            toasts: Toasts::default(),
            dialog: false,
            pressed: String::new(),
            options: ["Regular", "Percent", "Logarithmic", "Indexed to 100"]
                .map(String::from)
                .to_vec(),
            marks: Default::default(),
        }
    }
}

impl Gallery {
    pub fn palette(&self) -> Palette {
        palette_for(self.dark)
    }

    /// Draws a frame of the whole window.
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        theme::apply(&ctx, &self.palette());
        let k = theme::palette(&ctx);
        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, k.strip.to32());
        ui.spacing_mut().item_spacing.y = 0.0;
        window::title_bar(ui, TAB_BAR_H, |ui| self.title(ui));
        ui.spacing_mut().item_spacing.y = 6.0;

        let body = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(body, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, k.bg.to32());
        let mut page = ui.new_child(UiBuilder::new().max_rect(body.shrink2(vec2(2.0, 0.0))));
        ScrollArea::vertical()
            .id_salt("gallery")
            .auto_shrink([false, false])
            .show(&mut page, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| self.columns(ui));
            });

        if self.dialog {
            self.settings_dialog(&ctx);
        }
        self.toasts.show(&ctx);
        window::resize_borders(&ctx);
        window::border(&ctx);
    }

    fn title(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        let (mark, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
        icons::CANDLE.paint(ui.painter(), mark, k.accent);
        ui.label(text::rich("RustBar", TEXT, 700, k.text));
        ui.label(text::rich("Kit gallery", SMALL, 400, k.muted));
        ui.add_space(12.0);
        let light = IconButton::new(icons::LOOK, "Light theme").on(!self.dark);
        if ui.add(light).clicked() {
            self.dark = !self.dark;
        }
        ui.add(IconButton::new(icons::UNDO, "Undo").muted());
        ui.add_enabled(false, IconButton::new(icons::REDO, "Redo").muted());
        ui.add(IconButton::new(icons::CAMERA, "Snapshot").muted());
    }

    fn columns(&mut self, ui: &mut Ui) {
        let gap = 28.0;
        let width = ui.available_width();
        let count = if width >= 1000.0 { 3 } else { 2 };
        let each = (width - gap * (count - 1) as f32) / count as f32;
        let origin = ui.cursor().min;
        let mut bottom = origin.y;
        for column in 0..count {
            let at = pos2(origin.x + column as f32 * (each + gap), origin.y);
            let rect = Rect::from_min_size(at, vec2(each, 100_000.0));
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(rect)
                    .id_salt(("column", column))
                    .layout(Layout::top_down(Align::Min)),
            );
            child.set_width(each);
            match column {
                0 => {
                    self.type_section(&mut child);
                    self.button_section(&mut child);
                    self.form_section(&mut child);
                }
                1 => {
                    self.table_section(&mut child);
                    self.list_section(&mut child);
                    if count == 2 {
                        self.menu_section(&mut child);
                    }
                    self.state_section(&mut child);
                }
                _ => {
                    self.menu_section(&mut child);
                    self.panel_section(&mut child);
                }
            }
            bottom = bottom.max(child.min_rect().bottom());
        }
        ui.allocate_rect(
            Rect::from_min_max(origin, pos2(origin.x + width, bottom)),
            Sense::hover(),
        );
        ui.add_space(18.0);
        self.icon_section(ui);
    }

    fn type_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Type");
        for (weight, name) in [
            (400, "Regular"),
            (500, "Medium"),
            (600, "Semibold"),
            (700, "Bold"),
        ] {
            ui.horizontal(|ui| {
                ui.label(text::rich(
                    format!("{name} · 价格 行情"),
                    14.0,
                    weight,
                    k.text,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(text::rich("1,111,117.10", 14.0, weight, k.up));
                });
            });
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(text::rich("8,048,096.88", 14.0, weight, k.down));
                });
            });
        }
    }

    fn button_section(&mut self, ui: &mut Ui) {
        heading(ui, "Buttons");
        ui.horizontal_wrapped(|ui| {
            if ui.add(Button::new("OK").primary().min_width(56.0)).clicked() {
                self.pressed = "OK".into();
            }
            if ui.add(Button::new("Cancel")).clicked() {
                self.pressed = "Cancel".into();
            }
            ui.add(Button::new("Delete").danger());
            ui.add(Button::new("Indicators").ghost().icon(icons::FX));
            ui.add(Button::new("Replay").ghost().icon(icons::REPLAY).selected(true));
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(false, Button::new("Disabled").primary());
            ui.add_enabled(false, Button::new("Disabled too"));
            ui.add(Button::new("Open folder").icon(icons::SAVE));
            let more = ui.add(Button::new("More").chevron());
            popover(&more, "More", 180.0, |ui| {
                ui.label(text::rich(
                    "A popover: closes on Esc or a click outside.",
                    SMALL,
                    400,
                    theme::palette(ui.ctx()).muted,
                ));
                ui.add(Button::new("Inside"));
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add(IconButton::new(icons::CURSOR, "Cursor").on(true).size(34.0).icon_size(24.0));
            ui.add(IconButton::new(icons::TOOL_TREND, "Trend line").size(34.0).icon_size(24.0));
            ui.add(IconButton::new(icons::TOOL_FIB, "Fib").size(34.0).icon_size(24.0));
            ui.add_space(8.0);
            ui.add(IconButton::new(icons::LOCK, "Lock").muted());
            ui.add(IconButton::new(icons::EYE, "Show").muted());
            ui.add(IconButton::new(icons::TRASH, "Delete drawing").muted());
            ui.add_enabled(false, IconButton::new(icons::COPY, "Copy").muted());
        });
    }

    fn form_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Controls");
        ui.horizontal(|ui| {
            ui.add(Checkbox::new(&mut self.checks[0], "Countdown to bar close"));
            ui.add(Checkbox::new(&mut self.checks[1], "Day lines"));
        });
        ui.horizontal(|ui| {
            ui.add(Checkbox::new(&mut self.checks[2], "开盘价线"));
            let mut on = true;
            ui.add_enabled(false, Checkbox::new(&mut on, "Disabled"));
        });
        Segmented::new(
            &mut self.interval,
            &["1m", "5m", "15m", "1h", "4h", "1D", "1W"],
            "Interval",
        )
        .show(ui);
        tabs(ui, &mut self.page, &["Inputs", "Style", "Visibility"]);
        row(ui, "Scale mode", |ui| {
            ui.add(Select::new(&mut self.mode, &self.options, "Scale mode").width(180.0));
        });
        row(ui, "Name", |ui| {
            TextField::new(&mut self.name, "Name")
                .hint("Type a name, 中文也行")
                .width(180.0)
                .show(ui);
        });
        row(ui, "Risk %", |ui| {
            ui.add(
                NumberField::new(&mut self.risk, "Risk %")
                    .step(0.5)
                    .range(0.0..=100.0)
                    .decimals(1)
                    .width(90.0),
            );
        });
        row(ui, "Opacity", |ui| {
            ui.add(
                Slider::new(&mut self.opacity, 0.0..=100.0, "Opacity")
                    .step(1.0)
                    .width(150.0),
            );
            ui.label(text::rich(format!("{}%", self.opacity), SMALL, 400, k.muted));
        });
        row(ui, "Color", |ui| {
            let well = ColorPicker::new(&mut self.color, "Color")
                .custom(&mut self.custom)
                .show(ui);
            self.marks.insert("picker", well.id);
            ui.label(text::rich(self.color.to_hex(), SMALL, 400, k.muted));
        });
        ui.add_space(4.0);
        TextField::search(&mut self.query, "Search")
            .hint("Symbol or name: PEPE, NQ, NVDA")
            .width(ui.available_width())
            .show(ui);
    }

    fn table_section(&mut self, ui: &mut Ui) {
        heading(ui, "Sortable table");
        let columns = [
            Column::new("Watchlist", 110.0).grow(1.0).sortable(),
            Column::new("Last price", 90.0).right().sortable(),
            Column::new("Change %", 80.0).right().sortable(),
        ];
        let mut rows = SYMBOLS.to_vec();
        if let Some(sort) = self.sort {
            rows.sort_by(|a, b| {
                let order = match sort.column {
                    0 => a.0.cmp(b.0),
                    1 => a.1.total_cmp(&b.1),
                    _ => a.2.total_cmp(&b.2),
                };
                if sort.descending { order.reverse() } else { order }
            });
        }
        let k = theme::palette(ui.ctx());
        let out = Table::new("symbols", "Watchlist", &columns)
            .sort(&mut self.sort)
            .selected(&mut self.row)
            .row_height(30.0)
            .max_height(30.0 * 7.0)
            .shrink()
            .show(
                ui,
                rows.len(),
                |i| rows[i].0.to_owned(),
                |ui, i, column, _| {
                    let (name, price, change) = rows[i];
                    let ink = k.move_color(change);
                    match column {
                        0 => table::cell(ui, name, 600, k.text),
                        1 => table::cell(ui, &format!("{price}"), 500, k.text),
                        _ => table::cell(ui, &format!("{change:+.2}%"), 500, ink),
                    };
                },
            );
        for (_, response) in &out.list.rows {
            menu::context_menu(response, |ui| {
                ui.add(MenuItem::new("Add alert").icon(icons::BELL));
                ui.add(MenuItem::new("Remove").icon(icons::TRASH).danger());
            });
        }
    }

    fn list_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Virtualised list, 100,000 rows");
        List::new("big", "Bars", 24.0)
            .selected(&mut self.item)
            .max_height(120.0)
            .show(
                ui,
                100_000,
                |i| format!("Bar {i}"),
                |ui, i, state| {
                    ui.add_space(8.0);
                    let weight = if state.selected { 600 } else { 400 };
                    ui.label(text::rich(format!("Bar {i}"), TEXT, weight, k.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(12.0);
                        ui.label(text::rich(
                            format!("{:.2}", 80_000.0 + (i as f64 * 7.31) % 900.0),
                            SMALL,
                            400,
                            k.muted,
                        ));
                    });
                },
            );
    }

    fn state_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Badges and states");
        ui.horizontal_wrapped(|ui| {
            badge(ui, "8", Tone::Neutral);
            badge(ui, "1 added", Tone::Soft(k.accent));
            badge(ui, "D", Tone::Soft(k.amber));
            badge(ui, "LIVE", Tone::Solid(k.down));
            status(ui, "Live", k.up);
            spinner(ui, 18.0);
        });
        skeleton_rows(ui, 3, 22.0);
        if EmptyState::new("Nothing found for “zzz”")
            .hint("Try a symbol, a name or its pinyin.")
            .icon(icons::SEARCH)
            .action("Retry")
            .show(ui)
            .is_some()
        {
            self.toasts
                .push(ToastKind::Info, "", "Asked again, still nothing.");
        }
    }

    fn menu_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Menu");
        ui.horizontal(|ui| {
            let button = ui.add(Button::new("Open menu").chevron());
            self.marks.insert("menu", button.id);
            menu::menu(&button, "Chart menu", |ui| self.chart_menu(ui, false));
            let area = ui.add(Button::new("Right-click me"));
            menu::context_menu(&area, |ui| self.chart_menu(ui, false));
        });
        surface_frame(ui.ctx(), 6).show(ui, |ui| {
            ui.set_width(232.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                self.chart_menu(ui, true);
            });
        });
        ui.horizontal(|ui| {
            if ui.add(Button::new("Dialog…")).clicked() {
                self.dialog = true;
            }
            if ui.add(Button::new("Toast")).clicked() {
                self.sample_toasts();
            }
        });
        if !self.pressed.is_empty() {
            ui.label(text::rich(
                format!("Pressed: {}", self.pressed),
                SMALL,
                400,
                k.muted,
            ));
        }
    }

    /// `preview` draws it in the page, where nothing closes.
    fn chart_menu(&mut self, ui: &mut Ui, preview: bool) {
        let item = |label: &str| {
            let item = MenuItem::new(label);
            if preview { item.keep_open() } else { item }
        };
        menu::header(ui, "Chart");
        if ui
            .add(item("Reset chart").icon(icons::RESET).shortcut("Alt+R"))
            .clicked()
        {
            self.pressed = "Reset chart".into();
        }
        ui.add(item("Copy price").icon(icons::COPY).shortcut("Ctrl+C"));
        ui.add(item("Magnet").checked(self.checks[0]));
        ui.add(item("Day lines").checked(self.checks[1]));
        menu::separator(ui);
        menu::submenu(ui, "Interval", Some(icons::CANDLE), |ui| {
            for name in ["1 minute", "1 hour", "1 day"] {
                if ui.add(MenuItem::new(name)).clicked() {
                    self.pressed = name.into();
                }
            }
        });
        ui.add_enabled(false, item("Paste").shortcut("Ctrl+V"));
        menu::separator(ui);
        ui.add(item("Remove all drawings").icon(icons::TRASH).danger());
    }

    fn panel_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, "Splitter and drag to reorder");
        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::hover());
        let max = area.width() - 100.0;
        self.side = self.side.min(max);
        let left = Rect::from_min_size(area.min, vec2(self.side, area.height()));
        let strip = Rect::from_min_size(left.right_top(), vec2(theme::PANEL_GAP, area.height()));
        let right = Rect::from_min_max(strip.right_top(), area.max);
        ui.painter().rect_filled(area, 8.0, k.strip.to32());
        for (rect, words) in [(left, "Drag the gap"), (right, "Arrows too")] {
            ui.painter().rect_filled(rect, 8.0, k.field.to32());
            text::paint(
                ui.painter(),
                rect.center(),
                Align2::CENTER_CENTER,
                words,
                SMALL,
                400,
                k.muted,
            );
        }
        Splitter::columns(&mut self.side, 80.0..=max.max(80.0), "Panel width").show_at(ui, strip);
        ui.add_space(6.0);
        let mut items = Vec::new();
        for name in &self.order {
            let (rect, response) = ui.allocate_exact_size(
                vec2(ui.available_width(), 28.0),
                Sense::click_and_drag(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, name)
            });
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(rect, 4.0, k.hover.to32());
            }
            icons::GRIP.paint(
                ui.painter(),
                Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(16.0)),
                k.muted,
            );
            text::paint(
                ui.painter(),
                pos2(rect.left() + 28.0, rect.center().y),
                Align2::LEFT_CENTER,
                *name,
                TEXT,
                400,
                k.text,
            );
            items.push(response.on_hover_cursor(egui::CursorIcon::Grab));
        }
        let id = ui.scope_id().with("order");
        if let Some((from, to)) = reorder::reorder(ui, id, Axis::Column, &items) {
            reorder::apply(&mut self.order, from, to);
        }
    }

    fn icon_section(&mut self, ui: &mut Ui) {
        let k = theme::palette(ui.ctx());
        heading(ui, format!("{} icons", icons::ALL.len()).as_str());
        ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
        ui.horizontal_wrapped(|ui| {
            for (name, icon) in icons::ALL {
                super::svg::icon(ui, icon, 16.0, k.text).on_hover_text(*name);
            }
        });
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            for (name, icon) in icons::ALL {
                super::svg::icon(ui, &icon.fine(), 24.0, k.text).on_hover_text(*name);
            }
        });
    }

    pub fn sample_toasts(&mut self) {
        self.toasts.push(
            ToastKind::Warning,
            "BTC/USDT crossed 80,000",
            "Alert · 1h · Binance",
        );
        self.toasts
            .push(ToastKind::Success, "", "Copied the chart to the clipboard.");
    }

    fn settings_dialog(&mut self, ctx: &egui::Context) {
        let out = Dialog::new("settings", "Settings").width(460.0).show(ctx, |ui| {
            row(ui, "Scale mode", |ui| {
                ui.add(Select::new(&mut self.mode, &self.options, "Scale mode in dialog").width(220.0));
            });
            row(ui, "Title", |ui| {
                TextField::new(&mut self.name, "Title")
                    .hint("Optional")
                    .width(220.0)
                    .autofocus()
                    .show(ui);
            });
            row(ui, "Price labels", |ui| {
                ui.add(Checkbox::new(&mut self.checks[0], "No overlapping labels"));
            });
            let mut done = false;
            footer(
                ui,
                |ui| {
                    ui.add(Button::new("Reset to defaults"));
                },
                |ui| {
                    done |= ui.add(Button::new("Apply").primary().min_width(56.0)).clicked();
                    done |= ui.add(Button::new("Close dialog")).clicked();
                },
            );
            done
        });
        if out.close || out.inner {
            self.dialog = false;
        }
    }
}

fn heading(ui: &mut Ui, title: &str) {
    let k = theme::palette(ui.ctx());
    ui.add_space(8.0);
    ui.label(text::rich(title, SMALL, 600, k.muted));
    ui.add_space(2.0);
}

/// A label and its control, as a settings page's rows.
fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    let k = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(110.0, 28.0), Sense::hover());
        text::paint(
            ui.painter(),
            rect.left_center(),
            Align2::LEFT_CENTER,
            label,
            TEXT,
            400,
            k.text,
        );
        control(ui);
    });
}

/// What the gallery's screenshots are of, in turn.
const SHOTS: [(&str, bool, &str); 6] = [
    ("gallery-dark", true, ""),
    ("gallery-light", false, ""),
    ("gallery-menu-dark", true, "menu"),
    ("gallery-dialog-light", false, "dialog"),
    ("gallery-picker-dark", true, "picker"),
    ("gallery-scrolled-dark", true, "scrolled"),
];

struct Shooting {
    dir: PathBuf,
    at: usize,
    /// Frames drawn of this shot.
    frames: u32,
    asked: bool,
    saved: Arc<AtomicBool>,
}

/// The gallery as a window of its own.
struct App {
    gallery: Gallery,
    shooting: Option<Shooting>,
    zoom: f32,
}

fn save_png(path: &Path, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let [w, h] = image.resolution();
    let mut encoder = png::Encoder::new(file, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|p| [p.r(), p.g(), p.b()])
        .collect();
    encoder.write_header()?.write_image_data(&data)?;
    Ok(())
}

impl App {
    /// Puts the gallery in the state of the next shot, asks for it, and
    /// closes the window after the last.
    fn shoot(&mut self, ui: &mut Ui) {
        let Some(shot) = &mut self.shooting else {
            return;
        };
        let ctx = ui.ctx().clone();
        ctx.request_repaint();
        if shot.saved.swap(false, Ordering::SeqCst) {
            shot.at += 1;
            shot.frames = 0;
            shot.asked = false;
            self.gallery.dialog = false;
            egui::Popup::close_all(&ctx);
        }
        let Some(&(name, dark, scene)) = SHOTS.get(shot.at) else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        self.gallery.dark = dark;
        shot.frames += 1;
        if shot.frames == 3 {
            match scene {
                "dialog" => self.gallery.dialog = true,
                "menu" => self.gallery.sample_toasts(),
                _ => {}
            }
        }
        if !shot.asked && shot.frames > 40 {
            shot.asked = true;
            let path = shot.dir.join(format!("{name}.png"));
            let saved = shot.saved.clone();
            let waker = ctx.clone();
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                move |image| {
                    match save_png(&path, &image) {
                        Ok(()) => println!("saved {}", path.display()),
                        Err(e) => eprintln!("{}: {e}", path.display()),
                    }
                    saved.store(true, Ordering::SeqCst);
                    waker.request_repaint();
                },
            )));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if ui.ctx().zoom_factor() != self.zoom {
            ui.ctx().set_zoom_factor(self.zoom);
        }
        self.shoot(ui);
        self.gallery.ui(ui);
    }

    /// Scripted clicks of the screenshot run go in before the frame does.
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(shot) = &self.shooting else {
            return;
        };
        let Some(&(_, _, scene)) = SHOTS.get(shot.at) else {
            return;
        };
        let size = ctx.content_rect().size();
        match (scene, shot.frames) {
            ("menu" | "picker", 4) => {
                if let Some(id) = self.gallery.marks.get(scene) {
                    press(input, *id);
                }
            }
            ("scrolled", 4) => {
                input
                    .events
                    .push(egui::Event::PointerMoved(pos2(size.x / 2.0, size.y / 2.0)));
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Page,
                    delta: vec2(0.0, -20.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                });
            }
            _ => {}
        }
    }
}

/// A click on the widget `id`, by AccessKit's own way in.
fn press(input: &mut egui::RawInput, id: egui::Id) {
    input.events.push(egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: id.accesskit_id(),
            data: None,
        },
    ));
}

/// Opens the gallery's window. `args` are the command line's.
pub fn run(args: impl Iterator<Item = String>) -> eframe::Result {
    let mut gallery = Gallery::default();
    let mut shooting = None;
    let mut zoom = 1.0;
    let mut size = [1280.0, 860.0];
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--light" => gallery.dark = false,
            "--zoom" => zoom = args.next().and_then(|v| v.parse().ok()).unwrap_or(1.0),
            "--size" => {
                if let Some((w, h)) = args.next().as_deref().and_then(|v| v.split_once('x'))
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                {
                    size = [w, h];
                }
            }
            "--shots" => {
                shooting = args.next().map(|dir| Shooting {
                    dir: dir.into(),
                    at: 0,
                    frames: 0,
                    asked: false,
                    saved: Arc::default(),
                });
            }
            other => eprintln!("unknown argument {other}"),
        }
    }
    let options = eframe::NativeOptions {
        viewport: window::viewport("RustBar", size),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "RustBar",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx, &gallery.palette());
            window::install_snap_layouts(cc, &cc.egui_ctx);
            Ok(Box::new(App {
                gallery,
                shooting,
                zoom,
            }))
        }),
    )
}
