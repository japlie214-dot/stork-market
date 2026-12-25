//! orderbook.go's panel: the depth curve, the buy/sell balance, the walls, the
//! ladder with its cumulative depth bars and the spread, and the footer.

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use rb_core::{
    bottombar::BOTTOM_BAR_H,
    orderbook::{BookMetrics, ORDER_BOOK_LEVELS, compute_book_metrics, format_order_qty, format_spread_bps},
    style::Palette,
};
use rb_lang::{t, tf};
use rb_market as market;
use rb_ui::kit::{icons, text};

use super::common::{self, HEADER_H};
use crate::{
    app::App,
    util::{col, comma_price},
};

const PAD: f32 = 10.0;
const TOTAL_W: f32 = 72.0;
const ROW_H: f32 = 24.0;
const SPREAD_H: f32 = 42.0;
const CURVE_H: f32 = 92.0;

/// Takes the next `h` points from the top of `rest`.
fn take(rest: &mut Rect, h: f32) -> Rect {
    let (top, below) = rest.split_top_bottom_at_y((rest.min.y + h).min(rest.max.y));
    *rest = below;
    top
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let sym = app.m.active_cell().symbol.clone();
    if app.m.ob.symbol != sym {
        app.m.sync_order_book();
    }
    let k = crate::chart::palette(app);
    let (muted, ink) = (col(k.muted), col(k.text));
    let supported = market::supports_depth(&sym);
    let mut rest = ui.max_rect();
    let head = take(&mut rest, HEADER_H);
    let name = app.m.order_book_symbol_name(&sym);
    let refresh_name = t("刷新盘口");
    let h = common::header(ui, head, &k, &t("盘口深度"), &name, 11.5, supported.then_some(refresh_name.as_str()), &t("关闭盘口深度"));
    if h.close {
        super::toggle_book(app);
        return;
    }
    if h.refresh {
        app.m.refresh_order_book();
    }
    if !supported {
        let words = t("当前品种不支持实时 L2 盘口（支持 Binance、Bybit、Gate 现货与永续合约）");
        common::message(ui, rest, Some((icons::ORDER_BOOK, muted.gamma_multiply(0.55))), &[(&words, 12.5, 400, muted)], None);
        return;
    }
    let ob = &app.m.ob;
    let has_book = !ob.book.bids.is_empty() || !ob.book.asks.is_empty();
    if !has_book && !ob.err.is_empty() {
        let (title, err) = (t("盘口深度加载失败"), ob.err.clone());
        if common::message(ui, rest, None, &[(&title, 13.5, 600, ink), (&err, 11.5, 400, muted)], Some(&t("重试"))) {
            app.m.refresh_order_book();
        }
        return;
    }
    if !has_book {
        let words = if ob.loading { t("正在加载盘口深度…") } else { t("暂无盘口数据") };
        common::message(ui, rest, None, &[(&words, 12.5, 400, muted)], None);
        return;
    }

    let book = ob.book.clone();
    let metrics = compute_book_metrics(&book);
    let curve = take(&mut rest, CURVE_H);
    depth_curve(ui, curve, &book, &metrics, &k);
    common::line(ui, &k, curve.x_range(), curve.max.y - 0.5);
    imbalance(ui, take(&mut rest, 39.0), &metrics, &k);
    let mut wall = 0.0;
    if let Some(f) = app.m.books.feeds.get(&app.m.ob.symbol) {
        wall = f.wall;
        walls(app, ui, take(&mut rest, ROW_H), &k);
    }

    let cols = take(&mut rest, ROW_H);
    let p = ui.painter().clone();
    let y = cols.center().y;
    text::paint(&p, pos2(cols.min.x + PAD, y), Align2::LEFT_CENTER, t("价格"), 11.0, 400, muted);
    text::paint(&p, pos2(cols.max.x - PAD - TOTAL_W - 4.0, y), Align2::RIGHT_CENTER, t("数量"), 11.0, 400, muted);
    text::paint(&p, pos2(cols.max.x - PAD, y), Align2::RIGHT_CENTER, t("累计"), 11.0, 400, muted);
    common::line(ui, &k, cols.x_range(), cols.max.y - 0.5);

    let asks = &book.asks[..book.asks.len().min(ORDER_BOOK_LEVELS)];
    let bids = &book.bids[..book.bids.len().min(ORDER_BOOK_LEVELS)];
    let max_cum = [asks, bids].iter().filter_map(|s| s.last()).fold(0.0_f64, |m, l| rb_lang::go::max(m, l.total));

    let (rest, footer) = rest.split_top_bottom_at_y((rest.max.y - BOTTOM_BAR_H).max(rest.min.y));
    let stale_h = if app.m.ob.err.is_empty() { 0.0 } else { 28.0 };
    let (ladder, stale) = rest.split_top_bottom_at_y((rest.max.y - stale_h).max(rest.min.y));
    let mut alert = None;
    ui.scope_builder(UiBuilder::new().max_rect(ladder), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(ladder));
        egui::ScrollArea::vertical().id_salt("ob-ladder").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let row = |ui: &mut Ui, i: usize, l: &market::DepthLevel, bid: bool| {
                let price = comma_price(&app.m, &sym, l.price);
                let side = col(if bid { k.up } else { k.down });
                let name = if bid { tf!("买盘 %s", price) } else { tf!("卖盘 %s", price) };
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                let response = ui.interact(rect, ui.scope_id().with((bid, i)), Sense::click());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("点击在此价格创建警报"));
                let p = ui.painter();
                if response.hovered() {
                    p.rect_filled(rect, 0.0, col(k.hover));
                }
                let frac = if max_cum > 0.0 { (l.total / max_cum).clamp(0.0, 1.0) as f32 } else { 0.0 };
                if frac > 0.0 {
                    let bar = Rect::from_min_max(pos2(rect.max.x - rect.width() * frac, rect.min.y + 1.0), pos2(rect.max.x, rect.max.y - 1.0));
                    let tint = if bid { k.up } else { k.down };
                    p.rect_filled(bar, 0.0, col(tint.alpha(0.18)));
                }
                // a wall: its quantity bold in its side's color, and a bar at its left
                let is_wall = wall > 0.0 && l.qty >= wall;
                if is_wall {
                    p.rect_filled(Rect::from_min_max(pos2(rect.min.x, rect.min.y + 2.0), pos2(rect.min.x + 3.0, rect.max.y - 2.0)), 0.0, side);
                }
                let y = rect.center().y;
                text::paint(p, pos2(rect.min.x + PAD, y), Align2::LEFT_CENTER, price, 11.5, 500, side);
                let (weight, qty_ink) = if is_wall { (700, side) } else { (400, ink) };
                text::paint(p, pos2(rect.max.x - PAD - TOTAL_W - 4.0, y), Align2::RIGHT_CENTER, format_order_qty(l.qty), 11.5, weight, qty_ink);
                text::paint(p, pos2(rect.max.x - PAD, y), Align2::RIGHT_CENTER, format_order_qty(l.total), 11.5, 400, muted);
                response.clicked().then_some(l.price)
            };
            // Highest to lowest, so the best ask and bid sit by the spread.
            for (i, l) in asks.iter().enumerate().rev() {
                alert = row(ui, i, l, false).or(alert);
            }
            spread(app, ui, &sym, &metrics, &k);
            for (i, l) in bids.iter().enumerate() {
                alert = row(ui, i, l, true).or(alert);
            }
        });
    });

    // A poll that failed, under the last good book.
    if stale_h > 0.0 {
        ui.painter().rect_filled(stale, 0.0, col(k.field));
        common::line(ui, &k, stale.x_range(), stale.min.y + 0.5);
        let retry = t("重试");
        let w = text::width(ui.painter(), &retry, 10.5, 400) + 12.0;
        let button = Rect::from_min_size(pos2(stale.max.x - PAD - w, stale.center().y - 10.0), vec2(w, 20.0));
        let response = ui.interact(button, ui.scope_id().with("ob-stale-retry"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &retry));
        if response.hovered() {
            ui.painter().rect_filled(button, 4.0, col(k.hover));
        }
        text::paint(ui.painter(), button.center(), Align2::CENTER_CENTER, retry.clone(), 10.5, 400, col(k.accent));
        let room = Rect::from_min_max(pos2(stale.min.x + PAD, stale.min.y), pos2(button.min.x - 6.0, stale.max.y));
        text::paint_in(ui.painter(), room, &app.m.ob.err, 10.5, 400, col(k.down));
        if response.clicked() {
            app.m.refresh_order_book();
        }
    }

    common::line(ui, &k, footer.x_range(), footer.min.y + 0.5);
    let y = footer.center().y;
    text::paint(ui.painter(), pos2(footer.min.x + PAD, y), Align2::LEFT_CENTER, app.m.venue(&sym), 10.5, 400, muted);
    text::paint(ui.painter(), pos2(footer.max.x - PAD, y), Align2::RIGHT_CENTER, t("点击价格设警报"), 10.5, 400, muted);

    if let Some(price) = alert {
        crate::tools::open_alerts(app, Some(price));
    }
}

/// The bids' share of the book, in words and as a bar.
fn imbalance(ui: &mut Ui, rect: Rect, m: &BookMetrics, k: &Palette) {
    let none = m.total_bid_qty + m.total_ask_qty == 0.0;
    let ratio = if none { 0.5 } else { m.bid_ratio as f32 };
    let bid = if none { 50 } else { (m.bid_ratio * 100.0).round() as i64 };
    let p = ui.painter();
    let y = rect.min.y + 13.0;
    text::paint(p, pos2(rect.min.x + 12.0, y), Align2::LEFT_CENTER, tf!("买盘 %d%%", bid), 11.0, 600, col(k.up));
    text::paint(p, pos2(rect.max.x - 12.0, y), Align2::RIGHT_CENTER, tf!("卖盘 %d%%", 100 - bid), 11.0, 600, col(k.down));
    let bar = Rect::from_min_size(pos2(rect.min.x + 12.0, rect.max.y - 13.0), vec2(rect.width() - 24.0, 6.0));
    let cut = bar.min.x + bar.width() * ratio;
    let round = |left: bool, right: bool| {
        let (l, r) = (if left { 3 } else { 0 }, if right { 3 } else { 0 });
        CornerRadius { nw: l, sw: l, ne: r, se: r }
    };
    if ratio <= 0.0 {
        p.rect_filled(bar, 3.0, col(k.down));
    } else if ratio >= 1.0 {
        p.rect_filled(bar, 3.0, col(k.up));
    } else {
        p.rect_filled(bar, 3.0, col(k.field));
        if cut - 0.75 > bar.min.x {
            p.rect_filled(Rect::from_min_max(bar.min, pos2(cut - 0.75, bar.max.y)), round(true, false), col(k.up));
        }
        if cut + 0.75 < bar.max.x {
            p.rect_filled(Rect::from_min_max(pos2(cut + 0.75, bar.min.y), bar.max), round(false, true), col(k.down));
        }
    }
    common::line(ui, k, rect.x_range(), rect.max.y - 0.5);
}

/// The walls nearest the mid, a side each; the chart marks them all at its
/// right.
fn walls(app: &App, ui: &mut Ui, rect: Rect, k: &Palette) {
    let Some(f) = app.m.books.feeds.get(&app.m.ob.symbol) else { return };
    let mut job = egui::text::LayoutJob::default();
    let mut add = |words: &str, color: Color32, weight: u16| {
        job.append(words, 0.0, egui::TextFormat::simple(text::font(11.0, weight), color));
    };
    for (bid, name, color) in [(true, "买墙", k.up), (false, "卖墙", k.down)] {
        if !bid {
            add("   ", col(k.muted), 400);
        }
        add(&format!("{} ", t(name)), col(k.muted), 400);
        match f.walls.iter().find(|w| w.bid == bid) {
            None => add("—", col(k.muted), 400),
            Some(w) => {
                add(&format!("{} ", comma_price(&app.m, &app.m.ob.symbol, w.price)), col(color), 600);
                add(&format_order_qty(w.qty), col(k.text), 400);
            }
        }
    }
    // one line, cut off, so that long prices never widen the panel
    job.wrap = egui::text::TextWrapping { max_width: rect.width() - 2.0 * PAD, max_rows: 1, break_anywhere: true, ..Default::default() };
    let words = job.text.clone();
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.min.x + PAD, rect.center().y - galley.size().y / 2.0), galley, col(k.text));
    let response = ui.interact(rect, ui.scope_id().with("ob-walls"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
    response.on_hover_text(tf!("大单墙：挂单量至少 %s 的价位（中位数 4 倍且在前 10%%），主图右侧标出", format_order_qty(f.wall)));
    common::line(ui, k, rect.x_range(), rect.max.y - 0.5);
}

/// The mid price and the spread, between the asks and the bids.
fn spread(app: &App, ui: &mut Ui, sym: &str, m: &BookMetrics, k: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), SPREAD_H), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, col(k.field));
    common::line(ui, k, rect.x_range(), rect.min.y + 0.5);
    common::line(ui, k, rect.x_range(), rect.max.y - 0.5);
    let x = rect.center().x;
    if !m.valid {
        text::paint(ui.painter(), rect.center(), Align2::CENTER_CENTER, "—", 12.5, 600, col(k.muted));
        return;
    }
    let mid = comma_price(&app.m, sym, m.mid_price);
    let words = tf!("价差 %s · %s bps", comma_price(&app.m, sym, m.spread), format_spread_bps(m.spread_bps));
    text::paint(ui.painter(), pos2(x, rect.center().y - 7.0), Align2::CENTER_CENTER, mid, 13.0, 700, col(k.text));
    text::paint(ui.painter(), pos2(x, rect.center().y + 9.0), Align2::CENTER_CENTER, words, 10.5, 400, col(k.muted));
}

/// The cumulative depth as two staircases: the bids left of the middle, the
/// asks right of it, as far out as they are from the mid price.
fn depth_curve(ui: &Ui, r: Rect, ob: &market::OrderBook, m: &BookMetrics, k: &Palette) {
    if r.width() <= 24.0 || r.height() <= 24.0 || m.max_cum_qty <= 0.0 {
        return;
    }
    let (left, right) = (r.min.x + 6.0, r.max.x - 6.0);
    let (top, bottom) = (r.min.y + 10.0, r.max.y - 8.0);
    let mid = r.center().x;
    let plot_h = (bottom - top).max(8.0);
    let scale_y = m.max_cum_qty * 1.08;
    let y_of = |cum: f64| bottom - (cum / scale_y).clamp(0.0, 1.0) as f32 * plot_h;

    let p = ui.painter();
    let s = p.pixels_per_point();
    let px = 1.0 / s;
    let snap = |v: f32| ((v * s).floor() + 0.5) / s;
    p.line_segment([pos2(left, snap(bottom)), pos2(right, snap(bottom))], Stroke::new(px, col(k.line)));
    p.extend(Shape::dashed_line(&[pos2(snap(mid), top), pos2(snap(mid), bottom)], Stroke::new(px, col(k.muted.alpha(0.35))), 4.0, 3.0));

    // the price span, the same both sides of the mid
    let reference = |levels: &[market::DepthLevel]| if m.mid_price > 0.0 { m.mid_price } else { levels[0].price };
    let bid_span = ob.bids.last().map_or(0.0, |l| (reference(&ob.bids) - l.price).max(0.0));
    let ask_span = ob.asks.last().map_or(0.0, |l| (l.price - reference(&ob.asks)).max(0.0));
    let span = bid_span.max(ask_span);

    let clip = Rect::from_min_max(pos2(left, r.min.y), pos2(right, r.max.y));
    let cp = p.with_clip_rect(clip.intersect(p.clip_rect()));
    for (levels, start, edge, color) in [(&ob.bids, mid - 2.0, left, k.up), (&ob.asks, mid + 2.0, right, k.down)] {
        if levels.is_empty() {
            continue;
        }
        let from = reference(levels);
        let fill = col(color.alpha(0.22));
        let (mut x0, mut y0) = (start, bottom);
        let mut points = vec![pos2(x0, y0)];
        for (i, l) in levels.iter().enumerate() {
            let mut fraction = i as f32 / levels.len() as f32;
            if span > 0.0 && (l.price - from) * f64::from(edge - start) >= 0.0 {
                fraction = ((l.price - from).abs() / span).min(1.0) as f32;
            }
            let x = start + (edge - start) * fraction;
            let y = y_of(l.total);
            if i > 0 {
                cp.rect_filled(Rect::from_two_pos(pos2(x0, y0), pos2(x, bottom)), 0.0, fill);
            }
            points.extend([pos2(x, y0), pos2(x, y)]);
            (x0, y0) = (x, y);
        }
        cp.rect_filled(Rect::from_two_pos(pos2(x0, y0), pos2(edge, bottom)), 0.0, fill);
        points.push(pos2(edge, y0));
        points.dedup();
        cp.add(Shape::line(points, Stroke::new(1.7, col(color))));
    }
    // the deeper side's total, in the valley above the spread
    text::paint(p, pos2(mid, r.min.y + 8.0), Align2::CENTER_CENTER, format_order_qty(m.max_cum_qty), 9.5, 400, col(k.muted));
}
