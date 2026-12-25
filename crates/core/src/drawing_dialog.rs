//! drawing_dialog.go: a drawing's settings, what of them is logic. Owner: drawings.

use crate::{
    drawing::Drawing,
    drawing_style::*,
    model::Model,
    position::{account, fix_position, is_position, risk_money, risk_pct},
};
use rb_lang::{t, tf};

/// How 坐标 writes a time, and reads one typed.
pub const TIME_LAYOUT: &str = "%Y-%m-%d %H:%M";

/// The tabs of a drawing of `kind`'s settings.
pub fn draw_tabs(kind: &str) -> Vec<&'static str> {
    let mut tabs = Vec::new();
    if kind != "text" {
        tabs.push("样式");
    }
    if has_text(kind) {
        tabs.push("文字");
    }
    if kind != "brush" {
        // a stroke's points are its samples: it moves whole
        tabs.push("坐标|画线");
    }
    tabs.push("可见性");
    tabs
}

/// What `d`'s points are called, in the language shown, and whether each has a
/// price and a time to set.
pub fn point_names(d: &Drawing) -> Vec<(String, bool, bool)> {
    let named = |l: &[(&str, bool, bool)]| l.iter().map(|&(n, p, w)| (t(n), p, w)).collect();
    match d.kind.as_str() {
        "long" | "short" => named(&[("入场", true, true), ("止盈", true, false), ("止损", true, false), ("右边界", false, true)]),
        "hline" => named(&[("价格", true, false)]),
        "vline" => named(&[("时间", false, true)]),
        "avwap" => named(&[("锚点", false, true)]),
        "hray" | "text" | "arrow_up" | "arrow_down" => named(&[("位置", true, true)]),
        "callout" => named(&[("指向", true, true), ("文字框", true, true)]),
        _ => (0..d.pts.len()).map(|i| (tf!("点 %d", i + 1), true, true)).collect(),
    }
}

impl Model {
    /// Opens a drawing's settings, keeping its market's drawings as they were
    /// for 取消 and 撤销.
    pub fn open_drawing(&mut self, id: i64) {
        let Some(mut d) = self.drawing_by_id(id).cloned() else {
            self.publish_ui();
            return;
        };
        self.draw.draw_before = self.drawings().to_vec();
        // What showed by default becomes what the dialog edits.
        if has_levels(&d.kind) && d.levels.is_empty() {
            (d.levels, d.one_color) = (fib_levels(&d), true);
        }
        if is_position(&d.kind) {
            d.account = account(&d);
            d.risk = if d.risk_amt { risk_money(&d) } else { risk_pct(&d) };
        }
        let mut ds = self.drawings().to_vec();
        if let Some(slot) = ds.iter_mut().find(|s| s.id == id) {
            *slot = d;
        }
        self.set_drawings(ds);
        self.draw.draw_opened = self.drawings().to_vec();
        if let Some(c) = self.c_mut() {
            c.draw.sel = id;
        }
        self.draw.draw_edit = id;
        (self.draw.draw_dialog, self.draw.draw_editing) = (true, true);
        self.draw.draw_tab = 0;
        self.draw.pt_times.clear();
        self.publish_ui();
    }

    /// Closes the settings: kept (one step to undo) or put back.
    pub fn close_drawing(&mut self, keep: bool) {
        if !std::mem::take(&mut self.draw.draw_dialog) {
            return;
        }
        self.draw.draw_editing = false;
        let before = std::mem::take(&mut self.draw.draw_before);
        let opened = std::mem::take(&mut self.draw.draw_opened);
        let id = std::mem::take(&mut self.draw.draw_edit);
        if !keep || self.drawings() == opened {
            // nothing changed: not even the defaults made plain as it opened
            self.set_drawings(before);
        } else {
            let now = self.drawings().to_vec();
            self.set_drawings(before);
            self.remember("");
            if let Some(c) = self.c_mut() {
                c.draw.last_edit.clear();
            }
            self.set_drawings(now);
            if let Some(d) = self.drawing_by_id(id).cloned()
                && opened.iter().any(|o| o.id == id && style_of(o.clone()) != style_of(d.clone()))
            {
                self.save_drawing_style(&d);
            }
        }
        self.save();
        self.publish_ui();
    }

    /// Sets the price of point `i` of `d` as typed; a locked drawing keeps it.
    pub fn type_point_price(d: &mut Drawing, i: usize, text: &str) {
        if let Ok(v) = text.trim().parse::<f64>()
            && v.is_finite()
            && !d.locked
        {
            d.pts[i].p = v;
            if is_position(&d.kind) {
                fix_position(d);
            }
        }
    }

    /// Sets the time of point `i` of `d` as typed in the chart's zone: on the
    /// bar nearest it, once it reads as a time.
    pub fn type_point_time(&mut self, d: &mut Drawing, i: usize, text: &str) {
        let Ok(tm) = chrono::NaiveDateTime::parse_from_str(text.trim(), TIME_LAYOUT) else { return };
        if d.locked {
            return;
        }
        let mut ms = self.set.chart.loc().ms(tm);
        let mapper = self.draw_mapper();
        if let Some(m) = &mapper {
            ms = m.time_at(m.idx(ms).round());
        }
        d.pts[i].t = ms;
        if d.kind == "avwap"
            && let Some(m) = &mapper
            && let (Some(first), Some(last)) = (m.bars.first(), m.bars.last())
        {
            let t = ms.clamp(first.t, last.t);
            d.pts[0].t = t;
            if let Some(b) = m.bars.get(m.bars.partition_point(|b| b.t < t)) {
                d.pts[0] = crate::drawing::Point { t: b.t, p: (b.h + b.l + b.c) / 3.0 };
            }
        }
        if is_position(&d.kind) {
            fix_position(d);
        }
    }
}
