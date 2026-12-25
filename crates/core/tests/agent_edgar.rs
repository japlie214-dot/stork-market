mod common;

use common::{Mcp, drive, get, serve};
use rb_core::Model;
use rb_edgar::{Client, Error, ErrorKind, Settings, fake::{Fake, Reply}};
use serde_json::json;

#[tokio::test]
async fn edgar_is_read_through_the_apps_client() {
    let fake = Fake::new(|method, params| match params["company"].as_str() {
        Some("NOBODY") => Reply::Error(Error::new(ErrorKind::NotFound, "no such company")),
        Some("WHO") => Reply::Error(Error::new(ErrorKind::Identity, "SEC wants a contact")),
        _ => Reply::Result(json!({"asked": method, "company": params["company"]})),
    });
    let log = fake.log.clone();
    let mut m = Model::test();
    m.edgar.set_client(Client::with(Settings::default(), fake));
    let addr = serve(&mut m);

    let a = drive(&mut m, get(&addr, "/api/edgar?method=financials&company=US%3AAAPL")).await;
    assert_eq!((a.status, a.json()), (200, json!({"asked": "financials", "company": "AAPL"})));
    for (query, status, kind) in [
        ("method=bulk_download&company=AAPL", 400, "bad_request"),
        ("method=hello&company=AAPL", 400, "bad_request"),
        ("company=AAPL", 400, "bad_request"),
        ("method=filings", 400, "bad_request"),
        ("method=filings&company=%0A", 400, "bad_request"),
        ("method=filings&company=NOBODY", 404, "not_found"),
        ("method=filings&company=WHO", 503, "identity"),
    ] {
        let a = drive(&mut m, get(&addr, &format!("/api/edgar?{query}"))).await;
        assert_eq!((a.status, a.json()["kind"].as_str()), (status, Some(kind)), "{query}");
    }
    // only what was allowed reached the service
    let asked: Vec<String> = log.lock().calls.iter().map(|c| c.0.clone()).collect();
    assert_eq!(asked, ["financials", "filings", "filings"]);

    let mut c = Mcp { addr, key: String::new(), id: 0 };
    let (out, bad, text) = c.tool(&mut m, "edgar", json!({"method": "insiders", "company": "Apple Inc."})).await;
    assert!(!bad && out["company"] == "Apple Inc.", "{text}");
    let (_, bad, text) = c.tool(&mut m, "edgar", json!({"method": "bulk_download", "company": "x"})).await;
    assert!(bad && text.contains("method must be one of"), "{text}");
}
