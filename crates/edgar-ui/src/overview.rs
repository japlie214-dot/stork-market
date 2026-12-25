//! The first page: key figures, three small charts, the latest filings and
//! what checking the data found.

use egui::{Sense, Stroke, Ui, vec2};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{ColumnType, Dataset};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Palette, text};

use crate::load::Query;
use crate::{EdgarUi, Page, chart, data, names, provenance, statement};

const CARD: egui::Vec2 = egui::vec2(172.0, 58.0);

pub(crate) fn stat(ui: &mut Ui, k: &Palette, label: &str, value: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(CARD, Sense::click());
    let name = format!("{label} {value}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, &name));
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, k.line.to32()), egui::StrokeKind::Inside);
    let inner = rect.shrink2(vec2(10.0, 8.0));
    let top = egui::Rect::from_min_size(inner.min, vec2(inner.width(), 16.0));
    text::paint_in(&painter, top, label, 12.0, 400, k.muted.to32());
    text::paint(&painter, inner.left_bottom(), egui::Align2::LEFT_BOTTOM, value, 17.0, 600, k.text.to32());
    response
}

impl EdgarUi {
    pub(crate) fn overview_queries(&self) -> [Query; 3] {
        let company = self.company.as_str();
        let annual = |statement: &str| {
            Query::new("financials")
                .with("company", company)
                .with("statement", statement)
                .with("period", "annual")
                .with("limit", 10)
        };
        [Query::new("key_stats").with("company", company), annual("income"), annual("cash_flow")]
    }

    pub(crate) fn overview(&mut self, ui: &mut Ui, k: &Palette) {
        let [key_stats, income, cash] = self.overview_queries();
        // All three are asked at once; the figures' state stands for the page.
        let (income, cash) = (self.loader.get(&income), self.loader.get(&cash));
        let ready = |slot: &crate::load::Slot| match slot {
            crate::load::Slot::Ready(r) => r.dataset().ok().cloned(),
            _ => None,
        };
        let (income, cash) = (ready(&income), ready(&cash));
        let stats = self.answer(ui, k, &key_stats);
        let stats: Option<&Dataset> = stats.as_ref().and_then(|r| r.dataset().ok());
        if let Some(d) = stats.filter(|d| !d.rows.is_empty()) {
            let value = |key: &str| d.value(&d.rows[0].key, key).as_str().unwrap_or("").to_owned();
            let basis = if value("basis").starts_with("trailing") { t("过去十二个月") } else { t("年度") };
            let mut title = tf!("关键数据 · %s，截至 %s", basis, value("period_end"));
            // Dollars go without saying; anything else must not pass for them.
            if let Some(currency) = d.currency.as_deref().filter(|c| *c != "USD") {
                title = format!("{title} · {currency}");
            }
            ui.label(text::rich(title, 14.0, 600, k.text));
            for warning in &d.warnings {
                ui.label(text::rich(warning, 12.0, 400, k.amber));
            }
            ui.horizontal_wrapped(|ui| {
                for (i, c) in d.columns.iter().enumerate() {
                    if c.kind.is_numeric() {
                        let shown = format::cell(d.rows[0].cell(i), c.kind, &FormatOptions::default());
                        let card = stat(ui, k, &names::column(c), &shown);
                        provenance::attach(card, k, d, 0, i, &mut self.events);
                    }
                }
            });
        }

        if income.is_some() || cash.is_some() {
            ui.add_space(10.0);
            let series = |d: &Option<Dataset>, key: &str| {
                d.as_ref().map_or((Vec::new(), ColumnType::Money), |d| statement::money(d, key))
            };
            let charts = [
                (t("营业收入"), series(&income, "revenue")),
                (t("净利润|财报"), series(&income, "net_income")),
                (t("自由现金流"), series(&cash, "free_cash_flow")),
            ];
            let size = chart::card(ui, charts.len());
            ui.horizontal_wrapped(|ui| {
                for (title, (points, kind)) in &charts {
                    chart::bars(ui, k, title, points, *kind, size);
                }
            });
        }

        // Nothing more to ask of a company the SEC does not know.
        if stats.is_none() && income.is_none() && cash.is_none() {
            return;
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(text::rich(t("最新申报"), 14.0, 600, k.text));
            if ui.add(Button::new(t("全部申报")).ghost()).clicked() {
                self.go(Page::Filings);
            }
        });
        let filings = Query::new("filings").with("company", self.company.as_str()).with("limit", 100);
        if let Some(response) = self.answer(ui, k, &filings)
            && let Ok(d) = response.dataset()
        {
            let mut latest = d.clone();
            latest.rows.truncate(8);
            self.filing_rows(ui, k, &latest);
        }
        ui.add_space(8.0);
        let tables: Vec<&Dataset> = stats.into_iter().chain(&income).chain(&cash).collect();
        data::quality(ui, k, &tables);
    }
}
