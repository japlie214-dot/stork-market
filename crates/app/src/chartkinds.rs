//! How the bars are drawn for each chart type (draw.go's `drawBars`), their
//! colors, and what of the price data is shaded or marked behind them.
//!
//! Footprint charts are drawn by flow.rs.

use egui::{Color32, Rect, pos2, vec2};
use rb_core::{
    chart::AXIS_W,
    extended::{POST_COLOR, PRE_COLOR},
    style::{Palette, Style},
};
use rb_lang::t;
use rb_market::{Bar, Session, us_session};
use rb_ui::{
    canvas::{Align, BarColors, Bars, CandleStyle, Canvas, LineStyle, Ohlc, on_color},
    kit::text,
};

use crate::{app::App, chart::Frame, util::col};

/// Whether `bars[i]` counts as up: by its own move, or by the move from the
/// last close (ignored for Heikin Ashi and Renko, whose direction is their own
/// body's).
pub fn rising(st: &Style, bars: &[Bar], i: usize) -> bool {
    let b = bars[i];
    if st.prev_close && st.kind != "heikin" && st.kind != "renko" && i > 0 {
        return b.c >= bars[i - 1].c;
    }
    b.c >= b.o
}

/// A rising or falling bar's color for what is drawn as a line or as text,
/// which must show on the background.
pub fn ink(k: &Palette, st: &Style, up: bool) -> Color32 {
    let k = k.with_ink(st, st.background.or(k.bg));
    col(if up { k.up } else { k.down })
}

/// The volume's colors: the candles', unless lost on the background.
pub fn volume_colors(f: &Frame, st: &Style) -> (Color32, Color32) {
    let k = &f.palette;
    let bg = st.background.or(k.bg);
    let base = rb_core::style::palette_for(rb_core::style::luma(bg) < 0.5);
    let near = |a: rb_core::style::Color| (rb_core::style::luma(a) - rb_core::style::luma(bg)).abs() < 0.12;
    let pick = |body: rb_core::style::Color, default| if near(body) { default } else { body };
    (col(pick(k.body_up, base.up)), col(pick(k.body_down, base.down)))
}

/// The middle of the closes in sight, where a baseline chart splits.
pub fn baseline_level(bars: &[Bar], from: usize, to: usize) -> f64 {
    let Some(last) = bars.last() else { return 0.0 };
    let to = to.min(bars.len() - 1);
    if to < from {
        return last.c;
    }
    let (lo, hi) = bars[from..=to].iter().fold((bars[from].c, bars[from].c), |(lo, hi), b| (lo.min(b.c), hi.max(b.c)));
    (lo + hi) / 2.0
}

/// The last price's label and line.
pub fn last_color(f: &Frame, st: &Style, base: f64) -> Color32 {
    let n = f.bars.len();
    match st.kind.as_str() {
        "line" | "area" => col(st.line.or(f.palette.accent)),
        "baseline" => ink(&f.palette, st, f.bars[n - 1].c >= base),
        _ => ink(&f.palette, st, rising(st, &f.bars, n - 1)),
    }
}

/// Candles for bars `from` to `to`, as a footprint falls back to.
pub fn paint_candles(app: &App, cv: &mut Canvas, f: &Frame, from: usize, to: usize) {
    let st = &app.m.set.chart;
    let style = candle_style(st, &f.palette);
    let bars = Bars {
        from,
        to,
        spacing: f.view.spacing,
        bw: f.bw,
        x: |i: usize| f.x(i as i64),
        y: |p: f64| f.y(p),
        bar: |i: usize| {
            let b = f.bars[i];
            Ohlc { o: b.o, h: b.h, l: b.l, c: b.c }
        },
    };
    cv.candles(&bars, &style, |_| None);
}

fn candle_style(st: &Style, k: &Palette) -> CandleStyle {
    CandleStyle {
        up: BarColors { body: col(k.body_up), border: col(st.border_up.or(k.body_up)), wick: col(st.wick_up.or(k.body_up)) },
        down: BarColors { body: col(k.body_down), border: col(st.border_down.or(k.body_down)), wick: col(st.wick_down.or(k.body_down)) },
        body: st.body,
        borders: st.borders,
        wick: st.wick,
        hollow: st.kind == "hollow",
        prev_close: st.prev_close && st.kind != "heikin" && st.kind != "renko",
    }
}

/// Draws the bars in sight as the chart type has them.
pub fn paint_bars(app: &mut App, cv: &mut Canvas, f: &Frame, base: f64) {
    if app.m.set.chart.kind == "footprint" {
        crate::flow::footprint(app, cv, f);
        return;
    }
    let st = &app.m.set.chart;
    let k = &f.palette;
    let n = f.bars.len();
    let style = candle_style(st, k);
    let bars = Bars {
        from: f.from,
        to: f.to,
        spacing: f.view.spacing,
        bw: f.bw,
        x: |i: usize| f.x(i as i64),
        y: |p: f64| f.y(p),
        bar: |i: usize| {
            let b = f.bars[i];
            Ohlc { o: b.o, h: b.h, l: b.l, c: b.c }
        },
    };
    let points = || -> Vec<egui::Pos2> {
        // One bar past each edge, so the line runs off the plot.
        (f.from.saturating_sub(1)..=(f.to + 1).min(n - 1)).map(|i| pos2(f.x(i as i64), f.y(f.bars[i].c))).collect()
    };
    match st.kind.as_str() {
        "line" | "area" => {
            let color = col(st.line.or(k.accent));
            let points = points();
            if st.kind == "area" {
                cv.area_gradient(&points, f.plot.max.y, rb_ui::canvas::with_alpha(color, 0.28), rb_ui::canvas::with_alpha(color, 0.02));
            }
            cv.polyline(&points, 2.0, color, rb_ui::canvas::LineStyle::Solid);
        }
        "baseline" => {
            let (up, down) = (ink(k, st, true), ink(k, st, false));
            cv.baseline(&points(), f.y(base), up, down, col(k.muted.alpha(0.6)), f.plot);
        }
        "renko" => cv.bricks(&bars, &style, st.renko_wicks),
        "bars" => cv.ohlc_bars(&bars, |i, _| ink(k, st, rising(st, &f.bars, i))),
        _ => cv.candles(&bars, &style, |_| None),
    }
}

pub(crate) fn session_color(s: Session) -> rb_core::style::Color {
    if s == Session::Pre { PRE_COLOR } else { POST_COLOR }
}

/// 盘前 or 盘后.
pub fn session_name(s: Session) -> String {
    if s == Session::Pre { t("盘前") } else { t("盘后") }
}

/// Tints the pre-market's and the after-hours' bars of a US stock shown with
/// its extended hours, a run of them at a time.
pub fn shade_sessions(app: &mut App, cv: &mut Canvas, f: &Frame) {
    if !app.m.eth() || app.m.c().is_some_and(|c| c.replay.picking) {
        return;
    }
    let spacing = f.view.spacing;
    let mut i = f.from;
    while i <= f.to {
        let s = us_session(f.bars[i].t);
        let mut j = i;
        while j < f.to && us_session(f.bars[j + 1].t) == s {
            j += 1;
        }
        if s != Session::Regular {
            let (l, r) = (f.x(i as i64) - spacing / 2.0, f.x(j as i64) + spacing / 2.0);
            cv.fill(Rect::from_min_max(pos2(l, f.plot.min.y), pos2(r, f.plot.max.y)), col(session_color(s).alpha(0.07)));
        }
        i = j + 1;
    }
}

/// The pre-market or after-hours price as a dashed line across the chart and
/// its label on the price axis, while the candles do not show it themselves
/// (RTH, or days).
pub fn paint_extended(app: &mut App, cv: &mut Canvas, f: &Frame) {
    let Some(c) = app.m.c() else { return };
    if c.replay.active || app.m.eth() {
        return;
    }
    let Some(q) = app.m.ext_quote(&c.symbol) else { return };
    let y = cv.mid(f.y(q.price));
    if y < f.plot.min.y || y > f.plot.max.y {
        return;
    }
    let color = col(session_color(q.session));
    cv.dash(pos2(f.plot.min.x, y), pos2(f.plot.max.x, y), f.px, color, LineStyle::Dashed);
    let size = app.m.set.chart.text_size as f32;
    let font = text::font(size, 600);
    let name = session_name(q.session);
    let w = cv.text_size(&name, &font).x;
    cv.label(f.plot.max.x - w - 8.0, y - 9.0, &name, &font, color, Align::Start);
    cv.fill_rounded(Rect::from_min_size(pos2(f.plot.max.x, y - 10.0), vec2(AXIS_W, 20.0)), color, 2.0);
    cv.label(f.plot.max.x + 8.0, y, &f.price_text(q.price), &text::font(size + 0.5, 600), on_color(color), Align::Start);
}
