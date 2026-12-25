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
        "verify" => Reply::Result(json!({"dataset": "verify", "title": "Checked", "columns": [
            {"key": "period"}, {"key": "line"}, {"key": "shown", "type": "float"}, {"key": "filed", "type": "float"}, {"key": "result"}],
            "rows": if params["statement"] == "cash_flow" {
                json!([{"key": "a", "values": ["FY2025", "free_cash_flow", 110, 120, "differs"], "src": []}])
            } else {
                json!([{"key": "a", "values": ["FY2025", "revenue", 110, 110, "match"], "src": []},
                    {"key": "b", "values": ["FY2025", "net_income", 110, 110, "match"], "src": []},
                    {"key": "c", "values": ["FY2024", "revenue", 100, null, "calculated"], "src": []}])
            }})),
        "notes" => Reply::Result(json!({"document": {"title": format!("Notes, {} {}", params["period"].as_str().unwrap(), params["accession"].as_str().unwrap_or("newest")),
            "source": {"form": "10-K", "filed": "2025-10-31", "url": "https://www.sec.gov/notes"},
            "sections": [
                {"id": "note-1", "title": "Income Taxes", "markdown": "INCOME TAXES\n\nThe rate was 16%."},
                {"id": "note-2", "title": "Leases", "markdown":
                    "→ Lease liabilities\n\n| Year | Amount |\n| --- | --- |\n| 2026 | $1,824 |"}]}})),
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
fn a_statement_says_whether_the_filing_agrees() {
    let s = Screens::open("AAPL", Page::Income);
    assert!(s.has("✓ Matches the filing: 2 of 2"));
    let s = Screens::open("AAPL", Page::CashFlow);
    assert!(s.has("Matches the filing: 0 of 1") && !s.has("✓ Matches the filing: 0 of 1"));
    // Trailing figures are sums of several filings: there is nothing to hold them against.
    let s = Screens::open("AAPL", Page::Ratios);
    assert!(!s.fake.log.lock().calls.iter().any(|(m, _)| m == "verify"));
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

fn covered() -> rb_market::analyst::Analysts {
    use rb_market::analyst::*;
    let forecast = |day: &str, eps| Forecast { day: day.into(), end: "2027-01-31".into(), eps: Some(eps), ..Default::default() };
    let report = |end: &str, expected, actual| Report { end: end.into(), day: None, expected: Some(expected), actual: Some(actual) };
    let rating = |firm: &str, action: &str| Rating {
        day: "2026-12-18".into(), firm: firm.into(), action: action.into(), from: "Hold".into(), to: "Buy".into(),
        target: Some(150.0), target_before: Some(120.0),
    };
    Analysts {
        day: "2026-12-25".into(),
        price: Some(100.0),
        consensus: "buy".into(),
        analysts: Some(59),
        target: Target { low: Some(80.0), mean: Some(130.0), high: Some(150.0), ..Default::default() },
        next_report: Some("2027-02-24".into()),
        next_report_guessed: true,
        currency: "USD".into(),
        estimates: vec![Estimate { period: "0q".into(), end: "2027-01-31".into(), eps: Some(2.87), revenue: Some(130.4e9), ..Default::default() }],
        votes: vec![Votes { ago: 0, counts: [11, 40, 12, 2, 0] }],
        ratings: vec![rating("Tigress", "up"), rating("Evercore", "init")],
        history: History {
            forecasts: vec![forecast("2026-12-01", 2.7), forecast("2026-12-20", 2.8)],
            reports: vec![report("2026-07-31", 2.0, 2.2), report("2026-10-31", 2.5, 2.4)],
            ..Default::default()
        },
    }
}

#[test]
fn notes_are_read_and_searched() {
    let mut s = Screens::open("AAPL", Page::Notes);
    assert!(s.has("Notes, annual") && s.has("The rate was 16%."));
    assert!(!s.has("INCOME TAXES"), "the title is shown once");
    s.harness.get_all_by_label("Leases").next().unwrap().click();
    s.settle();
    assert!(s.has("$1,824") && s.has("Lease liabilities"));
    s.click("Open at sec.gov");
    assert!(matches!(s.events().last(), Some(Event::OpenLink(url)) if url == "https://www.sec.gov/notes"));
    s.harness.get_by_label("Find in the notes").focus();
    s.settle();
    s.harness.get_by_label("Find in the notes").type_text("16%");
    s.settle();
    assert!(s.has("The rate was 16%.") && !s.has("Leases"));
    s.click("Quarterly report");
    assert!(s.has("Notes, quarterly"));
}

#[test]
fn analysts_are_shown_as_yahoos() {
    use rb_market::analyst::{Failed, Slot};
    let mut s = Screens::open("AAPL", Page::Analysts);
    assert!(s.has("Reading analyst data"));
    let screens = &mut s.harness.state_mut().0;
    assert_eq!(screens.analysts_wanted().as_deref(), Some("US:AAPL"));
    screens.set_analysts(Some(Slot::Ready(std::sync::Arc::new(covered()))), false);
    s.settle();
    for words in ["not the SEC", "Consensus Buy", "Average target 130", "Against the price +30.0%", "Next report (estimated) 2027-02-24",
        "51 buy · 12 hold · 2 sell", "1 of 2 beat", "Quarter ending 2027-01-31 2.87"] {
        assert!(s.has(words), "{words}");
    }
    s.click("Show targets on the chart");
    assert!(s.events().contains(&Event::AnalystLines(true)));
    s.click("Rating changes");
    assert!(s.has("Tigress") && s.has("Upgrade") && s.has("New coverage"));
    s.click("CSV");
    assert!(s.events().iter().any(|e| matches!(e, Event::SaveCsv { name, text } if name == "AAPL-ratings.csv" && text.contains("Tigress"))));
    s.click("Expected vs actual");
    assert!(s.has("2026-10-31"));

    s.harness.state_mut().0.set_analysts(Some(Slot::Failed(Failed::NoCoverage)), false);
    s.settle();
    assert!(s.has("No analyst coverage"));
    s.harness.state_mut().0.set_analysts(Some(Slot::Failed(Failed::Limited)), false);
    s.settle();
    s.click("Retry");
    assert!(s.events().contains(&Event::RefreshAnalysts("US:AAPL".into())));
}

/// Two annual reports, and seventeen years of figures.
fn long_history(method: &str, params: &Value) -> Reply {
    match method {
        "filings" => Reply::Result(json!({"dataset": "filings", "title": "Filings", "columns": [
            {"key": "accession"}, {"key": "form"}, {"key": "filed", "type": "date"}, {"key": "period", "type": "date"}, {"key": "xbrl", "type": "bool"}],
            "rows": [{"key": "a", "values": ["0000000001-26-000001", "10-K", "2026-02-05", "2025-12-31", true], "src": []},
                {"key": "b", "values": ["0000000001-25-000001", "10-K", "2025-02-06", "2024-12-31", true], "src": []},
                {"key": "c", "values": ["0000000001-05-000001", "10-K", "2005-02-06", "2004-12-31", false], "src": []}]})),
        "financials" => {
            let rows: Vec<Value> = (0..17).map(|i| json!({"key": format!("FY{}", 2025 - i), "src": [],
                "values": [format!("FY{}", 2025 - i), format!("{}-12-31", 2025 - i), 1_000_000 * (100 - i)]})).collect();
            Reply::Result(json!({"dataset": "statement", "title": "Statement", "currency": "USD", "rows": rows, "columns": [
                {"key": "period"}, {"key": "period_end", "type": "date"}, {"key": "revenue", "label": "Revenue", "type": "money"}]}))
        }
        _ => service(method, params),
    }
}

#[test]
fn an_older_reports_notes_are_a_choice_away() {
    let mut s = Screens::served("AAPL", Page::Notes, long_history);
    assert!(s.has("Notes, annual newest") && s.has("2 reports"), "one from before notes were tagged is left out");
    s.click("Previous report");
    s.settle();
    assert!(s.has("Notes, annual 0000000001-25-000001"));
    s.click("Next report");
    s.settle();
    assert!(s.has("Notes, annual newest"));
}

#[test]
fn a_year_far_back_is_one_click_away() {
    let mut s = Screens::served("AAPL", Page::Income, long_history);
    assert!(s.has("FY2025") && !s.has("FY2010"));
    s.click("Go to 2010");
    s.settle();
    assert!(s.has("FY2010") && !s.has("FY2025"));
}

#[test]
fn filings_are_narrowed_by_when_and_the_choice_holds_on_other_pages() {
    let mut s = Screens::open("AAPL", Page::Filings);
    s.click("When filed: Any time");
    s.settle();
    s.click("Last 12 months");
    s.settle();
    let since = |s: &Screens, method: &str| s.fake.log.lock().calls.iter().filter(|(m, p)| m == method && p["start_date"].is_string()).count();
    assert_eq!(since(&s, "filings"), 1);
    s.harness.state_mut().0.go(Page::Insiders);
    s.settle();
    assert_eq!(since(&s, "insiders"), 1);
}
