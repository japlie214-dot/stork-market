//! The screens over a fake service that answers with recorded tables.

use std::time::Duration;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rb_edgar::fake::{Fake, Reply};
use rb_edgar::{Client, Error, ErrorKind, Settings};
use rb_edgar_ui::{EdgarUi, Event, Page};
use rb_ui::kit::{palette_for, theme};
use serde_json::{Value, json};

fn recorded(text: &str) -> Reply {
    Reply::Result(serde_json::from_str(text).unwrap())
}

fn statement(params: &Value) -> Reply {
    let cash = params["statement"] == "cash_flow";
    let keys: &[&str] = if cash { &["free_cash_flow"] } else { &["revenue", "net_income"] };
    let row = |year: i32, scale: i64| {
        let mut values = vec![json!(format!("FY{year}")), json!(format!("{}-09-28", year - 1)), json!(format!("{year}-09-27"))];
        values.extend(keys.iter().map(|_| json!(scale)));
        let mut out = json!({"key": format!("FY{year}"), "values": values, "src": [0],
               "flags": {"revenue": ["restated"]}});
        // Two filings are behind the row; each figure is from one of them.
        if !cash {
            out["cells"] = json!({"revenue": {"src": [1], "first": 90_000_000, "first_src": 0},
                "net_income": {"src": [0]}});
        }
        out
    };
    let mut columns = vec![
        json!({"key": "period", "label": "Period"}),
        json!({"key": "period_start", "label": "Start", "type": "date"}),
        json!({"key": "period_end", "label": "End", "type": "date"}),
    ];
    columns.extend(keys.iter().map(|k| json!({"key": k, "label": k, "type": "money"})));
    Reply::Result(json!({"dataset": "statement", "title": "Statement", "currency": "USD",
        "columns": columns, "rows": [row(2025, 110_000_000), row(2024, 100_000_000)],
        "sources": [{"form": "10-K", "filed": "2025-10-31", "url": "https://www.sec.gov/x"},
            {"form": "10-K/A", "filed": "2025-12-01", "url": "https://www.sec.gov/amended"}],
        "missing": [{"key": "inventory", "label": "Inventory", "why": "never_tagged"}],
        "checks": [{"name": "identity", "row": "FY2025", "ok": false, "difference": 1}]}))
}

fn service(method: &str, params: &Value) -> Reply {
    match method {
        "hello" => Reply::Result(json!({"protocol": 1})),
        "company" => recorded(include_str!("recorded/company.json")),
        "filings" => recorded(include_str!("recorded/filings.json")),
        "financials" => statement(params),
        "institution" => Reply::Error(Error::new(ErrorKind::Identity, "contact wanted")),
        "large_holders" => Reply::Error(Error { retry_after: Some(60), ..Error::new(ErrorKind::RateLimited, "slow") }),
        "proxy" => Reply::Silent,
        _ => Reply::Error(Error::new(ErrorKind::NoData, "none")),
    }
}

struct Screens {
    harness: Harness<'static, (EdgarUi, Vec<Event>)>,
    fake: Fake,
    _runtime: tokio::runtime::Runtime,
}

impl Screens {
    fn open(company: &str, page: Page) -> Screens {
        Screens::served(company, page, service)
    }

    fn served(company: &str, page: Page, service: fn(&str, &Value) -> Reply) -> Screens {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let fake = Fake::new(service);
        let client = Client::with(Settings::default(), fake.clone());
        let mut screens = EdgarUi::new(client, runtime.handle().clone(), || {});
        screens.open(company);
        screens.go(page);
        let harness = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, (screens, events): &mut (EdgarUi, Vec<Event>)| {
                let _english = rb_lang::scoped("en");
                let k = palette_for(true);
                theme::apply(ui.ctx(), &k);
                events.extend(screens.show(ui, &k));
            },
            (screens, Vec::new()),
        );
        let mut screens = Screens { harness, fake, _runtime: runtime };
        screens.settle();
        screens
    }

    fn settle(&mut self) {
        let mut quiet = 0;
        for _ in 0..600 {
            self.harness.step();
            quiet = if self.harness.state().0.busy() { 0 } else { quiet + 1 };
            if quiet > 4 {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has(&self, words: &str) -> bool {
        self.harness.query_all_by_label_contains(words).next().is_some()
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    fn events(&self) -> &[Event] {
        &self.harness.state().1
    }
}

#[test]
fn overview_shows_the_company_and_its_filings() {
    let s = Screens::open("US:AAPL", Page::Overview);
    assert!(s.has("Apple Inc."));
    assert!(s.has("CIK 0000320193"));
    assert!(s.has("Latest filings"));
    assert!(s.has("Revenue"));
    let calls = &s.fake.log.lock().calls;
    assert!(calls.iter().any(|(m, p)| m == "company" && p["company"] == "AAPL"));
}

#[test]
fn a_statement_has_periods_across_and_a_change() {
    let mut s = Screens::open("AAPL", Page::Income);
    assert!(s.has("FY2025") && s.has("FY2024"));
    assert!(s.has("110.00M"));
    assert!(s.has("1 failed"));
    s.click("Change on a year before");
    assert!(s.has("+10.0%"));
    s.click("CSV");
    assert!(s.events().iter().any(|e| matches!(e, Event::SaveCsv { name, text }
        if name == "AAPL-statement-annual.csv" && text.contains("110000000"))));
    s.click("Quarterly");
    assert!(s.fake.log.lock().calls.iter().any(|(m, p)| m == "financials" && p["period"] == "quarterly"));
}

#[test]
fn a_figure_opens_the_filing_it_is_from() {
    let mut s = Screens::open("AAPL", Page::Income);
    assert!(s.has("1 lines not shown: Inventory"));
    s.click("revenue FY2025 110.00M");
    assert!(s.has("10-K/A  2025-12-01"));
    s.click("10-K/A  2025-12-01  ");
    assert!(matches!(s.events().last(), Some(Event::OpenLink(url)) if url == "https://www.sec.gov/amended"));
    s.click("net_income FY2025 110.00M");
    s.click("10-K  2025-10-31  ");
    assert!(matches!(s.events().last(), Some(Event::OpenLink(url)) if url == "https://www.sec.gov/x"));
}

#[test]
fn a_contact_wanted_leads_to_settings() {
    let mut s = Screens::open("AAPL", Page::Institutions);
    assert!(s.has("SEC wants a contact"));
    s.click("Open settings");
    assert!(s.events().contains(&Event::OpenSettings));
}

#[test]
fn rate_limited_waits_and_no_data_is_said() {
    let s = Screens::open("AAPL", Page::Holders);
    assert!(s.has("Rate limited by SEC"));
    assert!(s.has("Try again in"));
    let s = Screens::open("AAPL", Page::Segments);
    assert!(s.has("Nothing of this kind"));
}

fn annual_only(method: &str, params: &Value) -> Reply {
    if method == "financials" && params["period"] == "quarterly" {
        return Reply::Error(Error::new(ErrorKind::NoData, "no quarterly figures"));
    }
    service(method, params)
}

#[test]
fn a_filer_without_quarters_is_told_apart_from_no_data() {
    let mut s = Screens::served("TSM", Page::Income, annual_only);
    s.click("Quarterly");
    s.harness.get_by_label("No interim figures");
}

#[test]
fn a_foreign_symbol_is_not_asked_about() {
    let s = Screens::open("HK:00700", Page::Overview);
    assert!(s.has("Not an SEC filer"));
    assert!(!s.fake.log.lock().calls.iter().any(|(m, _)| m == "company"));
}

#[test]
fn loading_is_shown_while_waiting() {
    let mut s = Screens::open("AAPL", Page::Overview);
    s.harness.state_mut().0.go(Page::Governance);
    for _ in 0..3 {
        s.harness.step();
    }
    assert!(s.has("Reading SEC data"));
}

#[test]
fn every_page_draws_in_both_states() {
    let mut s = Screens::open("AAPL", Page::Overview);
    for page in Page::ALL {
        s.harness.state_mut().0.go(page);
        s.harness.step();
        s.settle_briefly();
    }
}

impl Screens {
    fn settle_briefly(&mut self) {
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
    }
}

/// Three companies whose years end in different months, one of them in
/// another currency and without trailing figures.
fn several(method: &str, params: &Value) -> Reply {
    let company = params["company"].as_str().unwrap_or("");
    let (currency, ends, revenue, margin) = match company {
        "MSFT" => ("USD", ["2026-06-30", "2025-06-30"], [300, 200], 0.7),
        "OLD" => ("USD", ["2024-12-31", "2023-12-31"], [2, 1], 0.1),
        "TSM" => ("TWD", ["2025-12-31", "2024-12-31"], [4000, 2000], 0.6),
        _ => ("USD", ["2026-09-26", "2025-09-27"], [400, 500], 0.4),
    };
    let table = |keys: &[(&str, &str)], figures: [Vec<Value>; 2], currency: Option<&str>| {
        let mut columns = vec![
            json!({"key": "period", "label": "Period"}),
            json!({"key": "period_start", "label": "Start", "type": "date"}),
            json!({"key": "period_end", "label": "End", "type": "date"}),
        ];
        columns.extend(keys.iter().map(|(k, kind)| json!({"key": k, "label": k, "type": kind})));
        let rows: Vec<Value> = figures
            .into_iter()
            .zip(ends)
            .map(|(figures, end)| {
                let key = format!("FY{}", &end[..4]);
                let mut values = vec![json!(key), json!(null), json!(end)];
                values.extend(figures);
                json!({"key": key, "values": values, "src": [0]})
            })
            .collect();
        Reply::Result(json!({"dataset": "d", "currency": currency,
            "entity": {"cik": company, "name": company, "tickers": [company]},
            "columns": columns, "rows": rows,
            "sources": [{"form": "10-K", "filed": "2026-01-01", "url": format!("https://www.sec.gov/{company}")}],
            "missing": [{"key": "total_debt", "label": "Total debt", "why": "never_tagged"}]}))
    };
    match method {
        "financials" | "ratios" if company == "TSM" && params["period"] == "ttm" => {
            Reply::Error(Error::new(ErrorKind::NoData, "SEC has no quarterly XBRL figures for TSM"))
        }
        "ratios" => table(
            &[("gross_margin", "percent")],
            [vec![json!(margin)], vec![json!(margin)]],
            None,
        ),
        "financials" if params["statement"] == "income" => table(
            &[("revenue", "money")],
            revenue.map(|v| vec![json!(i64::from(v) * 1_000_000)]),
            Some(currency),
        ),
        "financials" => table(&[], [vec![], vec![]], Some(currency)),
        "search_companies" => Reply::Result(json!({"dataset": "companies",
            "columns": [{"key": "cik"}, {"key": "name"}, {"key": "ticker"}],
            "rows": [{"key": "1", "values": ["0001046179", "Taiwan Semiconductor", "TSM"]}]})),
        _ => service(method, params),
    }
}

fn comparison(others: &[&str]) -> Screens {
    let mut s = Screens::served("AAPL", Page::Compare, several);
    s.harness.set_size(egui::vec2(1200.0, 1400.0));
    s.harness.state_mut().0.compare_with(others);
    s.settle();
    s
}

#[test]
fn companies_are_lined_up_by_period_end_and_currencies_are_marked() {
    let mut s = comparison(&["MSFT", "TSM"]);
    for end in ["AAPL Period end 2026-09-26  USD", "MSFT Period end 2026-06-30  USD", "TSM Period end 2025-12-31  TWD"] {
        assert!(s.has(end), "{end}");
    }
    assert!(s.has("Different currencies (TWD, USD)"));
    assert!(s.has("TSM Revenue 4.00B TWD"));
    assert!(s.has("MSFT Gross margin 70.0% (highest)"));
    assert!(s.has("AAPL Gross margin 40.0% (lowest)"));
    assert!(!s.has("Revenue 400.00M USD (") && !s.has("TWD ("), "amounts are not ranked");
    s.click("Copy");
    assert!(s.events().iter().any(|e| matches!(e, Event::Copy(text)
        if text.contains("Period end\t2026-09-26\t2026-06-30\t2025-12-31") && text.contains("Currency\tUSD\tUSD\tTWD"))));
    s.click("CSV");
    assert!(s.events().iter().any(|e| matches!(e, Event::SaveCsv { name, text }
        if name == "compare-AAPL-MSFT-TSM-annual.csv" && text.contains("Revenue,400000000,300000000,4000000000"))));
}

#[test]
fn a_compared_figure_opens_its_filing_and_a_blank_says_why() {
    let mut s = comparison(&["MSFT"]);
    s.click("MSFT Revenue 300.00M");
    s.click("10-K  2026-01-01  ");
    assert!(matches!(s.events().last(), Some(Event::OpenLink(url)) if url == "https://www.sec.gov/MSFT"));
    s.harness.get_by_label("MSFT Total debt —").hover();
    s.settle();
    s.settle_briefly();
    assert!(s.has("The company never tags this line"));
}

#[test]
fn the_chart_leaves_out_another_currency_unless_indexed() {
    let mut s = comparison(&["MSFT", "TSM"]);
    assert!(s.has("Not drawn: TSM (in TWD)"));
    s.click("First shared period = 100");
    assert!(!s.has("Not drawn"));
    assert!(s.has("100 = the periods ending about"));
}

#[test]
fn a_company_without_a_period_in_the_window_is_not_shifted_into_it() {
    let mut s = comparison(&["OLD"]);
    assert!(s.has("OLD has no period in this time window; its newest ends 2024-12-31."));
    assert!(s.has("OLD Revenue —"));
    s.harness.state_mut().0.set_compare_view(false, 1, "revenue", false);
    s.settle();
    assert!(s.has("OLD Period end 2024-12-31"));
}

#[test]
fn trailing_figures_a_foreign_filer_lacks_are_explained() {
    let mut s = comparison(&["TSM"]);
    s.click("Trailing 12 months");
    assert!(s.has("TSM: No trailing 12-month figures"));
    assert!(s.has("SEC has no quarterly XBRL figures for TSM"));
}

#[test]
fn a_company_is_added_by_search_removed_by_a_click_and_remembered() {
    let mut s = comparison(&[]);
    assert!(s.has("Add another company"));
    s.harness.get_by_label("Add a company").focus();
    s.harness.step();
    s.harness.get_by_label("Add a company").type_text("taiwan");
    s.harness.step();
    std::thread::sleep(Duration::from_millis(400));
    s.harness.input_mut().time = Some(100.0);
    s.settle();
    s.click("Add Taiwan Semiconductor · TSM");
    assert!(s.has("TSM Period end 2025-12-31"));
    s.harness.state_mut().0.open("MSFT");
    s.harness.state_mut().0.go(Page::Compare);
    s.settle();
    assert!(s.has("MSFT Period end") && s.has("TSM Period end"));
    s.click("Remove TSM");
    assert!(!s.has("TSM Period end"));
}

#[test]
fn enter_adds_the_best_match_before_the_search_has_answered() {
    let mut s = comparison(&[]);
    s.harness.get_by_label("Add a company").focus();
    s.harness.step();
    s.harness.get_by_label("Add a company").type_text("tsm");
    s.harness.step();
    s.harness.key_press(egui::Key::Enter);
    s.settle();
    assert!(s.has("TSM Period end 2025-12-31") && s.has("Remove TSM"));
}
