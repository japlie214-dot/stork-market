//! drawing_dialog.go: a drawing's settings, after TradingView's: its style, its
//! text, where its points are, and on which bar sizes it shows. What changes
//! shows at once; 确认 keeps it as one step to undo, 取消, Escape or a click
//! beside the dialog puts it back.

use egui::{Color32, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use rb_core::{
    Model,
    chart::{format_price, intervals_with},
    drawing::{Drawing, star_tool_of},
    drawing_dialog::{TIME_LAYOUT, draw_tabs, point_names},
    drawing_style::*,
    position::{account, is_position, position_size, qty_text, risk_money},
    style::{HexColor, opt},
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Checkbox, Dialog, MenuItem, NumberField, Select, TextField, footer, tabs};

use super::{color_control, color_well, set_drawing};
use crate::app::App;

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.add_sized(vec2(90.0, 28.0), egui::Label::new(t(label)));
        add(ui);
    });
}

/// A check box reading `label`, named `name`.
fn check(ui: &mut Ui, label: &str, name: &str, v: &mut bool) {
    ui.add(Checkbox::new(v, t(label)).name(t(name)));
}

/// A check box for a switch whose default is `def`.
fn tri_check(ui: &mut Ui, name: &str, v: &mut Tri, def: bool) {
    let was = v.on(def);
    let mut on = was;
    check(ui, name, name, &mut on);
    if on != was {
        *v = Tri::of(on);
    }
}

/// A drop-down of choices keyed by `keys`, showing `now`; what was picked.
pub(super) fn choice(ui: &mut Ui, name: String, keys: &[&str], labels: Vec<String>, now: &str, width: f32) -> Option<usize> {
    let mut at = keys.iter().position(|k| *k == now).unwrap_or(usize::MAX);
    ui.add(Select::new(&mut at, &labels, name).width(width)).changed().then_some(at)
}

fn choices(ui: &mut Ui, name: &str, opts: &[rb_core::style::Choice], now: &str, width: f32) -> Option<String> {
    let keys: Vec<&str> = opts.iter().map(|o| o.key).collect();
    let labels = opts.iter().map(|o| t(o.label)).collect();
    choice(ui, t(name), &keys, labels, now, width).map(|i| keys[i].to_string())
}

pub(super) const TEXT_SIZES: [&str; 6] = ["12", "14", "16", "20", "24", "32"];
pub(super) const ARROW_SIZES: [&str; 5] = ["12", "18", "24", "32", "40"];

pub(super) fn sizes(ui: &mut Ui, name: &str, keys: &[&str], now: f64, width: f32) -> Option<f64> {
    let now = rb_lang::go::format_float(now, 'f', -1);
    let labels = keys.iter().map(|k| k.to_string()).collect();
    choice(ui, t(name), keys, labels, &now, width).and_then(|i| keys[i].parse().ok())
}

fn well(ui: &mut Ui, name: &str, now: &mut HexColor) {
    if let Some(c) = color_control(ui, t(name), *now) {
        *now = c;
    }
}

/// A well showing the up (or down) color while none is set.
fn side_well(ui: &mut Ui, name: &str, now: &mut HexColor, up: bool) {
    let hex = if up { rb_core::indicator::BAR_UP } else { rb_core::indicator::BAR_DOWN };
    let def = super::kit_color(HexColor::parse(hex).unwrap_or_default());
    if let Some(c) = color_well(ui, t(name), *now, def, false) {
        *now = c;
    }
}

/// The end of a path's line as `arrow` draws it, at the left when `start`.
fn endpoint_glyph(p: &egui::Painter, r: Rect, color: Color32, arrow: bool, start: bool) {
    let (x, y, dir) = if start { (r.min.x + 3.0, r.center().y, 1.0) } else { (r.max.x - 3.0, r.center().y, -1.0) };
    let line = Stroke::new(1.0, color);
    if arrow {
        p.line_segment([pos2(r.min.x + 3.0, y), pos2(r.max.x - 3.0, y)], line);
        for side in [-4.0, 4.0] {
            p.line_segment([pos2(x + dir * 5.0, y + side), pos2(x, y)], line);
        }
    } else {
        p.line_segment([pos2(x + dir * 2.0, y), pos2(x + dir * (r.width() - 6.0), y)], line);
        p.circle_stroke(pos2(x, y), 2.0, line);
    }
}

/// A well showing how one end of a path looks, opening the two choices. The
/// end's new look, once one is picked.
pub(super) fn endpoint(ui: &mut Ui, name: &str, start: bool, now: bool) -> Option<bool> {
    let (r, resp) = ui.allocate_exact_size(vec2(44.0, 28.0), Sense::click());
    let label = t(name);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, label.clone()));
    let color = ui.visuals().text_color();
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, ui.visuals().widgets.hovered.bg_fill);
    }
    endpoint_glyph(ui.painter(), Rect::from_center_size(r.center(), vec2(28.0, 16.0)), color, now, start);
    let resp = resp.on_hover_text(t(name));
    let mut picked = None;
    egui::Popup::menu(&resp).show(|ui| {
        for arrow in [false, true] {
            ui.horizontal(|ui| {
                let (g, _) = ui.allocate_exact_size(vec2(28.0, 16.0), Sense::hover());
                endpoint_glyph(ui.painter(), g, color, arrow, start);
                if ui.add(MenuItem::new(t(if arrow { "箭头" } else { "普通|端点" })).checked(now == arrow)).clicked() {
                    picked = Some(arrow);
                }
            });
        }
    });
    picked.filter(|&p| p != now)
}

fn widths(ui: &mut Ui, d: &mut Drawing) {
    for n in 1..=4 {
        let name = tf!("线宽 %g", f64::from(n));
        if ui.add(Button::new(format!("{n}px")).name(name).selected(line_width(d) as i32 == n)).clicked() {
            d.width = f64::from(n);
        }
    }
}

fn line_row(ui: &mut Ui, label: &str, d: &mut Drawing) {
    row(ui, label, |ui| {
        if let Some(c) = color_control(ui, tf!("%s颜色", t(label)), d.color) {
            d.color = c;
        }
        widths(ui, d);
        if let Some(v) = choices(ui, "线型", &LINE_STYLES, &d.style.to_string(), 96.0) {
            d.style = v.parse().unwrap_or_default();
        }
    });
}

fn style_page(ui: &mut Ui, d: &mut Drawing) {
    match d.kind.as_str() {
        k if is_arrow(k) => {
            row(ui, "颜色", |ui| well(ui, "箭头颜色", &mut d.color));
            row(ui, "大小", |ui| {
                if let Some(v) = sizes(ui, "箭头大小", &ARROW_SIZES, arrow_size(d), 96.0) {
                    d.size = v;
                }
            });
            return;
        }
        "callout" => row(ui, "边框", |ui| well(ui, "边框颜色", &mut d.color)),
        "range" => {
            row(ui, "颜色", |ui| {
                side_well(ui, "上涨颜色", &mut d.color, true);
                side_well(ui, "下跌颜色", &mut d.color2, false);
            });
            row(ui, "箭头", |ui| widths(ui, d));
            tri_check(ui, "背景", &mut d.back, true);
            tri_check(ui, "显示读数（涨跌、K线数、时长）", &mut d.stats, true);
            row(ui, "读数字号", |ui| {
                if let Some(v) = sizes(ui, "读数字号", &TEXT_SIZES, if d.size > 0.0 { d.size } else { 12.0 }, 96.0) {
                    d.size = v;
                }
            });
            return;
        }
        k if is_position(k) => return position_page(ui, d),
        k if has_levels(k) => {
            if k == "fib" {
                tri_check(ui, "趋势线（两点之间的虚线）", &mut d.trend, true);
            }
            line_row(ui, "档位线", d);
        }
        _ => line_row(ui, "线条", d),
    }
    if d.kind == "path" {
        row(ui, "端点", |ui| {
            for (name, value, def, start) in [("起点", &mut d.start_head, false, true), ("终点", &mut d.end_head, true, false)] {
                if let Some(on) = endpoint(ui, name, start, value.on(def)) {
                    *value = Tri::of(on);
                }
            }
        });
    }
    if d.kind == "avwap" {
        row(ui, "标准差带", |ui| {
            if let Some(v) = choices(ui, "标准差倍数", &AVWAP_BANDS, &rb_lang::go::format_float(d.band_mult, 'f', -1), 104.0) {
                d.band_mult = v.parse().unwrap_or_default();
            }
            well(ui, "标准差带颜色", &mut d.color2);
        });
    }
    if has_extend(&d.kind) {
        row(ui, "延伸", |ui| {
            check(ui, "向左", "向左延伸", &mut d.ext_l);
            if d.kind == "ray" {
                ui.add_enabled_ui(false, |ui| check(ui, "向右", "向右延伸", &mut true));
            } else {
                check(ui, "向右", "向右延伸", &mut d.ext_r);
            }
        });
    }
    if has_back(&d.kind) {
        ui.horizontal(|ui| {
            let was = back_on(d);
            let mut on = was;
            check(ui, "背景", "背景", &mut on);
            if on != was {
                d.back = Tri::of(on);
            }
            if matches!(d.kind.as_str(), "fib" | "fib_channel" | "avwap") {
                let now = if d.opacity > 0.0 { d.opacity.min(1.0) } else { 0.1 };
                if let Some(v) = choices(ui, "背景不透明度", &OPACITIES, &rb_lang::go::format_float(now as f32 as f64, 'f', -1), 96.0) {
                    d.opacity = v.parse().unwrap_or_default();
                }
            } else {
                well(ui, "背景颜色", &mut d.fill);
            }
        });
    }
    if has_mid(&d.kind) {
        let def = d.kind == "channel";
        tri_check(ui, "中线", &mut d.mid, def);
    }
    if has_labels(&d.kind) {
        let name = match d.kind.as_str() {
            "hline" | "hray" | "avwap" => "价格标签（价格轴上）",
            "vline" => "时间标签（时间轴上）",
            _ => "坐标轴标签（各点的价格和时间）",
        };
        let def = labels_on(&Drawing { kind: d.kind.clone(), ..Default::default() });
        tri_check(ui, name, &mut d.labels, def);
    }
    if matches!(d.kind.as_str(), "trend" | "ray") {
        tri_check(ui, "显示统计（涨跌、K线数、时长、角度）", &mut d.stats, false);
    }
    if has_levels(&d.kind) {
        fib_settings(ui, d);
    }
}

/// A position's colors, account and risk, and the size they give.
fn position_page(ui: &mut Ui, d: &mut Drawing) {
    row(ui, "颜色", |ui| {
        side_well(ui, "止盈颜色", &mut d.color, true);
        side_well(ui, "止损颜色", &mut d.color2, false);
    });
    row(ui, "账户金额", |ui| {
        let mut v = account(d);
        if ui.add(NumberField::new(&mut v, t("账户金额")).step(100.0).range(1.0..=1e12).width(170.0)).changed() {
            d.account = v;
        }
    });
    row(ui, "风险", |ui| {
        let (step, hi) = if d.risk_amt { (10.0, 1e12) } else { (0.5, 100.0) };
        let mut v = d.risk;
        if ui.add(NumberField::new(&mut v, t("风险")).step(step).range(0.01..=hi).width(130.0)).changed() {
            d.risk = v;
        }
        let now = if d.risk_amt { "amt" } else { "pct" };
        if let Some(i) = choice(ui, t("风险单位"), &["pct", "amt"], vec![t("账户的 %"), t("金额")], now, 160.0)
            && (i == 1) != d.risk_amt
        {
            let money = risk_money(d);
            d.risk_amt = i == 1;
            d.risk = if d.risk_amt { money } else { money / account(d) * 100.0 };
        }
    });
    if let Some(q) = position_size(d) {
        row(ui, "数量", |ui| {
            ui.label(qty_text(q));
        });
    }
    tri_check(ui, "显示读数（价格、涨跌、盈亏、盈亏比）", &mut d.stats, true);
}

/// A retracement's, a Fibonacci channel's and a Gann box's: their levels, how
/// they read, and which way they run.
fn fib_settings(ui: &mut Ui, d: &mut Drawing) {
    check(ui, "反转（0 和 1 对调）", "反转（0 和 1 对调）", &mut d.reverse);
    tri_check(ui, "显示价格", &mut d.stats, true);
    row(ui, "档位文字", |ui| {
        if let Some(v) = choices(ui, "档位文字", &LEVEL_TEXTS, &d.level_text.to_string(), 110.0) {
            d.level_text = v.parse().unwrap_or_default();
        }
        if let Some(v) = choices(ui, "标签位置", &LABEL_SIDES, &d.label_side.to_string(), 96.0) {
            d.label_side = v.parse().unwrap_or_default();
        }
        if let Some(v) = sizes(ui, "标签字号", &["10", "11", "12", "14", "16"], fib_size(d), 80.0) {
            d.size = v;
        }
    });
    check(ui, "各档位都用线条的颜色", "各档位都用线条的颜色", &mut d.one_color);
    if d.kind == "gann_box" {
        tri_check(ui, "价格水平（横线和价格）", &mut d.price_levels, true);
        tri_check(ui, "时间水平（竖线和时间）", &mut d.time_levels, true);
        tri_check(ui, "对角线", &mut d.diagonals, true);
    }
    ui.strong(t("档位"));
    let half = d.levels.len().div_ceil(2);
    let (one_color, color) = (d.one_color, d.color);
    let mut gone = None;
    ui.columns(2, |cols| {
        for (col, ui) in cols.iter_mut().enumerate() {
            for (i, lv) in d.levels.iter_mut().enumerate().skip(col * half).take(half) {
                let name = tf!("档位 %d", i + 1);
                ui.horizontal(|ui| {
                    let mut on = !lv.off;
                    ui.add(Checkbox::new(&mut on, "").name(tf!("%s 显示", name)));
                    lv.off = !on;
                    ui.add(NumberField::new(&mut lv.v, tf!("%s 数值", name)).step(0.001).range(-100.0..=100.0).width(70.0).no_buttons());
                    if !one_color && let Some(c) = color_control(ui, tf!("%s 颜色", name), if lv.c.is_set() { lv.c } else { color }) {
                        lv.c = c;
                    }
                    if ui.add(Button::new("×").name(tf!("%s 删除", name)).ghost()).clicked() {
                        gone = Some(i);
                    }
                });
            }
        }
    });
    if let Some(i) = gone {
        d.levels.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.add(Button::new(t("添加档位"))).clicked() {
            let next = d.levels.iter().fold(1.0, |n, l| rb_lang::go::max(n, l.v + 0.5));
            d.levels.push(FibLevel { v: next, c: HexColor::parse("#787b86").unwrap_or_default(), ..Default::default() });
        }
        if ui.add(Button::new(t("恢复默认档位")).tooltip(t("TradingView 的档位和颜色"))).clicked() {
            (d.levels, d.one_color) = (builtin_drawing(&d.kind).levels, false);
        }
    });
}

/// A drop-down for the `text_h` or `text_v` kept as a number.
fn place(ui: &mut Ui, name: &str, opts: &[rb_core::style::Choice], v: &mut i64, now: i64) {
    if let Some(s) = choices(ui, name, opts, &now.to_string(), 120.0) {
        *v = s.parse().unwrap_or_default();
    }
}

fn text_page(ui: &mut Ui, d: &mut Drawing) {
    let arrow = is_arrow(&d.kind);
    let hint = t(if arrow { "箭头旁边的文字，可以不写" } else { "在画线旁边写点什么" });
    TextField::new(&mut d.text, t("文字内容")).hint(hint).width(480.0).rows(if arrow { 1 } else { 4 }).id(Id::new("dialog-text")).show(ui);
    ui.add_space(8.0);
    row(ui, "样式", |ui| {
        // a text's color is the drawing's, the others' text has its own
        well(ui, "文字颜色", if d.kind == "text" { &mut d.color } else { &mut d.text_color });
        if !arrow {
            if let Some(v) = sizes(ui, "文字字号", &TEXT_SIZES, text_size(d), 80.0) {
                d.size = v;
            }
            check(ui, "粗体", "粗体", &mut d.bold);
        }
        check(ui, "斜体", "斜体", &mut d.italic);
    });
    if arrow {
        return;
    }
    let (h, v) = (text_h(d), text_v(d));
    match d.kind.as_str() {
        "text" => {
            ui.horizontal(|ui| {
                let was = back_on(d);
                let mut on = was;
                check(ui, "背景", "文字背景", &mut on);
                if on != was {
                    d.back = Tri::of(on);
                }
                well(ui, "背景颜色", &mut d.fill);
            });
            ui.horizontal(|ui| {
                check(ui, "边框", "文字边框", &mut d.border);
                well(ui, "边框颜色", &mut d.color2);
            });
        }
        "callout" => {
            ui.label(t("标注的框和背景在「样式」里改。"));
        }
        "vline" => row(ui, "位置", |ui| {
            place(ui, "文字位置", &[opt("1", "底部"), opt("2", "中间"), opt("3", "顶部")], &mut d.text_h, h);
            place(ui, "文字在线的哪边", &[opt("1", "左侧"), opt("2", "线上"), opt("3", "右侧")], &mut d.text_v, v);
        }),
        kind => {
            let vs = if kind == "rect" { &TEXT_BOX_VS } else { &TEXT_VS };
            row(ui, "位置", |ui| {
                place(ui, "文字水平位置", &TEXT_HS, &mut d.text_h, h);
                place(ui, "文字垂直位置", vs, &mut d.text_v, v);
            });
        }
    }
}

/// A field holding what was typed, from `now` until the dialog closes: kept as
/// typed while it reads as nothing yet. What it says when that changed to
/// something else than `now`.
fn point_field(m: &mut Model, ui: &mut Ui, key: String, name: String, now: String, tip: String) -> Option<String> {
    let mut text = m.draw.pt_times.get(&key).cloned().unwrap_or_else(|| now.clone());
    let r = TextField::new(&mut text, name).width(170.0).id(Id::new(&key)).show(ui).response;
    r.clone().on_hover_text(tip);
    let typed = (r.changed() && text != now).then(|| text.clone());
    m.draw.pt_times.insert(key, text);
    typed
}

fn points_page(m: &mut Model, ui: &mut Ui, d: &mut Drawing) {
    if d.locked {
        ui.label(t("画线已锁定，解锁后才能改位置。"));
    }
    let names = point_names(d);
    for (i, (name, price, when)) in names.into_iter().enumerate().take(d.pts.len()) {
        ui.horizontal(|ui| {
            ui.add_sized(vec2(56.0, 28.0), egui::Label::new(name.clone()));
            ui.add_enabled_ui(!d.locked, |ui| {
                if price {
                    let now = format_price(d.pts[i].p, m.chart_decimals(d.pts[i].p));
                    let key = format!("画线坐标 价格 {} {i}", d.id);
                    if let Some(s) = point_field(m, ui, key, tf!("%s 价格", name), now, t("价格")) {
                        Model::type_point_price(d, i, &s);
                    }
                }
                if when {
                    let now = m.set.chart.loc().at(d.pts[i].t).format(TIME_LAYOUT).to_string();
                    let key = format!("画线坐标 时间 {} {i}", d.id);
                    if let Some(s) = point_field(m, ui, key, tf!("%s 时间", name), now, t("时间，如 2026-11-15 09:30")) {
                        m.type_point_time(d, i, &s);
                    }
                }
            });
        });
    }
    ui.label(t("时间按图表的时区，写法如 2026-11-15 09:30，落在最近的一根K线上。"));
}

fn visibility_page(m: &Model, ui: &mut Ui, d: &mut Drawing) {
    ui.strong(t("在这些周期上显示："));
    let ivs = intervals_with(&m.set.custom_intervals);
    egui::Grid::new("drawing-visibility").num_columns(3).min_col_width(150.0).show(ui, |ui| {
        for (i, iv) in ivs.iter().enumerate() {
            let mut on = !hidden_on(d, &iv.key);
            if ui.add(Checkbox::new(&mut on, iv.name()).name(tf!("%s 显示", iv.name()))).changed() {
                if on {
                    d.hide_on.retain(|k| *k != iv.key);
                } else if !hidden_on(d, &iv.key) {
                    d.hide_on.push(iv.key.clone());
                }
            }
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
    ui.label(t("在没勾的周期上看不到它，也点不到它。"));
}

pub(super) fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.draw.draw_dialog {
        return;
    }
    let id = app.m.draw.draw_edit;
    let Some(d) = app.m.drawing_by_id(id).cloned() else {
        app.m.close_drawing(true);
        return;
    };
    let mut e = d.clone();
    let kind_tabs = draw_tabs(&d.kind);
    let mut tab = app.m.draw.draw_tab.min(kind_tabs.len() - 1);
    let title = star_tool_of(&d.kind).map_or_else(|| t("画线设置"), |tl| tf!("%s 设置", t(tl.label)));
    let mut reset = false;
    let out = Dialog::new("drawing-settings", title).width(540.0).show(ctx, |ui| {
        let shown: Vec<String> = kind_tabs.iter().map(|s| t(s)).collect();
        tabs(ui, &mut tab, &shown.iter().map(String::as_str).collect::<Vec<_>>());
        let height = (ui.ctx().content_rect().height() - 48.0).min(600.0) - 200.0;
        let m = &mut app.m;
        egui::ScrollArea::vertical().id_salt(("drawing-tab", tab)).max_height(height.max(80.0)).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            match kind_tabs[tab] {
                "样式" => style_page(ui, &mut e),
                "文字" => text_page(ui, &mut e),
                "坐标|画线" => points_page(m, ui, &mut e),
                _ => visibility_page(m, ui, &mut e),
            }
            check(ui, "锁定", "锁定", &mut e.locked);
        });
        let (mut ok, mut cancel) = (false, false);
        footer(
            ui,
            |ui| reset = ui.add(Button::new(t("恢复默认")).tooltip(t("换回默认的样式，位置不变"))).clicked(),
            |ui| {
                ok = ui.add(Button::new(t("确认")).primary()).clicked();
                cancel = ui.add(Button::new(t("取消"))).clicked();
            },
        );
        (ok, cancel)
    });
    app.m.draw.draw_tab = tab;
    if reset {
        e = Drawing { id: d.id, pts: d.pts.clone(), locked: d.locked, text: d.text.clone(), ..builtin_drawing(&d.kind) };
    }
    if e != d {
        set_drawing(app, id, e);
    }
    let (ok, cancel) = out.inner;
    if cancel || (out.close && !ok) {
        app.m.close_drawing(false);
    } else if ok {
        app.m.close_drawing(true);
    }
}
