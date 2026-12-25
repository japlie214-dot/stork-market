//! The filings list with its filters, and a reader for a filing's sections.

use egui::{ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use rb_edgar::{Dataset, Document};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, IconButton, List, Palette, Segmented, Select, TextField, calendar, icons, table, text};

use crate::load::{Query, Slot};
use crate::{EdgarUi, Event, Page, data};

pub(crate) const FORMS: [&str; 12] =
    ["", "10-K", "10-Q", "8-K", "4", "144", "13F-HR", "SC 13D", "SC 13G", "DEF 14A", "S-1", "424B2"];

#[derive(Default)]
pub(crate) struct Filters {
    pub form: usize,
    /// The cursors of the pages asked beyond the first.
    pub more: Vec<String>,
}

pub(crate) struct Reader {
    pub accession: String,
    pub url: Option<String>,
    pub section: usize,
}

pub(crate) fn form_options() -> Vec<String> {
    FORMS.iter().map(|f| if f.is_empty() { t("全部表格") } else { (*f).to_owned() }).collect()
}

/// EDGAR's first filings.
fn first_day() -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(1993, 1, 1).unwrap_or_default()
}

/// A report in a list to choose from: "31 Dec 2025 · 10-K, filed 5 Feb 2026".
fn report_name(d: &Dataset, row: usize) -> String {
    let field = |key: &str| d.column_index(key).and_then(|c| d.rows[row].cell(c).as_str().map(str::to_owned)).unwrap_or_default();
    let day = |key: &str| {
        let s = field(key);
        chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_or(s, calendar::day_name)
    };
    let (form, filed) = (field("form"), day("filed"));
    if field("period").is_empty() { tf!("%s，%s 提交", form, filed) } else { tf!("截至 %s 的 %s，%s 提交", day("period"), form, filed) }
}

impl EdgarUi {
    /// When the filings of a page are from: one choice for all of them.
    pub(crate) fn when(&mut self, ui: &mut Ui) -> egui::Response {
        calendar::span_button(ui, "edgar-when", &mut self.span, &t("提交时间"), first_day())
    }

    pub(crate) fn read(&mut self, accession: String, url: Option<String>) {
        self.reader = Some(Reader { accession, url, section: 0 });
    }

    pub(crate) fn filings_query(&self, cursor: &str) -> Query {
        Query::new("filings")
            .with("company", self.company.as_str())
            .with("form", FORMS[self.filters.form])
            .within(self.span)
            .with("limit", 100)
            .with("cursor", cursor)
    }

    /// A short list of filings, each opening the reader.
    pub(crate) fn filing_rows(&mut self, ui: &mut Ui, k: &Palette, d: &Dataset) {
        let text_of = |i: usize, key: &str| d.value(&d.rows[i].key, key).as_str().unwrap_or("").to_owned();
        let label = |i: usize| format!("{} {} {}", text_of(i, "form"), text_of(i, "filed"), text_of(i, "description"));
        let out = List::new("latest", t("最新申报"), 28.0)
            .max_height(28.0 * d.rows.len() as f32)
            .shrink()
            .show(ui, d.rows.len(), label, |ui, i, _| {
                ui.add_space(8.0);
                for (key, wide, ink) in [("filed", 90.0, k.muted), ("form", 80.0, k.accent)] {
                    ui.allocate_ui(vec2(wide, 20.0), |ui| {
                        ui.set_min_width(wide);
                        table::cell(ui, &text_of(i, key), 400, ink.to32());
                    });
                }
                table::cell(ui, &text_of(i, "description"), 400, k.text.to32());
            });
        if let Some(i) = out.list_clicked() {
            let url = text_of(i, "url");
            self.read(text_of(i, "accession"), (!url.is_empty()).then_some(url));
        }
    }

    pub(crate) fn filings(&mut self, ui: &mut Ui, k: &Palette) {
        let mut changed = false;
        ui.horizontal(|ui| {
            let options = form_options();
            let before = self.filters.form;
            ui.add(Select::new(&mut self.filters.form, &options, t("表格类型")).width(130.0));
            changed |= before != self.filters.form;
            changed |= self.when(ui).changed();
        });
        if changed {
            self.filters.more.clear();
        }
        ui.add_space(4.0);
        let first = self.filings_query("");
        let Some(response) = self.answer(ui, k, &first) else { return };
        let mut pages = vec![response];
        let mut waiting = None;
        for cursor in self.filters.more.clone() {
            let query = self.filings_query(&cursor);
            match self.loader.get(&query) {
                Slot::Ready(r) => pages.push(r),
                _ => waiting = Some(query),
            }
        }
        let Some(all) = data::join(pages.iter().filter_map(|r| r.dataset().ok())) else { return };
        if let Some(query) = &waiting {
            self.answer(ui, k, query);
        } else if let Some(next) = all.next.clone()
            && ui.add(Button::new(t("加载更早的申报"))).clicked()
        {
            self.filters.more.push(next);
        }
        let action = self.grid(ui, k, "filings", &all);
        self.follow(action);
    }

    pub(crate) fn reader(&mut self, ui: &mut Ui, k: &Palette) {
        let Some(reader) = &self.reader else { return };
        let (accession, url) = (reader.accession.clone(), reader.url.clone());
        let query = Query::new("filing_document").with("accession", accession.as_str());
        let link = match self.loader.peek(&query) {
            Some(Slot::Ready(r)) => r.document().and_then(|d| d.source.as_ref()?.url.clone()),
            _ => None,
        }
        .or(url);
        let mut back = false;
        ui.horizontal(|ui| {
            back = ui.add(Button::new(t("返回")).icon(icons::BACK)).clicked();
            if let Some(url) = &link
                && ui.add(Button::new(t("在 sec.gov 打开"))).clicked()
            {
                self.events.push(Event::OpenLink(url.clone()));
            }
            ui.label(text::rich(&accession, 12.0, 400, k.muted));
        });
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.reader = None;
            ui.ctx().request_repaint();
            return;
        }
        let Some(response) = self.answer(ui, k, &query) else { return };
        let Some(document) = response.document() else { return };
        ui.label(text::rich(&document.title, 15.0, 600, k.text));
        if let Some(reader) = &mut self.reader {
            let all: Vec<usize> = (0..document.sections.len()).collect();
            sections(ui, k, document, &all, &mut reader.section);
        }
    }
}

/// What the notes page is at: the note chosen, and the words looked for.
#[derive(Default)]
pub(crate) struct NotesView {
    /// Which report, the newest first.
    pub report: usize,
    pub section: usize,
    pub words: String,
    /// The sections with `words` in them, for what was typed and in which answer.
    found: (String, usize, Vec<usize>),
}

impl EdgarUi {
    /// The notes to the statements of an annual or quarterly report, the newest first.
    pub(crate) fn notes_page(&mut self, ui: &mut Ui, k: &Palette) {
        let mut at = self.tab.get(&Page::Notes).copied().unwrap_or(0).min(1);
        let before = at;
        ui.horizontal(|ui| {
            Segmented::new(&mut at, &[&t("年报"), &t("季报")], &t("报告")).show(ui);
            ui.add_space(8.0);
            TextField::search(&mut self.notes.words, t("在附注中查找")).hint(t("在附注中查找")).width(260.0).show(ui);
        });
        self.tab.insert(Page::Notes, at);
        if at != before {
            self.notes.section = 0;
            self.notes.report = 0;
        }
        ui.add_space(6.0);
        let reports = Query::new("filings")
            .with("company", self.company.as_str())
            .with("form", if at == 1 { "10-Q" } else { "10-K,20-F,40-F" })
            .with("amendments", false)
            .with("limit", 100);
        let mut query = Query::new("notes")
            .with("company", self.company.as_str())
            .with("period", if at == 1 { "quarterly" } else { "annual" });
        // Every report the notes can be read from; until the list is in, the newest.
        if let Slot::Ready(listed) = self.loader.get(&reports)
            && let Ok(d) = listed.dataset()
        {
            // Notes are tagged since 2009; what came before has none to show.
            let tagged = |r: &rb_edgar::Row| d.column_index("xbrl").is_none_or(|c| r.cell(c).as_bool() != Some(false));
            let rows: Vec<usize> = (0..d.rows.len()).filter(|&i| tagged(&d.rows[i])).collect();
            let names: Vec<String> = rows.iter().map(|&i| report_name(d, i)).collect();
            if names.len() > 1 {
                let was = self.notes.report;
                self.notes.report = was.min(names.len() - 1);
                ui.horizontal(|ui| {
                    let older = self.notes.report + 1 < names.len();
                    if ui.add_enabled(older, IconButton::new(icons::SCROLL_LEFT, t("上一份报告"))).clicked() {
                        self.notes.report += 1;
                    }
                    ui.add(Select::new(&mut self.notes.report, &names, t("哪一份报告")).width(400.0));
                    if ui.add_enabled(self.notes.report > 0, IconButton::new(icons::SCROLL_RIGHT, t("下一份报告"))).clicked() {
                        self.notes.report -= 1;
                    }
                    ui.label(text::rich(tf!("共 %d 份", names.len()), 12.0, 400, k.muted));
                });
                if was != self.notes.report {
                    self.notes.section = 0;
                }
                ui.add_space(6.0);
                if self.notes.report > 0
                    && let Some(accession) = d.column_index("accession").and_then(|c| d.rows[rows[self.notes.report]].cell(c).as_str())
                {
                    query = query.with("accession", accession);
                }
            }
        }
        let Some(response) = self.answer(ui, k, &query) else { return };
        let Some(document) = response.document() else { return };
        ui.horizontal(|ui| {
            let source = document.source.as_ref();
            let filed = source.and_then(|s| s.filed.clone()).unwrap_or_default();
            ui.label(text::rich(&document.title, 14.0, 600, k.text));
            ui.label(text::rich(filed.to_string(), 12.0, 400, k.muted));
            if let Some(url) = source.and_then(|s| s.url.clone())
                && ui.add(Button::new(t("在 sec.gov 打开"))).clicked()
            {
                self.events.push(Event::OpenLink(url));
            }
        });
        let words = self.notes.words.trim().to_lowercase();
        let whole = std::ptr::from_ref(document) as usize;
        if self.notes.found.0 != words || self.notes.found.1 != whole {
            let has = |s: &rb_edgar::Section| s.title.to_lowercase().contains(&words) || s.markdown.to_lowercase().contains(&words);
            let hits = document.sections.iter().enumerate().filter(|(_, s)| words.is_empty() || has(s));
            let hits = hits.map(|(i, _)| i).collect();
            self.notes.found = (words, whole, hits);
        }
        if self.notes.found.2.is_empty() {
            rb_ui::kit::EmptyState::new(t("没有找到")).hint(t("换个词试试")).show(ui);
            return;
        }
        sections(ui, k, document, &self.notes.found.2, &mut self.notes.section);
    }
}

trait Clicked {
    fn list_clicked(&self) -> Option<usize>;
}

impl Clicked for rb_ui::kit::ListOutput {
    fn list_clicked(&self) -> Option<usize> {
        self.clicked.or(self.activated)
    }
}

/// The contents of a document at the left, `shown` of them, and the one chosen.
fn sections(ui: &mut Ui, k: &Palette, document: &Document, shown: &[usize], chosen: &mut usize) {
    if document.sections.is_empty() {
        rb_ui::kit::EmptyState::new(t("这份文件没有可读的章节")).show(ui);
        return;
    }
    if !shown.contains(chosen) {
        *chosen = shown.first().copied().unwrap_or(0);
    }
    let area = ui.available_rect_before_wrap();
    let split = area.left() + (area.width() * 0.26).clamp(150.0, 260.0);
    let mut left = ui.new_child(UiBuilder::new().max_rect(area.with_max_x(split)).id_salt("contents"));
    let mut selected = shown.iter().position(|s| s == chosen);
    let name = |i: usize| document.sections[shown[i]].title.clone();
    List::new("sections", t("章节"), 28.0)
        .selected(&mut selected)
        .show(&mut left, shown.len(), name, |ui, i, _| {
            ui.add_space(8.0);
            table::cell(ui, &document.sections[shown[i]].title, 400, k.text.to32());
        });
    *chosen = selected.map_or(*chosen, |i| shown[i]);
    let right = egui::Rect::from_min_max(pos2(split + 14.0, area.top()), area.max);
    let mut body = ui.new_child(UiBuilder::new().max_rect(right).id_salt("body"));
    let section = &document.sections[*chosen];
    ScrollArea::vertical()
        .id_salt(("section", section.id.as_str()))
        .auto_shrink([false, false])
        .show(&mut body, |ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            ui.label(text::rich(&section.title, 17.0, 600, k.text));
            markdown(ui, k, untitled(&section.markdown, &section.title));
        });
    ui.allocate_rect(area, Sense::hover());
    ui.label(text::rich(tf!("%d 个章节", document.sections.len()), 11.0, 400, k.muted));
}

/// A section's text without its title where that stands over it once more.
fn untitled<'a>(text: &'a str, title: &str) -> &'a str {
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect::<String>();
    match text.split_once('\n') {
        Some((first, rest)) if letters(first) == letters(title) => rest,
        _ => text,
    }
}

/// The markdown a filing's text comes as: headings, lists, tables and prose.
fn markdown(ui: &mut Ui, k: &Palette, source: &str) {
    let wrap = |ui: &mut Ui, words: egui::RichText| {
        ui.add(egui::Label::new(words).wrap().selectable(true));
    };
    let mut rows: Vec<Vec<&str>> = Vec::new();
    let mut tables = 0;
    for line in source.lines().chain([""]) {
        let line = line.trim_end();
        if line.starts_with('|') {
            if !line.chars().all(|c| "|-: ".contains(c)) || !line.contains('-') {
                let inner = line.strip_prefix('|').unwrap_or(line);
                rows.push(inner.strip_suffix('|').unwrap_or(inner).split('|').map(str::trim).collect());
            }
            continue;
        }
        if !rows.is_empty() {
            tables += 1;
            grid(ui, k, tables, &std::mem::take(&mut rows));
        }
        let plain = line.replace("**", "");
        if let Some(heading) = plain.strip_prefix('#') {
            ui.add_space(6.0);
            wrap(ui, text::rich(heading.trim_start_matches('#').trim(), 14.0, 600, k.text));
        } else if let Some(about) = plain.strip_prefix("→ ") {
            wrap(ui, text::rich(tf!("报表项目：%s", about), 12.0, 400, k.muted));
        } else if let Some(item) = plain.strip_prefix("- ").or_else(|| plain.strip_prefix("* ")) {
            wrap(ui, text::rich(format!("•  {item}"), 13.0, 400, k.text));
        } else if plain.trim().is_empty() {
            ui.add_space(4.0);
        } else {
            wrap(ui, text::rich(plain, 13.0, 400, k.text));
        }
    }
}

/// Whether a cell holds a figure, which belongs at the right of its column.
fn figure(cell: &str) -> bool {
    let bare = cell.trim_start_matches(|c: char| !c.is_ascii_digit() && !c.is_alphabetic() && c != '—' && c != '–');
    let first = bare.trim_start_matches("NT$").chars().next();
    matches!(cell, "-" | "N/A") || first.is_some_and(|c| c.is_ascii_digit() || c == '—' || c == '–')
}

/// A table with its columns in line, scrolled sideways where it is wide.
fn grid(ui: &mut Ui, k: &Palette, nth: usize, rows: &[Vec<&str>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    // Headings are what stands over the first row with a figure in it.
    let head = rows.iter().position(|r| r.iter().skip(1).any(|c| figure(c) && !c.starts_with("20"))).unwrap_or(1);
    ScrollArea::horizontal().id_salt(("table", nth)).show(ui, |ui| {
        egui::Grid::new(("grid", nth)).striped(true).spacing([18.0, 5.0]).min_col_width(10.0).show(ui, |ui| {
            for (n, row) in rows.iter().enumerate() {
                for c in 0..columns {
                    let words = row.get(c).copied().unwrap_or_default();
                    let total = n >= head && row.first().is_some_and(|l| l.to_lowercase().starts_with("total"));
                    let (weight, ink) = if n < head { (600, k.muted) } else { (if total { 600 } else { 400 }, k.text) };
                    let label = egui::Label::new(text::rich(words, 12.5, weight, ink)).selectable(true);
                    if c == 0 {
                        ui.scope(|ui| {
                            ui.set_max_width(300.0);
                            ui.add(if words.chars().count() > 44 { label.wrap() } else { label.extend() });
                        });
                    } else if n < head || figure(words) {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(label.extend()));
                    } else {
                        ui.scope(|ui| {
                            ui.set_max_width(340.0);
                            ui.add(if words.chars().count() > 50 { label.wrap() } else { label.extend() });
                        });
                    }
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(6.0);
}
