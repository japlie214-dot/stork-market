//! One shorthand for each method of `docs/edgar-contract.md`. Optional
//! parameters go on with [`Request::param`]; `hello` is [`Client::hello`].

use crate::client::{Client, Params, Request};

macro_rules! methods {
    ($($(#[$doc:meta])* $name:ident($($arg:ident),*);)*) => {
        impl Client {
            $(
                $(#[$doc])*
                pub fn $name(&self, $($arg: &str),*) -> Request {
                    self.call(stringify!($name), Params::new())$(.param(stringify!($arg), $arg))*
                }
            )*
        }

    };
}

methods! {
    search_companies(query);
    company(company);
    filings(company);
    filing(accession);
    filing_document(accession);
    attachments(accession);
    current_filings();
    full_text_search(query);
    forms();
    /// `statement`: income, balance, cash_flow, equity, comprehensive.
    /// `period`: annual, quarterly, ttm.
    financials(company, statement, period);
    ratios(company);
    /// The figures of a statement held against the filings' own XML.
    verify(company, statement, period);
    segments(company);
    facts(company);
    concept(company, concept);
    /// One concept, all companies, one period.
    frames(concept, period);
    key_stats(company);
    insiders(company);
    planned_sales(company);
    institution(company);
    large_holders(company);
    events(company);
    earnings(company);
    offerings(company);
    tender_offers(company);
    correspondence(company);
    proxy(company);
    auditor(company);
    fund(company);
    fund_holdings(company);
    fund_census(company);
    fund_report(company);
    fund_votes(company);
    money_market(company);
    prospectus(company);
    bdc(company);
    abs(company);
    muni_advisors();
    ats();
    form_data(accession);
    chart_events(company);
    /// One figure by the day it became public.
    fundamental_series(company, concept);
    bulk_status();
    bulk_download();
}
