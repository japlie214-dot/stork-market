//! script_draw.go: what a script draws, turned into drawable values without
//! painting them. Owner: indicators.

use std::sync::Arc;

use rb_pine as pine;

use crate::{
    indicator::{IndKind, Indicator, Series},
    style::HexColor,
};

/// The tables' margin and padding.
pub const TABLE_MARGIN: f32 = 8.0;
pub const TABLE_PAD_X: f32 = 6.0;
pub const TABLE_PAD_Y: f32 = 3.0;
pub const LABEL_FONT: [f32; 6] = [11.0, 9.0, 10.0, 12.0, 15.0, 20.0];
pub const SHAPE_SIZES: [f32; 6] = [9.0, 6.0, 9.0, 13.0, 18.0, 26.0];

/// The drawing objects a script's machine holds, taken once per run of it.
#[derive(Default)]
pub struct PineDrawObjects {
    pub lines: Vec<pine::Segment>,
    pub boxes: Vec<pine::Box>,
    pub labels: Vec<pine::Label>,
    pub fills: Vec<pine::LineFill>,
    pub polylines: Vec<pine::Polyline>,
    pub tables: Vec<pine::Table>,
}

pub fn drawing_objects(vm: &mut pine::Machine) -> Arc<PineDrawObjects> {
    Arc::new(PineDrawObjects {
        lines: vm.lines(),
        boxes: vm.boxes(),
        labels: vm.labels(),
        fills: vm.line_fills(),
        polylines: vm.polylines(),
        tables: vm.tables(),
    })
}

/// A label's text size by its size: auto, tiny … huge; past those, version 6's
/// size in points.
pub fn label_font_size(size: i64) -> f32 {
    if size < LABEL_FONT.len() as i64 { LABEL_FONT[size.max(0) as usize] } else { size as f32 }
}

pub fn shape_size(size: i64) -> f32 {
    SHAPE_SIZES[(size.max(0) as usize).min(SHAPE_SIZES.len() - 1)]
}

impl Indicator {
    pub fn item_hidden(&self, key: &str) -> bool {
        self.hide.get(key) == Some(&true)
    }

    pub fn set_item_hidden(&mut self, key: &str, off: bool) {
        if off {
            self.hide.insert(key.into(), true);
        } else {
            self.hide.remove(key);
        }
    }

    /// Shape `j`'s location: the one set for it, else the script's.
    pub fn shape_loc(&self, j: usize, sh: &pine::Shape) -> i64 {
        match self.shape_locs.get(j) {
            Some(&v) if (1..=pine::LOC_ABSOLUTE + 1).contains(&v) => v - 1,
            _ => sh.location,
        }
    }

    pub fn set_shape_loc(&mut self, j: usize, loc: i64) {
        if !(pine::LOC_ABOVE_BAR..=pine::LOC_ABSOLUTE).contains(&loc) {
            return;
        }
        if self.shape_locs.len() <= j {
            self.shape_locs.resize(j + 1, 0);
        }
        self.shape_locs[j] = loc + 1;
    }

    /// The color set for a script's drawing object layer, if any.
    pub fn draw_color(&self, key: &str) -> Option<HexColor> {
        self.draw_colors.get(key).copied().filter(|h| h.is_set())
    }

    pub fn set_draw_color(&mut self, key: &str, h: HexColor) {
        if h.is_set() {
            self.draw_colors.insert(key.into(), h);
        } else {
            self.draw_colors.remove(key);
        }
    }

    pub fn set_shape_color(&mut self, j: usize, h: HexColor) {
        if self.shape_colors.len() <= j {
            self.shape_colors.resize(j + 1, HexColor::default());
        }
        self.shape_colors[j] = h;
    }

    pub fn line_style(&self, j: usize) -> i64 {
        self.styles.get(j).copied().unwrap_or(0)
    }

    pub fn set_line_style(&mut self, n: usize, j: usize, style: i64) {
        if self.styles.len() < n {
            self.styles.resize(n, 0);
        }
        if let Some(s) = self.styles.get_mut(j) {
            *s = style;
        }
        if self.styles.iter().all(|s| *s == 0) {
            self.styles.clear();
        }
    }
}

/// The bars to the right plot `j` is drawn.
pub fn plot_shift(s: &Series, j: usize) -> i64 {
    s.vm.as_ref().and_then(|v| v.plot_offset.get(j)).copied().unwrap_or(0)
}

/// Whether the script of `s` shows item `key` ("plot:0") in `place`
/// (pine::DISPLAY_PANE …) on this run.
pub fn shows(s: &Series, key: &str, place: i64) -> bool {
    s.vm.as_ref().is_none_or(|v| v.shows(key, place))
}

/// Whether the script leaves item `key` out of the pane on this run.
pub fn off(s: &Series, key: &str) -> bool {
    !shows(s, key, pine::DISPLAY_PANE)
}

/// Whether plot `j` is not shown in `place`: off in the settings, or left out
/// of it by its display.
pub fn plot_not_in(ind: &Indicator, k: &IndKind, s: &Series, j: usize, place: i64) -> bool {
    ind.plot_hidden(k, j) || (k.script.is_some() && !shows(s, &format!("plot:{j}"), place))
}

/// The first bar item `key` is drawn on: of the newest show_last, else 0.
pub fn first_shown(vm: &pine::Machine, key: &str) -> i64 {
    vm.show_last.get(key).map_or(0, |&n| (vm.bars() as i64 - n).max(0))
}

/// Whether an item of a script, with a pane of its own or not, is drawn over
/// the candles: forced there or not.
pub fn on_candles(pane: bool, forced: bool) -> bool {
    !pane || forced
}

/// The bars of `n` values, drawn `off` to the right, that land from `from` to
/// `to`, and one past each end.
pub fn bar_span(n: usize, from: usize, to: usize, off: i64) -> std::ops::Range<i64> {
    (from as i64 - 1 - off).max(0)..(to as i64 + 2 - off).min(n as i64)
}

/// `v` in `h`'s color where `v` has one; `v` itself where it has none.
pub fn replace_color(v: f64, h: HexColor) -> f64 {
    if pine::unpack(v).is_none() { v } else { pine::pack(h.r, h.g, h.b, h.a) }
}

/// `v` in the color set for a script's drawing object layer.
pub fn draw_color_of(ind: &Indicator, key: &str, v: f64) -> f64 {
    ind.draw_color(key).map_or(v, |h| replace_color(v, h))
}

/// A packed color that draws something.
pub fn solid(v: f64) -> Option<(u8, u8, u8, u8)> {
    pine::unpack(v).filter(|c| c.3 > 0)
}

/// The color set for 窗格标签 goes to a label's background where the script
/// gives it one, else its text, so the two never become one color.
pub fn label_color_of(ind: &Indicator, lb: &mut pine::Label) {
    let Some(h) = ind.draw_color("labels") else { return };
    if solid(lb.color).is_some() {
        lb.color = pine::pack(h.r, h.g, h.b, h.a);
    } else {
        lb.text_color = replace_color(lb.text_color, h);
    }
}

pub fn extends_left(extend: i64) -> bool {
    extend == pine::EXTEND_LEFT || extend == pine::EXTEND_BOTH
}

pub fn extends_right(extend: i64) -> bool {
    extend == pine::EXTEND_RIGHT || extend == pine::EXTEND_BOTH
}

/// Widens `lo` and `hi` to the values in sight of `ind`'s items drawn over the
/// candles (`main`) or in its pane: the plots, the levels, the bases bars rise
/// from, and a pane's polylines and line fills.
#[allow(clippy::too_many_arguments)]
pub fn script_range(ind: &Indicator, k: &IndKind, s: &Series, from: usize, to: usize, mut lo: f64, mut hi: f64, main: bool) -> (f64, f64) {
    let (Some(vm), Some(sc)) = (&s.vm, &k.script) else { return (lo, hi) };
    if vm.err.is_some() {
        return (lo, hi);
    }
    let (from, to) = (from as i64, to as i64);
    for (j, pl) in sc.plots.iter().enumerate() {
        let Some(vals) = s.out.get(j) else { continue };
        if plot_not_in(ind, k, s, j, pine::DISPLAY_PANE) || on_candles(k.pane, pl.force_overlay) != main {
            continue;
        }
        let off = plot_shift(s, j);
        let i0 = (from - off).max(first_shown(vm, &format!("plot:{j}")));
        let i1 = (to - off).min(vals.len() as i64 - 1);
        let mut seen = false;
        for i in i0..=i1 {
            let i = i as usize;
            let v = vals[i];
            if !v.is_finite() {
                continue;
            }
            (lo, hi, seen) = (lo.min(v), hi.max(v), true);
            if pl.ohlc()
                && let Some(cs) = vm.plot_candles.get(j)
            {
                if let Some(l) = cs.low.get(i).filter(|v| v.is_finite()) {
                    lo = lo.min(*l);
                }
                if let Some(h) = cs.high.get(i).filter(|v| v.is_finite()) {
                    hi = hi.max(*h);
                }
            }
        }
        if seen && matches!(pl.style, pine::STYLE_HISTOGRAM | pine::STYLE_COLUMNS | pine::STYLE_AREA | pine::STYLE_AREA_BR) {
            (lo, hi) = (lo.min(pl.histbase), hi.max(pl.histbase));
        }
    }
    if k.pane && !main {
        for j in 0..sc.hlines.len() {
            let key = format!("hline:{j}");
            if ind.item_hidden(&key) || off(s, &key) {
                continue;
            }
            if let Some(&v) = vm.hline_price.get(j).filter(|v| v.is_finite()) {
                (lo, hi) = (lo.min(v), hi.max(v));
            }
        }
    }
    for (j, sh) in sc.shapes.iter().enumerate() {
        let key = format!("shape:{j}");
        if ind.shape_loc(j, sh) != pine::LOC_ABSOLUTE || ind.item_hidden(&key) || off(s, &key) || on_candles(k.pane, sh.force_overlay) != main {
            continue;
        }
        let (Some(vals), shift) = (vm.shape_vals.get(j), vm.shape_off.get(j).copied().unwrap_or(0)) else { continue };
        for i in (from - shift).max(first_shown(vm, &key))..=(to - shift).min(vals.len() as i64 - 1) {
            let v = vals[i as usize];
            if v.is_finite() {
                (lo, hi) = (lo.min(v), hi.max(v));
            }
        }
    }
    if k.pane && !main {
        if !ind.item_hidden("polylines") {
            for pl in s.objects.polylines.iter().filter(|p| !p.overlay && !p.points.is_empty()) {
                let left = pl.points.iter().map(|p| p.bar).min().unwrap_or(0);
                let right = pl.points.iter().map(|p| p.bar).max().unwrap_or(0);
                if left <= to && right >= from {
                    for p in pl.points.iter().filter(|p| p.price.is_finite()) {
                        (lo, hi) = (lo.min(p.price), hi.max(p.price));
                    }
                }
            }
        }
        if !ind.item_hidden("linefills") {
            for f in &s.objects.fills {
                let (a, b) = (f.first, f.second);
                if solid(f.color).is_none() || a.overlay || !a.has_endpoints() || !b.has_endpoints() {
                    continue;
                }
                let left = extends_left(a.extend) && extends_left(b.extend);
                let right = extends_right(a.extend) && extends_right(b.extend);
                if !left && a.x1.min(a.x2).min(b.x1).min(b.x2) > to || !right && a.x1.max(a.x2).max(b.x1).max(b.x2) < from {
                    continue;
                }
                for l in [a, b] {
                    (lo, hi) = (lo.min(l.y1).min(l.y2), hi.max(l.y1).max(l.y2));
                    if l.x1 == l.x2 {
                        continue;
                    }
                    let slope = (l.y2 - l.y1) / (l.x2 - l.x1) as f64;
                    if left && from < l.x1.min(l.x2) {
                        let v = l.y1 + (from - l.x1) as f64 * slope;
                        (lo, hi) = (lo.min(v), hi.max(v));
                    }
                    if right && to > l.x1.max(l.x2) {
                        let v = l.y1 + (to - l.x1) as f64 * slope;
                        (lo, hi) = (lo.min(v), hi.max(v));
                    }
                }
            }
        }
    }
    (lo, hi)
}

/// A representative color of a script's drawing object layer, for its color
/// well.
pub fn drawing_object_color(objs: &PineDrawObjects, vm: &pine::Machine, key: &str) -> Option<(u8, u8, u8, u8)> {
    fn first(vals: impl IntoIterator<Item = f64>) -> Option<(u8, u8, u8, u8)> {
        vals.into_iter().find_map(solid)
    }
    if let Some((what, j)) = key.split_once(':') {
        let j: usize = j.parse().ok()?;
        return match what {
            "hline" => first(vm.hline_color.get(j).copied()),
            "fill" => [&vm.fill_colors, &vm.fill_top_col, &vm.fill_bot_col]
                .into_iter()
                .find_map(|c| c.get(j).and_then(|c| first(c.iter().copied()))),
            "bg" => first(vm.bg_colors.get(j)?.iter().copied()),
            "barcolor" => first(vm.bar_colors.get(j)?.iter().copied()),
            _ => None,
        };
    }
    match key {
        "boxes" => first(objs.boxes.iter().flat_map(|b| [b.bg, b.border])),
        "labels" => first(objs.labels.iter().flat_map(|l| [l.color, l.text_color])),
        "lines" => first(objs.lines.iter().map(|l| l.color)),
        "tables" => objs.tables.iter().find_map(|t| first(std::iter::once(t.bg).chain(t.cells.iter().map(|c| c.bg)).chain([t.frame, t.border]))),
        "polylines" => first(objs.polylines.iter().flat_map(|p| [p.line_color, p.fill_color])),
        "polylines-fill" => first(objs.polylines.iter().map(|p| p.fill_color)),
        "linefills" => first(objs.fills.iter().map(|f| f.color)),
        _ => None,
    }
}
