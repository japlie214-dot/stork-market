//! Price bars and columns: candles (and hollow and Heikin Ashi ones), OHLC
//! bars, Renko bricks, histogram and volume columns. All rectangles, on whole
//! device pixels, in the canvas's one mesh.
//!
//! Heikin Ashi and Renko differ from candles in their data, which the caller
//! works out: Heikin Ashi is drawn by [`Canvas::candles`], Renko by
//! [`Canvas::bricks`].

use eframe::egui::{Color32, Rect, pos2, vec2};

use super::{Canvas, bar_stroke, stroke_center, with_alpha};

/// One bar's prices.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ohlc {
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
}

/// The colours of a bar's parts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BarColors {
    pub body: Color32,
    pub border: Color32,
    pub wick: Color32,
}

impl BarColors {
    /// One colour for every part.
    pub fn flat(c: Color32) -> Self {
        Self {
            body: c,
            border: c,
            wick: c,
        }
    }
}

/// How candles and bricks are drawn, as the chart's settings have it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandleStyle {
    pub up: BarColors,
    pub down: BarColors,
    pub body: bool,
    pub borders: bool,
    pub wick: bool,
    /// Hollow candles: coloured by the last close, hollow when the bar closed
    /// higher than it opened, always bordered.
    pub hollow: bool,
    /// Rising means closing no lower than the bar before, not than the open.
    /// Off for Heikin Ashi and Renko, whose direction is their own body's.
    pub prev_close: bool,
}

impl CandleStyle {
    /// Filled candles with wicks and borders in the two colours.
    pub fn new(up: Color32, down: Color32) -> Self {
        Self {
            up: BarColors::flat(up),
            down: BarColors::flat(down),
            body: true,
            borders: true,
            wick: true,
            hollow: false,
            prev_close: false,
        }
    }
}

/// The bars in sight and how they land on the screen.
pub struct Bars<X, Y, B>
where
    X: Fn(usize) -> f32,
    Y: Fn(f64) -> f32,
    B: Fn(usize) -> Ohlc,
{
    /// The first and last bar drawn.
    pub from: usize,
    pub to: usize,
    /// The room a bar takes.
    pub spacing: f32,
    /// A body's width: [`bar_width`](super::bar_width) of the spacing.
    pub bw: f32,
    /// The middle of bar `i`.
    pub x: X,
    pub y: Y,
    pub bar: B,
}

/// Walks bars `from` to `to` one screen column at a time: when `merge` (bars
/// closer than a pixel), the run of bars whose `xmid` is the same pixel is one
/// step. Gives the column's middle and its first and last bar.
pub fn pixel_columns(
    from: usize,
    to: usize,
    merge: bool,
    xmid: impl Fn(usize) -> f32,
) -> impl Iterator<Item = (f32, usize, usize)> {
    let mut i = from;
    std::iter::from_fn(move || {
        if i > to {
            return None;
        }
        let (xc, first) = (xmid(i), i);
        let mut last = i;
        while merge && last < to && xmid(last + 1) == xc {
            last += 1;
        }
        i = last + 1;
        Some((xc, first, last))
    })
}

/// The volume the bars' volume stands up to: the largest, unless that is more
/// than four times the 95th percentile, as a burst of trade in a quiet night
/// makes it. Then the cap is there, so the rest still read; on liquid markets
/// the largest of 110 bars runs 2 to 5 times that percentile, so the cap
/// seldom bites.
pub fn volume_cap(mut volumes: Vec<f64>) -> f64 {
    const CAP_TIMES: f64 = 4.0;
    volumes.sort_by(f64::total_cmp);
    let Some(&top) = volumes.last() else {
        return 0.0;
    };
    let p95 = volumes[(volumes.len() - 1) * 95 / 100];
    if p95 > 0.0 && top > p95 * CAP_TIMES {
        p95 * CAP_TIMES
    } else {
        top
    }
}

impl<X, Y, B> Bars<X, Y, B>
where
    X: Fn(usize) -> f32,
    Y: Fn(f64) -> f32,
    B: Fn(usize) -> Ohlc,
{
    /// The columns of the bars, each with its bars folded into one: the first
    /// open, the highest high, the lowest low, the last close.
    fn merged<'a>(&'a self, cv: &Canvas) -> impl Iterator<Item = (f32, usize, usize, Ohlc)> + 'a {
        let s = cv.scale();
        let merge = self.spacing < cv.px();
        pixel_columns(self.from, self.to, merge, move |i| {
            super::mid_pixel((self.x)(i), s)
        })
        .map(move |(xc, first, last)| {
            let mut b = (self.bar)(first);
            for j in first + 1..=last {
                let n = (self.bar)(j);
                (b.h, b.l, b.c) = (b.h.max(n.h), b.l.min(n.l), n.c);
            }
            (xc, first, last, b)
        })
    }

    /// A rough count of rectangles each part takes, to size the mesh once.
    fn columns(&self, cv: &Canvas) -> usize {
        let bars = (self.to + 1).saturating_sub(self.from);
        bars.min((cv.visible().width() * cv.scale()).max(0.0) as usize + 2)
    }
}

impl Canvas {
    /// Draws candles, hollow or not. `tint`, given a bar, overrides its colours
    /// (Pine's `barcolor`).
    pub fn candles<X, Y, B>(
        &mut self,
        bars: &Bars<X, Y, B>,
        style: &CandleStyle,
        tint: impl Fn(usize) -> Option<Color32>,
    ) where
        X: Fn(usize) -> f32,
        Y: Fn(f64) -> f32,
        B: Fn(usize) -> Ohlc,
    {
        let px = self.px();
        // The body is odd, centred on a pixel's middle; an even wick takes a
        // body one pixel narrower, so the wick still runs down its middle.
        let stroke = bar_stroke(px).min(bars.bw);
        let mut body_w = bars.bw;
        if (stroke / px).round() as i64 % 2 == 0 {
            body_w -= px;
        }
        let parts = style.wick as usize * 2 + style.body as usize + style.borders as usize * 4;
        self.reserve(bars.columns(self) * parts);
        for (xc, first, last, b) in bars.merged(self) {
            let mut up = b.c >= b.o;
            if style.prev_close && first > 0 {
                up = b.c >= (bars.bar)(first - 1).c;
            }
            let (mut filled, mut edged) = (style.body, style.borders);
            if style.hollow {
                up = first == 0 || b.c >= (bars.bar)(first - 1).c;
                (filled, edged) = (b.c < b.o, true);
            }
            let mut colors = if up { style.up } else { style.down };
            if let Some(c) = tint(last) {
                colors = BarColors::flat(c);
            }
            let t = self.snap((bars.y)(b.o.max(b.c)));
            let bottom = self.snap((bars.y)(b.o.min(b.c)));
            let cx = stroke_center(xc, stroke, px);
            let body = Rect::from_min_size(
                pos2(cx - body_w / 2.0, t),
                vec2(body_w, (bottom - t).max(px)),
            );
            if style.wick {
                let (hi, lo) = (self.snap((bars.y)(b.h)), self.snap((bars.y)(b.l)));
                self.vline(cx, hi, body.min.y, stroke, colors.wick);
                // a flat bar's body, a pixel high, already covers its low
                if lo > body.max.y {
                    self.vline(cx, body.max.y, lo, stroke, colors.wick);
                }
            }
            if filled {
                self.fill(body, colors.body);
            }
            if edged {
                self.outline(body, colors.border);
            }
        }
    }

    /// Draws OHLC bars, each in the colour `ink` gives its last bar and merged
    /// prices.
    pub fn ohlc_bars<X, Y, B>(
        &mut self,
        bars: &Bars<X, Y, B>,
        ink: impl Fn(usize, Ohlc) -> Color32,
    ) where
        X: Fn(usize) -> f32,
        Y: Fn(f64) -> f32,
        B: Fn(usize) -> Ohlc,
    {
        let px = self.px();
        let stroke = bar_stroke(px).min(bars.bw);
        let tick = px.max((bars.spacing * 0.36 / px).floor() * px);
        self.reserve(bars.columns(self) * 3);
        for (xc, _, last, b) in bars.merged(self) {
            let c = ink(last, b);
            let cx = stroke_center(xc, stroke, px);
            let open = stroke_center(self.mid((bars.y)(b.o)), stroke, px);
            let close = stroke_center(self.mid((bars.y)(b.c)), stroke, px);
            let (hi, lo) = (self.snap((bars.y)(b.h)), self.snap((bars.y)(b.l)));
            self.vline(cx, hi, lo, stroke, c);
            self.hline(cx - tick, cx, open, stroke, c);
            self.hline(cx, cx + tick, close, stroke, c);
        }
    }

    /// Draws Renko bricks, each as wide as its whole slot, with wicks if
    /// `wicks`.
    pub fn bricks<X, Y, B>(&mut self, bars: &Bars<X, Y, B>, style: &CandleStyle, wicks: bool)
    where
        X: Fn(usize) -> f32,
        Y: Fn(f64) -> f32,
        B: Fn(usize) -> Ohlc,
    {
        let px = self.px();
        let stroke = bar_stroke(px).min(bars.bw);
        for i in bars.from..=bars.to {
            let b = (bars.bar)(i);
            let colors = if b.c >= b.o { style.up } else { style.down };
            let xc = (bars.x)(i);
            let left = self.snap(xc - bars.spacing / 2.0);
            let right = self.snap(xc + bars.spacing / 2.0);
            let t = self.snap((bars.y)(b.o.max(b.c)));
            let bottom = self.snap((bars.y)(b.o.min(b.c)));
            let brick = Rect::from_min_size(
                pos2(left, t),
                vec2((right - left).max(px), (bottom - t).max(px)),
            );
            if wicks {
                let cx = stroke_center(self.mid(xc), stroke, px);
                let (hi, lo) = (self.snap((bars.y)(b.h)), self.snap((bars.y)(b.l)));
                self.vline(cx, hi, brick.min.y, stroke, colors.wick);
                self.vline(cx, brick.max.y, lo, stroke, colors.wick);
            }
            if style.body {
                self.fill(brick, colors.body);
            }
            if style.borders {
                self.outline(brick, colors.border);
            }
        }
    }

    /// A column about `xc`, `bw` wide, between the heights `base` and `y`, at
    /// least a pixel high: histograms, volume in its own pane, Pine's columns.
    pub fn column(&mut self, xc: f32, bw: f32, base: f32, y: f32, color: Color32) {
        if !(base.is_finite() && y.is_finite()) {
            return;
        }
        let top = base.min(y);
        let h = (y - base).abs().max(self.px());
        self.fill(
            Rect::from_min_size(pos2(xc - bw / 2.0, top), vec2(bw, h)),
            color,
        );
    }

    /// A volume column under the candles, standing at most 18% of `plot`: past
    /// the cap it stands at it, darker and topped in the full colour.
    pub fn volume_column(
        &mut self,
        plot: Rect,
        xc: f32,
        bw: f32,
        volume: f64,
        cap: f64,
        color: Color32,
    ) {
        if !(cap > 0.0) || volume.is_nan() {
            return;
        }
        let h = (volume / cap).min(1.0) as f32 * plot.height() * 0.18;
        let r = Rect::from_min_size(pos2(xc - bw / 2.0, plot.max.y - h), vec2(bw, h));
        if volume > cap {
            self.fill(r, with_alpha(color, 0.6));
            let top = 2.0 * self.px();
            self.fill(Rect::from_min_size(r.min, vec2(bw, top)), color);
        } else {
            self.fill(r, with_alpha(color, 0.3));
        }
    }

    /// One of Pine's `plotcandle` candles, from the screen heights of its open,
    /// high, low and close; a part with no colour is left out.
    pub fn script_candle(
        &mut self,
        xc: f32,
        bw: f32,
        [o, h, l, c]: [f32; 4],
        body: Option<Color32>,
        wick: Option<Color32>,
        border: Option<Color32>,
    ) {
        let px = self.px();
        if let Some(col) = wick {
            self.vline(xc, h, o.min(c), px, col);
            self.vline(xc, o.max(c), l, px, col);
        }
        let top = o.min(c);
        let height = (o - c).abs().max(px);
        let (left, right) = (xc - bw / 2.0, xc + bw / 2.0);
        if let Some(col) = body {
            self.fill(
                Rect::from_min_size(pos2(left, top), vec2(bw, height)),
                col,
            );
        }
        if let Some(col) = border {
            self.hline(left, right, top, px, col);
            self.hline(left, right, top + height, px, col);
            self.vline(left, top, top + height, px, col);
            self.vline(right, top, top + height, px, col);
        }
    }

    /// One of Pine's `plotbar` bars: a high-low line, the open ticked left, the
    /// close right.
    pub fn script_bar(&mut self, xc: f32, bw: f32, [o, h, l, c]: [f32; 4], color: Color32) {
        let px = self.px();
        self.vline(xc, h, l, px, color);
        self.hline(xc - bw / 2.0, xc, o, px, color);
        self.hline(xc, xc + bw / 2.0, c, px, color);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Pos2;

    use super::super::testing::*;
    use super::super::{bar_width, snap_pixel};
    use super::*;

    const UP: Color32 = Color32::from_rgb(38, 166, 154);
    const DOWN: Color32 = Color32::from_rgb(239, 83, 80);

    fn style() -> CandleStyle {
        CandleStyle {
            borders: false,
            ..CandleStyle::new(UP, DOWN)
        }
    }

    fn ohlc(o: f64, h: f64, l: f64, c: f64) -> Ohlc {
        Ohlc { o, h, l, c }
    }

    fn draw(cv: &mut Canvas, list: &[Ohlc], spacing: f32, style: &CandleStyle) {
        let s = cv.scale();
        cv.candles(
            &Bars {
                from: 0,
                to: list.len() - 1,
                spacing,
                bw: bar_width(spacing, s),
                x: |i| 10.0 + i as f32 * spacing,
                y: |p| 200.0 - p as f32,
                bar: |i| list[i],
            },
            style,
            |_| None,
        );
    }

    /// Every rectangle of the pending mesh, as its bounds and colour.
    fn quads(cv: &Canvas) -> Vec<(Rect, Color32)> {
        cv.pending()
            .vertices
            .chunks(4)
            .map(|q| {
                let mut r = Rect::NOTHING;
                q.iter().for_each(|v| r.extend_with(v.pos));
                (r, q[0].color)
            })
            .collect()
    }

    #[test]
    fn a_candle_is_two_wicks_and_a_body_on_whole_pixels() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            with_canvas(s, |cv| {
                draw(cv, &[ohlc(10.2, 50.7, 3.3, 30.9)], 9.3, &style());
                let q = quads(cv);
                assert_eq!(q.len(), 3, "scale {s}");
                for (r, c) in &q {
                    assert_eq!(*c, UP);
                    for v in [r.min.x, r.min.y, r.max.x, r.max.y] {
                        assert!((v * s - (v * s).round()).abs() < 1e-3, "{v} at scale {s}");
                    }
                }
                let (top, bottom, body) = (q[0].0, q[1].0, q[2].0);
                assert_eq!(top.min.y, snap_pixel(200.0 - 50.7, s));
                assert_eq!(top.max.y, body.min.y);
                assert_eq!(bottom.min.y, body.max.y);
                assert_eq!(bottom.max.y, snap_pixel(200.0 - 3.3, s));
                // The wick runs down the body's middle.
                assert!((top.center().x - body.center().x).abs() < 1e-3, "scale {s}");
                assert!(body.width() > top.width());
            });
        }
    }

    #[test]
    fn colour_follows_the_body_or_the_last_close() {
        let list = [ohlc(20.0, 40.0, 10.0, 30.0), ohlc(10.0, 40.0, 5.0, 25.0)];
        with_canvas(1.0, |cv| {
            draw(cv, &list, 10.0, &style());
            assert_eq!(quads(cv)[5].1, UP);
        });
        with_canvas(1.0, |cv| {
            let prev = CandleStyle {
                prev_close: true,
                ..style()
            };
            draw(cv, &list, 10.0, &prev);
            assert_eq!(quads(cv)[5].1, DOWN);
        });
    }

    #[test]
    fn a_hollow_candle_that_closed_higher_is_only_edged() {
        let hollow = CandleStyle {
            hollow: true,
            ..style()
        };
        with_canvas(1.0, |cv| {
            draw(cv, &[ohlc(20.0, 40.0, 10.0, 30.0)], 10.0, &hollow);
            assert_eq!(quads(cv).len(), 6, "two wicks and four edges");
        });
        with_canvas(1.0, |cv| {
            draw(cv, &[ohlc(30.0, 40.0, 10.0, 20.0)], 10.0, &hollow);
            assert_eq!(quads(cv).len(), 7, "and the body when it closed lower");
        });
    }

    #[test]
    fn a_flat_candle_still_shows_and_a_tint_overrides() {
        with_canvas(2.0, |cv| {
            draw(cv, &[ohlc(20.0, 20.0, 20.0, 20.0)], 10.0, &style());
            let q = quads(cv);
            assert_eq!(q.len(), 1);
            assert_eq!(q[0].0.height(), 0.5);
        });
        with_canvas(1.0, |cv| {
            cv.candles(
                &Bars {
                    from: 0,
                    to: 0,
                    spacing: 10.0,
                    bw: 7.0,
                    x: |_| 10.0,
                    y: |p| 100.0 - p as f32,
                    bar: |_| ohlc(20.0, 40.0, 10.0, 30.0),
                },
                &CandleStyle::new(UP, DOWN),
                |_| Some(Color32::WHITE),
            );
            assert!(quads(cv).iter().all(|q| q.1 == Color32::WHITE));
        });
    }

    #[test]
    fn bars_closer_than_a_pixel_merge_into_one_a_column() {
        let list: Vec<Ohlc> = (0..400)
            .map(|i| ohlc(50.0, 60.0 + (i % 4) as f64, 40.0 - (i % 4) as f64, 55.0))
            .collect();
        with_canvas(1.0, |cv| {
            draw(cv, &list, 0.25, &style());
            let q = quads(cv);
            assert!(q.len() <= 3 * 101, "{}", q.len());
            // The column keeps the highest high and the lowest low.
            assert_eq!(q[3].0.min.y, 200.0 - 63.0);
            assert_eq!(q[4].0.max.y, 200.0 - 37.0);
        });
        let cols: Vec<_> = pixel_columns(0, 7, true, |i| (i / 4) as f32).collect();
        assert_eq!(cols, [(0.0, 0, 3), (1.0, 4, 7)]);
        assert_eq!(pixel_columns(0, 7, false, |_| 0.0).count(), 8);
    }

    #[test]
    fn ohlc_bars_tick_open_left_and_close_right() {
        with_canvas(1.0, |cv| {
            cv.ohlc_bars(
                &Bars {
                    from: 0,
                    to: 0,
                    spacing: 10.0,
                    bw: 7.0,
                    x: |_| 10.2,
                    y: |p| 100.0 - p as f32,
                    bar: |_| ohlc(20.0, 40.0, 10.0, 30.0),
                },
                |_, _| UP,
            );
            let q = quads(cv);
            assert_eq!(q.len(), 3);
            assert_eq!(q[0].0, Rect::from_min_max(pos2(10.0, 60.0), pos2(11.0, 90.0)));
            assert_eq!((q[1].0.min.x, q[1].0.max.x), (7.5, 10.5));
            assert_eq!((q[2].0.min.x, q[2].0.max.x), (10.5, 13.5));
            assert!(q[1].0.center().y > q[2].0.center().y);
        });
    }

    #[test]
    fn bricks_meet_edge_to_edge() {
        with_canvas(1.25, |cv| {
            cv.bricks(
                &Bars {
                    from: 0,
                    to: 9,
                    spacing: 7.3,
                    bw: 5.0,
                    x: |i| 10.0 + i as f32 * 7.3,
                    y: |p| 100.0 - p as f32,
                    bar: |_| ohlc(20.0, 40.0, 10.0, 30.0),
                },
                &style(),
                false,
            );
            let q = quads(cv);
            assert_eq!(q.len(), 10);
            for pair in q.windows(2) {
                assert_eq!(pair[0].0.max.x, pair[1].0.min.x);
            }
        });
    }

    #[test]
    fn columns_stand_on_their_base_and_volume_stops_at_its_cap() {
        with_canvas(1.0, |cv| {
            cv.column(10.0, 5.0, 100.0, 70.0, UP);
            cv.column(20.0, 5.0, 100.0, 130.0, UP);
            cv.column(30.0, 5.0, 100.0, 100.0, UP);
            cv.column(40.0, 5.0, 100.0, f32::NAN, UP);
            let q = quads(cv);
            assert_eq!(q.len(), 3);
            assert_eq!((q[0].0.min.y, q[0].0.max.y), (70.0, 100.0));
            assert_eq!((q[1].0.min.y, q[1].0.max.y), (100.0, 130.0));
            assert_eq!(q[2].0.height(), 1.0);
        });
        let plot = Rect::from_min_max(Pos2::ZERO, pos2(200.0, 100.0));
        with_canvas(1.0, |cv| {
            cv.volume_column(plot, 10.0, 5.0, 50.0, 100.0, UP);
            cv.volume_column(plot, 20.0, 5.0, 1000.0, 100.0, UP);
            let q = quads(cv);
            assert_eq!(q.len(), 3);
            assert_eq!(q[0].0.height(), 9.0);
            assert_eq!(q[0].1, with_alpha(UP, 0.3));
            assert_eq!(q[1].0.height(), 18.0);
            assert_eq!((q[2].0.height(), q[2].1), (2.0, UP));
        });
    }

    #[test]
    fn one_wild_volume_does_not_flatten_the_rest() {
        let mut v = vec![10.0; 100];
        v[80] = 10_000.0;
        assert_eq!(volume_cap(v), 40.0);
        assert_eq!(volume_cap(vec![1.0, 2.0, 3.0]), 3.0);
        assert_eq!(volume_cap(vec![0.0, 0.0, 5.0]), 5.0);
        assert_eq!(volume_cap(Vec::new()), 0.0);
    }

    #[test]
    fn script_candles_and_bars() {
        with_canvas(1.0, |cv| {
            cv.script_candle(10.5, 5.0, [60.0, 20.0, 90.0, 40.0], Some(UP), Some(DOWN), None);
            assert_eq!(quads(cv).len(), 3);
            cv.script_bar(30.5, 5.0, [60.0, 20.0, 90.0, 40.0], UP);
            assert_eq!(quads(cv).len(), 6);
        });
    }
}
