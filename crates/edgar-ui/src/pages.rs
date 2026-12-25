//! The pages that are tables, and the market-wide ones with a form to fill.

use egui::Ui;
use rb_lang::{t, tf};
use rb_ui::kit::{calendar, Button, EmptyState, List, Palette, Segmented, Select, TextField, icons, table, tabs, text};

use crate::filings::{FORMS, form_options};
use crate::load::Query;
use crate::{EdgarUi, Page};

/// One revenue-like figure to screen by: the XBRL concept and its name.
const FIGURES: [(&str, &str); 9] = [
    ("Revenues", "营业收入"),
    ("RevenueFromContractWithCustomerExcludingAssessedTax", "合同收入"),
    ("NetIncomeLoss", "净利润|财报"),
    ("OperatingIncomeLoss", "营业利润"),
    ("Assets", "资产总计"),
    ("Liabilities", "负债合计"),
    ("StockholdersEquity", "股东权益"),
    ("CashAndCashEquivalentsAtCarryingValue", "现金及等价物"),
    ("NetCashProvidedByUsedInOperatingActivities", "经营现金流"),
];

fn instant(concept: &str) -> bool {
    matches!(concept, "Assets" | "Liabilities" | "StockholdersEquity" | "CashAndCashEquivalentsAtCarryingValue")
}

/// The last five calendar years and the last eight quarters that have ended.
pub(crate) fn frame_periods(today: chrono::NaiveDate) -> Vec<String> {
    use chrono::Datelike;
    let year = today.year();
    let mut out: Vec<String> = (1..=5).map(|back| format!("CY{}", year - back)).collect();
    let ended = year * 4 + (today.month0() / 3) as i32 - 1;
    out.extend((0..8).map(|back| {
        let q = ended - back;
        format!("CY{}Q{}", q.div_euclid(4), q.rem_euclid(4) + 1)
    }));
    out
}

/// The last days of the `n` quarters that ended before `today`, newest first.
fn quarter_ends(today: chrono::NaiveDate, n: usize) -> Vec<chrono::NaiveDate> {
    use chrono::{Datelike, Months, NaiveDate};
    let first = NaiveDate::from_ymd_opt(today.year(), today.month0() / 3 * 3 + 1, 1).unwrap_or(today);
    let start = |i: usize| first.checked_sub_months(Months::new(3 * i as u32));
    (0..n).filter_map(|i| start(i)?.pred_opt()).collect()
}

/// The methods that take a first and a last day.
const DATED: [&str; 6] = ["earnings", "events", "insiders", "planned_sales", "offerings", "correspondence"];

/// A dataset's tab in the language shown.
fn table_title(name: &str, title: &str) -> String {
    match name {
        "transactions" => t("交易|申报"),
        "derivatives" => t("衍生品"),
        "holdings" => t("持仓|13F"),
        "planned" => t("拟售出"),
        "past_sales" => t("近期已售"),
        "summary" => t("汇总"),
        "current" | "large_holders" => t("当前持有人"),
        "stakes" => t("持有他人的股份"),
        "large_holder_filings" | "history" => t("申报记录"),
        "releases" => t("业绩公告"),
        "figures" => t("公告数字"),
        "filings" => t("申报记录"),
        "exempt" => t("豁免发行"),
        "pay_vs_performance" => t("薪酬与业绩"),
        "proposals" => t("议案"),
        "votes" => t("投票"),
        "report" => t("报告"),
        _ => title.to_owned(),
    }
}

impl EdgarUi {
    /// The requests a page of plain tables chooses between, with their tabs.
    pub(crate) fn sources(&self) -> Vec<(String, Query)> {
        let of = |title: &str, method| (t(title), Query::new(method).with("company", self.company.as_str()));
        match self.page {
            Page::Segments => vec![of("分部", "segments")],
            Page::Earnings => vec![of("业绩公告", "earnings"), of("重大事件", "events")],
            Page::Insiders => vec![of("内部人交易", "insiders"), of("拟售出 (144)", "planned_sales")],
            Page::Holders => vec![of("大股东", "large_holders")],
            Page::Governance => {
                vec![of("薪酬与投票", "proxy"), of("审计师", "auditor"), of("SEC 问询函", "correspondence")]
            }
            Page::Offerings => vec![of("发行", "offerings"), of("要约收购", "tender_offers")],
            Page::Fund => vec![
                of("系列与份额", "fund"),
                of("基金持仓", "fund_holdings"),
                of("年度普查", "fund_census"),
                of("股东报告", "fund_report"),
                of("代理投票", "fund_votes"),
                of("货币市场", "money_market"),
                of("招募说明书", "prospectus"),
            ],
            Page::Bdc => vec![of("投资组合", "bdc")],
            Page::Abs => vec![of("资产支持证券", "abs")],
            _ => Vec::new(),
        }
    }

    /// Source tabs, then the tables of the chosen one.
    pub(crate) fn tables_page(&mut self, ui: &mut Ui, k: &Palette) {
        let sources = self.sources();
        let Some(last) = sources.len().checked_sub(1) else { return };
        let mut at = self.tab.get(&self.page).copied().unwrap_or(0).min(last);
        if sources.len() > 1 {
            let labels: Vec<&str> = sources.iter().map(|(l, _)| l.as_str()).collect();
            tabs(ui, &mut at, &labels);
            self.tab.insert(self.page, at);
            ui.add_space(4.0);
        }
        let mut query = sources[at].1.clone();
        if DATED.contains(&query.method) {
            let was = self.span;
            ui.horizontal(|ui| self.when(ui));
            ui.add_space(4.0);
            query = query.within(self.span);
            if was != self.span {
                self.filters.more.clear();
            }
        }
        self.result(ui, k, &query);
    }

    /// The tables a request answers with.
    fn result(&mut self, ui: &mut Ui, k: &Palette, query: &Query) {
        let Some(response) = self.answer(ui, k, query) else { return };
        let all = response.datasets();
        if all.is_empty() {
            EmptyState::new(t("没有此类数据")).show(ui);
            return;
        }
        let id = format!("{} {}", self.page.key(), query.method);
        let mut at = self.table.get(&id).copied().unwrap_or(0).min(all.len() - 1);
        if all.len() > 1 {
            let labels: Vec<String> =
                all.iter().map(|d| format!("{} {}", table_title(&d.name, &d.title), d.rows.len())).collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            Segmented::new(&mut at, &labels, &t("表")).show(ui);
            self.table.insert(id.clone(), at);
            ui.add_space(4.0);
        }
        let action = self.grid(ui, k, &format!("{id} {}", all[at].name), all[at]);
        self.follow(action);
    }

    /// Search for any 13F filer, then its holdings and their changes.
    pub(crate) fn institutions(&mut self, ui: &mut Ui, k: &Palette) {
        let mut entered = false;
        ui.horizontal(|ui| {
            let out = TextField::search(&mut self.manager_text, t("搜索 13F 机构"))
                .hint(t("机构名称或 CIK，如 Berkshire Hathaway"))
                .width(340.0)
                .show(ui);
            entered = out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            entered |= ui.add(Button::new(t("搜索"))).clicked();
        });
        if entered {
            self.manager_query = self.manager_text.trim().to_owned();
            self.manager = None;
        }
        ui.add_space(6.0);
        if self.manager.is_none() && !self.manager_query.is_empty() {
            let query = Query::new("search_companies")
                .with("query", self.manager_query.as_str())
                .with("all_filers", true)
                .with("limit", 25);
            let Some(response) = self.answer(ui, k, &query) else { return };
            let Ok(d) = response.dataset() else { return };
            if d.rows.is_empty() {
                EmptyState::new(t("没有找到")).hint(t("换个词试试")).show(ui);
                return;
            }
            let field = |i: usize, key: &str| d.value(&d.rows[i].key, key).as_str().unwrap_or("").to_owned();
            let out = List::new("managers", t("机构"), 30.0).show(ui, d.rows.len(), |i| field(i, "name"), |ui, i, _| {
                ui.add_space(8.0);
                table::cell(ui, &field(i, "name"), 500, k.text.to32());
                table::cell(ui, &tf!("CIK %s", field(i, "cik")), 400, k.muted.to32());
            });
            if let Some(i) = out.clicked.or(out.activated) {
                self.manager = Some((field(i, "cik"), field(i, "name")));
                ui.ctx().request_repaint();
            }
            return;
        }
        // Without a search, the company shown, which may itself file 13F.
        let (cik, name) = self.manager.clone().unwrap_or_else(|| (self.company.clone(), self.company.clone()));
        if cik.is_empty() {
            EmptyState::new(t("查看任一机构的持仓"))
                .hint(t("按名称搜索提交 13F 的基金、银行或资产管理公司。点击持仓可打开其图表。"))
                .icon(icons::SEARCH)
                .show(ui);
            return;
        }
        let quarters = quarter_ends(self.today, 48);
        ui.horizontal(|ui| {
            ui.label(text::rich(tf!("%s 的 13F 持仓", name), 14.0, 600, k.text));
            let mut names = vec![t("最新一季")];
            names.extend(quarters.iter().map(|d| calendar::day_name(*d)));
            ui.add(Select::new(&mut self.manager_quarter, &names, t("季度末")).width(150.0));
        });
        let quarter = self.manager_quarter.checked_sub(1).and_then(|i| quarters.get(i));
        let quarter = quarter.map(|d| d.to_string()).unwrap_or_default();
        self.result(ui, k, &Query::new("institution").with("company", cik).with("period", quarter));
    }

    pub(crate) fn current_query(&self) -> Query {
        Query::new("current_filings").with("form", FORMS[self.current_form])
    }

    pub(crate) fn current(&mut self, ui: &mut Ui, k: &Palette) {
        let query = self.current_query();
        ui.horizontal(|ui| {
            let options = form_options();
            ui.add(Select::new(&mut self.current_form, &options, t("表格类型")).width(130.0));
            if ui.add(Button::new(t("刷新")).icon(icons::REFRESH)).clicked() {
                self.loader.retry(&query, true);
            }
        });
        ui.add_space(4.0);
        let query = self.current_query();
        self.result(ui, k, &query);
    }

    pub(crate) fn text_search(&mut self, ui: &mut Ui, k: &Palette) {
        let mut entered = false;
        ui.horizontal(|ui| {
            let out = TextField::search(&mut self.words_text, t("全文搜索"))
                .hint(t("在申报文件中查找文字"))
                .width(340.0)
                .show(ui);
            entered = out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let options = form_options();
            ui.add(Select::new(&mut self.words_form, &options, t("表格类型")).width(130.0));
            entered |= ui.add(Button::new(t("搜索"))).clicked();
        });
        if entered {
            self.words = self.words_text.trim().to_owned();
        }
        ui.add_space(4.0);
        if self.words.is_empty() {
            EmptyState::new(t("全文搜索"))
                .hint(t("搜索所有公司申报文件的正文。"))
                .icon(icons::SEARCH)
                .show(ui);
            return;
        }
        let query = Query::new("full_text_search")
            .with("query", self.words.as_str())
            .with("form", FORMS[self.words_form]);
        self.result(ui, k, &query);
    }

    pub(crate) fn screener_query(&self) -> Query {
        let periods = frame_periods(self.today);
        let concept = FIGURES[self.figure].0;
        let mut period = periods[self.frame.min(periods.len() - 1)].clone();
        // A balance is of a moment: SEC names those frames with an I.
        if instant(concept) {
            if !period.contains('Q') {
                period.push_str("Q4");
            }
            period.push('I');
        }
        Query::new("frames").with("concept", concept).with("period", period)
    }

    pub(crate) fn screener(&mut self, ui: &mut Ui, k: &Palette) {
        ui.horizontal(|ui| {
            let figures: Vec<String> = FIGURES.iter().map(|(_, n)| t(n)).collect();
            ui.add(Select::new(&mut self.figure, &figures, t("指标|筛选")).width(200.0));
            let periods = frame_periods(self.today);
            ui.add(Select::new(&mut self.frame, &periods, t("期间")).width(130.0));
        });
        ui.label(text::rich(t("一个指标，所有公司。点击列名排序，点击一行打开公司。"), 12.0, 400, k.muted));
        ui.add_space(4.0);
        let query = self.screener_query();
        self.result(ui, k, &query);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn periods_are_the_ones_that_have_ended() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
        let p = super::frame_periods(day);
        assert_eq!(p[0], "CY2025");
        assert_eq!((p[5].as_str(), p[6].as_str()), ("CY2025Q4", "CY2025Q3"));
        assert_eq!(p.len(), 13);
    }
}
