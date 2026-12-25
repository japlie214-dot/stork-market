//! Bar replay and paper trading, in a replay and live, on the chart. Owner:
//! simulation.
//! Play money only: nothing here sends a real order.
//!
//! The frame calls every `pub fn` here.
// PORT-GAP: the strategy tester (strategy_view.go) is not ported.

use std::{collections::HashMap, time::Duration};

use egui::{Key, Modifiers, Popup, PopupCloseBehavior, Rect, Response, Sense, Ui, UiBuilder, pos2, vec2};
use rb_core::{
    CellId,
    cell::DRAG_PAPER,
    geom,
    paper::{PAPER_LEVERAGES, PAPER_SIZES, PaperAccount, PaperPosition, stop_fits},
    paper_chart::{PaperHit, PaperPart, TAG_H, TAG_PAD, TAG_RIGHT},
    paper_live::{PAPER_KINDS, exit_text, leverage_text, order_text, position_side_text, size_text},
    replay::REPLAY_SPEEDS,
    replay_trade::{format_compact_signed_usd, format_signed_usd, format_usd, format_whole_usd, holding_text},
};
use rb_lang::{t, tf};
use rb_ui::{
    canvas::{Align, Canvas, LineStyle},
    kit::{self, Button, Dialog, IconButton, MenuItem, TextField, footer, icons, menu, text},
};

use rb_ui::kit::menu::menu;

use crate::{
    app::App,
    chart::{
        Frame,
        input::{ChartEvent, Kind},
        pct_text,
    },
    util::comma_price,
};

#[derive(Debug, Default)]
pub struct SimUi {
    /// The replay bar's size as last laid out, by chart.
    sizes: HashMap<(CellId, bool), egui::Vec2>,
    /// The chart whose replay's trades the report shows.
    pub(crate) report: Option<CellId>,
}

/// The top bar's 回放: picks the bar to cut at, or leaves the replay.
pub fn toggle_replay(app: &mut App) {
    let id = app.m.active_id();
    app.m.on(id, |m| {
        let Some(c) = m.c() else { return };
        if c.replay.picking {
            m.cancel_picking();
        } else if c.replay.active {
            m.exit_replay();
        } else {
            m.start_picking();
        }
    });
}

/// The bar under `x` of a chart being picked on: not the newest, so that there
/// is one to step to.
fn picked(app: &mut App, x: f32) -> Option<usize> {
    let n = app.m.display_bars().0.len();
    let c = app.m.c()?;
    if n < 2 || c.view.spacing <= 0.0 {
        return None;
    }
    let at = (x - c.view.x(0, c.plot_w, n)) / c.view.spacing;
    Some((at.round().max(0.0) as usize).min(n - 2))
}

/// The click on the chart that picks where the replay starts.
pub fn pick_bar(app: &mut App, x: f32, _y: f32) {
    if let Some(i) = picked(app, x) {
        app.m.cut_at(i);
    }
}

/// While a bar is picked: the bars past the one under the pointer washed out,
/// a line at the cut and its time on the axis.
pub fn paint_picking(app: &mut App, cv: &mut Canvas, f: &Frame) {
    if !app.m.c().is_some_and(|c| c.replay.picking) {
        return;
    }
    let Some(p) = f.pointer.filter(|p| f.plot.x_range().contains(p.x) && p.y >= f.plot.min.y) else { return };
    let Some(i) = picked(app, p.x - f.plot.min.x) else { return };
    let k = kit::theme::palette(cv.painter().ctx());
    let x = f.x(i as i64);
    let edge = x + f.view.spacing / 2.0;
    let bottom = f.rect.max.y - rb_core::chart::TIME_H;
    if edge < f.plot.max.x {
        cv.fill(Rect::from_min_max(pos2(edge, f.plot.min.y), pos2(f.plot.max.x, bottom)), k.bg.alpha(0.65).to32());
    }
    cv.vline(x, f.plot.min.y, bottom, 1.5, k.accent.to32());
    let Some(bar) = f.bars.get(i) else { return };
    let words = app.m.set.chart.cross_time(bar.t, f.iv_ms);
    let font = text::font(12.5, 400);
    let w = cv.text_size(&words, &font).x + 34.0;
    let left = rb_core_clamp(x - w / 2.0, f.plot.min.x, f.plot.max.x - w);
    let tag = Rect::from_min_size(pos2(left, bottom + 3.0), vec2(w, rb_core::chart::TIME_H - 6.0));
    cv.fill_rounded(tag, k.accent.to32(), 2.0);
    let ink = rb_ui::canvas::on_color(k.accent.to32());
    cv.text_at(pos2(left + 26.0, tag.min.y + 2.0), &words, &font, ink);
    for (a, b) in [((-5.0, -3.0), (5.0, 4.0)), ((-5.0, 3.0), (5.0, -4.0))] {
        let mid = pos2(left + 13.0, tag.center().y);
        cv.line(mid + vec2(a.0, a.1), mid + vec2(b.0, b.1), 1.2, ink);
    }
}

fn rb_core_clamp(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}

/// The bar a time falls in, none before the first or after what is shown.
fn bar_at(bars: &[rb_market::Bar], t: i64, max_t: i64) -> Option<usize> {
    if bars.last().is_none_or(|b| t > b.t.max(max_t)) {
        return None;
    }
    match bars.binary_search_by_key(&t, |b| b.t) {
        Ok(i) => Some(i),
        Err(i) => i.checked_sub(1),
    }
}

/// A piece of a tag: its text, fill and border, and what a press on it does.
struct Piece {
    text: String,
    weight: u16,
    ink: egui::Color32,
    fill: egui::Color32,
    border: egui::Color32,
    part: PaperPart,
}

/// A tag at the right of the plot for the price at `y`; `at` is where it ends
/// up, stepped aside from the others.
struct Tag {
    y: f32,
    at: f32,
    id: i64,
    pieces: Vec<Piece>,
}

/// A triangle with its tip at (`x`, `y`): a trade done there.
fn triangle(cv: &mut Canvas, x: f32, y: f32, up: bool, fill: egui::Color32, halo: egui::Color32) {
    let dir = if up { 1.0 } else { -1.0 };
    cv.triangle(pos2(x, y - dir * 1.2), pos2(x - 6.7, y + dir * 9.5), pos2(x + 6.7, y + dir * 9.5), halo);
    cv.triangle(pos2(x, y), pos2(x - 5.5, y + dir * 8.5), pos2(x + 5.5, y + dir * 8.5), fill);
}

/// The paper account's trades on the chart: their marks and what joins them,
/// each open position's line and tag, the lines of the stops, the liquidation
/// and the orders waiting, and the stop being dragged. It keeps where the
/// tags' pieces are, for `chart_input`.
pub fn paint(app: &mut App, cv: &mut Canvas, f: &Frame) {
    if let Some(c) = app.m.c_mut() {
        c.paper_hits.clear();
    }
    let Some((acct, sym, max_t)) = app.m.paper_shown().map(|(a, s, t)| (a.clone(), s, t)) else { return };
    let Some(c) = app.m.c() else { return };
    let Some(cur) = c.bars.last().map(|b| b.c) else { return };
    let (symbol, dragging, grab) = (c.symbol.clone(), c.drag == DRAG_PAPER, c.grab);
    if f.bars.is_empty() {
        return;
    }
    let k = kit::theme::palette(cv.painter().ctx());
    let field = k.field.to32();
    let (up, down, ink) = (k.up.to32(), k.down.to32(), k.text.to32());
    let on = rb_ui::canvas::on_color;
    let plot = f.plot;
    let px = f.px;
    let price = |p: f64| comma_price(&app.m, &symbol, p);
    let in_plot = |y: f32| y >= plot.min.y && y <= plot.max.y;
    let side_color = |side: i64| if side > 0 { up } else { down };
    let move_color = |v: f64| k.move_color(v).to32();

    let level = |cv: &mut Canvas, at: f64, color: egui::Color32, words: String| {
        let y = cv.mid(f.y(at));
        if !in_plot(y) {
            return;
        }
        cv.dash(pos2(plot.min.x, y), pos2(plot.max.x, y), px.max(1.0), color, LineStyle::Dotted);
        let words = format!("{words} {}", price(at));
        let font = text::font(11.5, 600);
        let w = cv.text_size(&words, &font).x;
        cv.fill_rounded(Rect::from_min_size(pos2(plot.min.x + 8.0, y - 9.0), vec2(w + 12.0, 18.0)), color, 4.0);
        cv.label(plot.min.x + 14.0, y, &words, &font, on(color), Align::Start);
    };
    for o in acct.orders.iter().filter(|o| o.symbol == sym) {
        level(cv, o.price, side_color(o.side), order_text(o.kind, o.side));
    }
    let (liq, _) = acct.liquidation(&sym);
    if liq > 0.0 {
        level(cv, liq, k.amber.to32(), t("强平"));
    }
    let mark = |cv: &mut Canvas, side: i64, at: i64| {
        let Some(i) = bar_at(&f.bars, at, max_t).filter(|&i| i >= f.from && i <= f.to) else { return };
        let x = cv.mid(f.x(i as i64));
        if side > 0 {
            triangle(cv, x, (f.y(f.bars[i].l) + 4.0).min(plot.max.y - 11.0), true, up, k.bg.alpha(0.85).to32());
        } else {
            triangle(cv, x, (f.y(f.bars[i].h) - 4.0).max(plot.min.y + 11.0), false, down, k.bg.alpha(0.85).to32());
        }
    };

    // Closed trades: what joins the two, and the two trades.
    // The live account's in another market are left out.
    for tr in acct.trades.iter().filter(|tr| tr.symbol.is_empty() || tr.symbol == symbol) {
        if let (Some(e), Some(x)) = (bar_at(&f.bars, tr.entry_time, max_t), bar_at(&f.bars, tr.exit_time, max_t))
            && e <= f.to
            && x >= f.from
        {
            let color = if tr.pnl < 0.0 { k.down } else { k.up }.alpha(0.55).to32();
            let a = pos2(cv.mid(f.x(e as i64)), cv.mid(f.y(tr.entry)));
            let b = pos2(cv.mid(f.x(x as i64)), cv.mid(f.y(tr.exit)));
            cv.stroke(a, b, px.max(1.25), color, LineStyle::Dotted);
        }
        mark(cv, tr.side, tr.entry_time);
        mark(cv, -tr.side, tr.exit_time); // closing a long sells, a short buys
    }

    // Open positions: entry marks and lines, and the tags of them and of their
    // stops.
    let piece = |text: String, weight: u16, ink, fill, border, part| Piece { text, weight, ink, fill, border, part };
    let result = |p: &PaperPosition, at: f64, border, part| {
        let gain = p.gain(at);
        piece(format!("{} ({})", format_signed_usd(gain), pct_text(p.move_pct(at), 1)), 600, move_color(gain), field, border, part)
    };
    let mut tags: Vec<Tag> = Vec::new();
    for p in acct.in_market(&sym) {
        let color = side_color(p.side);
        mark(cv, p.side, p.time);
        let y = cv.mid(f.y(p.entry));
        if in_plot(y) {
            cv.dash(pos2(plot.min.x, y), pos2(plot.max.x, y), px.max(1.25), color, LineStyle::Dashed);
        }
        let head = format!("{} {}", position_side_text(p.side), price(p.entry));
        let mut pieces = vec![piece(head, 600, on(color), color, color, PaperPart::None), result(&p, cur, color, PaperPart::None)];
        let grabbing = |part| dragging && grab.id == p.id && grab.part == part;
        for (part, label, set, color) in [(PaperPart::Tp, "TP", p.tp, up), (PaperPart::Sl, "SL", p.sl, down)] {
            if set == 0.0 && !grabbing(part) {
                pieces.push(piece(label.into(), 700, color, field, color, part));
            }
        }
        pieces.push(piece("×".into(), 600, ink, field, color, PaperPart::Close));
        tags.push(Tag { y, at: 0.0, id: p.id, pieces });
        for (part, set) in [(PaperPart::Tp, p.tp), (PaperPart::Sl, p.sl)] {
            let at = if grabbing(part) && grab.price > 0.0 { grab.price } else { set };
            if at <= 0.0 {
                continue;
            }
            let loss = part == PaperPart::Sl;
            let (mut color, name, off) = if loss { (down, t("止损"), PaperPart::ClearSl) } else { (up, t("止盈"), PaperPart::ClearTp) };
            if grabbing(part) && !stop_fits(p.side, loss, at, cur) {
                color = k.amber.to32(); // let go here, it would not be set
            }
            let y = cv.mid(f.y(at));
            if in_plot(y) {
                cv.dash(pos2(plot.min.x, y), pos2(plot.max.x, y), px.max(1.25), color, LineStyle::Dashed);
            }
            let mut pieces = vec![piece(format!("{name} {}", price(at)), 600, on(color), color, color, part), result(&p, at, color, part)];
            if !grabbing(part) {
                pieces.push(piece("×".into(), 600, ink, field, color, off));
            }
            tags.push(Tag { y, at: 0.0, id: p.id, pieces });
        }
    }

    // The tags step down from one another where they would cover each other,
    // kept inside the plot.
    tags.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut bottom = plot.min.y - TAG_H;
    for tag in &mut tags {
        tag.at = (tag.y - TAG_H / 2.0).max(bottom + TAG_H + 2.0).max(plot.min.y + 4.0);
        bottom = tag.at;
    }
    let over = bottom + TAG_H - (plot.max.y - 4.0);
    if over > 0.0 && !tags.is_empty() {
        // Pushed off the bottom: lift them all, as far as the top allows.
        let lift = over.min(tags[0].at - (plot.min.y + 4.0));
        for tag in &mut tags {
            tag.at -= lift;
        }
    }
    let mut hits = Vec::new();
    for tag in &tags {
        if tag.y < plot.min.y - TAG_H || tag.y > plot.max.y + TAG_H {
            continue; // its price is far out of sight
        }
        let sizes: Vec<f32> = tag.pieces.iter().map(|p| cv.text_size(&p.text, &text::font(11.5, p.weight)).x + 2.0 * TAG_PAD).collect();
        let mut x = (plot.max.x - sizes.iter().sum::<f32>() - TAG_RIGHT).max(plot.min.x + 8.0);
        for (i, (p, w)) in tag.pieces.iter().zip(&sizes).enumerate() {
            let r = Rect::from_min_size(pos2(x, tag.at), vec2(*w, TAG_H));
            cv.fill_rounded(r, p.fill, 4.0);
            if i > 0 || p.fill != p.border {
                cv.outline(r, p.border);
            }
            cv.label(x + TAG_PAD, tag.at + TAG_H / 2.0, &p.text, &text::font(11.5, p.weight), p.ink, Align::Start);
            if p.part != PaperPart::None {
                let r = geom::Rect { x: r.min.x - plot.min.x, y: r.min.y - plot.min.y, w: r.width(), h: r.height() };
                hits.push(PaperHit { r, id: tag.id, part: p.part });
            }
            x += w;
        }
    }
    if let Some(c) = app.m.c_mut() {
        c.paper_hits = hits;
    }
}

/// The pointer on the tags, before the drawings and the panning, the tags
/// being on top of them; whether it was used.
pub fn chart_input(app: &mut App, _ui: &mut Ui, ev: ChartEvent) -> bool {
    let dragging = app.m.c().is_some_and(|c| c.drag == DRAG_PAPER);
    match ev.kind {
        Kind::Press => ev.button == 0 && ev.clicks < 2 && app.m.paper_press(ev.x, ev.y),
        Kind::Move if dragging => {
            if ev.button != 0 {
                app.m.paper_release(true); // let go somewhere we did not hear of
            } else {
                app.m.paper_drag(ev.y);
            }
            true
        }
        Kind::Release | Kind::Cancel if dragging => {
            app.m.paper_release(ev.kind == Kind::Cancel);
            true
        }
        _ => false,
    }
}

/// Which bar floats over a chart.
#[derive(Clone, Copy, PartialEq)]
enum Floating {
    Replay,
    Paper,
}

/// The replay's bar, or with live paper trading on the active chart's.
pub fn cell_overlay(app: &mut App, ui: &mut Ui, plot: Rect) {
    if let Some(wait) = app.m.play_replay() {
        ui.ctx().request_repaint_after(Duration::from_millis(wait.max(1) as u64));
    }
    if app.m.c().is_some_and(|c| c.id == app.m.active_id()) {
        crate::strategy::auto::pill(app, ui, plot);
    }
    let Some(c) = app.m.c() else { return };
    let id = c.id;
    let which = if c.replay.picking || c.replay.active {
        Floating::Replay
    } else if app.m.set.paper.on && id == app.m.active_id() {
        Floating::Paper
    } else {
        return;
    };
    let k = kit::theme::palette(ui.ctx());
    let key = (id, which == Floating::Paper);
    let size = app.sim.sizes.get(&key).copied().unwrap_or(vec2(plot.width().min(700.0), 40.0));
    let (sx, sy) = match which {
        Floating::Replay => (app.m.set.replay_bar_x, app.m.set.replay_bar_y),
        Floating::Paper => (app.m.set.paper_bar_x, app.m.set.paper_bar_y),
    };
    let fx = (sx as f32).clamp(0.0, 1.0);
    let fy = (sy as f32).clamp(0.0, 1.0);
    let room = vec2((plot.width() - size.x).max(0.0), (plot.height() - size.y - 40.0).max(0.0));
    let at = plot.min + vec2(room.x * fx, room.y * fy);
    let mut bar = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(plot.width(), 40.0))).id_salt(("sim-bar", key)));
    let frame = egui::Frame::new()
        .fill(k.field.to32())
        .stroke(egui::Stroke::new(1.0, k.line.to32()))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(6, 4));
    let name = match which {
        Floating::Replay => t("拖动回放控制栏"),
        Floating::Paper => t("拖动模拟交易工具栏"),
    };
    let out = frame.show(&mut bar, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let (grip, resp) = ui.allocate_exact_size(vec2(10.0, 28.0), Sense::drag());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, name.clone()));
            for y in [-4.0, 0.0, 4.0] {
                ui.painter().circle_filled(grip.center() + vec2(0.0, y), 1.2, k.muted.to32());
            }
            if resp.dragged() && room.x > 0.0 && room.y > 0.0 {
                let d = resp.drag_delta();
                let to = (f64::from((fx + d.x / room.x).clamp(0.0, 1.0)), f64::from((fy + d.y / room.y).clamp(0.0, 1.0)));
                match which {
                    Floating::Replay => (app.m.set.replay_bar_x, app.m.set.replay_bar_y) = to,
                    Floating::Paper => (app.m.set.paper_bar_x, app.m.set.paper_bar_y) = to,
                }
            }
            if resp.drag_stopped() {
                app.m.save();
            }
            match which {
                Floating::Replay => controls(app, ui, id, plot.width()),
                Floating::Paper => paper_controls(app, ui, plot.width()),
            }
        });
        if which == Floating::Paper && !app.m.paper.err.is_empty() {
            ui.label(text::rich(&app.m.paper.err, 12.0, 400, k.down));
        }
    });
    app.sim.sizes.insert(key, out.response.rect.size());
}

/// A menu of the bar's that stays open while its form is filled in.
fn form_menu(button: &Response, content: impl FnOnce(&mut Ui)) {
    Popup::menu(button).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(content);
}

/// The live paper trading bar: the account, its leverage and money, the order
/// to make, and the open position's close, reverse and stops.
fn paper_controls(app: &mut App, ui: &mut Ui, width: f32) {
    let compact = width < 820.0;
    let k = kit::theme::palette(ui.ctx());
    let Some(sym) = app.m.c().map(|c| c.symbol.clone()) else { return };
    let mark = app.m.paper_mark();
    let acct = &app.m.set.paper.acct;
    let st = acct.stats(&sym, mark);
    let (leverage, initial, busy) = (acct.leverage, acct.initial, acct.busy());
    let (words, color) = if !acct.positions.is_empty() {
        (holding_text(acct, st.unrealized, false), k.move_color(st.unrealized))
    } else {
        let money = format_whole_usd(st.equity);
        (if compact { money } else { tf!("权益 %s", money) }, k.text)
    };
    let held = acct.in_market(&sym);
    let one_side = acct.side(&sym) != 0;
    let orders = acct.orders.clone();

    // the bar says whose money this is before any figure of it
    ui.label(text::rich(t("模拟交易"), 12.0, 600, k.accent));
    let words = ui.label(text::rich(&words, 12.0, 600, color));
    let pill = ui.interact(words.rect, words.id.with("stats"), Sense::click());
    pill.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, t("模拟交易统计")));
    if pill.on_hover_text(t("查看模拟交易绩效与成交记录")).clicked() {
        app.m.set.paper.acct.report_open ^= true;
        app.m.publish_ui();
    }
    ui.separator();
    let lev = ui.add(Button::new(leverage_text(leverage)).ghost().name(t("杠杆与初始资金")).tooltip(t("杠杆与初始资金")));
    if lev.clicked() {
        app.m.paper.capital = rb_lang::go::format_float(initial, 'f', -1);
    }
    form_menu(&lev, |ui| {
        ui.set_width(220.0);
        ui.label(text::rich(t("杠杆"), 12.0, 400, k.muted));
        if busy {
            ui.label(text::rich(t("有持仓或挂单时不能改杠杆"), 11.5, 400, k.muted));
        }
        ui.horizontal_wrapped(|ui| {
            for l in PAPER_LEVERAGES {
                if ui.add_enabled(!busy, Button::new(leverage_text(l)).ghost().selected(l == leverage)).clicked() {
                    app.m.set.paper.acct.leverage = l;
                    app.m.save();
                }
            }
        });
        ui.label(text::rich(t("初始资金"), 12.0, 400, k.muted));
        TextField::new(&mut app.m.paper.capital, t("初始资金")).width(200.0).show(ui);
        if ui.add(Button::new(t("按此资金重置账户"))).clicked() {
            app.m.reset_paper();
            if app.m.paper.err.is_empty() {
                ui.close();
            }
        }
    });
    ui.separator();
    let kind = app.m.paper.kind.min(2);
    let b = ui.add(Button::new(t(PAPER_KINDS[kind])).ghost().name(t("订单类型")).tooltip(t("订单类型")));
    menu(&b, &t("订单类型"), |ui| {
        for (i, name) in PAPER_KINDS.iter().enumerate() {
            if ui.add(MenuItem::new(t(name)).checked(i == kind)).clicked() {
                app.m.paper.kind = i;
                if app.m.paper.price.is_empty()
                    && let Some(p) = app.m.live_price()
                {
                    app.m.paper.price = rb_lang::go::format_float(p, 'f', -1);
                }
            }
        }
    });
    if app.m.paper.kind != 0 {
        TextField::new(&mut app.m.paper.price, t("挂单价格")).hint(t("价格")).width(96.0).show(ui);
    }
    let size = app.m.order_size();
    let b = ui.add(Button::new(size_text(size)).ghost().name(t("下单占可用资金的比例")).tooltip(t("下单占可用资金的比例")));
    menu(&b, &t("下单占可用资金的比例"), |ui| {
        for s in PAPER_SIZES {
            if ui.add(MenuItem::new(size_text(s)).checked(s == size)).clicked() {
                app.m.set.paper.size = s;
                app.m.save();
            }
        }
    });
    for (label, side, color) in [("买入", 1, k.up), ("卖出", -1, k.down)] {
        if ui.add(egui::Button::new(text::rich(t(label), 12.5, 600, color))).clicked() {
            app.m.paper_order(side);
        }
    }
    if !orders.is_empty() {
        let b = ui.add(Button::new(tf!("挂单 %d", orders.len())).ghost().tooltip(t("挂单")));
        menu(&b, &t("挂单"), |ui| {
            for o in &orders {
                let mut words = format!("{}  {}", order_text(o.kind, o.side), comma_price(&app.m, &o.symbol, o.price));
                if o.symbol != sym {
                    words = format!("{} {words}", app.m.names(&o.symbol).0);
                }
                ui.horizontal(|ui| {
                    ui.label(words);
                    if ui.add(IconButton::new(icons::CLEAR, t("撤单")).tooltip(t("撤单"))).clicked() {
                        app.m.change_paper(|a| {
                            a.cancel(o.id);
                            true
                        });
                    }
                });
            }
        });
    }
    if !held.is_empty() {
        ui.separator();
        if ui.add(Button::new(t("平仓")).ghost().tooltip(t("按现价平掉这个品种的持仓"))).clicked() {
            app.m.paper_close();
        }
        if one_side && ui.add(Button::new(t("反手")).ghost().tooltip(t("平掉持仓，再反向开同样多"))).clicked() {
            app.m.paper_reverse();
        }
        // with more, each position's stops are on its tag on the chart
        if let [p] = held.as_slice() {
            let mut name = t("止盈止损");
            if p.sl > 0.0 || p.tp > 0.0 {
                name += " ✓";
            }
            let b = ui.add(Button::new(name).ghost().name(t("给持仓设止损和止盈")).tooltip(t("给持仓设止损和止盈")));
            if b.clicked() {
                let text = |v: f64| if v > 0.0 { rb_lang::go::format_float(v, 'f', -1) } else { String::new() };
                (app.m.paper.sl, app.m.paper.tp) = (text(p.sl), text(p.tp));
            }
            form_menu(&b, |ui| {
                ui.set_width(220.0);
                ui.label(text::rich(t("止损"), 12.0, 400, k.muted));
                TextField::new(&mut app.m.paper.sl, t("止损")).hint(t("不设")).width(200.0).show(ui);
                ui.label(text::rich(t("止盈"), 12.0, 400, k.muted));
                TextField::new(&mut app.m.paper.tp, t("止盈")).hint(t("不设")).width(200.0).show(ui);
                if ui.add(Button::new(t("设置")).primary()).clicked() && app.m.set_stops() {
                    ui.close();
                }
            });
        }
    }
    ui.separator();
    if ui.add(IconButton::new(icons::CLOSE, t("关闭模拟交易")).tooltip(t("关闭模拟交易（账户会保留）"))).clicked() {
        app.m.toggle_paper();
    }
}

fn controls(app: &mut App, ui: &mut Ui, id: CellId, width: f32) {
    let Some(c) = app.m.c() else { return };
    let r = &c.replay;
    if r.picking {
        ui.label(t("点击一根 K 线开始回放"));
        if ui.add(Button::new(t("取消")).name(t("取消选择回放起点"))).clicked() {
            app.m.cancel_picking();
        }
        return;
    }
    if let Some(lead) = r.lead {
        let (name, off) = app.m.cell(lead).map_or((String::new(), true), |l| {
            let name = rb_core::chart::interval_of(&l.interval).map(|iv| iv.name()).unwrap_or_default();
            (name, l.replay.at_end() || l.replay.stepping || l.replay.restoring())
        });
        ui.label(tf!("跟随 %s 图表回放", name));
        if ui.add_enabled(!off, IconButton::new(icons::STEP, t("同步步进")).tooltip(t("让正在回放的图表步进"))).clicked() {
            app.m.replay_step(1);
        }
        if ui.add(Button::new(t("退出同步回放")).ghost()).clicked() {
            app.m.exit_replay();
        }
        return;
    }
    let compact = width < 760.0;
    let busy = r.stepping || r.restoring();
    let (at_start, at_end, playing) = (r.at_start(), r.at_end(), r.playing);
    let progress = format!("{}/{}", r.cut + 1, r.full.len());
    let step = r.step.clone();
    let acct = &r.sim;
    let price = c.bars.last().map_or(0.0, |b| b.c);
    let st = acct.stats("", price);
    let flat = acct.positions.is_empty();
    let k = kit::theme::palette(ui.ctx());
    let tight = width < 540.0;
    let (pill, pill_color) = if !flat {
        (holding_text(acct, st.unrealized, tight), if st.unrealized < 0.0 { k.down } else { k.up })
    } else if st.total_trades > 0 {
        let gain = format_compact_signed_usd(st.realized_pnl);
        let words = if compact { gain } else { tf!("%s (%d笔)", gain, st.total_trades) };
        (words, if st.realized_pnl < 0.0 { k.down } else { k.up })
    } else {
        let money = format_whole_usd(st.initial);
        (if compact { money } else { tf!("模拟 %s", money) }, k.text)
    };
    let step_text = app.m.replay_step_text();
    let options = app.m.step_options();

    let cut = if compact {
        ui.add(IconButton::new(icons::SCISSOR, t("切到此处")).tooltip(t("重新选一根K线开始回放")))
    } else {
        ui.add(Button::new(t("切到此处")).ghost().icon(icons::SCISSOR).tooltip(t("重新选一根K线开始回放")))
    };
    if cut.clicked() {
        app.m.start_picking();
        return;
    }
    if !tight {
        ui.separator();
    }
    if ui.add_enabled(!at_start && !busy, IconButton::new(icons::BACK, t("退一步"))).clicked() {
        if let Some(c) = app.m.c_mut() {
            c.replay.playing = false;
        }
        app.m.replay_step(-1);
    }
    let (icon, label) = if playing { (icons::PAUSE, t("暂停")) } else { (icons::PLAY, t("播放")) };
    if ui.add_enabled(playing || !(at_end || busy), IconButton::new(icon, label)).clicked() {
        app.m.toggle_play();
        ui.ctx().request_repaint();
    }
    if ui.add_enabled(!at_end && !busy, IconButton::new(icons::STEP, t("步进")).tooltip(format!("{} (Shift+→)", t("步进")))).clicked() {
        step_on(app);
    }
    if !tight {
        ui.separator();
    }
    let rate = app.m.replay_rate();
    let speed = ui.add(Button::new(format!("{rate}x")).ghost().name(t("回放速度")).tooltip(t("回放速度：每秒几根K线")));
    menu(&speed, &t("回放速度"), |ui| {
        for s in REPLAY_SPEEDS {
            if ui.add(MenuItem::new(format!("{s}x")).checked(s == rate)).clicked() {
                app.m.set_replay_speed(s);
            }
        }
    });
    if !options.is_empty() {
        let b = ui.add(Button::new(step_text).ghost().name(t("步进周期")).tooltip(t("每步走多长：可以比图表周期小，一根 K 线在回放里一点点长出来")));
        menu(&b, &t("步进周期"), |ui| {
            if ui.add(MenuItem::new(t("逐根（图表周期）")).checked(step.is_empty())).clicked() {
                app.m.set_replay_step("");
            }
            for key in options {
                let name = rb_core::chart::interval_of(key).map(|iv| iv.name()).unwrap_or_default();
                if ui.add(MenuItem::new(name).checked(step == key)).clicked() {
                    app.m.set_replay_step(key);
                }
            }
        });
    }
    if !tight {
        ui.label(text::rich(&progress, 12.0, 400, k.muted)).on_hover_text(t("回放到第几根 / 一共几根"));
    }
    if !tight {
        ui.separator();
    }
    if ui.add(Button::new(t("买入")).ghost().tooltip(t("按当前回放收盘价开一笔多单，可连续开多笔"))).clicked() {
        app.m.replay_order(1);
    }
    if ui.add(Button::new(t("卖出")).ghost().tooltip(t("按当前回放收盘价开一笔空单，可连续开多笔"))).clicked() {
        app.m.replay_order(-1);
    }
    // too narrow for the words, as Go: the icon
    if ui.add_enabled(!flat, if tight { Button::new("").icon(icons::CLEAR).name(t("全部平仓")).ghost().tooltip(t("按当前回放收盘价平掉全部持仓；单笔平仓点图上持仓标签的 ×")) } else { Button::new(t("全部平仓")).ghost().tooltip(t("按当前回放收盘价平掉全部持仓；单笔平仓点图上持仓标签的 ×")) }).clicked() {
        app.m.replay_flatten();
    }
    let words = ui.label(text::rich(&pill, 12.5, 600, pill_color));
    let stats = ui.interact(words.rect, words.id.with("stats"), Sense::click());
    stats.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, t("回放统计")));
    if stats.on_hover_text(t("查看模拟交易绩效与成交记录")).clicked() {
        app.sim.report = Some(id);
    }
    if !tight {
        ui.separator();
    }
    let exit = if compact {
        ui.add(IconButton::new(icons::CLOSE, t("退出回放")).tooltip(t("退出回放，回到实时行情")))
    } else {
        ui.add(Button::new(t("退出回放")).ghost().icon(icons::CLEAR).tooltip(t("退出回放，回到实时行情")))
    };
    if exit.clicked() {
        app.m.exit_replay();
    }
}

fn step_on(app: &mut App) {
    if let Some(c) = app.m.c_mut() {
        c.replay.playing = false;
    }
    app.m.replay_step(1);
}

/// Escape stops picking; Shift+→ steps the replay on.
pub fn keys(app: &mut App, ctx: &egui::Context) {
    let Some(c) = app.m.cell(app.m.active_id()) else { return };
    let (picking, active) = (c.replay.picking, c.replay.active);
    let id = app.m.active_id();
    let pressed = |m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
    if picking && pressed(Modifiers::NONE, Key::Escape) {
        app.m.on(id, |m| m.cancel_picking());
    }
    if active && !picking && pressed(Modifiers::SHIFT, Key::ArrowRight) {
        app.on(id, step_on);
    }
}

/// The paper account's report, the replay's or the live one's: its figures,
/// what it holds and its closed trades.
pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if app.m.set.paper.acct.report_open {
        let acct = app.m.set.paper.acct.clone();
        if crate::replay_report::show(app, ctx, &acct, "paper-report", t("模拟交易统计")) {
            app.m.set.paper.acct.report_open = false;
            app.m.publish_ui();
        }
    }
    let Some(id) = app.sim.report else { return };
    let Some(c) = app.m.cell(id).filter(|c| c.replay.active) else {
        app.sim.report = None;
        return;
    };
    let mut acct = c.replay.sim.clone();
    if let Some(last) = c.bars.last() {
        acct.marks.insert(String::new(), last.c);
    }
    if crate::replay_report::show(app, ctx, &acct, "replay-report", t("回放交易统计")) {
        app.sim.report = None;
    }
}

/// Replaced by replay_report.rs; to be deleted.
#[allow(dead_code)]
fn report(app: &mut App, ctx: &egui::Context, acct: &PaperAccount, id: &str, title: String) -> bool {
    // each market's own last price: the live account holds many
    let mark = |sym: &str| acct.marks.get(sym).copied().unwrap_or(0.0);
    let chart = app.m.c().map_or_else(String::new, |c| c.symbol.clone());
    let st = if id == "replay-report" { acct.stats("", mark("")) } else { acct.stats(&chart, app.m.paper_mark()) };
    let figures = [
        (t("账户权益"), format_usd(st.equity)),
        (t("净利润"), format!("{} ({:+.2}%)", format_signed_usd(st.net_pnl), st.net_pct)),
        (t("胜率"), format!("{:.1}% ({}/{})", st.win_rate, st.wins, st.total_trades)),
        (t("盈亏比"), format!("{:.2}", st.profit_factor)),
        (t("最大回撤"), format!("{:.2}%", st.max_drawdown)),
    ];
    // the replay's account is of the chart's market
    let market = |sym: &str| {
        let sym = if sym.is_empty() { chart.as_str() } else { sym };
        let (base, quote) = app.m.names(sym);
        format!("{base}{}", rb_core::app::suffix(&quote))
    };
    let at = |sym: &str, p: f64| comma_price(&app.m, if sym.is_empty() { &chart } else { sym }, p);
    let positions: Vec<(String, String)> = acct
        .positions
        .iter()
        .map(|p| {
            let held = tf!("%s · %s · 持仓数量 %s", market(&p.symbol), position_side_text(p.side), rb_lang::go::format_float(p.qty, 'f', -1));
            let price = match mark(&p.symbol) {
                m if m > 0.0 => m,
                _ => p.entry,
            };
            (held, tf!("持仓未实现盈亏 %s", format_signed_usd(p.gain(price))))
        })
        .collect();
    let trades: Vec<String> = acct
        .trades
        .iter()
        .rev()
        .map(|tr| {
            let side = if tr.side > 0 { t("多") } else { t("空") };
            format!("#{}  {}  {side}  {} → {}  {}  {}", tr.id, market(&tr.symbol), at(&tr.symbol, tr.entry), at(&tr.symbol, tr.exit), format_signed_usd(tr.pnl), exit_text(tr.why))
        })
        .collect();
    let out = Dialog::new(id, title).width(460.0).show(ctx, |ui| {
        for (name, value) in &figures {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(value));
            });
        }
        if !positions.is_empty() {
            ui.separator();
            ui.label(t("当前持仓"));
            for (held, gain) in &positions {
                ui.label(held);
                ui.label(gain);
            }
        }
        ui.separator();
        if trades.is_empty() {
            ui.label(t("还没有平仓记录"));
        }
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for line in &trades {
                ui.label(line);
            }
        });
        let mut close = false;
        footer(ui, |_| {}, |ui| close = ui.add(Button::new(t("关闭"))).clicked());
        close
    });
    out.close || out.inner
}

#[cfg(test)]
mod tests {
    use egui::{Key, Modifiers, pos2, vec2};
    use rb_core::{
        paper::{EXIT_MANUAL, new_paper_account},
        paper_chart::PaperPart,
        replay_trade::format_signed_usd,
    };
    use rb_lang::{t, tf};

    use crate::testing::Harness;

    /// replay_trade_test.go's first flow, by the labels a user clicks.
    #[test]
    fn replay_by_the_window() {
        let mut h = Harness::new();
        h.click("回放");
        assert!(h.has_text("点击一根 K 线开始回放"));
        let plot = h.plot();
        h.click_at(pos2(plot.center().x, plot.center().y - 60.0));
        let cut = {
            let c = h.app().m.active_cell();
            assert!(c.replay.active && !c.replay.picking);
            c.replay.cut
        };
        assert!(h.has_text("模拟 $10,000"));
        h.click("买入");
        h.click("步进");
        h.key_with(Modifiers::SHIFT, Key::ArrowRight);
        assert_eq!(h.app().m.active_cell().replay.cut, cut + 2);
        h.click("退一步");
        h.click("全部平仓");
        assert_eq!(h.app().m.active_cell().replay.sim.trades.len(), 1);
        h.click("回放统计");
        assert!(h.has_text("模拟权益"));
        h.click("关闭");
        h.click("退出回放");
        let c = h.app().m.active_cell();
        assert!(!c.replay.active && c.bars.len() == 600);
    }

    /// paper_test.go's live flow, by the labels a user clicks and the tags on
    /// the chart.
    #[test]
    fn live_paper_trading_by_the_window() {
        let mut h = Harness::new();
        h.app_mut().m.set.draw_tools = false;
        h.app_mut().m.toggle_paper();
        h.run();
        assert!(h.has_text("权益 $10,000"));
        assert!(h.has("模拟交易"), "the bar does not say it is paper");
        h.click("买入");
        let price = h.app().m.active_cell().bars.last().unwrap().c;
        let p = h.app().m.set.paper.acct.positions[0].clone();
        assert!(p.side == 1 && p.entry == price && p.symbol == "BTCUSDT");

        // TP dragged above the price sets the target, × closes.
        h.run();
        let plot = h.plot();
        let tag = |h: &Harness, part| {
            let hit = *h.app().m.active_cell().paper_hits.iter().find(|x| x.part == part).expect("no such tag");
            plot.min + vec2(hit.r.x + hit.r.w / 2.0, hit.r.y + hit.r.h / 2.0)
        };
        let tp = tag(&h, PaperPart::Tp);
        h.kit.hover_at(tp);
        h.kit.step();
        h.drag(tp, tp - vec2(0.0, 60.0));
        assert!(h.app().m.set.paper.acct.positions[0].tp > price, "{:?}", h.app().m.set.paper.acct.positions);
        let close = tag(&h, PaperPart::Close);
        h.click_at(close);
        assert!(h.app().m.set.paper.acct.positions.is_empty() && h.app().m.set.paper.acct.trades.len() == 1);

        h.click("订单类型");
        h.click("限价");
        assert!(h.app().m.paper.kind == 1 && !h.app().m.paper.price.is_empty());
        h.app_mut().m.paper.price = (price * 0.97).to_string();
        h.click("买入");
        assert!(h.app().m.set.paper.acct.orders.len() == 1 && h.has_text("挂单 1"));
        h.click("模拟交易统计");
        assert!(h.app().m.set.paper.acct.report_open && h.has_text("模拟权益"));
        h.click("关闭");
        h.click("关闭模拟交易");
        assert!(!h.app().m.set.paper.on && !h.has_text("挂单 1"));
    }

    /// paper_current_position_test.go: the report shows what is held, valued
    /// at its own market's price, and each trade's market.
    #[test]
    fn report_shows_positions_and_markets() {
        let mut h = Harness::new();
        let mut acct = new_paper_account(10000.0, 1.0);
        for (sym, entry, exit) in [("ETHUSDT", 3000.25, 3100.5), ("DOGEUSDT", 0.12345, 0.13)] {
            assert!(acct.open(sym, 1, 1.0, entry, 1) && acct.close_all(sym, 0, exit, 2, EXIT_MANUAL));
        }
        acct.open("ETHUSDT", 1, 0.25, 100.0, 123);
        acct.marks.insert("ETHUSDT".into(), 110.0);
        acct.report_open = true;
        let held = tf!("%s · %s · 持仓数量 %s", "ETH/USDT", t("多"), rb_lang::go::format_float(acct.positions[0].qty, 'f', -1));
        let gain = tf!("持仓未实现盈亏 %s", format_signed_usd(acct.positions[0].gain(110.0)));
        h.app_mut().m.set.paper.acct = acct;
        h.run();
        for want in ["当前持仓", &held, &gain, "ETH/USDT", "DOGE/USDT"] {
            assert!(h.has_text(want), "report without {want}");
        }
    }
}
