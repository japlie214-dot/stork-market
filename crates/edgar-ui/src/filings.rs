//! The filings list with its filters, and a reader for a filing's sections.

use egui::{ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use rb_edgar::{Dataset, Document};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, List, Palette, Select, TextField, icons, table, text};

use crate::load::{Query, Slot};
use crate::{EdgarUi, Event, data};

pub(crate) const FORMS: [&str; 12] =
    ["", "10-K", "10-Q", "8-K", "4", "144", "13F-HR", "SC 13D", "SC 13G", "DEF 14A", "S-1", "424B2"];

#[derive(Default)]
pub(crate) struct Filters {
    pub form: usize,
    pub from: String,
    pub to: String,
    /// The cursors of the pages asked beyond the first.
    pub more: Vec<String>,
}

pub(crate) struct Reader {
    pub accession: String,
    pub url: Option<String>,
    pub section: usize,
}

/// A date the service takes, or nothing while it is being typed.
fn date(s: &str) -> &str {
    let s = s.trim();
    let ok = s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok();
    if ok { s } else { "" }
}

pub(crate) fn form_options() -> Vec<String> {
    FORMS.iter().map(|f| if f.is_empty() { t("全部表格") } else { (*f).to_owned() }).collect()
}

impl EdgarUi {
    pub(crate) fn read(&mut self, accession: String, url: Option<String>) {
        self.reader = Some(Reader { accession, url, section: 0 });
    }

    pub(crate) fn filings_query(&self, cursor: &str) -> Query {
        Query::new("filings")
            .with("company", self.company.as_str())
            .with("form", FORMS[self.filters.form])
            .with("start_date", date(&self.filters.from))
            .with("end_date", date(&self.filters.to))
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
            for (value, name) in [(&mut self.filters.from, t("起始日期")), (&mut self.filters.to, t("截止日期"))] {
                let was = date(value).to_owned();
                TextField::new(value, name).hint("YYYY-MM-DD").width(116.0).show(ui);
                changed |= was != date(value);
            }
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
            sections(ui, k, document, &mut reader.section);
        }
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

fn sections(ui: &mut Ui, k: &Palette, document: &Document, chosen: &mut usize) {
    if document.sections.is_empty() {
        rb_ui::kit::EmptyState::new(t("这份文件没有可读的章节")).show(ui);
        return;
    }
    *chosen = (*chosen).min(document.sections.len() - 1);
    let area = ui.available_rect_before_wrap();
    let split = area.left() + (area.width() * 0.26).clamp(150.0, 260.0);
    let mut left = ui.new_child(UiBuilder::new().max_rect(area.with_max_x(split)).id_salt("contents"));
    let mut selected = Some(*chosen);
    let name = |i: usize| document.sections[i].title.clone();
    List::new("sections", t("章节"), 28.0)
        .selected(&mut selected)
        .show(&mut left, document.sections.len(), name, |ui, i, _| {
            ui.add_space(8.0);
            table::cell(ui, &document.sections[i].title, 400, k.text.to32());
        });
    *chosen = selected.unwrap_or(*chosen);
    let right = egui::Rect::from_min_max(pos2(split + 14.0, area.top()), area.max);
    let mut body = ui.new_child(UiBuilder::new().max_rect(right).id_salt("body"));
    let section = &document.sections[*chosen];
    ScrollArea::vertical()
        .id_salt(("section", section.id.as_str()))
        .auto_shrink([false, false])
        .show(&mut body, |ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            ui.label(text::rich(&section.title, 17.0, 600, k.text));
            markdown(ui, k, &section.markdown);
        });
    ui.allocate_rect(area, Sense::hover());
    ui.label(text::rich(tf!("%d 个章节", document.sections.len()), 11.0, 400, k.muted));
}

/// The markdown a filing's text comes as: headings, lists, tables and prose.
fn markdown(ui: &mut Ui, k: &Palette, source: &str) {
    let wrap = |ui: &mut Ui, words: egui::RichText| {
        ui.add(egui::Label::new(words).wrap().selectable(true));
    };
    let mut table = String::new();
    for line in source.lines().chain([""]) {
        let line = line.trim_end();
        if line.starts_with('|') {
            if !line.chars().all(|c| "|-: ".contains(c)) {
                table.push_str(line.trim_matches('|'));
                table.push('\n');
            }
            continue;
        }
        if !table.is_empty() {
            ScrollArea::horizontal().id_salt(table.as_str()).show(ui, |ui| {
                let rows = std::mem::take(&mut table);
                let words = egui::RichText::new(rows.trim_end()).monospace().color(k.text.to32());
                ui.add(egui::Label::new(words).extend().selectable(true));
            });
            table.clear();
        }
        let plain = line.replace("**", "");
        if let Some(heading) = plain.strip_prefix('#') {
            ui.add_space(6.0);
            wrap(ui, text::rich(heading.trim_start_matches('#').trim(), 14.0, 600, k.text));
        } else if let Some(item) = plain.strip_prefix("- ").or_else(|| plain.strip_prefix("* ")) {
            wrap(ui, text::rich(format!("•  {item}"), 13.0, 400, k.text));
        } else if plain.trim().is_empty() {
            ui.add_space(4.0);
        } else {
            wrap(ui, text::rich(plain, 13.0, 400, k.text));
        }
    }
}
