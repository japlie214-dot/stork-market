//! A small bar chart of one figure over its periods.

use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{ColumnType, Dataset};
use rb_ui::kit::{Palette, text};

/// The values of a column, oldest first, with their periods.
pub(crate) fn series(data: &Dataset, column: usize) -> Vec<(String, f64)> {
    data.rows
        .iter()
        .rev()
        .filter_map(|r| r.cell(column).as_f64().map(|v| (r.key.clone(), v)))
        .collect()
}

/// Bars from a zero line, with the latest value in the title.
pub(crate) fn bars(ui: &mut Ui, k: &Palette, title: &str, points: &[(String, f64)], kind: ColumnType, size: egui::Vec2) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let name = title.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, &name));
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, k.line.to32()), egui::StrokeKind::Inside);
    let inner = rect.shrink(10.0);
    let options = FormatOptions::default();
    text::paint(&painter, inner.left_top(), Align2::LEFT_TOP, title, 12.0, 600, k.text.to32());
    let Some(last) = points.last() else {
        text::paint(&painter, inner.center(), Align2::CENTER_CENTER, format::MISSING, 13.0, 400, k.muted.to32());
        return;
    };
    let latest = format::number(last.1, kind, &options);
    text::paint(&painter, inner.right_top(), Align2::RIGHT_TOP, latest, 12.0, 600, k.text.to32());

    let plot = Rect::from_min_max(pos2(inner.left(), inner.top() + 22.0), pos2(inner.right(), inner.bottom() - 16.0));
    let high = points.iter().fold(0.0f64, |m, p| m.max(p.1));
    let low = points.iter().fold(0.0f64, |m, p| m.min(p.1));
    let span = if high > low { high - low } else { 1.0 };
    let y = |v: f64| plot.bottom() - ((v - low) / span) as f32 * plot.height();
    let slot = plot.width() / points.len() as f32;
    let width = (slot * 0.66).clamp(1.0, 36.0);
    let hovered = response
        .hover_pos()
        .map(|p| (((p.x - plot.left()) / slot).max(0.0) as usize).min(points.len() - 1));
    for (i, (_, v)) in points.iter().enumerate() {
        let x = plot.left() + slot * (i as f32 + 0.5);
        let bar = Rect::from_two_pos(pos2(x - width / 2.0, y(*v)), pos2(x + width / 2.0, y(0.0)));
        let color = if *v < 0.0 { k.down } else { k.accent };
        let color = if hovered.is_some_and(|h| h != i) { color.alpha(0.45) } else { color };
        painter.rect_filled(bar, 2.0, color.to32());
    }
    painter.hline(plot.x_range(), y(0.0), Stroke::new(1.0, k.line.to32()));
    let below = inner.bottom();
    text::paint(&painter, pos2(inner.left(), below), Align2::LEFT_BOTTOM, &points[0].0, 11.0, 400, k.muted.to32());
    text::paint(&painter, pos2(inner.right(), below), Align2::RIGHT_BOTTOM, &last.0, 11.0, 400, k.muted.to32());
    if let Some(i) = hovered {
        let (period, v) = points[i].clone();
        let value = format::number(v, kind, &options);
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(text::rich(format!("{period}  {value}"), 12.0, 500, k.text));
        });
    }
}

/// How wide each of `count` charts side by side is.
pub(crate) fn card_width(ui: &Ui, count: usize) -> f32 {
    let gaps = ui.spacing().item_spacing.x * (count.saturating_sub(1)) as f32;
    ((ui.available_width() - gaps) / count.max(1) as f32).floor().max(220.0)
}

pub(crate) fn card(ui: &Ui, count: usize) -> egui::Vec2 {
    vec2(card_width(ui, count), 150.0)
}
