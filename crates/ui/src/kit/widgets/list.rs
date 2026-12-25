//! A virtualised list: only the rows in sight are laid out, however many
//! there are. It is one stop for the keyboard: ↑ ↓ Page Up and Down, Home
//! and End move the choice, Enter takes it.

use egui::{
    Id, Key, Rect, Response, Role, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo,
    pos2, vec2,
};

use super::{focus_ring, part, take_key};
use crate::kit::theme;

/// How a row stands as it is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowState {
    pub selected: bool,
    pub hovered: bool,
}

#[derive(Default)]
pub struct ListOutput {
    /// The row clicked this frame.
    pub clicked: Option<usize>,
    /// The row opened: double-clicked, or Enter on the chosen one.
    pub activated: Option<usize>,
    /// The rows in sight with their responses, for tooltips and context menus.
    pub rows: Vec<(usize, Response)>,
    /// The list's own focus stop.
    pub response: Option<Response>,
}

/// ```ignore
/// List::new("results", "搜索结果", 44.0)
///     .selected(&mut at)
///     .show(ui, hits.len(), |i| hits[i].symbol.clone(), |ui, i, state| { .. });
/// ```
#[must_use = "show it"]
pub struct List<'a> {
    salt: Id,
    name: String,
    row_height: f32,
    selected: Option<&'a mut Option<usize>>,
    max_height: f32,
    shrink: bool,
}

impl<'a> List<'a> {
    pub fn new(
        salt: impl egui::AsIdSalt,
        name: impl Into<String>,
        row_height: f32,
    ) -> List<'a> {
        List {
            salt: Id::unique(salt),
            name: name.into(),
            row_height,
            selected: None,
            max_height: f32::INFINITY,
            shrink: false,
        }
    }

    /// The chosen row, kept by the caller.
    pub fn selected(mut self, selected: &'a mut Option<usize>) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = height;
        self
    }

    /// Only as tall as its rows, not all the room there is.
    pub fn shrink(mut self) -> Self {
        self.shrink = true;
        self
    }

    /// Draws `count` rows; `label` names row `i` and `row` fills it, in a `Ui`
    /// the row's size.
    pub fn show(
        self,
        ui: &mut Ui,
        count: usize,
        label: impl Fn(usize) -> String,
        mut row: impl FnMut(&mut Ui, usize, RowState),
    ) -> ListOutput {
        let k = theme::palette(ui.ctx());
        let mut out = ListOutput::default();
        let id = ui.make_persistent_id(("list", self.salt));
        let height = self.row_height;
        let mut own = None;
        let mut chosen: Option<usize> = self.selected.as_deref().copied().flatten();
        chosen = chosen.filter(|&i| i < count);

        // The keys, before the rows, so this frame shows where they lead.
        let mut moved = false;
        if ui.memory(|m| m.has_focus(id)) && count > 0 {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            let page = 10usize;
            let last = count - 1;
            let next = if take_key(ui, Key::ArrowDown) {
                Some(chosen.map_or(0, |i| (i + 1).min(last)))
            } else if take_key(ui, Key::ArrowUp) {
                Some(chosen.map_or(last, |i| i.saturating_sub(1)))
            } else if take_key(ui, Key::PageDown) {
                Some(chosen.map_or(0, |i| (i + page).min(last)))
            } else if take_key(ui, Key::PageUp) {
                Some(chosen.map_or(0, |i| i.saturating_sub(page)))
            } else if take_key(ui, Key::Home) {
                Some(0)
            } else if take_key(ui, Key::End) {
                Some(last)
            } else {
                None
            };
            if let Some(next) = next {
                chosen = Some(next);
                moved = true;
            }
            if take_key(ui, Key::Enter) {
                out.activated = chosen;
            }
        }

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let area = ScrollArea::vertical()
                .id_salt(id)
                .max_height(self.max_height)
                .auto_shrink([false, self.shrink]);
            area.show_rows(ui, height, count, |ui, range| {
                let origin = ui.max_rect().left_top();
                let width = ui.available_width();
                let at = |i: usize| {
                    let y = origin.y + (i as f32 - range.start as f32) * height;
                    Rect::from_min_size(pos2(origin.x, y), vec2(width, height))
                };
                if moved && let Some(i) = chosen {
                    ui.scroll_to_rect(at(i), None);
                }
                // The list's focus stop covers what is in sight.
                // Sideways the clip is the parent's, up to the whole window.
                let sight = ui.clip_rect();
                let across = egui::Rangef::new(origin.x, origin.x + width);
                let sight = Rect::from_x_y_ranges(across, sight.y_range()).intersect(sight);
                let body = ui.interact(sight, id, Sense::focusable_noninteractive());
                let enabled = ui.is_enabled();
                body.widget_info(|| WidgetInfo::labeled(Role::List, enabled, &self.name));
                own = Some(body);
                for i in range.clone() {
                    let rect = at(i);
                    let response = ui.interact(rect, part(id, i), Sense::CLICK);
                    let selected = chosen == Some(i);
                    response.widget_info(|| {
                        WidgetInfo::selected(Role::ListItem, enabled, selected, label(i))
                    });
                    if response.clicked() {
                        chosen = Some(i);
                        out.clicked = Some(i);
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    if response.double_clicked() {
                        out.activated = Some(i);
                    }
                    if response.secondary_clicked() {
                        chosen = Some(i);
                    }
                    let state = RowState {
                        selected: chosen == Some(i),
                        hovered: response.hovered() || response.context_menu_opened(),
                    };
                    if state.selected {
                        ui.painter().rect_filled(rect, 0.0, k.sel.to32());
                    } else if state.hovered {
                        ui.painter()
                            .rect_filled(rect, 0.0, k.sel.alpha(0.55).to32());
                    }
                    let mut child = ui.new_child(
                        UiBuilder::new()
                            .max_rect(rect)
                            .id_salt(("row", i))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    child.set_clip_rect(rect.intersect(ui.clip_rect()));
                    row(&mut child, i, state);
                    out.rows.push((i, response));
                }
                ui.allocate_space(vec2(width, range.len() as f32 * height));
            });
        });
        if let Some(body) = &own
            && body.has_focus()
        {
            focus_ring(ui.painter(), body.rect, 0.0, &k);
        }
        out.response = own;
        if let Some(selected) = self.selected {
            *selected = chosen;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focus_ring_stays_round_the_list() {
        let ctx = egui::Context::default();
        let mut seen = Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let place = Rect::from_min_size(pos2(100.0, 50.0), vec2(150.0, 300.0));
        let mut drawn = ctx.run_ui(input, |ui| {
            let mut child = ui.new_child(UiBuilder::new().max_rect(place));
            let out = List::new("l", "l", 28.0).show(&mut child, 5, |i| i.to_string(), |_, _, _| {});
            seen = out.response.unwrap().rect;
        });
        drawn.textures_delta.clear();
        assert!(place.x_range().contains(seen.left()) && place.x_range().contains(seen.right()), "{seen:?}");
    }
}
