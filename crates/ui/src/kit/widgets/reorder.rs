//! Dragging items of a row or a column into another order.
//!
//! The caller lays its items out as it likes, each sensing
//! `Sense::click_and_drag()`, and hands their responses here; a drop, or
//! Alt with an arrow on a focused item, gives the move to make.

use egui::{Id, Key, Modifiers, Rect, Response, Stroke, Ui, pos2};

use crate::kit::theme;

/// Which way the items run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Column,
    Row,
}

/// The index an item dropped at `at` takes: that of the items before it
/// once it is out.
fn target(rects: &[Rect], axis: Axis, from: usize, at: egui::Pos2) -> usize {
    rects
        .iter()
        .enumerate()
        .filter(|&(i, r)| {
            i != from
                && match axis {
                    Axis::Column => r.center().y < at.y,
                    Axis::Row => r.center().x < at.x,
                }
        })
        .count()
}

/// Moves the item at `from` to `to`, `to` counted without it.
pub fn apply<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from >= items.len() || from == to {
        return;
    }
    let item = items.remove(from);
    items.insert(to.min(items.len()), item);
}

/// Follows the drag of `items`, drawing where the dragged one would land,
/// and returns `(from, to)` for [`apply`] when it is dropped.
pub fn reorder(ui: &Ui, id: Id, axis: Axis, items: &[Response]) -> Option<(usize, usize)> {
    let k = theme::palette(ui.ctx());
    let rects: Vec<Rect> = items.iter().map(|r| r.rect).collect();
    let (before, after) = match axis {
        Axis::Column => (Key::ArrowUp, Key::ArrowDown),
        Axis::Row => (Key::ArrowLeft, Key::ArrowRight),
    };
    for (from, item) in items.iter().enumerate() {
        if item.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    item.id,
                    egui::EventFilter {
                        horizontal_arrows: axis == Axis::Row,
                        vertical_arrows: axis == Axis::Column,
                        ..Default::default()
                    },
                );
            });
            if from > 0 && ui.input_mut(|i| i.consume_key(Modifiers::ALT, before)) {
                return Some((from, from - 1));
            }
            if from + 1 < items.len() && ui.input_mut(|i| i.consume_key(Modifiers::ALT, after)) {
                return Some((from, from + 1));
            }
        }
        if item.drag_started_by(egui::PointerButton::Primary) {
            ui.data_mut(|d| d.insert_temp(id, from));
        }
    }
    let from: usize = ui.data(|d| d.get_temp(id))?;
    let held = ui.input(|i| i.pointer.primary_down());
    let at = ui.input(|i| i.pointer.interact_pos());
    let (Some(at), true) = (at, from < items.len()) else {
        ui.data_mut(|d| d.remove::<usize>(id));
        return None;
    };
    let to = target(&rects, axis, from, at);
    if !held {
        ui.data_mut(|d| d.remove::<usize>(id));
        return (to != from).then_some((from, to));
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    ui.painter()
        .rect_filled(rects[from], 4.0, k.accent.alpha(0.12).to32());
    if to != from {
        let mut others = rects.clone();
        others.remove(from);
        let stroke = Stroke::new(2.0, k.accent.to32());
        let line = match others.get(to) {
            Some(r) => match axis {
                Axis::Column => [r.left_top(), r.right_top()],
                Axis::Row => [r.left_top(), r.left_bottom()],
            },
            None => others.last().map_or([pos2(0.0, 0.0); 2], |r| match axis {
                Axis::Column => [r.left_bottom(), r.right_bottom()],
                Axis::Row => [r.right_top(), r.right_bottom()],
            }),
        };
        ui.painter().line_segment(line, stroke);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn a_drop_lands_after_the_items_above_it() {
        let rects: Vec<Rect> = (0..4)
            .map(|i| Rect::from_min_size(pos2(0.0, i as f32 * 10.0), vec2(50.0, 10.0)))
            .collect();
        let at = |y| target(&rects, Axis::Column, 1, pos2(5.0, y));
        assert_eq!(at(2.0), 0);
        assert_eq!(at(12.0), 1);
        assert_eq!(at(28.0), 2);
        assert_eq!(at(90.0), 3);
        let mut v = vec!['a', 'b', 'c', 'd'];
        apply(&mut v, 1, 3);
        assert_eq!(v, ['a', 'c', 'd', 'b']);
        apply(&mut v, 3, 0);
        assert_eq!(v, ['b', 'a', 'c', 'd']);
        apply(&mut v, 9, 0);
        assert_eq!(v.len(), 4);
    }
}
