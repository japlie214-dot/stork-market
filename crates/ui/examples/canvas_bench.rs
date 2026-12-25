//! What the chart canvas costs for a frame of 3,000 candles and 10 lines:
//! building its meshes and egui's tessellation of them, without a window.
//!
//!     cargo run -p rb-ui --release --example canvas_bench
//!
//! The canvas's unit tests also run from here, apart from the app:
//!
//!     cargo test -p rb-ui --example canvas_bench

use rb_ui::canvas;


use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Context, FontId, LayerId, Pos2, RawInput, Rect, Shape, ViewportId, ViewportInfo, pos2,
};

use canvas::{Align, AxisTag, Bars, Canvas, CandleStyle, LineStyle, Ohlc, bar_width};

const BARS: usize = 3000;
const LINES: usize = 10;
const WARMUP: usize = 20;
const FRAMES: usize = 300;

/// A random walk, the same every run.
fn history() -> Vec<Ohlc> {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let mut c = 1000.0;
    (0..BARS)
        .map(|_| {
            let o = c;
            c = (o + next() * 12.0).clamp(850.0, 1150.0);
            Ohlc {
                o,
                h: o.max(c) + next().abs() * 8.0,
                l: o.min(c) - next().abs() * 8.0,
                c,
            }
        })
        .collect()
}

fn moving_average(bars: &[Ohlc], n: usize) -> Vec<f64> {
    let mut sum = 0.0;
    (0..bars.len())
        .map(|i| {
            sum += bars[i].c;
            if i >= n {
                sum -= bars[i - n].c;
            }
            if i + 1 >= n {
                sum / n as f64
            } else {
                f64::NAN
            }
        })
        .collect()
}

struct Scene {
    bars: Vec<Ohlc>,
    lines: Vec<Vec<f64>>,
}

impl Scene {
    /// One chart frame: grid, candles, the lines, the axis tags.
    fn draw(&self, cv: &mut Canvas, plot: Rect) {
        let spacing = plot.width() / BARS as f32;
        let x = |i: usize| plot.min.x + (i as f32 + 0.5) * spacing;
        let y = |p: f64| plot.max.y - (p - 800.0) as f32 / 400.0 * plot.height();
        let font = FontId::proportional(12.0);
        let px = cv.px();
        for k in 0..9 {
            let at = cv.mid(plot.min.y + k as f32 * plot.height() / 9.0);
            cv.hline(plot.min.x, plot.max.x, at, px, Color32::from_white_alpha(12));
            cv.label(plot.max.x + 8.0, at, "1000.00", &font, Color32::GRAY, Align::Start);
        }
        cv.clip(plot, |cv| {
            let bw = bar_width(spacing, cv.scale());
            cv.candles(
                &Bars {
                    from: 0,
                    to: BARS - 1,
                    spacing,
                    bw,
                    x,
                    y,
                    bar: |i| self.bars[i],
                },
                &CandleStyle::new(
                    Color32::from_rgb(38, 166, 154),
                    Color32::from_rgb(239, 83, 80),
                ),
                |_| None,
            );
            for (k, vals) in self.lines.iter().enumerate() {
                cv.series(
                    |i| x(i as usize),
                    y,
                    vals,
                    0,
                    BARS - 1,
                    0,
                    1.0,
                    Color32::from_rgb(41, 98 + 12 * k as u8, 255),
                    LineStyle::Solid,
                );
            }
        });
        let tags: Vec<AxisTag> = self
            .lines
            .iter()
            .enumerate()
            .map(|(k, vals)| AxisTag {
                y: y(vals[BARS - 1]),
                text: "1000.00".to_owned(),
                color: Color32::from_rgb(41, 98 + 12 * k as u8, 255),
            })
            .collect();
        let tags = canvas::spread_tags(tags, plot.min.y + 10.0, plot.max.y - 10.0);
        cv.draw_tags(plot.max.x, 70.0, &tags, &font);
    }
}

struct Times(Vec<Duration>);

impl Times {
    fn at(&mut self, q: usize) -> f64 {
        self.0.sort();
        self.0[(self.0.len() - 1) * q / 100].as_secs_f64() * 1e3
    }
}

/// Times `FRAMES` frames of the scene, after a warm-up.
fn run(scene: &Scene, name: &str, width: f32, ppp: f32) {
    let ctx = Context::default();
    let screen = Rect::from_min_max(Pos2::ZERO, pos2(width + 80.0, 900.0));
    let plot = Rect::from_min_max(Pos2::ZERO, pos2(width, 870.0));
    let (mut build, mut tessellate, mut total) = (Vec::new(), Vec::new(), Vec::new());
    let (mut triangles, mut vertices) = (0, 0);
    for frame in 0..WARMUP + FRAMES {
        let mut input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input.viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(ppp),
                ..Default::default()
            },
        );
        let mut built = Duration::ZERO;
        let mut out = ctx.run_ui(input, |ui| {
            let start = Instant::now();
            let painter = ui.ctx().layer_painter(LayerId::background());
            let mut cv = Canvas::new(painter);
            scene.draw(&mut cv, plot);
            drop(cv);
            built = start.elapsed();
        });
        out.textures_delta.clear();
        let shapes: Vec<_> = out
            .shapes
            .into_iter()
            .filter(|s| !matches!(s.shape, Shape::Noop))
            .collect();
        let start = Instant::now();
        let primitives = ctx.tessellate(shapes, out.pixels_per_point);
        let spent = start.elapsed();
        if frame < WARMUP {
            continue;
        }
        build.push(built);
        tessellate.push(spent);
        total.push(built + spent);
        (triangles, vertices) = primitives.iter().fold((0, 0), |(t, v), p| match &p.primitive {
            eframe::egui::epaint::Primitive::Mesh(m) => {
                (t + m.indices.len() / 3, v + m.vertices.len())
            }
            _ => (t, v),
        });
    }
    let (mut build, mut tessellate, mut total) = (Times(build), Times(tessellate), Times(total));
    println!(
        "{name:<34} build {:.3} ms  tessellate {:.3} ms  total {:.3} ms (p95 {:.3})  \
         {triangles} triangles {vertices} vertices",
        build.at(50),
        tessellate.at(50),
        total.at(50),
        total.at(95),
    );
}

fn main() {
    let bars = history();
    let lines = (0..LINES)
        .map(|k| moving_average(&bars, 5 + 10 * k))
        .collect();
    let scene = Scene { bars, lines };
    println!("{BARS} candles and {LINES} lines, median of {FRAMES} frames");
    run(&scene, "1600pt at 1x (candles merge)", 1600.0, 1.0);
    run(&scene, "1600pt at 2x (every candle)", 1600.0, 2.0);
    run(&scene, "2400pt at 1.5x (every candle)", 2400.0, 1.5);
    run(&scene, "9000pt at 1x (3px a candle)", 9000.0, 1.0);
}
