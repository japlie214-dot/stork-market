//! New in RustBar: SEC EDGAR's data, read only, for `GET /api/edgar` and MCP's
//! edgar tool. It asks the service the app's screens use (edgar.rs), which
//! alone talks to the SEC (docs/edgar-contract.md). Owner: api and edgar.

use std::time::Duration;

use hyper::{Request, StatusCode, body::Incoming};
use rb_edgar::{ErrorKind, Params, Settings};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    agent_api::{Reply, on_model, query, reply},
    post::Post,
};

/// What may be asked: the methods that read one company. Those that download in
/// bulk, take an accession number or write anything are not here.
pub const EDGAR_METHODS: [&str; 21] = [
    "company", "filings", "financials", "ratios", "segments", "facts", "key_stats", "insiders", "planned_sales",
    "institution", "large_holders", "events", "earnings", "offerings", "tender_offers", "correspondence", "proxy",
    "auditor", "chart_events", "notes", "verify",
];

/// How long an answer is waited for: less than a connection lives.
const EDGAR_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct Failed {
    pub status: StatusCode,
    pub kind: &'static str,
    pub message: String,
}

fn failed(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Failed {
    Failed { status, kind, message: message.into() }
}

/// The service's answer to `method` about `company` (a ticker, CIK or name,
/// or a chart's US: symbol), as it came.
pub(crate) async fn fetch(post: &Post, method: &str, company: &str) -> Result<Value, Failed> {
    let bad = |m: String| failed(StatusCode::BAD_REQUEST, "bad_request", m);
    let Some(method) = EDGAR_METHODS.iter().find(|m| **m == method) else {
        return Err(bad(format!("method must be one of: {}", EDGAR_METHODS.join(", "))));
    };
    let company = company.trim();
    let company = company.strip_prefix("US:").unwrap_or(company);
    if company.is_empty() || company.len() > 100 || company.chars().any(char::is_control) {
        return Err(bad("company is required: a ticker, CIK or name".into()));
    }
    let client = on_model(post, |m| {
        let c = &m.set.sec_contact;
        let mut identity = format!("{} {}", c.name.trim(), c.email.trim()).trim().to_string();
        if identity.is_empty() {
            identity = std::env::var("EDGAR_IDENTITY").unwrap_or_default();
        }
        m.edgar.client(Settings { identity, ..Settings::default() })
    })
    .await
    .map_err(|e| failed(StatusCode::SERVICE_UNAVAILABLE, "unavailable", e))?;
    let asked = client.call(method, Params::new().set("company", company)).raw();
    let Ok(answer) = timeout(EDGAR_TIMEOUT, asked).await else {
        return Err(failed(StatusCode::GATEWAY_TIMEOUT, "timeout", "The EDGAR data service did not answer in time."));
    };
    answer.map_err(|e| {
        let (status, kind) = match e.kind {
            ErrorKind::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ErrorKind::NoData => (StatusCode::NOT_FOUND, "no_data"),
            ErrorKind::BadRequest => (StatusCode::BAD_REQUEST, "bad_request"),
            ErrorKind::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
            ErrorKind::Network => (StatusCode::BAD_GATEWAY, "network"),
            ErrorKind::Parse => (StatusCode::BAD_GATEWAY, "parse"),
            ErrorKind::Identity => (StatusCode::SERVICE_UNAVAILABLE, "identity"),
            ErrorKind::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            ErrorKind::Timeout => (StatusCode::GATEWAY_TIMEOUT, "timeout"),
            ErrorKind::Internal => (StatusCode::BAD_GATEWAY, "internal"),
        };
        failed(status, kind, e.message)
    })
}

pub(crate) async fn route(req: Request<Incoming>, post: &Post) -> Reply {
    match fetch(post, &query(&req, "method"), &query(&req, "company")).await {
        Ok(v) => reply(StatusCode::OK, &v),
        Err(f) => reply(f.status, &json!({"error": f.message, "kind": f.kind})),
    }
}
