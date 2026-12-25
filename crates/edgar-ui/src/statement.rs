//! Financial statements and ratios: periods across, lines down, newest first.

use egui::{Sense, Ui};
use rb_edgar::format::FormatOptions;
use rb_edgar::{ColumnType, Dataset};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Checkbox, Column, IconButton, Palette, Segmented, Table, icons, table, text};

use crate::load::{Query, Slot};
use crate::{EdgarUi, Event, Page, chart, data, names, provenance};

const LINE_W: f32 = 250.0;
const PERIOD_W: f32 = 104.0;
/// Room for the scroll bar beside the newest figures.
const GUTTER: f32 = 12.0;

enum Line {
    Group(String),
    Figure(usize),
}

/// The lines of a statement, each group under its heading.
fn lines(d: &Dataset) -> Vec<Line> {
    let mut out = Vec::new();
    let mut group = None;
    for (i, c) in d.columns.iter().enumerate() {
        if matches!(c.key.as_str(), "period" | "period_start" | "period_end") {
            continue;
        }
        if c.group.as_deref() != group {
            group = c.group.as_deref();
            if let Some(g) = group.filter(|g| !g.is_empty()) {
                out.push(Line::Group(names::group(g)));
            }
        }
        out.push(Line::Figure(i));
    }
    out
}

/// Tab separated, as the screen has it: lines down, periods across.
fn tsv(d: &Dataset) -> String {
    let inert = |s: &str| if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_owned() };
    let mut out = String::new();
    for r in &d.rows {
        out.push('\t');
        out.push_str(&inert(&r.key));
    }
    out.push('\n');
    for line in lines(d) {
        let Line::Figure(c) = line else { continue };
        out.push_str(&inert(&names::column(&d.columns[c])));
        for r in &d.rows {
            out.push('\t');
            if let Some(v) = r.cell(c).as_f64() {
                out.push_str(&v.to_string());
            }
        }
        out.push('\n');
    }
    out
}

impl EdgarUi {
    pub(crate) fn statement_query(&self) -> Query {
        let period = ["annual", "quarterly", "ttm"][self.period];
        let query = match self.page {
            Page::Ratios => Query::new("ratios"),
            Page::Balance => Query::new("financials").with("statement", "balance"),
            Page::CashFlow => Query::new("financials").with("statement", "cash_flow"),
            _ => Query::new("financials").with("statement", "income"),
        };
        query.with("company", self.company.as_str()).with("period", period).with("limit", 80)
    }

    /// What a second reading of the filings themselves says of the figures on screen.
    fn checked(&mut self, ui: &mut Ui, k: &Palette) {
        let (statement, period) = match (self.page, self.period) {
            (Page::Income, 0 | 1) => ("income", self.period),
            (Page::Balance, 0 | 1) => ("balance", self.period),
            (Page::CashFlow, 0 | 1) => ("cash_flow", self.period),
            _ => return,
        };
        let query = Query::new("verify")
            .with("company", self.company.as_str())
            .with("statement", statement)
            .with("period", ["annual", "quarterly"][period]);
        let quiet = |ui: &mut Ui, words: String| ui.label(text::rich(words, 12.0, 400, k.muted));
        let response = match self.loader.get(&query) {
            Slot::Loading(_) => {
                quiet(ui, t("正在与申报原文核对…"));
                return;
            }
            // The statement stands without its proof; why there is none is said on hover.
            Slot::Failed(error, _) => {
                quiet(ui, t("未能与申报原文核对")).on_hover_text(error.message);
                return;
            }
            Slot::Ready(response) => response,
        };
        let Ok(d) = response.dataset() else { return };
        let Some(result) = d.column_index("result") else { return };
        let count = |what: &str| d.rows.iter().filter(|r| r.cell(result).as_str() == Some(what)).count();
        let (good, bad, worked) = (count("match"), count("differs") + count("absent"), count("calculated"));
        if good + bad == 0 {
            return;
        }
        let color = if bad == 0 { k.muted } else { k.amber };
        let mark = if bad == 0 { "✓ " } else { "" };
        let line = format!("{mark}{}", tf!("与申报原文一致：%d / %d", good, good + bad));
        ui.label(text::rich(line, 12.0, 400, color)).on_hover_ui(|ui| {
            ui.set_max_width(420.0);
            ui.label(t("最近几份申报中的每个数字，都用另一套程序直接从 SEC 原始文件重新读取，再与此页比较。"));
            for s in &d.sources {
                let part = |v: &Option<String>| v.clone().unwrap_or_default();
                ui.label(text::rich(format!("{}  {}", part(&s.form), part(&s.filed)), 12.0, 400, k.muted));
            }
            if worked > 0 {
                ui.label(tf!("另有 %d 个数字由申报数字计算得出，原文中没有。", worked));
            }
            let at = |r: &rb_edgar::Row, key: &str| d.column_index(key).map(|c| r.cell(c).clone()).unwrap_or_default();
            let wrong = d.rows.iter().filter(|r| matches!(r.cell(result).as_str(), Some("differs" | "absent")));
            for r in wrong.take(12) {
                let number = |key: &str| at(r, key).as_f64().map_or("—".to_owned(), |v| v.to_string());
                let period = at(r, "period").as_str().unwrap_or("").to_owned();
                let name = names::of(d, at(r, "line").as_str().unwrap_or(""));
                ui.label(format!("✗ {period} {name}: {} ≠ {}", number("shown"), number("filed")));
            }
            for warning in d.warnings.iter().take(4) {
                ui.label(warning.as_str());
            }
        });
    }

    pub(crate) fn statement(&mut self, ui: &mut Ui, k: &Palette) {
        let query = self.statement_query();
        let was = (self.period, self.change);
        ui.horizontal(|ui| {
            let labels = [t("年度"), t("季度"), t("过去十二个月")];
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            Segmented::new(&mut self.period, &labels, &t("期间")).show(ui);
            ui.add(Checkbox::new(&mut self.change, t("同比变化")));
        });
        if was.0 != self.period {
            self.offset = 0;
            ui.ctx().request_repaint();
            return;
        }
        ui.add_space(6.0);
        let Some(response) = self.answer(ui, k, &query) else { return };
        let Ok(d) = response.dataset() else { return };
        if d.rows.is_empty() {
            rb_ui::kit::EmptyState::new(t("没有此类数据")).show(ui);
            return;
        }
        let lines = lines(d);
        let figure = |key: &str| d.column_index(key);
        let chosen = figure(&self.line).or_else(|| {
            lines.iter().find_map(|l| match l {
                Line::Figure(c) => Some(*c),
                Line::Group(_) => None,
            })
        });
        if let Some(c) = chosen {
            let size = egui::vec2(ui.available_width(), 140.0);
            chart::bars(ui, k, &names::column(&d.columns[c]), &chart::series(d, c), d.columns[c].kind, size);
        }

        let fit = (((ui.available_width() - LINE_W - 16.0 - GUTTER) / PERIOD_W).floor() as usize).max(1);
        let shown = fit.min(d.rows.len());
        self.offset = self.offset.min(d.rows.len() - shown);
        let periods = self.offset..self.offset + shown;
        ui.horizontal(|ui| {
            let older = ui.add_enabled(periods.end < d.rows.len(), IconButton::new(icons::SCROLL_LEFT, t("更早的期间")));
            if older.clicked() {
                self.offset += shown.min(d.rows.len() - periods.end);
            }
            let newer = ui.add_enabled(periods.start > 0, IconButton::new(icons::SCROLL_RIGHT, t("更近的期间")));
            if newer.clicked() {
                self.offset = self.offset.saturating_sub(shown);
            }
            let currency = d.currency.as_deref().unwrap_or("");
            let span = tf!("第 %d–%d 期，共 %d 期", periods.start + 1, periods.end, d.rows.len());
            ui.label(text::rich(format!("{span}  {currency}"), 12.0, 400, k.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::new("CSV").icon(icons::CSV)).clicked() {
                    let name = format!("{}-{}-{}.csv", self.company, d.name, ["annual", "quarterly", "ttm"][self.period]);
                    self.events.push(Event::SaveCsv { name, text: d.to_csv() });
                }
                if ui.add(Button::new(t("复制")).icon(icons::COPY)).clicked() {
                    self.events.push(Event::Copy(tsv(d)));
                }
                data::quality(ui, k, &[d]);
                self.checked(ui, k);
            });
        });

        // Every year there is, those on screen marked: a click goes there.
        let year = |i: usize| d.rows[i].cell(d.column_index("period_end").unwrap_or(0)).as_str().and_then(|s| s.get(..4)).unwrap_or("").to_owned();
        let mut years: Vec<(String, usize)> = Vec::new();
        for i in 0..d.rows.len() {
            if years.last().is_none_or(|(y, _)| *y != year(i)) {
                years.push((year(i), i));
            }
        }
        if d.rows.len() > shown && years.len() > 1 {
            egui::ScrollArea::horizontal().id_salt("years").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (at, (year, first)) in years.iter().enumerate() {
                        let end = years.get(at + 1).map_or(d.rows.len(), |(_, i)| *i);
                        let on = *first < periods.end && end > periods.start;
                        let button = Button::new(year.as_str()).ghost().selected(on).height(24.0).name(tf!("跳到 %s 年", year));
                        if ui.add(button).clicked() {
                            self.offset = (*first).min(d.rows.len() - shown);
                            ui.ctx().request_repaint();
                        }
                    }
                });
            });
        }

        provenance::left_out(ui, k, d);

        // The period columns read left to right from the newest.
        let mut columns = vec![Column::new(t("项目"), LINE_W).grow(1.0)];
        columns.extend(periods.clone().map(|i| Column::new(d.rows[i].key.clone(), PERIOD_W).right()));
        columns.push(Column::new("", GUTTER));
        let mut selected = lines.iter().position(|l| matches!(l, Line::Figure(c) if Some(*c) == chosen));
        let label = |i: usize| match &lines[i] {
            Line::Group(g) => g.clone(),
            Line::Figure(c) => names::column(&d.columns[*c]),
        };
        let change = self.change;
        let events = &mut self.events;
        let salt = (d.name.as_str(), change);
        let out = Table::new(salt, t("财务报表"), &columns)
            .row_height(if change { 40.0 } else { 28.0 })
            .selected(&mut selected)
            .show(ui, lines.len(), label, |ui, i, col, _| {
                let c = match &lines[i] {
                    Line::Group(g) => {
                        if col == 0 {
                            table::cell(ui, g, 600, k.muted.to32());
                        }
                        return;
                    }
                    Line::Figure(c) => *c,
                };
                let column = &d.columns[c];
                if col == 0 {
                    table::cell(ui, &names::column(column), 400, k.text.to32());
                    return;
                }
                let at = periods.start + col - 1;
                if !periods.contains(&at) {
                    return;
                }
                cell(ui, k, d, at, c, change, events);
            });
        if let Some(Line::Figure(c)) = out.list.clicked.and_then(|i| lines.get(i)) {
            self.line = d.columns[*c].key.clone();
            ui.ctx().request_repaint();
        }
    }
}

/// Whether more of a line is no good news in itself, as with costs, taxes and
/// debts: its change is told without green and red.
fn is_outlay(key: &str) -> bool {
    matches!(
        key,
        "cost_of_revenue" | "research_and_development" | "sga" | "selling_and_marketing"
            | "general_and_administrative" | "operating_expenses" | "costs_and_expenses" | "noninterest_expense"
            | "provision_for_credit_losses" | "interest_expense" | "income_tax" | "effective_tax_rate"
            | "depreciation_amortization" | "share_based_compensation" | "capital_expenditures" | "acquisitions"
            | "purchases_of_investments" | "shares_basic" | "shares_diluted" | "debt_issued" | "debt_repaid"
    ) || ["liabilities", "debt", "payable"].iter().any(|p| key.contains(p))
}

fn cell(ui: &mut Ui, k: &Palette, d: &Dataset, row: usize, c: usize, with_change: bool, events: &mut Vec<Event>) {
    let column = &d.columns[c];
    let options = FormatOptions::default();
    let shown = d.display(row, c, &options);
    let flags = d.flags(row, &column.key);
    let suspect = flags.iter().any(|f| f == "suspect");
    let ink = match d.rows[row].cell(c).as_f64() {
        None => k.muted,
        _ if suspect => k.amber,
        _ => k.text,
    };
    let moved = with_change
        .then(|| {
            let before = data::year_before(&d.rows[row].key)?;
            let now = d.rows[row].cell(c).as_f64()?;
            data::change(now, d.value(&before, &column.key).as_f64()?, column.kind)
        })
        .flatten();
    let response = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                // In the middle of the row, with or without the line under it.
                ui.add_space(if with_change { 3.0 } else { 5.0 });
                let mark = if flags.iter().any(|f| f == "restated") { " *" } else { "" };
                ui.label(text::rich(format!("{shown}{mark}"), 13.0, 400, ink));
                if let Some((words, sign)) = &moved {
                    let ink = if is_outlay(&column.key) { k.muted } else { k.move_color(*sign) };
                    ui.label(text::rich(words, 11.0, 400, ink));
                }
            });
        })
        .response;
    let response = ui.interact(response.rect, ui.scope_id().with("value"), Sense::click());
    let name = format!("{} {} {shown}", names::column(column), d.rows[row].key);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
    provenance::attach(response, k, d, row, c, events);
}

/// Kinds that a chart of money can be drawn for.
pub(crate) fn money(d: &Dataset, key: &str) -> (Vec<(String, f64)>, ColumnType) {
    d.column_index(key)
        .map_or((Vec::new(), ColumnType::Money), |c| (chart::series(d, c), d.columns[c].kind))
}

#[cfg(test)]
mod outlay_tests {
    use super::is_outlay;

    #[test]
    fn costs_are_neutral_and_earnings_are_not() {
        for key in ["cost_of_revenue", "sga", "income_tax", "total_liabilities", "long_term_debt", "capital_expenditures"] {
            assert!(is_outlay(key), "{key}");
        }
        for key in ["revenue", "gross_profit", "operating_income", "pretax_income", "net_income", "eps_diluted", "total_assets"] {
            assert!(!is_outlay(key), "{key}");
        }
    }
}
