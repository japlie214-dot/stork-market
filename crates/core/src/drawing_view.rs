//! drawing_view.go and measure.go's input: picking, drawing and dragging on a
//! chart, undo and redo, copy and paste. Owner: drawings.

use rb_pine as pine;

use crate::{
    indicator::kind_of,
    script_draw::{first_shown, on_candles, plot_not_in, plot_shift},
    cell::{DRAG_CREATE, DRAG_DRAWING, DRAG_MEASURE, DRAG_NONE},
    drawing::{Drawing, MANY_POINTS, Magnet, MagnetStrength, Mapper, Point, grip_set, grip_xy, grips, hits, tool_of},
    drawing_style::{hidden_on, text_first},
    measure::{Ruler, RulerState},
    model::Model,
    position::{fix_position, is_position, position},
    style::{Choice, opt},
};

/// Steps back the drawings remember.
pub const UNDO_LIMIT: usize = 100;
pub const DRAW_TEXT_SIZES: [Choice; 6] = [opt("12", "12"), opt("14", "14"), opt("16", "16"), opt("20", "20"), opt("24", "24"), opt("32", "32")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawKind {
    Press,
    Move,
    Release,
    Cancel,
}

/// The pointer on a chart, from the plot's top left.
#[derive(Debug, Clone, Copy)]
pub struct DrawEvent {
    pub kind: DrawKind,
    pub x: f32,
    pub y: f32,
    /// 0 the primary button, -1 none.
    pub button: i32,
    pub clicks: u32,
    /// Ctrl or Cmd held: the magnet the other way.
    pub cmd: bool,
    pub shift: bool,
}

/// Whether `kind`'s first two points make a line Shift holds at 45 degrees.
pub fn angled(kind: &str) -> bool {
    matches!(kind, "trend" | "ray" | "channel" | "fib_channel")
}

impl Model {
    /// The chart's market.
    pub fn draw_symbol(&self) -> String {
        self.c().map_or_else(String::new, |c| c.symbol.clone())
    }

    /// The chart's market's drawings.
    pub fn drawings(&self) -> &[Drawing] {
        self.c().and_then(|c| self.set.drawings.get(&c.symbol)).map_or(&[], Vec::as_slice)
    }

    pub fn set_drawings(&mut self, ds: Vec<Drawing>) {
        let sym = self.draw_symbol();
        if ds.is_empty() {
            self.set.drawings.remove(&sym);
        } else {
            self.set.drawings.insert(sym, ds);
        }
    }

    pub fn drawing_by_id(&self, id: i64) -> Option<&Drawing> {
        self.drawings().iter().find(|d| d.id == id)
    }

    pub fn selected_drawing(&self) -> Option<&Drawing> {
        let sel = self.c()?.draw.sel;
        if sel == 0 { None } else { self.drawing_by_id(sel) }
    }

    /// Changes drawing `id` as one step to undo (changes under one key in a
    /// row make one), keeps its look as the tool's default when `look`.
    pub fn change_drawing(&mut self, id: i64, key: &str, look: bool, f: impl FnOnce(&mut Drawing)) {
        let mut ds = self.drawings().to_vec();
        let Some(i) = ds.iter().position(|d| d.id == id) else { return };
        let mut d = ds[i].clone();
        f(&mut d);
        if d == ds[i] {
            return;
        }
        self.remember(key);
        ds[i] = d.clone();
        self.set_drawings(ds);
        if look {
            self.save_drawing_style(&d);
        } else {
            self.save();
        }
    }

    pub fn draw_mapper(&mut self) -> Option<Mapper> {
        let (bars, _) = self.display_bars();
        let c = self.c()?;
        if bars.is_empty() || c.plot_w <= 0.0 || c.axis.h <= 0.0 || c.shown.hi <= c.shown.lo {
            return None;
        }
        let (mut v, w, h, sc, ax) = (c.view, c.plot_w, c.plot_h, c.shown, c.axis);
        self.clamp_view(&mut v, w, bars.len());
        let iv = self.interval_ms();
        Some(Mapper { v, w, h, bars, iv, sc, ax })
    }

    /// The magnet as the column sets it, `flip` switching it on or off.
    pub fn magnet(&self, flip: bool) -> Magnet {
        if self.set.magnet == flip {
            return Magnet::default();
        }
        let strength = if self.set.strong_magnet { MagnetStrength::Strong } else { MagnetStrength::Weak };
        let more = self.set.snap_indicators.then(|| self.overlay_values());
        Magnet { strength, more }
    }

    /// The values the overlays drawn over the candles show on a bar, of their
    /// lines shown: what the magnet takes with 吸附到指标 on. Indicators in a
    /// pane of their own are on another scale, and are left out.
    pub fn overlay_values(&self) -> Box<dyn Fn(usize) -> Vec<f64>> {
        // each line: its values, the bars it is drawn to the right, the first drawn
        let mut lines: Vec<(Vec<f64>, i64, i64)> = Vec::new();
        for ind in self.c().into_iter().flat_map(|c| c.indicators.iter().filter(|i| i.shows_on(&c.interval))) {
            let Some(k) = kind_of(&ind.kind) else { continue };
            let Some(s) = self.c().and_then(|c| c.series.get(&ind.id)) else { continue };
            let forced = k.script.as_ref().is_some_and(|sc| sc.force_overlay);
            if k.key == "vpvr" || (k.pane && !forced) {
                continue;
            }
            if let Some(sc) = &k.script {
                let Some(vm) = s.vm.as_ref().filter(|v| v.err.is_none()) else { continue };
                for (j, pl) in sc.plots.iter().enumerate() {
                    let Some(vals) = s.out.get(j) else { continue };
                    let key = format!("plot:{j}");
                    if plot_not_in(ind, &k, s, j, pine::DISPLAY_PANE) || !on_candles(k.pane, pl.force_overlay) {
                        continue;
                    }
                    lines.push((vals.clone(), plot_shift(s, j), first_shown(vm, &key)));
                }
                continue;
            }
            for (j, p) in k.plots.iter().enumerate() {
                if let Some(vals) = s.out.get(j).filter(|_| !ind.plot_hidden(&k, j) && !p.free) {
                    lines.push((vals.clone(), ind.offset as i64, 0));
                }
            }
        }
        Box::new(move |i| {
            lines
                .iter()
                .filter_map(|(vals, off, first)| {
                    let at = i as i64 - off;
                    if at < *first {
                        return None;
                    }
                    vals.get(usize::try_from(at).ok()?).copied().filter(|v| v.is_finite())
                })
                .collect()
        })
    }

    /// Takes up a tool, or puts it down when it is the one in hand.
    pub fn pick_tool(&mut self, kind: &str) {
        let kind = if self.draw.tool == kind { "" } else { kind };
        if let Some(c) = self.c_mut() {
            (c.draw.creating, c.draw.sel) = (None, 0);
        }
        self.clear_ruler();
        self.draw.tool = kind.into();
        let slot = match kind {
            "trend" | "ray" | "hline" | "hray" | "vline" => Some(&mut self.set.line_tool),
            "long" | "short" | "range" | "avwap" | "vprange" => Some(&mut self.set.proj_tool),
            "brush" | "path" => Some(&mut self.set.brush_tool),
            "rect" | "rotrect" | "circle" | "ellipse" | "triangle" | "curve" | "double_curve" => Some(&mut self.set.shape_tool),
            "fib" | "fib_channel" | "gann_box" => Some(&mut self.set.fib_tool),
            "text" | "callout" | "arrow_up" | "arrow_down" => Some(&mut self.set.text_tool),
            _ => None,
        };
        if let Some(slot) = slot
            && *slot != kind
        {
            *slot = kind.into();
            self.save();
        }
        self.publish_ui();
    }

    /// Keeps the market's drawings as they are, for 撤销, before they change.
    pub fn remember(&mut self, key: &str) {
        let now = self.drawings().to_vec();
        let Some(c) = self.c_mut() else { return };
        if !key.is_empty() && key == c.draw.last_edit {
            return;
        }
        c.draw.last_edit = key.into();
        self.push_undo(now);
    }

    fn push_undo(&mut self, ds: Vec<Drawing>) {
        let Some(c) = self.c_mut() else { return };
        if c.draw.undo.len() == UNDO_LIMIT {
            c.draw.undo.remove(0);
        }
        c.draw.undo.push(ds);
        c.draw.redo.clear();
    }

    pub fn undo_drawings(&mut self) {
        self.step_drawings(false);
    }
    pub fn redo_drawings(&mut self) {
        self.step_drawings(true);
    }

    fn step_drawings(&mut self, redo: bool) {
        let now = self.drawings().to_vec();
        let Some(c) = self.c_mut() else { return };
        let Some(back) = (if redo { c.draw.redo.pop() } else { c.draw.undo.pop() }) else { return };
        if redo {
            c.draw.undo.push(now);
        } else {
            c.draw.redo.push(now);
        }
        c.draw.last_edit.clear();
        c.draw.creating = None;
        if matches!(c.drag, DRAG_CREATE | DRAG_DRAWING) {
            c.drag = DRAG_NONE;
        }
        self.set_drawings(back);
        if self.selected_drawing().is_none()
            && let Some(c) = self.c_mut()
        {
            c.draw.sel = 0;
        }
        self.save();
    }

    /// Keeps a new drawing and selects it.
    pub fn add_drawing(&mut self, d: Drawing) {
        self.remember("");
        let id = d.id;
        let mut ds = self.drawings().to_vec();
        ds.push(d);
        self.set_drawings(ds);
        if let Some(c) = self.c_mut() {
            c.draw.sel = id;
        }
        self.save();
    }

    /// Keeps a drawing just drawn and goes back to the cursor, or keeps the
    /// tool in hand with 保持绘图模式 on.
    fn finish_drawing(&mut self, d: Drawing) {
        let (id, edit) = (d.id, text_first(&d.kind));
        self.add_drawing(d);
        if let Some(c) = self.c_mut() {
            (c.draw.creating, c.drag, c.draw.just_drawn, c.draw.edit_text) = (None, DRAG_NONE, id, edit);
        }
        if !self.set.stay_drawing {
            self.draw.tool.clear();
        }
    }

    pub fn delete_drawing(&mut self, id: i64) {
        if self.drawing_by_id(id).is_none() {
            return;
        }
        self.remember("");
        let ds = self.drawings().iter().filter(|d| d.id != id).cloned().collect();
        self.set_drawings(ds);
        if let Some(c) = self.c_mut()
            && c.draw.sel == id
        {
            c.draw.sel = 0;
        }
        self.save();
    }

    pub fn delete_selected(&mut self) {
        if let Some(id) = self.selected_drawing().map(|d| d.id) {
            self.delete_drawing(id);
        }
    }

    pub fn clear_drawings(&mut self) {
        if !self.drawings().is_empty() {
            self.remember("");
        }
        self.set_drawings(Vec::new());
        if let Some(c) = self.c_mut() {
            (c.draw.sel, c.draw.creating) = (0, None);
        }
        self.save();
    }

    /// Adds a copy of `src`, unlocked, three bars right of it and 16 points
    /// lower, and selects it.
    pub fn duplicate_drawing(&mut self, src: &Drawing) -> Option<Drawing> {
        let m = self.draw_mapper()?;
        let mut d = src.clone();
        self.draw.next_id += 1;
        (d.id, d.locked) = (self.draw.next_id, false);
        d.pts = m.moved(&src.pts, 3, 16.0);
        self.add_drawing(d.clone());
        Some(d)
    }

    /// Keeps the selected drawing for Ctrl+V.
    pub fn copy_selected(&mut self) {
        if let Some(d) = self.selected_drawing().cloned() {
            self.draw.clip_sym = self.draw_symbol();
            self.draw.clip = Some(d);
            self.publish_ui();
        }
    }

    pub fn can_paste(&self) -> bool {
        self.draw.clip.is_some() && self.draw.clip_sym == self.draw_symbol()
    }

    /// Pasting again steps on from the last copy. A copy stays on its market.
    pub fn paste_drawing(&mut self) {
        if !self.can_paste() {
            return;
        }
        let Some(clip) = self.draw.clip.clone() else { return };
        if let Some(d) = self.duplicate_drawing(&clip) {
            self.draw.clip = Some(d);
        }
    }

    pub fn drawing_visible(&self, d: &Drawing) -> bool {
        !d.hidden && self.c().is_some_and(|c| !hidden_on(d, &c.interval))
    }

    pub fn drawing_locked(&self, d: &Drawing) -> bool {
        self.set.lock_drawings || d.locked
    }

    /// The grip of `d` nearest x, y within reach; a locked drawing has none.
    fn grip_at(&self, m: &Mapper, d: &Drawing, x: f32, y: f32) -> i32 {
        if self.drawing_locked(d) {
            return -1;
        }
        let (mut at, mut best) = (-1, crate::drawing::HANDLE_RADIUS + 3.0);
        for (i, g) in grips(d).into_iter().enumerate() {
            let (gx, gy) = grip_xy(g, m, d);
            let r = (x - gx).hypot(y - gy);
            if r <= best {
                (at, best) = (i as i32, r);
            }
        }
        at
    }

    /// The drawing at x, y, the topmost, and which of its grips is there.
    pub fn hit_drawing(&self, m: &Mapper, x: f32, y: f32) -> Option<(i64, i32)> {
        if self.set.hide_drawings {
            return None;
        }
        if let Some(d) = self.selected_drawing()
            && self.drawing_visible(d)
        {
            let g = self.grip_at(m, d, x, y);
            if g >= 0 {
                return Some((d.id, g));
            }
        }
        let boxes = &self.c()?.draw.text_box;
        for behind in [false, true] {
            for d in self.drawings().iter().rev() {
                if d.behind == behind && self.drawing_visible(d) && hits(m, d, boxes, x, y) {
                    return Some((d.id, self.grip_at(m, d, x, y)));
                }
            }
        }
        None
    }

    /// Takes the measure away, and the ruler out of hand.
    pub fn clear_ruler(&mut self) {
        if let Some(c) = self.c_mut() {
            c.ruler = Ruler::default();
            if c.drag == DRAG_MEASURE {
                c.drag = DRAG_NONE;
            }
        }
        if self.draw.tool == "measure" {
            self.draw.tool.clear();
        }
    }

    fn measure_input(&mut self, ev: DrawEvent, in_plot: bool, m: &Mapper) -> bool {
        let mg = self.magnet(false);
        let at = || m.snap(ev.x, ev.y, &mg);
        let Some(c) = self.c() else { return false };
        let (state, drag, creating, dragged, px, py) = (c.ruler.state, c.drag, c.draw.creating.is_some(), c.draw.dragged, c.draw.press_x, c.draw.press_y);
        match ev.kind {
            DrawKind::Press => {
                if ev.button != 0 || !in_plot {
                    return false;
                }
                match state {
                    RulerState::Pinned => {
                        self.clear_ruler();
                        return true;
                    }
                    RulerState::Follows => {
                        // the second click of click, move, click
                        let to = at();
                        if let Some(c) = self.c_mut() {
                            (c.ruler.to, c.ruler.state) = (to, RulerState::Pinned);
                        }
                        return true;
                    }
                    RulerState::Off => {}
                }
                let mut shift = ev.shift && self.draw.tool.is_empty() && !creating;
                if shift && self.hit_drawing(m, ev.x, ev.y).is_some_and(|(_, g)| g >= 0) {
                    shift = false; // the grip's drag, held at 45 degrees
                }
                if self.draw.tool != "measure" && !shift {
                    return false;
                }
                let pt = at();
                if let Some(c) = self.c_mut() {
                    c.ruler = Ruler { state: RulerState::Follows, from: pt, to: pt };
                    (c.drag, c.draw.press_x, c.draw.press_y, c.draw.dragged) = (DRAG_MEASURE, ev.x, ev.y, false);
                }
                true
            }
            DrawKind::Move => {
                if state != RulerState::Follows {
                    return false;
                }
                let to = at();
                if let Some(c) = self.c_mut() {
                    if drag == DRAG_MEASURE && ev.button == 0 && (ev.x - px).hypot(ev.y - py) > 4.0 {
                        c.draw.dragged = true;
                    }
                    c.ruler.to = to;
                }
                true
            }
            DrawKind::Release | DrawKind::Cancel => {
                if drag != DRAG_MEASURE {
                    return false;
                }
                let to = at();
                if let Some(c) = self.c_mut() {
                    c.drag = DRAG_NONE;
                    if dragged {
                        (c.ruler.to, c.ruler.state) = (to, RulerState::Pinned);
                    }
                }
                true
            }
        }
    }

    /// Takes the pointer for the drawings before the chart pans; whether it
    /// was used.
    pub fn draw_input(&mut self, ev: DrawEvent, in_plot: bool) -> bool {
        let Some(m) = self.draw_mapper() else { return false };
        if self.measure_input(ev, in_plot, &m) {
            return true;
        }
        let mg = self.magnet(ev.cmd);
        let Some(c) = self.c() else { return false };
        let (drag, stage, px, py) = (c.drag, c.draw.stage, c.draw.press_x, c.draw.press_y);
        let creating = c.draw.creating.clone();
        // Where the next point goes: as snap, or with Shift on a line from
        // the point before across, down or at 45 degrees.
        let aim = |d: Option<&Drawing>| match d {
            Some(d) if ev.shift && stage > 0 && (d.kind == "path" || (stage == 1 && angled(&d.kind))) => m.angle_snap(d.pts[stage - 1], ev.x, ev.y),
            _ => m.snap(ev.x, ev.y, &mg),
        };
        let tool = self.draw.tool.clone();
        match ev.kind {
            DrawKind::Press => {
                if ev.button != 0 || !in_plot {
                    return false;
                }
                if tool == "brush" {
                    // a stroke from the press, where the pointer goes
                    let mut d = self.new_drawing("brush", 0);
                    d.pts = vec![m.free(ev.x, ev.y)];
                    if let Some(c) = self.c_mut() {
                        (c.draw.creating, c.draw.sel) = (Some(d), 0);
                    }
                    self.press(ev);
                    return true;
                }
                if creating.is_some() {
                    let pt = aim(creating.as_ref());
                    self.place(&m, pt, ev.x, ev.y);
                    self.press(ev);
                    return true;
                }
                if is_position(&tool) {
                    // one click places the whole box
                    let d = self.new_drawing(&tool, 4);
                    self.finish_drawing(position(d, m.snap(ev.x, ev.y, &mg), &m));
                    return true;
                }
                if !tool.is_empty() {
                    let Some(t) = tool_of(&tool) else { return false };
                    let n = if t.points == MANY_POINTS { 2 } else { t.points as usize };
                    let mut d = self.new_drawing(&tool, n);
                    let pt = m.snap(ev.x, ev.y, &mg);
                    d.pts.fill(pt);
                    if t.points == 1 {
                        self.finish_drawing(d);
                        return true;
                    }
                    if let Some(c) = self.c_mut() {
                        (c.draw.creating, c.draw.stage) = (Some(d), 1);
                    }
                    self.press(ev);
                    return true;
                }
                let hit = self.hit_drawing(&m, ev.x, ev.y);
                let just = self.c().map_or(0, |c| c.draw.just_drawn);
                let fresh = hit.is_some_and(|(id, _)| id == just);
                if let Some(c) = self.c_mut() {
                    c.draw.just_drawn = 0;
                    c.draw.sel = hit.map_or(0, |(id, _)| id);
                }
                let Some((id, h)) = hit else { return false };
                if ev.clicks >= 2 && !fresh {
                    self.open_drawing(id);
                    return true;
                }
                let Some(d) = self.drawing_by_id(id).cloned() else { return false };
                if self.drawing_locked(&d) {
                    return false;
                }
                let before = self.drawings().to_vec();
                if let Some(c) = self.c_mut() {
                    (c.drag, c.draw.handle, c.draw.press_x, c.draw.press_y) = (DRAG_DRAWING, h, ev.x, ev.y);
                    (c.draw.orig, c.draw.drag_before) = (d.pts, before);
                }
            }
            DrawKind::Move => {
                if let Some(mut d) = creating {
                    if d.kind == "brush" {
                        if ev.button != 0 {
                            self.end_stroke(&m);
                            return true;
                        }
                        if let Some(&last) = d.pts.last() {
                            let (lx, ly) = m.xy(last);
                            if (ev.x - lx).hypot(ev.y - ly) >= 4.0 {
                                d.pts.push(m.free(ev.x, ev.y));
                            }
                        }
                    } else {
                        let pt = aim(Some(&d));
                        for p in d.pts.iter_mut().skip(stage) {
                            *p = pt;
                        }
                    }
                    if let Some(c) = self.c_mut() {
                        if drag == DRAG_CREATE && ev.button == 0 && (ev.x - px).hypot(ev.y - py) > 4.0 {
                            c.draw.dragged = true;
                        }
                        c.draw.creating = Some(d);
                    }
                } else if drag == DRAG_DRAWING {
                    if ev.button != 0 {
                        self.end_drawing_drag();
                        return true;
                    }
                    self.drag_drawing_to(&m, ev, &mg);
                } else {
                    return false;
                }
            }
            DrawKind::Release | DrawKind::Cancel => {
                if let Some(mut d) = creating.clone().filter(|d| d.kind == "brush") {
                    if ev.kind != DrawKind::Cancel {
                        d.pts.push(m.free(ev.x, ev.y));
                    }
                    if let Some(c) = self.c_mut() {
                        c.draw.creating = Some(d);
                    }
                    self.end_stroke(&m);
                } else if creating.is_some() && drag == DRAG_CREATE {
                    let dragged = self.c().is_some_and(|c| c.draw.dragged);
                    if let Some(c) = self.c_mut() {
                        c.drag = DRAG_NONE;
                    }
                    if dragged {
                        // drawn by dragging: letting go places the point
                        let pt = aim(creating.as_ref());
                        self.place(&m, pt, ev.x, ev.y);
                    }
                } else if drag == DRAG_DRAWING {
                    self.end_drawing_drag();
                } else {
                    return false;
                }
            }
        }
        true
    }

    fn press(&mut self, ev: DrawEvent) {
        let done = self.c().is_some_and(|c| c.draw.creating.is_none());
        if let Some(c) = self.c_mut() {
            (c.drag, c.draw.press_x, c.draw.press_y, c.draw.dragged) = (if done { DRAG_NONE } else { DRAG_CREATE }, ev.x, ev.y, false);
        }
    }

    /// Keeps the brush stroke drawn, or drops a tap.
    fn end_stroke(&mut self, m: &Mapper) {
        let Some(mut d) = self.c().and_then(|c| c.draw.creating.clone()) else { return };
        if d.pts.len() == 2 {
            let (a, b) = (m.xy(d.pts[0]), m.xy(d.pts[1]));
            if (b.0 - a.0).hypot(b.1 - a.1) < 4.0 {
                d.pts.truncate(1);
            }
        }
        if d.pts.len() < 2 {
            if let Some(c) = self.c_mut() {
                (c.draw.creating, c.drag) = (None, DRAG_NONE);
            }
            return;
        }
        self.finish_drawing(d);
    }

    /// Puts the drawing's next point at `pt` and keeps it once it has all. A
    /// path takes points till a click on its last, Enter or Escape.
    fn place(&mut self, m: &Mapper, pt: Point, x: f32, y: f32) {
        let Some(c) = self.c_mut() else { return };
        let stage = c.draw.stage;
        let Some(d) = c.draw.creating.as_mut() else { return };
        if d.kind == "path" {
            let (lx, ly) = m.xy(d.pts[stage - 1]);
            if (x - lx).hypot(y - ly) <= crate::drawing::HANDLE_RADIUS + 3.0 {
                self.end_path();
                return;
            }
            d.pts[stage] = pt;
            d.pts.push(pt); // the next, following the pointer
            c.draw.stage += 1;
            return;
        }
        for p in d.pts.iter_mut().skip(stage) {
            *p = pt;
        }
        c.draw.stage += 1;
        if c.draw.stage == d.pts.len() {
            let d = d.clone();
            self.finish_drawing(d);
        }
    }

    /// Keeps the path being drawn up to the point placed last.
    pub fn end_path(&mut self) {
        let Some(c) = self.c() else { return };
        let Some(mut d) = c.draw.creating.clone().filter(|d| d.kind == "path") else { return };
        d.pts.truncate(c.draw.stage);
        if d.pts.len() < 2 {
            if let Some(c) = self.c_mut() {
                (c.draw.creating, c.drag) = (None, DRAG_NONE);
            }
            return;
        }
        self.finish_drawing(d);
    }

    /// Moves the dragged point, or the whole drawing by whole bars along and
    /// as far up or down as the pointer went.
    fn drag_drawing_to(&mut self, m: &Mapper, ev: DrawEvent, mg: &Magnet) {
        let Some(mut d) = self.selected_drawing().filter(|d| !self.drawing_locked(d)).cloned() else {
            if let Some(c) = self.c_mut() {
                c.drag = DRAG_NONE;
            }
            return;
        };
        let Some(c) = self.c() else { return };
        let (handle, px, py) = (c.draw.handle, c.draw.press_x, c.draw.press_y);
        if handle >= 0 && d.kind != "brush" {
            let h = handle as usize;
            let mut pt = m.snap(ev.x, ev.y, mg);
            if ev.shift && h < 2 && angled(&d.kind) {
                pt = m.angle_snap(d.pts[1 - h], ev.x, ev.y);
            }
            if let Some(&g) = grips(&d).get(h) {
                grip_set(g, &mut d, pt);
            }
            if is_position(&d.kind) {
                fix_position(&mut d);
            }
        } else {
            let bars = ((ev.x - px) / m.v.spacing).round() as i64;
            d.pts = m.moved(&c.draw.orig, bars, ev.y - py);
        }
        let mut ds = self.drawings().to_vec();
        if let Some(slot) = ds.iter_mut().find(|s| s.id == d.id) {
            *slot = d;
        }
        self.set_drawings(ds);
        self.publish_ui();
    }

    /// Ends a drag of a drawing: one step to undo, when it moved.
    pub fn end_drawing_drag(&mut self) {
        let moved = self.selected_drawing().is_some_and(|d| self.c().is_some_and(|c| d.pts != c.draw.orig));
        let Some(c) = self.c_mut() else { return };
        c.drag = DRAG_NONE;
        let before = std::mem::take(&mut c.draw.drag_before);
        if moved {
            c.draw.last_edit.clear();
            self.push_undo(before);
        }
        self.save();
    }

    /// Escape: puts the tool down, drops what is half drawn (a path is kept
    /// as far as it was placed) and unselects.
    pub fn escape_drawing(&mut self) {
        self.clear_ruler();
        self.end_path();
        if let Some(c) = self.c_mut() {
            (c.draw.creating, c.draw.sel) = (None, 0);
            if matches!(c.drag, DRAG_CREATE | DRAG_DRAWING) {
                c.drag = DRAG_NONE;
            }
        }
        self.draw.tool.clear();
        self.publish_ui();
    }
}
