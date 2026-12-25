//! A table with sortable column names over virtualised rows.

use egui::{
    Align, Align2, Color32, Layout, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::list::{List, ListOutput, RowState};
use super::{focus_ring, hand};
use crate::kit::theme::{self, SMALL, TEXT};
use crate::kit::{icons, text};

/// One column.
#[derive(Clone, Debug)]
pub struct Column {
    pub title: String,
    pub width: f32,
    /// Its share of the width the others leave.
    pub grow: f32,
    pub align: Align,
    pub sortable: bool,
}

impl Column {
    pub fn new(title: impl Into<String>, width: f32) -> Column {
        Column {
            title: title.into(),
            width,
            grow: 0.0,
            align: Align::Min,
            sortable: false,
        }
    }

    /// For numbers: against the right edge.
    pub fn right(mut self) -> Self {
        self.align = Align::Max;
        self
    }

    pub fn grow(mut self, share: f32) -> Self {
        self.grow = share;
        self
    }

    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }
}

/// The order by a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

impl Sort {
    /// The sort after a click on `column`'s name: high to low, low to high,
    /// then as they were.
    pub fn next(sort: Option<Sort>, column: usize) -> Option<Sort> {
        match sort {
            Some(Sort {
                column: c,
                descending,
            }) if c == column => descending.then_some(Sort {
                column,
                descending: false,
            }),
            _ => Some(Sort {
                column,
                descending: true,
            }),
        }
    }
}

/// The columns' places in a row `width` wide.
pub fn layout_columns(columns: &[Column], width: f32) -> Vec<(f32, f32)> {
    let fixed: f32 = columns.iter().map(|c| c.width).sum();
    let shares: f32 = columns.iter().map(|c| c.grow).sum();
    let spare = (width - fixed).max(0.0);
    let mut x = 0.0;
    columns
        .iter()
        .map(|c| {
            let w = c.width
                + if shares > 0.0 {
                    spare * c.grow / shares
                } else {
                    0.0
                };
            let at = (x, w);
            x += w;
            at
        })
        .collect()
}

const PAD: f32 = 8.0;
const HEADER_H: f32 = 28.0;

#[derive(Default)]
pub struct TableOutput {
    pub list: ListOutput,
    /// A click on a column's name changed the sort.
    pub sort_changed: bool,
}

/// ```ignore
/// let out = Table::new("watch", "自选", &columns)
///     .sort(&mut sort)
///     .selected(&mut row)
///     .show(ui, rows.len(), |i| rows[i].name.clone(), |ui, i, col| table::cell(ui, …));
/// ```
#[must_use = "show it"]
pub struct Table<'a> {
    salt: egui::Id,
    name: String,
    columns: &'a [Column],
    row_height: f32,
    sort: Option<&'a mut Option<Sort>>,
    selected: Option<&'a mut Option<usize>>,
    max_height: f32,
    shrink: bool,
}

impl<'a> Table<'a> {
    pub fn new(
        salt: impl egui::AsIdSalt,
        name: impl Into<String>,
        columns: &'a [Column],
    ) -> Table<'a> {
        Table {
            salt: egui::Id::unique(salt),
            name: name.into(),
            columns,
            row_height: 32.0,
            sort: None,
            selected: None,
            max_height: f32::INFINITY,
            shrink: false,
        }
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height;
        self
    }

    /// The caller orders the rows as this says.
    pub fn sort(mut self, sort: &'a mut Option<Sort>) -> Self {
        self.sort = Some(sort);
        self
    }

    pub fn selected(mut self, selected: &'a mut Option<usize>) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = height;
        self
    }

    pub fn shrink(mut self) -> Self {
        self.shrink = true;
        self
    }

    /// Draws `rows` rows; `label` names row `i`, `cell` fills column `col` of
    /// it in a `Ui` laid out to the column's side.
    pub fn show(
        self,
        ui: &mut Ui,
        rows: usize,
        label: impl Fn(usize) -> String,
        mut cell: impl FnMut(&mut Ui, usize, usize, RowState),
    ) -> TableOutput {
        let k = theme::palette(ui.ctx());
        let mut out = TableOutput::default();
        let width = ui.available_width();
        let places = layout_columns(self.columns, width - 2.0 * PAD);
        let sort_now = self.sort.as_deref().copied().flatten();
        let mut sort_next = sort_now;

        let (header, _) = ui.allocate_exact_size(vec2(width, HEADER_H), Sense::hover());
        let enabled = ui.is_enabled();
        for (i, column) in self.columns.iter().enumerate() {
            let (x, w) = places[i];
            let at = Rect::from_min_size(
                pos2(header.left() + PAD + x, header.top()),
                vec2(w, HEADER_H),
            );
            let id = ui.make_persistent_id(("column", self.salt, i));
            let sense = if column.sortable {
                Sense::click()
            } else {
                Sense::hover()
            };
            let response = ui.interact(at, id, sense);
            let role = if column.sortable {
                Role::Button
            } else {
                Role::Label
            };
            response.widget_info(|| WidgetInfo::labeled(role, enabled, &column.title));
            let sorted = sort_now.filter(|s| s.column == i);
            let ink = if sorted.is_some() || column.sortable && response.hovered() {
                k.text
            } else {
                k.muted
            };
            let (anchor, pos) = match column.align {
                Align::Max => (Align2::RIGHT_CENTER, pos2(at.right(), at.center().y)),
                Align::Center => (Align2::CENTER_CENTER, at.center()),
                Align::Min => (Align2::LEFT_CENTER, pos2(at.left(), at.center().y)),
            };
            let drawn = text::paint(
                ui.painter(),
                pos,
                anchor,
                &column.title,
                SMALL,
                400,
                ink,
            );
            if let Some(sort) = sorted {
                let beside = if column.align == Align::Max {
                    drawn.left() - 8.0
                } else {
                    drawn.right() + 8.0
                };
                let mark = Rect::from_center_size(pos2(beside, at.center().y), vec2(10.0, 10.0));
                let icon = if sort.descending {
                    icons::DOWN
                } else {
                    icons::UP
                };
                icon.paint(ui.painter(), mark, k.accent);
            }
            if column.sortable {
                if response.has_focus() {
                    focus_ring(ui.painter(), at.shrink2(vec2(0.0, 3.0)), 4.0, &k);
                }
                if hand(response).clicked() {
                    sort_next = Sort::next(sort_now, i);
                }
            }
        }
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            Stroke::new(1.0, k.line.to32()),
        );

        let mut list = List::new(self.salt, self.name.clone(), self.row_height)
            .max_height(self.max_height);
        if self.shrink {
            list = list.shrink();
        }
        if let Some(selected) = self.selected {
            list = list.selected(selected);
        }
        let columns = self.columns;
        out.list = list.show(ui, rows, label, |ui, row, state| {
            let row_rect = ui.max_rect();
            let places = layout_columns(columns, row_rect.width() - 2.0 * PAD);
            for (i, column) in columns.iter().enumerate() {
                let (x, w) = places[i];
                let at = Rect::from_min_size(
                    pos2(row_rect.left() + PAD + x, row_rect.top()),
                    vec2(w, row_rect.height()),
                );
                let layout = if column.align == Align::Max {
                    Layout::right_to_left(Align::Center)
                } else {
                    Layout::left_to_right(Align::Center)
                };
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .max_rect(at)
                        .id_salt(("cell", i))
                        .layout(layout),
                );
                child.set_clip_rect(at.intersect(ui.clip_rect()));
                cell(&mut child, row, i, state);
            }
        });
        if let Some(sort) = self.sort
            && sort_next != sort_now
        {
            *sort = sort_next;
            out.sort_changed = true;
            ui.ctx().request_repaint();
        }
        out
    }
}

/// A cell's text in the table's size, cut off if it does not fit.
pub fn cell(ui: &mut Ui, value: &str, weight: u16, color: impl Into<Color32>) -> Response {
    let color = color.into();
    let galley = text::layout_clipped(
        ui.painter(),
        value,
        TEXT,
        weight,
        color,
        ui.available_width(),
        1,
    );
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Label, enabled, value));
    text::galley(ui.painter(), rect.min, Align2::LEFT_TOP, galley, color);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_cycles_high_low_then_off() {
        let mut s = Sort::next(None, 2);
        assert_eq!(
            s,
            Some(Sort {
                column: 2,
                descending: true
            })
        );
        s = Sort::next(s, 2);
        assert_eq!(
            s,
            Some(Sort {
                column: 2,
                descending: false
            })
        );
        assert_eq!(Sort::next(s, 2), None);
        assert_eq!(
            Sort::next(s, 1),
            Some(Sort {
                column: 1,
                descending: true
            })
        );
    }

    #[test]
    fn growing_columns_share_what_is_left() {
        let columns = [
            Column::new("a", 100.0).grow(1.0),
            Column::new("b", 50.0),
            Column::new("c", 50.0).grow(3.0),
        ];
        assert_eq!(
            layout_columns(&columns, 600.0),
            [(0.0, 200.0), (200.0, 50.0), (250.0, 350.0)]
        );
        assert_eq!(layout_columns(&columns, 100.0)[2], (150.0, 50.0));
    }
}
