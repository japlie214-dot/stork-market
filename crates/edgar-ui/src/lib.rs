//! The EDGAR screens: everything SEC has on a company or a filer, and the
//! market-wide pages. The app gives [`EdgarUi`] a region and the palette
//! each frame (after `rb_ui::kit::theme::apply`) and acts on the [`Event`]s.

mod analysts;
mod chart;
mod compare;
mod data;
mod filings;
mod grid;
mod load;
mod names;
mod overview;
mod pages;
mod provenance;
mod state;
mod statement;

use std::collections::HashMap;
use std::sync::Arc;

use egui::{ScrollArea, Ui, UiBuilder, pos2, vec2};
use rb_edgar::{Client, Dataset, Settings};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, IconButton, List, Palette, TextField, icons, table, text};
use tokio::runtime::Handle;

use load::{Query, Slot};

/// What the screens ask of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A symbol such as `US:AAPL`.
    OpenChart(String),
    OpenLink(String),
    Copy(String),
    SaveCsv { name: String, text: String },
    /// Settings, at the data source.
    OpenSettings,
    /// Read the analysts of a symbol anew.
    RefreshAnalysts(String),
    /// Draw the price targets on the chart, or not.
    AnalystLines(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Overview,
    Income,
    Balance,
    CashFlow,
    Ratios,
    Compare,
    Segments,
    Notes,
    Earnings,
    Analysts,
    Filings,
    Insiders,
    Institutions,
    Holders,
    Governance,
    Offerings,
    Fund,
    Bdc,
    Abs,
    Current,
    TextSearch,
    Screener,
}

impl Page {
    pub const ALL: [Page; 22] = {
        use Page::*;
        [
            Overview, Income, Balance, CashFlow, Ratios, Compare, Segments, Notes, Earnings, Analysts, Filings,
            Insiders, Institutions, Holders, Governance, Offerings, Fund, Bdc, Abs, Current, TextSearch, Screener,
        ]
    };

    /// A short name in ASCII, as the example's `--page` takes it.
    pub fn key(self) -> &'static str {
        use Page::*;
        match self {
            Overview => "overview",
            Income => "income",
            Balance => "balance",
            CashFlow => "cashflow",
            Ratios => "ratios",
            Compare => "compare",
            Segments => "segments",
            Notes => "notes",
            Earnings => "earnings",
            Analysts => "analysts",
            Filings => "filings",
            Insiders => "insiders",
            Institutions => "institutions",
            Holders => "holders",
            Governance => "governance",
            Offerings => "offerings",
            Fund => "fund",
            Bdc => "bdc",
            Abs => "abs",
            Current => "current",
            TextSearch => "search",
            Screener => "screener",
        }
    }

    pub fn title(self) -> String {
        use Page::*;
        t(match self {
            Overview => "概览",
            Income => "利润表",
            Balance => "资产负债表",
            CashFlow => "现金流量表",
            Ratios => "财务比率",
            Compare => "公司对比",
            Segments => "分部",
            Notes => "报表附注",
            Earnings => "业绩",
            Analysts => "分析师",
            Filings => "申报文件",
            Insiders => "内部人",
            Institutions => "机构持仓",
            Holders => "大股东",
            Governance => "公司治理",
            Offerings => "证券发行",
            Fund => "基金",
            Bdc => "BDC 投资",
            Abs => "资产支持证券",
            Current => "最新申报流",
            TextSearch => "全文搜索",
            Screener => "全市场筛选",
        })
    }

    /// Not about the company shown.
    fn market_wide(self) -> bool {
        matches!(self, Page::Institutions | Page::Current | Page::TextSearch | Page::Screener)
    }
}

pub struct EdgarUi {
    loader: load::Loader,
    company: String,
    /// The symbol asked for is of a market outside the SEC's.
    foreign: Option<String>,
    page: Page,
    events: Vec<Event>,
    today: chrono::NaiveDate,
    // The company search.
    search: String,
    searching: Option<String>,
    typed: f64,
    // Statements.
    period: usize,
    change: bool,
    offset: usize,
    line: String,
    // Tables.
    tab: HashMap<Page, usize>,
    table: HashMap<String, usize>,
    sorts: HashMap<String, Option<rb_ui::kit::Sort>>,
    filters: filings::Filters,
    /// When the filings listed are from.
    span: rb_ui::kit::Span,
    reader: Option<filings::Reader>,
    notes: filings::NotesView,
    manager_text: String,
    manager_query: String,
    manager: Option<(String, String)>,
    /// The quarter of its holdings: 0 the latest filed, then back from now.
    manager_quarter: usize,
    current_form: usize,
    words_text: String,
    words: String,
    words_form: usize,
    figure: usize,
    frame: usize,
    analysts: analysts::AnalystPage,
    /// Kept from one company to the next.
    compare: compare::Compare,
}

impl EdgarUi {
    /// `wake` asks for a repaint when an answer or progress arrives.
    pub fn new(client: Client, handle: Handle, wake: impl Fn() + Send + Sync + 'static) -> EdgarUi {
        EdgarUi {
            loader: load::Loader::new(client, handle, Arc::new(wake)),
            company: String::new(),
            foreign: None,
            page: Page::Overview,
            events: Vec::new(),
            today: chrono::Local::now().date_naive(),
            search: String::new(),
            searching: None,
            typed: 0.0,
            period: 0,
            change: false,
            offset: 0,
            line: String::new(),
            tab: HashMap::new(),
            table: HashMap::new(),
            sorts: HashMap::new(),
            filters: Default::default(),
            span: Default::default(),
            reader: None,
            notes: filings::NotesView::default(),
            manager_text: String::new(),
            manager_query: String::new(),
            manager: None,
            manager_quarter: 0,
            current_form: 0,
            words_text: String::new(),
            words: String::new(),
            words_form: 0,
            figure: 0,
            frame: 0,
            analysts: Default::default(),
            compare: Default::default(),
        }
    }

    /// Shows a chart symbol (`US:AAPL`), ticker, CIK or filer's name.
    pub fn open(&mut self, company: &str) {
        let company = company.trim();
        let (company, foreign) = match company.split_once(':') {
            Some(("US", ticker)) => (ticker, None),
            Some(_) => ("", Some(company.to_owned())),
            None => (company, None),
        };
        self.search.clear();
        self.searching = None;
        if self.page.market_wide() {
            self.page = Page::Overview;
        }
        if company == self.company && foreign == self.foreign {
            return;
        }
        self.company = company.to_owned();
        self.foreign = foreign;
        self.loader.clear();
        self.reader = None;
        self.filters = Default::default();
        self.span = Default::default();
        self.notes = Default::default();
        self.manager = None;
        self.manager_quarter = 0;
        self.manager_query.clear();
        self.sorts.clear();
        self.offset = 0;
        self.line.clear();
        self.page = Page::Overview;
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn go(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            self.reader = None;
            self.offset = 0;
            self.line.clear();
        }
    }

    /// Statements by year (0), quarter (1) or trailing twelve months (2), with
    /// or without the change on a year before.
    pub fn set_statement_view(&mut self, period: usize, change: bool) {
        (self.period, self.change, self.offset) = (period.min(2), change, 0);
    }

    /// Answers are still on their way.
    pub fn busy(&self) -> bool {
        self.loader.busy()
    }

    /// New settings start a new service; everything is asked again.
    pub fn set_settings(&mut self, settings: Settings) {
        self.loader.client.set_settings(settings);
        self.loader.clear();
    }

    /// Draws the screens into all of `ui`.
    pub fn show(&mut self, ui: &mut Ui, k: &Palette) -> Vec<Event> {
        let all = ui.available_rect_before_wrap();
        ui.painter().rect_filled(all, 0.0, k.bg.to32());
        let area = all.shrink2(vec2(12.0, 8.0));
        let top = area.with_max_y(area.top() + 52.0);
        let mut header = ui.new_child(UiBuilder::new().max_rect(top).id_salt("header"));
        self.header(&mut header, k);
        ui.painter().hline(all.x_range(), top.bottom() + 4.0, egui::Stroke::new(1.0, k.line.to32()));

        let below = area.with_min_y(top.bottom() + 12.0);
        let split = below.left() + 148.0;
        let mut nav = ui.new_child(UiBuilder::new().max_rect(below.with_max_x(split)).id_salt("nav"));
        self.nav(&mut nav, k);
        let body = egui::Rect::from_min_max(pos2(split + 14.0, below.top()), below.max);
        let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).id_salt("body"));
        body_ui.set_clip_rect(body.expand(2.0));
        self.body(&mut body_ui, k);
        ui.allocate_rect(all, egui::Sense::hover());
        std::mem::take(&mut self.events)
    }

    fn profile(&mut self) -> Option<Dataset> {
        if self.company.is_empty() {
            return None;
        }
        match self.loader.get(&Query::new("company").with("company", self.company.as_str())) {
            Slot::Ready(r) => r.table("profile").or_else(|| r.dataset().ok()).cloned(),
            _ => None,
        }
    }

    fn header(&mut self, ui: &mut Ui, k: &Palette) {
        let profile = self.profile();
        // Asked here so that every page knows it, and what kind of filer this is.
        let filings = Query::new("filings").with("company", self.company.as_str()).with("limit", 100);
        let filings = (!self.company.is_empty()).then(|| self.loader.get(&filings));
        let latest = match filings {
            Some(Slot::Ready(r)) => r.dataset().ok().and_then(|d| {
                let row = &d.rows.first()?.key;
                let text_of = |key: &str| d.value(row, key).as_str().unwrap_or("").to_owned();
                Some(format!("{} {}", text_of("form"), text_of("filed")))
            }),
            _ => None,
        };
        ui.horizontal(|ui| {
            let out = TextField::search(&mut self.search, t("搜索公司或申报人"))
                .hint(t("名称、代码或 CIK"))
                .width(240.0)
                .show(ui);
            let now = ui.input(|i| i.time);
            if out.response.changed() {
                self.typed = now;
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
            }
            let typed = self.search.trim();
            if typed.is_empty() {
                self.searching = None;
            } else if (out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                || now - self.typed >= 0.35
            {
                self.searching = Some(typed.to_owned());
            }
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let value = |key: &str| {
                    profile
                        .as_ref()
                        .and_then(|d| d.value(&d.rows.first()?.key, key).as_str().map(str::to_owned))
                        .unwrap_or_default()
                };
                let name = match &self.foreign {
                    Some(symbol) => symbol.clone(),
                    None if value("name").is_empty() => self.company.clone(),
                    None => value("name"),
                };
                ui.label(text::rich(if name.is_empty() { "SEC EDGAR".into() } else { name }, 16.0, 700, k.text));
                let mut facts = Vec::new();
                let tickers = value("tickers");
                if !tickers.is_empty() {
                    facts.push(format!("{tickers} · {}", value("exchanges")));
                }
                if !value("cik").is_empty() {
                    facts.push(format!("CIK {}", value("cik")));
                }
                if !value("industry").is_empty() {
                    facts.push(value("industry"));
                }
                let end = value("fiscal_year_end");
                if !end.is_empty() {
                    facts.push(tf!("财年截止 %s", end));
                }
                if let Some(latest) = latest {
                    facts.push(tf!("最新申报 %s", latest));
                }
                ui.label(text::rich(facts.join("   "), 12.0, 400, k.muted));
            });
            let ticker = profile
                .as_ref()
                .and_then(|d| d.value(&d.rows.first()?.key, "tickers").as_str())
                .and_then(|s| s.split([',', ' ']).find(|s| !s.is_empty()))
                .map(str::to_owned);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(IconButton::new(icons::REFRESH, t("重新读取")).tooltip(t("重新读取"))).clicked() {
                    self.loader.clear();
                    if let Some(symbol) = self.analysts_wanted() {
                        self.events.push(Event::RefreshAnalysts(symbol));
                    }
                }
                if let Some(ticker) = ticker
                    && ui.add(Button::new(t("打开图表")).icon(icons::CHART_LINE)).clicked()
                {
                    self.events.push(Event::OpenChart(format!("US:{ticker}")));
                }
            });
        });
    }

    /// The company's pages, those for its kind of filer, then the market's.
    fn pages(&mut self) -> Vec<Page> {
        let mut fund = false;
        let mut bdc = false;
        let mut abs = self
            .profile()
            .is_some_and(|d| d.rows.first().is_some_and(|r| d.value(&r.key, "sic").as_str() == Some("6189")));
        let filings = Query::new("filings").with("company", self.company.as_str()).with("limit", 100);
        if let Some(Slot::Ready(r)) = self.loader.peek(&filings)
            && let Ok(d) = r.dataset()
            && let Some(c) = d.column_index("form")
        {
            for form in d.rows.iter().filter_map(|r| r.cell(c).as_str()) {
                // Not N-PX: firms that manage money file it too, as Nvidia does.
                fund |= ["NPORT", "N-CEN", "N-CSR", "N-MFP", "485", "497"].iter().any(|p| form.starts_with(p));
                bdc |= form.starts_with("N-54") || form.starts_with("N-2");
                abs |= form.starts_with("10-D") || form.starts_with("ABS");
            }
        }
        Page::ALL
            .into_iter()
            .filter(|p| match p {
                Page::Fund => fund || self.page == Page::Fund,
                Page::Bdc => bdc || self.page == Page::Bdc,
                Page::Abs => abs || self.page == Page::Abs,
                _ => true,
            })
            .collect()
    }

    fn nav(&mut self, ui: &mut Ui, k: &Palette) {
        let pages = self.pages();
        let first_wide = pages.iter().position(|p| *p == Page::Current);
        let mut selected = pages.iter().position(|p| *p == self.page);
        let out = List::new("pages", t("页面"), 28.0).selected(&mut selected).show(
            ui,
            pages.len(),
            |i| pages[i].title(),
            |ui, i, state| {
                if Some(i) == first_wide {
                    let r = ui.max_rect();
                    ui.painter().hline(r.x_range(), r.top(), egui::Stroke::new(1.0, k.line.to32()));
                }
                ui.add_space(8.0);
                let (weight, ink) = if state.selected { (600, k.accent) } else { (400, k.text) };
                table::cell(ui, &pages[i].title(), weight, ink.to32());
            },
        );
        let chose = out.clicked.is_some() || out.activated.is_some() || out.response.is_some_and(|r| r.has_focus());
        if let Some(i) = selected.filter(|_| chose)
            && pages[i] != self.page
        {
            self.go(pages[i]);
            self.search.clear();
            self.searching = None;
            ui.ctx().request_repaint();
        }
    }

    fn body(&mut self, ui: &mut Ui, k: &Palette) {
        if let Some(query) = self.searching.clone() {
            self.results(ui, k, &query);
            return;
        }
        if self.reader.is_some() {
            self.reader(ui, k);
            return;
        }
        if !self.page.market_wide() {
            if let Some(symbol) = &self.foreign {
                rb_ui::kit::EmptyState::new(t("不向 SEC 申报"))
                    .hint(tf!("%s 不在美国市场。可在上方按名称查找它在 SEC 的申报。", symbol))
                    .icon(icons::SEARCH)
                    .show(ui);
                return;
            }
            if self.company.is_empty() {
                rb_ui::kit::EmptyState::new(t("查找公司或申报人"))
                    .hint(t("在上方输入名称、股票代码或 CIK。"))
                    .icon(icons::SEARCH)
                    .show(ui);
                return;
            }
        }
        match self.page {
            Page::Overview => scroll(ui, "overview", |ui| self.overview(ui, k)),
            Page::Income | Page::Balance | Page::CashFlow | Page::Ratios => {
                scroll(ui, self.page.key(), |ui| self.statement(ui, k));
            }
            Page::Analysts => self.analysts_page(ui, k),
            Page::Notes => self.notes_page(ui, k),
            Page::Compare => scroll(ui, "compare", |ui| self.compare_page(ui, k)),
            Page::Filings => self.filings(ui, k),
            Page::Institutions => self.institutions(ui, k),
            Page::Current => self.current(ui, k),
            Page::TextSearch => self.text_search(ui, k),
            Page::Screener => self.screener(ui, k),
            _ => self.tables_page(ui, k),
        }
    }

    fn results(&mut self, ui: &mut Ui, k: &Palette, words: &str) {
        ui.label(text::rich(tf!("“%s” 的搜索结果", words), 14.0, 600, k.text));
        let query = Query::new("search_companies").with("query", words).with("limit", 25);
        let Some(response) = self.answer(ui, k, &query) else { return };
        let Ok(d) = response.dataset() else { return };
        if d.rows.is_empty() {
            rb_ui::kit::EmptyState::new(t("没有找到")).hint(t("换个词试试")).icon(icons::SEARCH).show(ui);
            return;
        }
        let action = self.grid(ui, k, "results", d);
        // A result is a company to open, whatever else its row has.
        if let grid::RowAction::Company(cik) | grid::RowAction::Chart(cik) = &action {
            let cik = cik.clone();
            self.open(&cik);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search.clear();
            self.searching = None;
        }
    }
}

fn scroll(ui: &mut Ui, salt: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - 8.0);
        add(ui);
    });
}
