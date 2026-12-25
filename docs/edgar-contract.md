# EDGAR data: the contract between Python and Rust

`python/rustbar_edgar` runs the real **edgartools** library and is the only
code that talks to the SEC. Rust (`rb-edgar`) starts it, asks, and gets
**clean** data. Nothing raw crosses the line: if the app shows it, it obeys
the rules below.

## Transport

`python -m rustbar_edgar serve`: UTF-8 JSON, one object a line, over
stdin/stdout. stdout carries protocol only (library prints and logs go to
stderr). Requests run concurrently and answers may come out of order.

    → {"id": 7, "method": "financials", "params": {"company": "AAPL", "statement": "income", "period": "quarterly"}}
    ← {"id": 7, "event": "progress", "done": 3, "total": 12, "note": "10-Q 2026-06-27"}     (optional, any number)
    ← {"id": 7, "ok": true, "result": {…}}
    ← {"id": 7, "ok": false, "error": {"kind": "not_found|no_data|rate_limited|network|bad_request|parse|identity|internal", "message": "…", "retry_after": 12}}
    → {"id": 7, "cancel": true}

`hello` answers `{protocol: 1, edgartools, python, methods: [{name, title, params, forms}]}`.
End of stdin ends the process. The same methods work from a shell:
`python -m rustbar_edgar call financials company=AAPL statement=income`.

Settings come as environment variables: `EDGAR_IDENTITY` (SEC asks every
client to name itself; the app has a setting for it, default `RustBar Desktop`),
`RUSTBAR_EDGAR_DIR` (cache folder), `EDGAR_RATE_LIMIT_PER_SEC`.

## Dataset

Every table is one shape, so one Rust view, CSV export and API serve them all:

    {
      "schema": 1,
      "dataset": "income_statement",
      "title": "Income statement",
      "entity": {"cik": "0000320193", "name": "Apple Inc.", "tickers": ["AAPL"], "exchanges": ["Nasdaq"]},
      "currency": "USD",
      "columns": [{"key": "revenue", "label": "Revenue", "type": "money", "unit": "USD", "group": "Income", "description": "…"}],
      "rows": [{"key": "FY2026", "values": [478834000000, …], "src": [0], "flags": {"revenue": ["restated"]},
                "cells": {"revenue": {"src": [0], "first": 477000000000, "first_src": 1}, "inventory": {"why": "never_tagged"}}}],
      "sources": [{"accession": "0000320193-26-000123", "form": "10-K", "filed": "2026-10-30", "period": "2026-09-26", "url": "https://www.sec.gov/…"}],
      "cleaning": [{"rule": "dedupe", "count": 118, "detail": "…"}],
      "checks": [{"name": "assets = liabilities + equity", "row": "FY2026", "ok": true, "difference": 0}],
      "warnings": ["…"],
      "missing": [{"key": "total_debt", "label": "Total debt", "why": "needs_parts", "needs": ["long_term_debt"]}],
      "next": "cursor or null"
    }

Column types: `text int float bool date datetime money shares percent ratio
per_share url`. A method that returns several tables answers
`{"datasets": {name: Dataset, …}}`; prose (sections, exhibits) is
`{"document": {title, sections: [{id, title, markdown}], source}}`.

Financial tables also say it figure by figure, in a row's `cells`: `src` the
filings that state the value (of a computed one, all it is made of), `concept`
where it is not the column's, `first` and `first_src` what was first reported
when a later filing changed it. A blank has `why` instead: `never_tagged`, `not_on_statement` (looked for in the company's own statement),
`not_this_period`, `only_yearly`, `needs_parts` (with `needs`), `bases_differ`,
`superseded`, `base_not_positive`,
and of total debt `no_borrowings_listed` (nothing borrowed is listed for the
year to that date, and no zero is stated) and `debt_incomplete` (the company
borrows, but the data holds only part of it or no balance). `missing` lists columns left out for having
no value in any row.

## Cleaning rules

A rule that touched anything is listed in `cleaning` with its count.

1. **Real types.** Numbers are JSON numbers in whole units (not thousands or
   millions), dates `YYYY-MM-DD`, booleans booleans. `NaN`, infinities, `""`,
   `-`, `N/A`, `None` are `null`. A missing value is never `0`, a true zero
   never `null`. Footnote marks, `$`, thousands commas and `(1,234)` are resolved.
2. **Percent is a fraction** (`0.253`), whatever the filing wrote.
3. **One value per fact.** Facts equal in concept, unit, period and dimensions
   collapse to one. The latest filing wins; if it changed the number the cell
   is flagged `restated` and the first-reported value is kept in the
   `*_as_first_reported` view.
4. **Amendments** replace what they amend, for that content only.
5. **Totals and breakdowns never mix.** Statement rows carry consolidated
   values only; segment, product and geography values are their own dataset.
   Heading rows with no values are group names, not rows.
6. **Periods by the calendar, not by the tag.** Fiscal year and quarter come
   from the period's own dates and the company's fiscal year end (52/53-week
   years, changed year ends and transition periods included). SEC's `fy`/`fp`
   describe the filing, not the fact, and are not trusted.
7. **Quarters are three months.** Year-to-date values are turned into the
   quarter by subtraction; Q4 = year − nine months, flagged `derived`. Per-share
   values and averages are never subtracted: they are recomputed from their
   parts and flagged, or `null`.
8. **Trailing twelve months** is four consecutive quarters or nothing.
9. **One name per line.** Company-specific tags map to a standard key; the
   filer's own label and concept stay in the column or row metadata. A tag that
   cannot be mapped is kept under its own name, never dropped or guessed.
10. **Signs mean what the label says.** Costs, dividends paid, buybacks and
    capital spending are positive amounts under those names; net cash flows are
    signed.
11. **Share splits.** Share counts and per-share values are on one basis across
    the table, today's; adjusted cells are flagged `split_adjusted`.
12. **Known filing errors.** 13F values filed in thousands (before 2023-01-03,
    and later filers still doing it) become dollars; scale slips are detected
    against neighbouring periods, flagged `suspect`, and never silently changed.
13. **People and firms** have one spelling (`Cook Timothy D` → `Timothy D. Cook`),
    CIKs ten digits, CUSIPs nine characters with a valid check digit or flagged.
14. **Checked.** Accounting identities (assets = liabilities + equity, gross
    profit, cash roll-forward, holdings total against the cover page) run on
    every table; failures show in `checks`, never hidden.
15. **Traceable.** Every row names its filings, and every figure of a financial
    table its own.

## Total debt and half-years

`total_debt` is made one of these ways, the first that applies, with every
filing of every part in its cell's `src`; a part is never counted twice:
IFRS `Borrowings` (plus short-term borrowings where it is only the long-term
debt, as Sony's); long-term debt noncurrent + current + short-term borrowings;
long-term debt including current + short-term borrowings; the filer's combined
figure; IFRS bonds + bank loans + current portion + short-term borrowings.
Commercial paper and "other" short-term borrowings add up where no one figure
holds both. Leases are in only where the filer's own debt concept has them.
A report that SEC's companyfacts feed lacks is read from the filing's own XBRL,
and a cost given only by product is added up and flagged `derived`.
Deposits and repurchase agreements are not debt, and borrowings on separate
lines of their own are not added. Otherwise it is blank, never zero.

Where no quarter is tagged but half-years are, `period=quarterly` of a flow
statement answers the first half-years (`FY2021H1`), with a warning. Interim
XBRL from foreign filers is patchy: SEC has none of SAP's, Sony's or ASML's.

## Methods

Every kind of data edgartools reads has a method. `company` is a ticker, CIK or name.

- Finding: `search_companies`, `company`, `filings` (form, dates, paged), `filing`,
  `filing_document` (sections as markdown), `attachments`, `current_filings`,
  `full_text_search`, `forms` (what is supported)
- Financials: `financials` (statement: income | balance | cash_flow | equity |
  comprehensive; period: annual | quarterly | ttm; view: standard | as_reported |
  as_first_reported), `verify` (statement, period: each figure of the newest three filings
  against their own XML, read a second time without edgartools; result: match | differs |
  absent | calculated), `ratios`, `segments`, `facts`, `concept`, `frames`
  (one concept, all companies, one period), `notes` (the notes of the newest annual
  or quarterly report as markdown sections, then the footnotes on single figures), `key_stats` (latest figures, for a panel)
- Owners: `insiders` (3, 4, 5), `planned_sales` (144), `institution` (13F holdings
  and changes), `large_holders` (13D, 13G)
- Events: `events` (8-K, 6-K by item), `earnings` (releases and their tables; `confirmed` is when a report with the same tagged figure was filed),
  `offerings` (S-1, S-3, 424B, Reg A, Reg CF, D), `tender_offers`, `correspondence`
- Governance: `proxy` (DEF 14A: pay, pay against performance, votes), `auditor`
- Funds: `fund` (series, classes), `fund_holdings` (N-PORT), `fund_census` (N-CEN),
  `fund_report` (N-CSR), `fund_votes` (N-PX), `money_market` (N-MFP), `prospectus`
- Other filers: `bdc`, `abs` (10-D, ABS-EE), `muni_advisors`, `ats` (ATS-N)
- Anything else: `form_data` turns any other form edgartools can parse into
  datasets by the same rules
- Chart: `chart_events` (filings, earnings, splits, insider trades by time),
  `fundamental_series` (one figure by the day it became public, never by period
  end, so back-tests do not see the future)
- Bulk: `bulk_status`, `bulk_download` (every company's facts and submissions;
  gigabytes, so only when the user starts it)

## Being a good client

**www.sec.gov is off limits while developing.** On 24 Dec 2026 it answered 403,
"Your Request Originates from an Undeclared Automated Tool", to the identity
`RustBar Desktop` on every path tried, the filing archive included: SEC wants a
contact name and e-mail, which only the user can give, and has not yet. So no
request to www.sec.gov or efts.sec.gov, by edgartools or anything else, until
the user has set `EDGAR_IDENTITY` themselves. This overrides any instruction to
"try it live". Instead:

- `data.sec.gov` answers normally: submissions, companyfacts, companyconcept,
  frames. Financials, facts, filing lists and frames can be built and checked
  live on it.
- Documents (Forms 3/4/5, 13F, 13D/G, 8-K, proxies, funds, ABS…) are built and
  tested on real filings recorded in the edgartools repository
  (github.com/dgunning/edgartools, `tests/` and `data/`): `python/tests/recorded/`
  holds a selection, `python/tests/recorded/INDEX.md` lists it. More can be read
  one file at a time with `gh api`.
- Report such methods as "checked on recorded filings, not live".

Also binding, for the service and for everybody working on it:

- One limiter for all processes: a lock file with the last request time in
  `RUSTBAR_EDGAR_DIR`, in front of every request. 1 a second while developing,
  at most 5 for users (SEC allows 10).
- A 403 or 429 starts a cooldown for that host, shared by all processes: 10
  minutes, doubling. During it, answer from the cache or with an error, and ask
  nothing.
- "Request Rate Threshold Exceeded" is `rate_limited` with `retry_after`.
  "Undeclared Automated Tool" is `identity`: SEC wants a contact, which only the
  user can give (Settings › Data source). It is never retried.
- The identity while developing is exactly `RustBar Desktop`. Never an invented
  address, never a person's, never a browser's User-Agent, no proxies.
- Prefer data.sec.gov where it has the data; it is one request for a company's
  whole history. Never fetch the same accession twice: filings do not change.
- Record what you fetch as fixtures, and test on those. What could not be
  checked live because SEC refused is reported as not checked.
