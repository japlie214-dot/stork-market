//! Any dataset as a sortable table, with its rows' details on hover.

use egui::{ScrollArea, Sense, Ui};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{Column as Field, ColumnType, Dataset};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Column, EmptyState, Palette, Sort, Table, icons, table, text};

use crate::{EdgarUi, Event, data, names};

/// Kept for the tooltip and the export, not for a column.
const HIDDEN: &[&str] = &[
    "accession", "cik", "insider_cik", "footnotes", "cusip", "tickers", "score", "url", "document_url",
    "statement_text", "statement", "remarks", "purpose", "size", "xbrl",
];

fn shown(d: &Dataset) -> Vec<usize> {
    let all = || d.columns.iter().enumerate();
    let some: Vec<usize> = all().filter(|(_, c)| !HIDDEN.contains(&c.key.as_str())).map(|(i, _)| i).collect();
    if some.is_empty() { all().map(|(i, _)| i).collect() } else { some }
}

fn width(kind: ColumnType, key: &str) -> (f32, f32) {
    match kind {
        ColumnType::Date => (96.0, 0.0),
        ColumnType::DateTime => (128.0, 0.0),
        ColumnType::Bool if key == "subtotal" => (136.0, 0.0),
        ColumnType::Bool => (70.0, 0.0),
        ColumnType::Int if key == "rank" => (56.0, 0.0),
        k if k.is_numeric() => (104.0, 0.0),
        _ => match key {
            "form" | "ticker" | "code" | "item" => (76.0, 0.0),
            "location" => (90.0, 0.0),
            "name" | "company" | "issuer" | "description" | "insider" | "holder" | "event" | "proposal" => (210.0, 2.0),
            _ => (130.0, 1.0),
        },
    }
}

/// Figures against the right edge; a place in a list reads with the name after it.
fn right(c: &Field) -> bool {
    c.kind.is_numeric() && !matches!(c.key.as_str(), "rank" | "number" | "sequence")
}

/// What a click on a row asks for.
pub(crate) enum RowAction {
    None,
    Chart(String),
    /// The filing's accession and, if known, its page.
    Filing(String, Option<String>),
    Link(String),
    Company(String),
}

fn action(d: &Dataset, row: usize) -> RowAction {
    let text = |key: &str| {
        d.column_index(key)
            .and_then(|c| d.rows[row].cell(c).as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let url = || text("url").or_else(|| d.row_sources(row).iter().find_map(|s| s.url.clone()));
    if matches!(d.name.as_str(), "companies" | "frames") {
        return text("cik").map_or(RowAction::None, RowAction::Company);
    }
    if let Some(ticker) = text("ticker") {
        return RowAction::Chart(ticker);
    }
    match text("accession") {
        Some(accession) => RowAction::Filing(accession, url()),
        None => url().map_or(RowAction::None, RowAction::Link),
    }
}

impl EdgarUi {
    /// The table with its count, Copy and CSV; returns what a click asked.
    pub(crate) fn grid(&mut self, ui: &mut Ui, k: &Palette, id: &str, d: &Dataset) -> RowAction {
        if d.rows.is_empty() {
            EmptyState::new(t("没有此类数据")).icon(icons::SEARCH).show(ui);
            data::quality(ui, k, &[d]);
            return RowAction::None;
        }
        let columns = shown(d);
        ui.horizontal(|ui| {
            ui.label(text::rich(tf!("%d 行", d.rows.len()), 12.0, 400, k.muted));
            // Taiwan dollars beside no word of it would be read as US dollars.
            if let Some(currency) = d.currency.as_deref().filter(|_| d.columns.iter().any(|c| c.kind == ColumnType::Money)) {
                ui.label(text::rich(currency, 12.0, 400, k.muted));
            }
            data::quality(ui, k, &[d]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::new("CSV").icon(icons::CSV)).clicked() {
                    let name = format!("{}-{}.csv", self.company, d.name);
                    self.events.push(Event::SaveCsv { name, text: d.to_csv() });
                }
                if ui.add(Button::new(t("复制")).icon(icons::COPY)).clicked() {
                    self.events.push(Event::Copy(d.to_csv()));
                }
            });
        });
        let mut table_columns: Vec<Column> = columns
            .iter()
            .map(|&i| {
                let c = &d.columns[i];
                let (w, grow) = width(c.kind, &c.key);
                let column = Column::new(names::column(c), w).grow(grow).sortable();
                if right(c) { column.right() } else { column }
            })
            .collect();
        // Room for the scroll bar.
        table_columns.push(Column::new("", 10.0));
        let sort = self.sorts.entry(id.to_owned()).or_insert(None);
        let order: Vec<usize> = match *sort {
            Some(Sort { column, descending }) if column < columns.len() => d.sorted(columns[column], !descending),
            _ => (0..d.rows.len()).collect(),
        };
        let total: f32 = table_columns.iter().map(|c| c.width).sum::<f32>() + 16.0;
        let label = |i: usize| {
            let row = &d.rows[order[i]];
            let words: Vec<String> = columns.iter().take(4).map(|&c| d.display(order[i], c, &FormatOptions::default())).collect();
            format!("{} {}", words.join(" "), row.key)
        };
        let height = ui.available_height().max(160.0);
        let out = ScrollArea::horizontal()
            .id_salt((id, "across"))
            .show(ui, |ui| {
                ui.set_width(total.max(ui.available_width()));
                Table::new(id, d.title.clone(), &table_columns)
                    .row_height(28.0)
                    .max_height(height - 40.0)
                    .sort(sort)
                    .show(ui, order.len(), label, |ui, i, col, _| {
                        let Some(&c) = columns.get(col) else { return };
                        let column = &d.columns[c];
                        // Dollars that arrive as plain numbers, as SEC's frames do.
                        let value = match d.rows[order[i]].cell(c).as_f64() {
                            Some(v) if column.unit.as_deref() == Some("USD") && column.kind == ColumnType::Float => {
                                format::number(v, ColumnType::Money, &FormatOptions::default())
                            }
                            _ => d.display(order[i], c, &FormatOptions::default()),
                        };
                        let cell = d.rows[order[i]].cell(c);
                        let ink = match cell.as_f64() {
                            _ if cell.is_null() => k.muted,
                            _ if column.key == "ticker" => k.accent,
                            Some(0.0) => k.text,
                            Some(v) if column.key.starts_with("share_change") || matches!(column.key.as_str(), "surprise" | "target_change") => k.move_color(v),
                            _ => k.text,
                        };
                        if !right(column) {
                            ui.set_max_width((ui.available_width() - 10.0).max(0.0));
                        }
                        table::cell(ui, &value.replace('\n', " "), 400, ink.to32());
                    })
            })
            .inner;
        for (i, response) in out.list.rows {
            let row = order[i];
            response.on_hover_ui(|ui| details(ui, k, d, row));
        }
        out.list
            .clicked
            .or(out.list.activated)
            .map_or(RowAction::None, |i| action(d, order[i]))
    }

    pub(crate) fn follow(&mut self, action: RowAction) {
        match action {
            RowAction::None => {}
            RowAction::Chart(ticker) => self.events.push(Event::OpenChart(format!("US:{ticker}"))),
            RowAction::Link(url) => self.events.push(Event::OpenLink(url)),
            RowAction::Filing(accession, url) => self.read(accession, url),
            RowAction::Company(cik) => self.open(&cik),
        }
    }
}

/// Every value of a row, the long ones wrapped.
fn details(ui: &mut Ui, k: &Palette, d: &Dataset, row: usize) {
    ui.set_max_width(420.0);
    let options = FormatOptions { compact: false, ..Default::default() };
    for (i, c) in d.columns.iter().enumerate() {
        if d.rows[row].cell(i).is_null() || matches!(c.key.as_str(), "url" | "document_url") {
            continue;
        }
        let mut value = d.display(row, i, &options);
        if let Some((at, _)) = value.char_indices().nth(400) {
            value.truncate(at);
            value.push('…');
        }
        let line = format!("{}: {value}", names::column(c));
        ui.add(egui::Label::new(text::rich(line, 12.0, 400, k.text)).wrap().sense(Sense::hover()));
    }
}
