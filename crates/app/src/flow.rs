//! Order flow: the order book and options gamma panels, the footprint and
//! volume profile on the chart, liquidations, and the local API's settings.
//! Owner: order flow.
//!
//! The frame calls every `pub fn` here.

use std::collections::HashMap;

use egui::{Rect, Ui, pos2, vec2};
use rb_core::{
    gex::{GexLevel, GexLevelKind},
    heatmap::{HEAT_ALPHA, HEAT_DARK, HEAT_LIGHT, HEAT_TILE_W, heat_lut},
    orderbook::ORDER_BOOK_WIDTH,
    gex_view::{GEX_WIDTH, gex_level_name},
    footprint::{FP_BAR_ROW_PX, FP_BAR_SPACING, FP_MIN_SPACING, FP_ROW_PX, Footprint, fp_qty},
    indicator::{IndKind, Indicator, Series, kind_of},
    style::HexColor,
    liqmap::{LIQ_MAP_HIGH, LIQ_MAP_LOW, LIQ_MAP_WINDOWS},
    liqs::LIQ_BUBBLE,
};
use rb_ui::{
    canvas::{Align, Canvas, LineStyle},
    kit::{text, theme},
};

use crate::{
    app::App,
    chart::{Frame, pct_text},
    util::{col, comma_price},
};

mod book_panel;
mod common;
mod gex_panel;
#[cfg(test)]
mod panel_tests;

#[derive(Default)]
pub struct FlowUi {
    /// The heatmap's tiles on the GPU, by market and tile, with the id of the
    /// painting uploaded.
    heat: HashMap<(String, i64), (u64, egui::TextureHandle)>,
}

/// Draws each bar in sight whose trades are all in as its footprint, by price,
/// with a thin candle on its left; bars whose trades are still coming, or
/// narrower than FP_BAR_SPACING, are candles. Bars FP_MIN_SPACING wide show
/// what sold into the bid left of what bought at the ask, on the row's delta:
/// the row that traded most boxed, a side outweighing the diagonal one
/// FP_IMBALANCE times in bold, the bar's delta under it. Narrower ones draw the
/// two as bars instead of numbers, sold leftward and bought rightward, as long
/// as the bar's most on a side makes half the bar, the row that traded most
/// boxed.
pub fn footprint(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let v = f.view;
    let Some(mut fp) = app.m.c_mut().and_then(|c| c.fp.take()) else {
        crate::chartkinds::paint_candles(app, cv, f, f.from, f.to);
        return;
    };
    if v.spacing < FP_BAR_SPACING {
        crate::chartkinds::paint_candles(app, cv, f, f.from, f.to);
    } else {
        draw_footprint(app, cv, f, &mut fp);
    }
    if let Some(c) = app.m.c_mut() {
        c.fp = Some(fp);
    }
}

fn draw_footprint(app: &App, cv: &mut Canvas, f: &Frame, fp: &mut Footprint) {
    let (v, px, iv_ms) = (f.view, f.px, app.m.interval_ms());
    let mut col_w = cv.snap(v.spacing - 6.0);
    let mut size = 11.0_f32; // the largest the widest number fits in half a bar at
    let mut numbers = v.spacing >= FP_MIN_SPACING;
    if numbers {
        while size >= 8.0 && cv.text_size("888K", &text::font(size, 600)).x > (col_w - 4.0) / 2.0 - 3.0 {
            size -= 1.0;
        }
        numbers = size >= 8.0;
    }
    let mut row_px = FP_ROW_PX;
    if !numbers {
        col_w = cv.snap(v.spacing * 0.8);
        row_px = FP_BAR_ROW_PX;
    }
    let reference = f.bars[f.to].c;
    let unit = (f.y(reference) - f.y(reference + fp.step)).abs() as f64;
    // As many rows merged, 1, 2 or 5 × 10ⁿ, as make one row_px high.
    let (mut mult, mut base) = (1_i64, 1_i64);
    while unit * (mult as f64) < row_px as f64 && base < 1_000_000_000_000 {
        match mult / base {
            1 => mult = 2 * base,
            2 => mult = 5 * base,
            _ => {
                base *= 10;
                mult = base;
            }
        }
    }
    let row_p = fp.step * mult as f64;
    let st = &app.m.set.chart;
    let k = f.palette;
    let ki = k.with_ink(st, st.background.or(k.bg));
    let mut levels = std::mem::take(&mut fp.scratch);
    for i in f.from..=f.to {
        let b = f.bars[i];
        let ready = fp.complete(b.t, iv_ms);
        let Some(fb) = fp.bars.get_mut(&b.t).filter(|_| ready) else {
            crate::chartkinds::paint_candles(app, cv, f, i, i);
            continue;
        };
        let poc = fb.levels_into(mult, &mut levels);
        let left = cv.snap(f.x(i as i64) - col_w / 2.0);
        let (cell_x, cell_w) = (left + 4.0, col_w - 4.0);
        let xm = cell_x + cell_w / 2.0;
        let body = col(if b.c >= b.o { k.body_up } else { k.body_down });
        cv.vline(cv.mid(left + 1.0), cv.snap(f.y(b.h)), cv.snap(f.y(b.l)), px, body);
        let (top, bottom) = (cv.snap(f.y(b.o.max(b.c))), cv.snap(f.y(b.o.min(b.c))));
        cv.fill(Rect::from_min_size(pos2(left, top), vec2(2.0 + px, (bottom - top).max(px))), body);
        let row_of = |cv: &Canvas, key: i64| (cv.snap(f.y((key + 1) as f64 * row_p)), cv.snap(f.y(key as f64 * row_p)));
        if !numbers {
            let most = levels.iter().fold(0.0_f64, |m, l| m.max(l.row.bid).max(l.row.ask));
            for (j, l) in levels.iter().enumerate() {
                let (top, bot) = row_of(cv, l.key);
                let h = (bot - top - px).max(px);
                if most > 0.0 {
                    let sold = cv.snap(cell_w / 2.0 * (l.row.bid / most) as f32);
                    let bought = cv.snap(cell_w / 2.0 * (l.row.ask / most) as f32);
                    cv.fill(Rect::from_min_size(pos2(xm - sold, top), vec2(sold, h)), col(k.down.alpha(0.85)));
                    cv.fill(Rect::from_min_size(pos2(xm, top), vec2(bought, h)), col(k.up.alpha(0.85)));
                }
                if j == poc {
                    cv.border(Rect::from_min_size(pos2(cell_x, top), vec2(cell_w, h)), px, col(k.amber));
                }
            }
            continue;
        }
        let most = levels.iter().fold(0.0_f64, |m, l| m.max((l.row.ask - l.row.bid).abs()));
        for (j, l) in levels.iter().enumerate() {
            let (top, bot) = row_of(cv, l.key);
            let r = Rect::from_min_size(pos2(cell_x, top), vec2(cell_w, (bot - top - px).max(px)));
            let d = l.row.ask - l.row.bid;
            if most > 0.0 && d != 0.0 {
                let tint = if d > 0.0 { k.up } else { k.down };
                cv.fill(r, col(tint.alpha((0.08 + 0.32 * d.abs() / most) as f32)));
            }
            if j == poc {
                cv.border(r, px, col(k.amber));
            }
            let cy = top + (bot - top) / 2.0;
            let (sell, sell_weight) = if l.sell_hot { (ki.down, 700) } else { (k.text, 400) };
            let (buy, buy_weight) = if l.buy_hot { (ki.up, 700) } else { (k.text, 400) };
            cv.label(xm - 3.0, cy, &fp_qty(l.row.bid.abs()), &text::font(size, sell_weight), col(sell), Align::End);
            cv.label(xm + 3.0, cy, &fp_qty(l.row.ask.abs()), &text::font(size, buy_weight), col(buy), Align::Start);
        }
        if let Some(first) = levels.first() {
            let d = fb.buy - fb.sell;
            let low = cv.snap(f.y(first.key as f64 * row_p));
            let words = format!("{}{}", if d < 0.0 { "-" } else { "+" }, fp_qty(d.abs()));
            cv.label(xm, low + size, &words, &text::font(size, 600), col(ki.mv(d)), Align::Center);
        }
    }
    fp.scratch = levels;
}

/// The big trades in sight as bubbles at their prices, the largest in sight
/// 12 points across in radius, the others by the square root of what they were
/// worth.
pub fn big_trades(cv: &mut Canvas, f: &Frame, ind: &Indicator, k: &IndKind, s: &Series) {
    let to = f.to.min(s.out.first().map_or(0, Vec::len).saturating_sub(1));
    let most = (f.from..=to).flat_map(|i| [s.at(2, i as i64), s.at(3, i as i64)]).filter(|v| !v.is_nan()).fold(0.0_f64, f64::max);
    if most <= 0.0 {
        return;
    }
    for side in 0..2 {
        if ind.plot_hidden(k, side) {
            continue;
        }
        let def = HexColor::parse(&k.plots[side].color).unwrap_or_default();
        let c = col(ind.colors.get(side).copied().filter(|c| c.is_set()).unwrap_or(def).or(f.palette.accent));
        for i in f.from..=to {
            let (price, worth) = (s.at(side, i as i64), s.at(side + 2, i as i64));
            if price.is_nan() {
                continue;
            }
            let r = 3.0 + 9.0 * (worth / most).sqrt() as f32;
            let at = pos2(f.x(i as i64), f.y(price));
            cv.circle(at, r, c.gamma_multiply(0.35));
            cv.ring(at, r - cv.px() / 2.0, cv.px(), c);
        }
    }
}

/// Each absorption (a diamond) and iceberg (a square) in sight where and when
/// it happened, green where the bid held, red the offer; the one under the
/// pointer says what it was.
pub fn micro_marks(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(c) = app.m.c() else { return };
    let Some(fp) = c.fp.as_ref() else { return };
    if fp.micro.events.is_empty() || f.bars.is_empty() {
        return;
    }
    let sp = if f.bars.len() > 1 { f.x(1) - f.x(0) } else { f.view.spacing };
    let iv = f.iv_ms.max(1);
    // in the bar it falls in, as much of its width as of its time
    let x = |t: i64| {
        let i = f.bars.partition_point(|b| b.t <= t).saturating_sub(1);
        f.x(i as i64) - sp / 2.0 + (t - f.bars[i].t) as f32 / iv as f32 * sp
    };
    let (t0, t1) = (f.bars[f.from].t, f.bars[f.to.min(f.bars.len() - 1)].t + iv);
    let mut hovered = None;
    for ev in &fp.micro.events {
        let mid = (ev.start + ev.time) / 2;
        if mid < t0 || mid >= t1 {
            continue;
        }
        let at = pos2(x(mid), f.y(ev.price));
        let color = col(if ev.bid { f.palette.up } else { f.palette.down });
        let r = 4.0;
        if ev.iceberg {
            cv.border(Rect::from_center_size(at, vec2(2.0 * r, 2.0 * r)), 1.5, color);
        } else {
            let d = r * std::f32::consts::SQRT_2;
            cv.convex(&[at - vec2(0.0, d), at + vec2(d, 0.0), at + vec2(0.0, d), at - vec2(d, 0.0)], color.gamma_multiply(0.9));
        }
        if f.pointer.is_some_and(|p| (p.x - at.x).abs() <= 6.0 && (p.y - at.y).abs() <= 6.0) {
            hovered = Some(ev);
        }
    }
    let (Some(ev), Some(p)) = (hovered, f.pointer) else { return };
    let words = app.m.micro_text(&c.symbol, ev);
    let font = text::font(11.5, 400);
    let ink = col(f.palette.text);
    let size = cv.painter().layout_no_wrap(words.clone(), font.clone(), ink).size();
    let min = pos2((p.x + 12.0).min(f.plot.max.x - size.x - 12.0), p.y + 12.0);
    let area = Rect::from_min_size(min, size + vec2(12.0, 8.0));
    cv.fill_rounded(area, col(f.palette.bg), 4.0);
    cv.border(area, 1.0, col(f.palette.line));
    cv.label(min.x + 6.0, area.center().y, &words, &font, ink, rb_ui::canvas::Align::Start);
}

/// What goes under the bars: gamma bands, the liquidation map and the book's
/// heatmap.
pub fn paint_under(app: &mut App, cv: &mut Canvas, f: &Frame) {
    draw_gex_bands(app, cv, f);
    draw_heatmap(app, cv, f);
    draw_liq_map(app, cv, f);
}

/// What goes over the bars: liquidations, gamma levels, the book's walls.
pub fn paint_over(app: &mut App, cv: &mut Canvas, f: &Frame) {
    draw_liq_bubbles(app, cv, f);
    draw_gex_levels(app, cv, f);
    draw_book_walls(app, cv, f);
}

/// Marks the walls of the chart's market's book at the right of the candles, at
/// their prices: a bar as long as they are big, green bid, red asked.
fn draw_book_walls(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(book) = app.m.c().and_then(|c| app.m.books.feeds.get(&c.symbol)) else { return };
    let most = book.walls.iter().fold(0.0_f64, |m, w| m.max(w.qty));
    for w in &book.walls {
        let y = f.y(w.price);
        if y < f.plot.min.y || y > f.plot.max.y {
            continue;
        }
        let len = 8.0 + 48.0 * (w.qty / most) as f32;
        let color = if w.bid { f.palette.up } else { f.palette.down };
        cv.fill_rounded(Rect::from_min_size(pos2(f.plot.max.x - len, y - 1.5), vec2(len, 3.0)), col(color.alpha(0.85)), 1.5);
    }
}

/// Draws the chart's market's book heatmap behind the candles: each tile
/// stretched over the time its columns span, its rows over their prices.
fn draw_heatmap(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let Some(c) = app.m.c() else { return };
    if !c.indicators.iter().any(|i| i.kind == "heatmap" && i.shows_on(&c.interval)) {
        return;
    }
    let sym = c.symbol.clone();
    let st = &app.m.set.chart;
    let bg = st.background.or(f.palette.bg);
    let dark = i32::from(bg.r) + i32::from(bg.g) + i32::from(bg.b) < 3 * 128;
    let Some(book) = app.m.books.feeds.get_mut(&sym) else { return };
    let (Some(first_t), Some(last_t)) = (book.depth.first().map(|c| c.t), book.depth.last().map(|c| c.t)) else { return };
    if book.step <= 0.0 || f.bars.is_empty() {
        return;
    }
    book.heat.update(&book.depth, dark);
    let x = |t: i64| {
        let i = f.bars.partition_point(|b| b.t <= t).saturating_sub(1);
        f.x(i as i64) - f.view.spacing / 2.0 + (t - f.bars[i].t) as f32 / f.iv_ms as f32 * f.view.spacing
    };
    let (t0, t1) = (f.bars[f.from].t, f.bars[f.to].t + f.iv_ms);
    let (hi, lo) = (book.heat.hi, book.heat.lo);
    let top = f.y((f64::from(hi) + 0.5) * book.step);
    let bottom = f.y((f64::from(lo) - 0.5) * book.step);
    let tile_ms = HEAT_TILE_W * 1000;
    let (first, last) = (t0.max(first_t) / tile_ms, (t1 - 1).min(last_t) / tile_ms);
    book.heat.tiles.retain(|&k, _| k >= first && k <= last);
    app.flow.heat.retain(|(s, k), _| *s != sym || (*k >= first && *k <= last));
    let lut = heat_lut(if dark { &HEAT_DARK } else { &HEAT_LIGHT });
    let tint = egui::Color32::from_white_alpha((HEAT_ALPHA * 255.0) as u8);
    for k in first..=last {
        let start = k * tile_ms;
        let (a0, a1) = (start.max(t0), (start + tile_ms).min(t1));
        if a0 >= a1 {
            continue;
        }
        let tile = book.heat.tile(k, &book.depth);
        if tile.indices.is_empty() {
            continue;
        }
        let key = (sym.clone(), k);
        if app.flow.heat.get(&key).is_none_or(|(id, _)| *id != tile.id) {
            let rgba: Vec<u8> = tile.indices.iter().flat_map(|&i| {
                let (r, g, b, a) = lut[usize::from(i)];
                [r, g, b, (a * 255.0).round() as u8]
            }).collect();
            let image = egui::ColorImage::from_rgba_unmultiplied([tile.width, tile.height as usize], &rgba);
            let texture = cv.painter().ctx().load_texture("heatmap", image, egui::TextureOptions::NEAREST);
            app.flow.heat.insert(key.clone(), (tile.id, texture));
        }
        let Some((_, texture)) = app.flow.heat.get(&key) else { continue };
        let uv = Rect::from_min_max(pos2((a0 - start) as f32 / tile_ms as f32, 0.0), pos2((a1 - start) as f32 / tile_ms as f32, 1.0));
        cv.image(texture.id(), Rect::from_min_max(pos2(x(a0), top), pos2(x(a1), bottom)), uv, tint);
    }
}

/// Dollars' color: the rising one for positive, the falling for negative.
fn gex_ink(v: f64, k: &rb_core::style::Palette) -> rb_core::style::Color {
    if v < 0.0 { k.down } else { k.up }
}

/// A level's color: its GEX's, the magnet the accent.
fn gex_level_ink(l: &GexLevel, k: &rb_core::style::Palette) -> rb_core::style::Color {
    if l.kind == GexLevelKind::Magnet { k.accent } else { gex_ink(l.gex, k) }
}

/// Shades each strike's price band on the chart, faintly, by the sign and size
/// of its net GEX, under the bars.
fn draw_gex_bands(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(r) = app.m.gex_on_chart() else { return };
    let top = r.strikes.iter().filter(|st| (st.strike / r.spot - 1.0).abs() <= 0.3).fold(0.0_f64, |m, st| m.max(st.net.abs()));
    if top <= 0.0 {
        return;
    }
    for (i, st) in r.strikes.iter().enumerate() {
        let alpha = (0.10 * st.net.abs() / top) as f32;
        if alpha < 0.01 {
            continue;
        }
        let below = if i > 0 { (st.strike - r.strikes[i - 1].strike) * 0.4 } else { st.strike * 0.005 };
        let above = r.strikes.get(i + 1).map_or(st.strike * 0.005, |n| (n.strike - st.strike) * 0.4);
        let (y0, y1) = (f.y(st.strike + above), f.y(st.strike - below));
        if y1 < f.plot.min.y || y0 > f.plot.max.y {
            continue;
        }
        cv.fill(Rect::from_min_size(pos2(f.plot.min.x, y0), vec2(f.plot.width(), (y1 - y0).max(1.0))), col(gex_ink(st.net, &f.palette).alpha(alpha)));
    }
}

/// Draws the key levels as dashed lines, each named with its distance from the
/// price at the plot's right edge, the labels making way for each other
/// leftwards.
fn draw_gex_levels(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(r) = app.m.gex_on_chart() else { return };
    let k = &f.palette;
    let font = text::font(10.5, 600);
    let pct = |p: f64| pct_text((p / r.spot - 1.0) * 100.0, 1);
    let mut placed: Vec<Rect> = Vec::new();
    // out of sight: marked at the edge they lie past
    let (mut above, mut below) = (Vec::new(), Vec::new());
    let tag = |cv: &mut Canvas, rect: Rect, words: &str, color: egui::Color32| {
        cv.fill_rounded(rect, col(k.bg.alpha(0.75)), 3.0);
        cv.label(rect.min.x + 4.0, rect.center().y, words, &font, color, Align::Start);
    };
    for l in &r.levels {
        let y = cv.mid(f.y(l.price));
        if y < f.plot.min.y {
            above.push(*l);
            continue;
        }
        if y > f.plot.max.y {
            below.push(*l);
            continue;
        }
        let mut color = gex_level_ink(l, k);
        let mut w = f.px;
        if l.kind != GexLevelKind::Rank {
            w = 1.0;
        } else {
            color = color.alpha(0.75);
        }
        cv.dash(pos2(f.plot.min.x, y), pos2(f.plot.max.x, y), w, col(color.alpha(0.8)), LineStyle::Dashed);
        let words = format!("{} {}", gex_level_name(l), pct(l.price));
        let size = cv.text_size(&words, &font);
        let mut rect = Rect::from_min_size(pos2(f.plot.max.x - 8.0 - size.x - 8.0, y - size.y - 3.0), vec2(size.x + 8.0, size.y + 2.0));
        let mut moved = true;
        while moved {
            moved = false;
            for o in &placed {
                if rect.intersects(*o) {
                    rect = rect.translate(vec2(o.min.x - rect.width() - 4.0 - rect.min.x, 0.0));
                    moved = true;
                }
            }
        }
        if rect.min.x < f.plot.min.x {
            continue;
        }
        placed.push(rect);
        tag(cv, rect, &words, col(color));
    }
    // The nearest first, stacked in from the edge.
    above.sort_by(|a, b| a.price.total_cmp(&b.price));
    below.sort_by(|a, b| b.price.total_cmp(&a.price));
    for (levels, arrow, top) in [(above, "↑", true), (below, "↓", false)] {
        let mut at = if top { f.plot.min.y + 4.0 } else { f.plot.max.y - 4.0 };
        for l in levels {
            let words = format!("{arrow} {} {} {}", gex_level_name(&l), comma_price(&app.m, app.m.c().map_or("", |c| &c.symbol), l.price), pct(l.price));
            let size = cv.text_size(&words, &font);
            let h = size.y + 2.0;
            let y = if top { at } else { at - h };
            let rect = Rect::from_min_size(pos2(f.plot.max.x - 8.0 - size.x - 8.0, y), vec2(size.x + 8.0, h));
            if rect.min.y < f.plot.min.y || rect.max.y > f.plot.max.y || rect.min.x < f.plot.min.x {
                break;
            }
            tag(cv, rect, &words, col(gex_level_ink(&l, k)));
            at += if top { h + 2.0 } else { -(h + 2.0) };
        }
    }
}

/// Draws the chart's liquidation map behind the candles: each of its columns
/// over the time it stands for, the newest on to the right edge, each band of
/// prices as strong as what waits there against the map's scale.
fn draw_liq_map(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(win) = app.m.liq_map_win() else { return };
    let Some(s) = app.m.c().and_then(|c| c.lmap.as_ref()) else { return };
    let m = &s.m;
    if m.scale <= 0.0 || f.bars.is_empty() || m.times.is_empty() || m.bins == 0 || s.win != win {
        return;
    }
    let iv_ms = f.iv_ms.max(1);
    let period = LIQ_MAP_WINDOWS[s.win].period_ms;
    // where time t is on the chart
    let at = |t: i64| {
        let i = f.bars.partition_point(|b| b.t <= t);
        if i == 0 {
            return f32::NEG_INFINITY;
        }
        let i = i - 1;
        f.x(i as i64) + ((t - f.bars[i].t) as f32 / iv_ms as f32 - 0.5) * f.view.spacing
    };
    let ramp: [egui::Color32; 17] = std::array::from_fn(|i| {
        let t = i as f32 / 16.0;
        col(LIQ_MAP_LOW.mix(LIQ_MAP_HIGH, t).alpha(0.05 + 0.25 * t))
    });
    let step = (m.range.max - m.range.min) / m.bins as f64;
    let edges: Vec<f32> = (0..=m.bins).map(|i| cv.snap(f.y(m.range.min + i as f64 * step))).collect();
    for (c, &t) in m.times.iter().enumerate() {
        let x0 = at(t);
        let x1 = if c == m.times.len() - 1 { f.plot.max.x } else { at(t + period) };
        if !x0.is_finite() || x1 < f.plot.min.x || x0 > f.plot.max.x {
            continue;
        }
        let (x0, x1) = (cv.snap(x0), cv.snap(x0 + (x1 - x0).max(1.0)));
        let levels = &m.levels[c * m.bins..(c + 1) * m.bins];
        let mut b = 0;
        while b < m.bins {
            let mut e = b + 1;
            while e < m.bins && levels[e] == levels[b] {
                e += 1;
            }
            let (top, bottom) = (edges[e], edges[b].max(edges[e] + 1.0));
            if levels[b] != 0 && bottom > f.plot.min.y && top < f.plot.max.y {
                cv.fill(Rect::from_min_max(pos2(x0, top), pos2(x1, bottom)), ramp[usize::from(levels[b])]);
            }
            b = e;
        }
    }
}

/// Draws, over the candles, the liquidations of the 爆仓 panes on the chart as
/// large as their parameter or larger: a circle at the price and bar each was
/// filled in, its area as its notional, red for a long's, green for a short's.
fn draw_liq_bubbles(app: &App, cv: &mut Canvas, f: &Frame) {
    let Some(c) = app.m.c() else { return };
    let Some(feed) = app.m.liqs.feeds.get(&c.symbol) else { return };
    if f.bars.is_empty() {
        return;
    }
    let mut floor = f64::INFINITY;
    for ind in c.indicators.iter().filter(|i| i.shows_on(&c.interval)) {
        if let Some(&p) = ind.params.get(LIQ_BUBBLE)
            && p > 0.0
            && kind_of(&ind.kind).is_some_and(|k| k.live.is_some_and(|l| l.reads_liqs()))
        {
            floor = floor.min(p);
        }
    }
    if floor.is_infinite() {
        return;
    }
    let (lo, hi) = (f.bars[f.from].t, f.bars[f.to].t + f.iv_ms);
    for l in feed.list.iter().filter(|l| l.notional >= floor && l.t >= lo && l.t < hi) {
        let i = f.bars.partition_point(|b| b.t <= l.t);
        if i == 0 {
            continue;
        }
        let r = (4.0 * (l.notional / floor).sqrt() as f32).min(28.0);
        let color = if l.long { f.palette.down } else { f.palette.up };
        let at = pos2(f.x(i as i64 - 1), f.y(l.price));
        if at.y + r < f.plot.min.y || at.y - r > f.plot.max.y {
            continue;
        }
        cv.circle(at, r, col(color.alpha(0.35)));
        cv.ring(at, r - 0.5, 1.0, col(color.alpha(0.9)));
    }
}

pub fn toggle_book(app: &mut App) {
    app.m.set.order_book = !app.m.set.order_book;
    app.m.sync_order_book();
    app.m.save();
}

pub fn panel_width(name: &str) -> f32 {
    if name == "盘口深度" { ORDER_BOOK_WIDTH } else { GEX_WIDTH }
}

pub fn panels(app: &App) -> Vec<&'static str> {
    let mut out = Vec::new();
    if app.m.set.order_book {
        out.push("盘口深度");
    }
    if app.m.set.gex {
        out.push("期权 Gamma（GEX）");
    }
    out
}

pub fn panel(app: &mut App, ui: &mut Ui, name: &str) {
    let k = theme::palette(ui.ctx());
    ui.painter().rect_filled(ui.max_rect(), egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, k.bg.to32());
    if name == "盘口深度" {
        book_panel::show(app, ui);
    } else {
        gex_panel::show(app, ui);
    }
}

pub fn dialogs(app: &mut App, _ctx: &egui::Context) {
    // As Go does each frame: the streams follow what reads them.
    app.m.sync_books();
    app.m.sync_liqs();
}

#[cfg(test)]
mod tests {
    use rb_core::Model;
    use rb_market::Trade;

    use crate::testing::Harness;

    /// A market with no trades greys the order flow kinds out in the list and
    /// says why.
    #[test]
    fn flow_kinds_need_trades() {
        let mut m = Model::test();
        m.c_mut().unwrap().symbol = "CME:ES".into();
        let h = Harness::with(m);
        let m = &h.app().m;
        for (key, why) in [("cvd", "需要逐笔成交：只支持币安现货和永续"), ("micro", "需要逐笔成交和实时盘口：只支持币安现货和永续")] {
            let kind = rb_core::indicator::kind_of(key).unwrap();
            assert_eq!(kind.live.unwrap().status(m), (rb_lang::t(why), false), "{key}");
        }
    }

    /// The kind streams the chart's trades and book, runs the trades streamed
    /// through the detectors, says in the legend how many it found since when,
    /// and alerts of them where asked to.
    #[test]
    fn micro_kind() {
        let mut h = Harness::new();
        let m = &mut h.app_mut().m;
        let id = m.add_indicator("micro").unwrap();
        m.c_mut().unwrap().indicators.iter_mut().find(|i| i.id == id).unwrap().params[0] = 1.0; // 警报
        h.app_mut().m.sync_chart();
        h.run();
        let m = &mut h.app_mut().m;
        let iv = m.interval_ms();
        let fp = m.c_mut().unwrap().fp.as_mut().expect("no trades coming");
        let step = fp.step;
        let bar = *m.c().unwrap().bars.last().unwrap();
        let base = bar.t + 300_000;
        let tr = |price: f64, buy: bool, t: i64| Trade { t, price: price * step, qty: 1.0, buy, ..Default::default() };
        let mut trades = Vec::new();
        for w in 0..6i64 {
            for i in 0..10i64 {
                trades.push(tr(100.0 + (i % 2) as f64, i % 2 == 1, base + w * 10_000 + i * 500));
            }
        }
        for i in 0..30i64 {
            trades.push(tr(100.0, false, base + 60_000 + i * 100));
        }
        trades.push(tr(101.0, true, base + 69_000));
        trades.push(tr(101.0, true, base + 70_000));
        m.c_mut().unwrap().fp.as_mut().unwrap().streamed(&trades);
        m.micro_trades(&trades);
        let events = m.c().unwrap().fp.as_ref().unwrap().micro.events.clone();
        assert!(events.len() == 1 && events[0].bid && events[0].price == 100.0 * step, "found {events:?}");
        let text = m.micro_text("BTCUSDT", &events[0]);
        assert!(m.custom.notices.last().is_some_and(|n| n.text.contains(&text)), "no alert");
        h.run();
        assert!(painted(&h).iter().any(|s| s.contains("起 1 个")) || h.has_text("起 1 个"), "the legend does not count what was found");

        // One at the newest bar's middle and close: the pointer over it says
        // what it was.
        let m = &mut h.app_mut().m;
        let ev = rb_core::micro::MicroEvent { bid: true, price: bar.c, start: bar.t + iv / 2 - 5_000, time: bar.t + iv / 2 + 5_000, volume: 12.0, ratio: 2.0, ..Default::default() };
        let words = m.micro_text("BTCUSDT", &ev);
        m.c_mut().unwrap().fp.as_mut().unwrap().micro.events.push(ev);
        h.run();
        assert!(!painted(&h).contains(&words));
        let app = h.app();
        let frame = app.charts.frame(app.m.active_id()).expect("the chart is drawn");
        let at = egui::pos2(frame.x(frame.bars.len() as i64 - 1), frame.y(bar.c));
        h.hover_at(at);
        assert!(painted(&h).contains(&words), "hovering the mark says nothing");
    }

    /// Every text painted in the last frame.
    pub(super) fn painted(h: &Harness) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.kit.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    fn set_view(h: &mut Harness, spacing: f32) {
        h.app_mut().m.c_mut().unwrap().view.spacing = spacing;
        h.run();
    }

    /// 200 trades in each of the last `n` bars, `scale` times the quantity.
    fn fill(h: &mut Harness, n: usize, scale: f64) {
        let m = &mut h.app_mut().m;
        let iv = m.interval_ms();
        let c = m.c_mut().unwrap();
        let bars = c.bars.clone();
        let fp = c.fp.as_mut().expect("no footprint started");
        fp.bars.clear();
        let mut id = 1;
        for b in &bars[bars.len() - n..] {
            let trades: Vec<Trade> = (0..200)
                .map(|j| {
                    id += 1;
                    let price = b.l + (b.h - b.l) * f64::from(j * 37 % 200) / 200.0;
                    Trade { id, t: b.t + i64::from(j) * 1000, price, qty: scale * (0.1 + f64::from(j % 7) * 0.3), buy: j % 3 == 0 }
                })
                .collect();
            fp.add(&trades, &bars, iv);
        }
        fp.cover(i64::MIN);
        h.run();
    }

    /// The bars' quantities and deltas, as painted: what ends in K.
    fn thousands(h: &Harness) -> usize {
        painted(h).iter().filter(|s| s.ends_with('K')).count()
    }

    #[test]
    fn footprint_picked_from_the_menu_keeps_the_zoom() {
        let mut h = Harness::new();
        let before = h.app().m.c().unwrap().view.spacing;
        h.click("图表类型");
        h.click("足迹图");
        assert_eq!(h.app().m.set.chart.kind, "footprint");
        assert_eq!(h.app().m.c().unwrap().view.spacing, before);
        assert!(h.has_text("放大后显示足迹"), "no word to zoom in");
    }

    #[test]
    fn footprint_draws_numbers_when_wide_and_bars_when_narrow() {
        let mut m = Model::test();
        m.set.chart.kind = "footprint".into();
        let mut h = Harness::with(m);
        set_view(&mut h, 96.0);
        assert!(h.has_text("足迹图载入成交中…"), "no word of the trades coming");
        fill(&mut h, 40, 1000.0);
        assert!(!h.has_text("足迹图载入成交中…"), "still loading with every trade in");
        assert!(thousands(&h) > 20, "wide bars draw no numbers: {}", thousands(&h));
        set_view(&mut h, 30.0);
        assert_eq!(thousands(&h), 0, "numbers drawn at 30 points");
        set_view(&mut h, 8.0);
        assert!(h.has_text("放大后显示足迹"), "no word to zoom in");
    }

    #[test]
    fn footprint_unsupported_market() {
        let mut m = Model::test();
        m.c_mut().unwrap().symbol = "CME:ES".into();
        let mut h = Harness::with(m);
        h.click("图表类型");
        h.click("足迹图");
        assert_eq!(h.app().m.set.chart.kind, "", "picked");
        h.app_mut().m.set.chart.kind = "footprint".into();
        h.run();
        assert!(h.app().m.c().unwrap().fp.is_none());
        assert!(h.has_text("足迹图目前只支持币安现货和永续"), "no hint");
    }

    #[test]
    fn gex_opens_from_the_tools_menu() {
        let mut h = Harness::new();
        h.click("工具");
        h.click("期权 Gamma（GEX）");
        assert!(h.app().m.set.gex);
        let spot = h.app().m.c().unwrap().bars.last().unwrap().c;
        let k0 = (spot / 1000.0).round() * 1000.0;
        let now = chrono::Utc::now();
        let opt = |strike, call, oi, days| rb_market::deribit::DeribitOption {
            strike,
            call,
            oi,
            iv: 0.45,
            underlying: spot,
            index: spot,
            expiry: now + chrono::Duration::days(days),
        };
        let options = [opt(k0, true, 900.0, 1), opt(k0 + 2000.0, true, 1500.0, 9), opt(k0 - 2000.0, false, 1800.0, 9)];
        h.app_mut().m.gex.report = rb_core::gex::build_gex("BTC", &options, now.timestamp_millis());
        h.run();
        for want in ["BTC · Deribit · 刚刚更新", "正 Gamma · 波动被压制", "零 Gamma 价", "看涨阻力", "看跌支撑", "磁吸", "行权价", "2-7DTE", "合计"] {
            assert!(h.has_text(want) || painted(&h).iter().any(|s| s.contains(want)), "GEX panel missing {want}");
        }
        assert!(painted(&h).iter().any(|s| s.starts_with("磁吸 ")), "no magnet level on the chart");
        h.click("关闭期权 Gamma");
        assert!(!h.app().m.set.gex);
    }
}
