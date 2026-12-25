use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rb_edgar::fake::{Fake, Reply};
use rb_edgar::{Client, Error, ErrorKind, FormatOptions, Progress, Response, Settings};
use serde_json::json;

fn client(fake: &Fake) -> Client {
    Client::with(Settings::default(), fake.clone())
}

fn table(name: &str) -> serde_json::Value {
    json!({"dataset": name, "columns": [{"key": "a", "type": "int"}], "rows": [{"key": "r", "values": [1]}]})
}

#[tokio::test]
async fn recorded_statement_lookup_sorting_and_display() {
    let fake = Fake::recorded();
    let client = client(&fake);
    let answer = client.financials("AAPL", "income", "annual").param("view", "standard").send().await.unwrap();
    let data = answer.dataset().unwrap();
    assert_eq!(data.name, "income_statement");
    assert_eq!(data.value("FY2024", "revenue").as_i64(), Some(391_035_000_000));
    assert!(data.value("FY2023", "eps_diluted").is_null());
    assert_eq!(data.flags(1, "revenue"), ["restated"]);
    assert_eq!(data.row_sources(0)[0].form.as_deref(), Some("10-K"));
    assert_eq!(data.failed_checks().count(), 0);
    let options = FormatOptions::default();
    assert_eq!(data.display(0, 0, &options), "416.16B");
    assert_eq!(data.display(0, 3, &options), "26.9%");
    let eps = data.column_index("eps_diluted").unwrap();
    assert_eq!(data.sorted(eps, true), [1, 0, 2]);
    assert_eq!(data.sorted(eps, false), [0, 1, 2]);
    let csv = data.to_csv();
    assert!(csv.starts_with("key,Revenue,Net income,\"EPS, diluted\",Net margin\r\n"), "{csv}");
    assert!(csv.contains("FY2023,383285000000,96995000000,,0.2531\r\n"), "{csv}");

    let (method, params) = fake.log.lock().calls[0].clone();
    assert_eq!(method, "financials");
    assert_eq!(params, json!({"company": "AAPL", "statement": "income", "period": "annual", "view": "standard"}));

    let hello = client.hello().await.unwrap();
    assert_eq!(hello.protocol, 1);
    assert_eq!(hello.methods[0].name, "search_companies");
    let prose = client.filing_document("x").send().await.unwrap();
    assert_eq!(prose.document().unwrap().sections.len(), 2);
    let none = client.insiders("AAPL").send().await.unwrap_err();
    assert_eq!(none.kind, ErrorKind::NoData);
}

#[tokio::test]
async fn several_tables_progress_and_typed_errors() {
    let fake = Fake::new(|method, _| match method {
        "events" => Reply::After(
            vec![Progress { done: 1, total: Some(2), note: "8-K".into() }],
            Box::new(Reply::Result(json!({"datasets": {"z": table("z"), "a": table("a")}}))),
        ),
        _ => Reply::Error(Error { kind: ErrorKind::RateLimited, message: "slow down".into(), retry_after: Some(600) }),
    });
    let client = client(&fake);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    let answer = client.events("X").on_progress(move |p| into.lock().push(p.note)).send().await.unwrap();
    assert_eq!(*seen.lock(), ["8-K"]);
    let Response::Datasets(all) = &answer else { panic!("{answer:?}") };
    assert_eq!(all.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["z", "a"]);
    let error = client.ratios("X").send().await.unwrap_err();
    assert_eq!((error.kind, error.retry_after), (ErrorKind::RateLimited, Some(600)));
}

#[tokio::test]
async fn decoding_is_tolerant() {
    let fake = Fake::new(|_, _| {
        Reply::Result(json!({"columns": [{"key": "a", "type": "new"}, {"key": "b"}], "warnings": null,
            "extra": 1, "rows": [{"key": "r", "values": [1.5], "flags": null}]}))
    });
    let answer = client(&fake).forms().send().await.unwrap();
    let data = answer.dataset().unwrap();
    assert_eq!(data.rows[0].values.len(), 2);
    assert!(data.value("r", "b").is_null());
    assert_eq!(data.value("r", "a").as_f64(), Some(1.5));
}

#[tokio::test(start_paused = true)]
async fn dropping_and_timing_out_cancel() {
    let fake = Fake::new(|_, _| Reply::Silent);
    let client = client(&fake);
    let dropped = tokio::time::timeout(Duration::from_secs(1), client.forms().send()).await;
    assert!(dropped.is_err());
    let late = client.forms().timeout(Duration::from_secs(2)).send().await.unwrap_err();
    assert_eq!(late.kind, ErrorKind::Timeout);
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert_eq!(fake.log.lock().cancelled, [1, 2]);
}

#[tokio::test(start_paused = true)]
async fn restarts_with_back_off_and_new_settings() {
    let fake = Fake::new(|method, _| match method {
        "forms" => Reply::Exit,
        _ => Reply::Result(table("ok")),
    });
    let client = client(&fake);
    let start = tokio::time::Instant::now();
    for _ in 0..3 {
        let error = client.forms().send().await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
    }
    // Waits of 0.5 s and 1 s before the second and third start.
    assert_eq!(start.elapsed().as_millis() / 100, 15);
    client.ats().send().await.unwrap();
    assert_eq!(fake.log.lock().starts, 4);
    client.ats().send().await.unwrap();
    assert_eq!(fake.log.lock().starts, 4);

    let settings = Settings { identity: "Me me@example.test".into(), ..Settings::default() };
    client.set_settings(settings.clone());
    client.ats().send().await.unwrap();
    assert_eq!(fake.log.lock().starts, 5);
    assert_eq!(fake.log.lock().settings, settings);
}

/// A process that is alive but answers nothing is not waited on for ever.
#[tokio::test(start_paused = true)]
async fn a_hung_service_is_started_again() {
    let fake = Fake::new(|method, _| match method {
        "forms" => Reply::Silent,
        _ => Reply::Result(table("ok")),
    });
    let client = client(&fake);
    client.ats().send().await.unwrap();
    // a short wait says nothing about the service
    let short = client.forms().timeout(Duration::from_secs(2)).send().await.unwrap_err();
    assert_eq!(short.kind, ErrorKind::Timeout);
    client.ats().send().await.unwrap();
    assert_eq!(fake.log.lock().starts, 1);
    let long = client.forms().send().await.unwrap_err();
    assert_eq!(long.kind, ErrorKind::Timeout);
    client.ats().send().await.unwrap();
    assert_eq!(fake.log.lock().starts, 2);
}

/// Starts the real service. `hello` and `forms` ask SEC nothing.
#[tokio::test]
#[ignore]
async fn live_service_starts_and_answers() {
    let client = Client::new(Settings::default());
    let hello = client.hello().await.unwrap();
    assert_eq!(hello.protocol, 1);
    let forms = client.forms().send().await.unwrap();
    assert!(!forms.dataset().unwrap().rows.is_empty());
}
