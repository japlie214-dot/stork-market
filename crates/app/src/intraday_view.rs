//! intraday.go: the minutes of a chart of days (分时图), as Chinese apps show
//! them when a day's candle is double-clicked: the price minute by minute, its
//! average, the close the day before and the volume, of one day or of a few in
//! a row. PageUp and PageDown go a day back and on, the wheel shows more days
//! or fewer.

use std::collections::HashMap;

use egui::{Event, FontId, Key, MouseWheelUnit, Pos2, Rect, Sense, WidgetInfo, pos2, vec2};
use rb_core::{
    Model,
    app::has_volume,
    chart::{format_price, format_signed, format_volume},
    intraday::{Intraday, MAX_INTRA_DAYS, iv_ms},
    style::{Zone, weekday},
};
use rb_lang::{t, tf};
use rb_market::Bar;
use rb_ui::{
    canvas::{Align, Canvas, LineStyle},
    kit::{Color, Dialog, Palette, text, theme},
};

use crate::{app::App, chart::pct_text};

fn col(c: Color) -> egui::Color32 {
    c.to32()
}

/// A touchpad's scrolling that makes a day, in points.
const NOTCH: f32 = 25.0;
const SIDE_W: f32 = 66.0;
const BOTTOM_H: f32 = 22.0;
/// How long after opening a click beside it does not close it: the second of a
/// double click.
const KEEP_MS: i64 = 500;

/// Opens the minutes of the day whose candle's column is at `x`, on a chart of
/// days; whether one is: a double click right of the newest goes back to it, as
/// it does in TradingView.
pub fn open(app: &mut App, x: f32, y: f32) -> bool {
    let m = &app.m;
    let c = m.active_cell();
    let n = c.bars.len();
    if c.interval != "1d" || y >= c.plot_h || x >= c.plot_w || c.plot_w <= 0.0 || n == 0 {
        return false;
    }
    let mut v = c.view;
    m.clamp_view(&mut v, c.plot_w, n);
    let i = v.index(x, c.plot_w, n).round();
    if i < 0.0 || i >= n as f32 {
        return false;
    }
    let i = i as usize;
    let (sym, days) = (c.symbol.clone(), c.bars.clone());
    let base = app.m.names(&sym).0;
    let mut d = Intraday {
        name: base + &app.m.after(&sym),
        decimals: app.m.chart_decimals(days[i].c),
        volume: has_volume(&sym),
        feed: app.m.bar_feed(&sym),
        sym,
        days,
        last: i,
        span: 1,
        got: HashMap::new(),
        tasks: Vec::new(),
        wheel: 0.0,
        keep: app.m.now() + KEEP_MS,
    };
    if let Some(c) = app.m.c_mut() {
        c.drag = rb_core::cell::DRAG_NONE;
    }
    app.m.load_intraday(&mut d);
    app.tools.intra = Some(d);
    true
}

/// Shows the days `by` days later (earlier, negative), as far as the chart's
/// days go.
pub fn shift(m: &mut Model, d: &mut Intraday, by: isize) {
    d.last = (d.last as isize + by).clamp(d.span as isize - 1, d.days.len() as isize - 1) as usize;
    m.load_intraday(d);
}

/// Shows `by` days more (fewer, negative), before the newest shown.
pub fn span(m: &mut Model, d: &mut Intraday, by: isize) {
    d.span = (d.span as isize + by).max(1).min(MAX_INTRA_DAYS as isize).min(d.last as isize + 1) as usize;
    m.load_intraday(d);
}

pub fn title(d: &Intraday, loc: Zone) -> String {
    let at = |i: usize| loc.at(d.days[i].t);
    let date = |i: usize| at(i).format("%Y-%m-%d").to_string();
    if d.span == 1 {
        return tf!("%s 分时 · %s %s", d.name, date(d.last), weekday(at(d.last)));
    }
    tf!("%s 分时 · %s 至 %s，%d 天", d.name, date(d.first()), date(d.last), d.span)
}

/// The days' candle read out, as one, and the size of the bars below.
fn summary(d: &Intraday, k: &Palette) -> Vec<(String, Color)> {
    let mut b: Bar = d.days[d.first()];
    for x in &d.days[d.first() + 1..=d.last] {
        (b.h, b.l, b.v) = (b.h.max(x.h), b.l.min(x.l), b.v + x.v);
    }
    b.c = d.days[d.last].c;
    let prev = d.prev(d.first());
    let f = |v: f64| format_price(v, d.decimals);
    let color = k.move_color(b.c - if prev > 0.0 { prev } else { b.o });
    let mut out = Vec::new();
    for (name, v) in [("开", b.o), ("高", b.h), ("低", b.l), ("收", b.c)] {
        out.push((format!("{} ", t(name)), k.muted));
        out.push((format!("{}   ", f(v)), color));
    }
    if prev > 0.0 {
        out.push((format!("{} ({})   ", format_signed(b.c - prev, d.decimals), pct_text((b.c / prev - 1.0) * 100.0, 2)), color));
    }
    if d.volume {
        out.push((format!("{} ", t("量")), k.muted));
        out.push((format_volume(b.v), k.text));
    }
    let shown = d.shown();
    let has = |iv: &str| shown.days.iter().any(|sd| sd.m.iv == iv);
    let words = match (has("1m"), has("5m")) {
        (true, true) => "1 分钟，较早的几天 5 分钟",
        (true, false) => "1 分钟",
        (false, true) => "5 分钟（更细的已经没有了）",
        _ => "",
    };
    if !words.is_empty() {
        out.push((format!("   · {}", t(words)), k.muted));
    }
    out
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mut d) = app.tools.intra.take() else { return };
    let loc = app.m.set.chart.loc();
    let (back, on) = ctx.input_mut(|i| {
        let mut key = |k| i.consume_key(egui::Modifiers::NONE, k);
        (key(Key::PageUp) || key(Key::ArrowLeft), key(Key::PageDown) || key(Key::ArrowRight))
    });
    if back {
        shift(&mut app.m, &mut d, -1);
    } else if on {
        shift(&mut app.m, &mut d, 1);
    }
    let screen = ctx.content_rect();
    let width = 880f32.min(screen.width() - 60.0);
    let height = 580f32.min(screen.height() - 40.0);
    let title = title(&d, loc);
    let mut inside = Rect::NOTHING;
    let out = Dialog::new("intraday", title).width(width).show(ctx, |ui| {
        let k = theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (words, color) in summary(&d, &k) {
                ui.label(text::rich(words, 13.0, 400, color));
            }
        });
        let h = (height - 52.0 - 80.0).max(120.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Image, true, t("分时图")));
        // The wheel shows a day more for a notch up, a day fewer for one down;
        // a touchpad's scrolling, every half notch.
        if resp.contains_pointer() {
            let turns: Vec<(MouseWheelUnit, f32)> = ui.input(|i| i.events.iter().filter_map(|e| if let Event::MouseWheel { unit, delta, .. } = e { Some((*unit, delta.y)) } else { None }).collect());
            for (unit, mut dy) in turns {
                if unit == MouseWheelUnit::Point {
                    d.wheel += dy;
                    if d.wheel.abs() < NOTCH {
                        continue;
                    }
                    (dy, d.wheel) = (d.wheel, 0.0);
                }
                if dy != 0.0 {
                    span(&mut app.m, &mut d, if dy > 0.0 { 1 } else { -1 });
                }
            }
        }
        let shown = d.shown();
        let mut cv = Canvas::new(ui.painter_at(rect));
        draw(&mut cv, &d, &shown.days, rect, &k, loc, ui.ctx().pointer_hover_pos().filter(|_| resp.contains_pointer()));
        drop(cv);
        let mut msg = ("", String::new());
        if shown.days.is_empty() {
            let gone = || t("数据源只留最近一段时间的分钟线（东方财富约一个半月、Yahoo 两个月），更早的日子没有");
            msg = if shown.waiting > 0 {
                ("正在加载分时…", String::new())
            } else if shown.failed > 0 {
                ("分时没加载上", shown.err.clone())
            } else if d.span == 1 {
                ("这一天的分时拿不到", gone())
            } else {
                ("这几天的分时都拿不到", gone())
            };
        }
        if !msg.0.is_empty() {
            let mid = rect.center();
            ui.put(Rect::from_center_size(mid - vec2(0.0, 14.0), vec2(520.0, 20.0)), egui::Label::new(text::rich(t(msg.0), 14.0, 600, k.text)));
            if !msg.1.is_empty() {
                ui.put(Rect::from_center_size(mid + vec2(0.0, 20.0), vec2(520.0, 40.0)), egui::Label::new(text::rich(msg.1, 12.0, 400, k.muted)).wrap());
            }
        }
        // Under the minutes: the days not drawn among those that are, and the keys.
        let mut notes = Vec::new();
        if !shown.days.is_empty() {
            if shown.waiting > 0 {
                notes.push(tf!("还有 %d 天在加载", shown.waiting));
            }
            if shown.none > 0 {
                notes.push(tf!("%d 天的分时数据源已经不给了，没有画", shown.none));
            }
            if shown.failed > 0 {
                notes.push(tf!("%d 天没加载上：%s", shown.failed, shown.err));
            }
        }
        ui.horizontal(|ui| {
            ui.label(text::rich(notes.join(&t("；")), 12.0, 400, k.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(text::rich(t("PageUp/PageDown 切换日期 · 滚轮增减天数"), 12.0, 400, k.muted));
            });
        });
        inside = ui.min_rect().expand2(vec2(20.0, 0.0));
        inside.min.y -= 52.0;
    });
    let beside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !inside.contains(p)));
    if !out.close || beside && app.m.now() < d.keep {
        app.tools.intra = Some(d);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// The days with minutes in `r`, each its share of the width: the prices spread
/// evenly above and below the close the day before the first, the volume under
/// them, the hours the market is shut left out. A day still on fills only its
/// part. Under the pointer, the crosshair snapped to a minute.
fn draw(cv: &mut Canvas, d: &Intraday, days: &[rb_core::intraday::ShownDay], r: Rect, k: &Palette, loc: Zone, hover: Option<Pos2>) {
    if days.is_empty() {
        return;
    }
    let px = cv.px();
    let plot = Rect::from_min_max(pos2(r.min.x + SIDE_W, r.min.y), pos2(r.max.x - SIDE_W, r.max.y - BOTTOM_H));
    if plot.width() <= 0.0 || plot.height() <= 0.0 {
        return;
    }
    let price_h = if d.volume { plot.height() * 0.72 } else { plot.height() };
    let (vol_top, vol_h) = (plot.min.y + price_h + 8.0, plot.height() - price_h - 8.0);
    let seg_w = plot.width() / days.len() as f32;
    // The minutes laid out: each day's in slots of its share, the average since
    // its open (均价), and the close before each.
    struct Minute {
        x: f32,
        b: Bar,
        avg: f64,
        before: f64,
    }
    let mut pts: Vec<Minute> = Vec::new();
    let mut starts = vec![0]; // where each day's minutes end in pts
    let mut slots = Vec::new(); // a day's bars, and those still to come when it is on
    let mut reference = days[0].prev;
    if reference <= 0.0 {
        reference = days[0].m.bars[0].o;
    }
    let (mut far, mut vmax) = (0.0f64, 0.0f64);
    for (j, sd) in days.iter().enumerate() {
        let n = sd.m.bars.len().max((sd.m.minutes * 60_000 / iv_ms(&sd.m.iv)) as usize);
        slots.push(n);
        let (x0, w) = (plot.min.x + j as f32 * seg_w, seg_w / n as f32);
        let mut before = if sd.prev > 0.0 { sd.prev } else { sd.m.bars[0].o };
        let (mut pv, mut vol) = (0.0, 0.0);
        for (i, b) in sd.m.bars.iter().enumerate() {
            (pv, vol, vmax) = (pv + (b.h + b.l + b.c) / 3.0 * b.v, vol + b.v, vmax.max(b.v));
            let avg = if vol > 0.0 { pv / vol } else { b.c };
            pts.push(Minute { x: x0 + (i as f32 + 0.5) * w, b: *b, avg, before });
            before = b.c;
            far = far.max((b.c - reference).abs());
            if d.volume {
                far = far.max((avg - reference).abs());
            }
        }
        starts.push(pts.len());
    }
    if far == 0.0 {
        far = reference * 0.01;
    }
    far *= 1.08;
    let y = |v: f64| plot.min.y + ((reference + far - v) / (2.0 * far)) as f32 * price_h;
    let small = FontId::proportional(11.0);

    cv.outline(Rect::from_min_size(plot.min, vec2(plot.width(), price_h)), col(k.line));
    if d.volume {
        cv.outline(Rect::from_min_size(pos2(plot.min.x, vol_top), vec2(plot.width(), vol_h)), col(k.line));
    }
    for f in [1.0, 0.5, 0.0, -0.5, -1.0] {
        let v = reference + f * far;
        let yy = cv.mid(y(v));
        if f == 0.0 {
            cv.dash(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, col(k.muted), LineStyle::Dashed);
        } else {
            cv.line(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, col(k.grid));
        }
        let ly = yy.min(plot.min.y + price_h - 8.0).max(plot.min.y + 8.0);
        let color = col(if f == 0.0 { k.muted } else { k.move_color(f) });
        cv.label(plot.min.x - 6.0, ly, &format_price(v, d.decimals), &small, color, Align::End);
        cv.label(plot.max.x + 6.0, ly, &pct_text((v / reference - 1.0) * 100.0, 2), &small, color, Align::Start);
    }
    for j in 1..days.len() {
        // where each day begins
        let xx = cv.mid(plot.min.x + j as f32 * seg_w);
        cv.line(pos2(xx, plot.min.y), pos2(xx, plot.min.y + price_h), px, col(k.muted.alpha(0.6)));
        if d.volume {
            cv.line(pos2(xx, vol_top), pos2(xx, vol_top + vol_h), px, col(k.muted.alpha(0.6)));
        }
    }
    for (j, &n) in slots.iter().enumerate() {
        let w = px.max(seg_w / n as f32 * 0.6);
        for m in &pts[starts[j]..starts[j + 1]] {
            let color = col(if m.b.c < m.before { k.down } else { k.up }.alpha(0.7));
            let h = (m.b.v / vmax.max(1e-12)) as f32 * vol_h;
            if h > 0.0 && d.volume {
                cv.fill(Rect::from_min_size(pos2(m.x - w / 2.0, vol_top + vol_h - h), vec2(w, h)), color);
            }
        }
    }
    if d.volume {
        let mut mean = cv.liner(1.2, col(k.amber));
        for j in 0..days.len() {
            for m in &pts[starts[j]..starts[j + 1]] {
                mean.line_to(m.x, y(m.avg));
            }
            mean.lift();
        }
    }
    let line: Vec<Pos2> = pts.iter().map(|m| pos2(m.x, y(m.b.c))).collect();
    cv.polyline(&line, 1.5, col(k.accent), LineStyle::Solid);

    // The minute under the pointer, if it is on the minutes.
    let clock = |t: i64| loc.at(t).format("%H:%M").to_string();
    let ty = plot.max.y + BOTTOM_H / 2.0;
    let at = hover.filter(|p| p.x >= plot.min.x && p.x < plot.max.x && p.y >= plot.min.y && p.y < plot.max.y).map(|p| {
        let j = (((p.x - plot.min.x) / seg_w) as usize).min(days.len() - 1);
        let i = ((p.x - plot.min.x - j as f32 * seg_w) / (seg_w / slots[j] as f32)) as usize;
        (p, starts[j] + i.min(starts[j + 1] - starts[j] - 1))
    });
    // its time on the axis, where the axis's own labels give way to it
    let tag = at.map(|(_, i)| {
        let m = &pts[i];
        let when = if days.len() > 1 { loc.at(m.b.t).format("%m-%d %H:%M").to_string() } else { clock(m.b.t) };
        let w = cv.text_size(&when, &small).x + 12.0;
        let x = (cv.mid(m.x) - w / 2.0).min(plot.max.x - w).max(plot.min.x);
        (when, x, w)
    });
    let axis = |cv: &mut Canvas, x: f32, words: &str, align: Align| {
        let w = cv.text_size(words, &small).x;
        let x0 = match align {
            Align::Center => x - w / 2.0,
            Align::End => x - w,
            _ => x,
        };
        if tag.as_ref().is_some_and(|(_, tx, tw)| x0 < tx + tw + 4.0 && x0 + w > tx - 4.0) {
            return;
        }
        cv.label(x0, ty, words, &small, col(k.muted), Align::Start);
    };
    // The time: of one day the open, the middle of it and the close, when it is
    // in; of a few, the date of each.
    if days.len() == 1 {
        let (bars, iv) = (&days[0].m.bars, iv_ms(&days[0].m.iv));
        let n = bars.len();
        axis(cv, plot.min.x, &clock(bars[0].t), Align::Start);
        let i = slots[0] / 2;
        if i < n {
            axis(cv, pts[i].x, &clock(bars[i].t), Align::Center);
        }
        if n == slots[0] {
            axis(cv, plot.max.x, &clock(bars[n - 1].t + iv), Align::End);
        }
    } else {
        let date = |t: i64| loc.at(t).format("%m-%d").to_string();
        let w = cv.text_size(&date(days[0].day.t), &small).x;
        let step = (((w + 12.0) / seg_w).ceil() as usize).max(1);
        for j in (0..days.len()).step_by(step) {
            axis(cv, plot.min.x + (j as f32 + 0.5) * seg_w, &date(days[j].day.t), Align::Center);
        }
    }

    // The crosshair.
    let (Some((p, i)), Some((when, tx, tw))) = (at, tag) else { return };
    let m = &pts[i];
    let xx = cv.mid(m.x);
    cv.dash(pos2(xx, plot.min.y), pos2(xx, plot.max.y), px, col(k.cross), LineStyle::Dashed);
    cv.fill(Rect::from_center_size(pos2(xx, y(m.b.c)), vec2(4.0, 4.0)), col(k.accent));
    let dark = |cv: &mut Canvas, x: f32, y: f32, w: f32, words: &str, align: Align| {
        cv.fill_rounded(Rect::from_min_size(pos2(x, y - 9.0), vec2(w, 18.0)), col(k.label), 2.0);
        let at = if align == Align::End { x + w - 6.0 } else { x + 6.0 };
        cv.label(at, y, words, &small, col(k.on_label), align);
    };
    let yy = cv.mid(p.y);
    if yy < plot.min.y + price_h {
        cv.dash(pos2(plot.min.x, yy), pos2(plot.max.x, yy), px, col(k.cross), LineStyle::Dashed);
        let v = reference + far - f64::from((yy - plot.min.y) / price_h) * 2.0 * far;
        let ly = yy.min(plot.min.y + price_h - 9.0).max(plot.min.y + 9.0);
        dark(cv, r.min.x, ly, SIDE_W - 2.0, &format_price(v, d.decimals), Align::End);
        dark(cv, plot.max.x + 2.0, ly, SIDE_W - 2.0, &pct_text((v / reference - 1.0) * 100.0, 2), Align::Start);
    }
    dark(cv, tx, ty, tw, &when, Align::Start);

    // The minute read out, in a box in the corner away from the pointer.
    let color = k.move_color(m.b.c - reference);
    let mut rows = vec![
        (t("时间"), when, k.text),
        (t("价格"), format_price(m.b.c, d.decimals), color),
        (t("涨跌"), format_signed(m.b.c - reference, d.decimals), color),
        (t("涨幅"), pct_text((m.b.c / reference - 1.0) * 100.0, 2), color),
    ];
    if d.volume {
        rows.push((t("均价"), format_price(m.avg, d.decimals), k.amber));
        rows.push((t("成交量"), format_volume(m.b.v), k.text));
    }
    let (mut lw, mut vw) = (0.0f32, 0.0f32);
    for (name, v, _) in &rows {
        lw = lw.max(cv.text_size(name, &small).x);
        vw = vw.max(cv.text_size(v, &small).x);
    }
    const ROW: f32 = 17.0;
    const PAD: f32 = 7.0;
    let size = vec2(PAD + lw + 14.0 + vw + PAD, PAD + ROW * rows.len() as f32 + PAD - 4.0);
    let mut card = Rect::from_min_size(plot.min + vec2(6.0, 6.0), size);
    if xx < card.max.x + 12.0 {
        card = card.translate(vec2(plot.max.x - 6.0 - size.x - card.min.x, 0.0));
    }
    cv.fill_rounded(card, col(k.bg.alpha(0.92)), 4.0);
    cv.outline(card, col(k.line));
    for (n, (name, v, color)) in rows.iter().enumerate() {
        let ry = card.min.y + PAD + ROW * (n as f32 + 0.5) - 2.0;
        cv.label(card.min.x + PAD, ry, name, &small, col(k.muted), Align::Start);
        cv.label(card.max.x - PAD, ry, v, &small, col(*color), Align::End);
    }
}
