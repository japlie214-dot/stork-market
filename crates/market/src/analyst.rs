//! What analysts expect of a US stock, from Yahoo Finance: price targets,
//! ratings and forecasts, and how the forecasts moved. New in Stork Market.
//!
//! Yahoo shows a forecast as it is now and at four days in the last 90. What
//! was read before is therefore kept in a [`History`], a file a company, so
//! that a forecast can be followed to the day it was put to the test.

use std::time::Duration;

use chrono::{DateTime, Days, NaiveDate};
use rb_net::{Http, Request, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const AGENT: &str = "Mozilla/5.0 (RustBar)";
const TIMEOUT: Duration = Duration::from_secs(15);
const MODULES: &str = "financialData,earningsTrend,earningsHistory,calendarEvents,recommendationTrend,upgradeDowngradeHistory";

/// The forecasts for one quarter or year.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Estimate {
    /// `0q`, `+1q`, `0y` or `+1y`: this one and the next.
    pub period: String,
    /// The period's last day.
    pub end: String,
    pub eps: Option<f64>,
    pub eps_low: Option<f64>,
    pub eps_high: Option<f64>,
    pub eps_year_ago: Option<f64>,
    pub eps_growth: Option<f64>,
    pub eps_analysts: Option<i64>,
    /// The average as it was 7, 30, 60 and 90 days ago.
    pub eps_before: Vec<(u64, f64)>,
    pub revenue: Option<f64>,
    pub revenue_low: Option<f64>,
    pub revenue_high: Option<f64>,
    pub revenue_growth: Option<f64>,
}

/// One firm's rating of a day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rating {
    pub day: String,
    pub firm: String,
    /// `init`, `up`, `down`, `main` or `reit`.
    pub action: String,
    pub from: String,
    pub to: String,
    pub target: Option<f64>,
    pub target_before: Option<f64>,
}

/// How many analysts say what, `ago` months back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Votes {
    pub ago: u32,
    /// Strong buy, buy, hold, sell, strong sell.
    pub counts: [u32; 5],
}

/// The average price target and its range on a day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    pub day: String,
    pub low: Option<f64>,
    pub mean: Option<f64>,
    pub median: Option<f64>,
    pub high: Option<f64>,
}

/// The forecast for the quarter to `end` as it was on `day`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forecast {
    pub day: String,
    pub end: String,
    pub eps: Option<f64>,
    pub revenue: Option<f64>,
    pub analysts: Option<i64>,
}

/// A quarter reported: what was expected and what came.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub end: String,
    /// The day it was announced, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    pub expected: Option<f64>,
    pub actual: Option<f64>,
}

impl Report {
    /// By how much the figure beat what was expected, as a share of it.
    pub fn surprise(&self) -> Option<f64> {
        let (e, a) = (self.expected?, self.actual?);
        (e != 0.0).then(|| (a - e) / e.abs())
    }
}

/// What was read over time, oldest first; a day that changed nothing is left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub version: u32,
    pub forecasts: Vec<Forecast>,
    pub targets: Vec<Target>,
    pub reports: Vec<Report>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Analysts {
    /// The day these are of.
    pub day: String,
    pub price: Option<f64>,
    /// `strong_buy`, `buy`, `hold`, `underperform`, `sell`, or "".
    pub consensus: String,
    pub analysts: Option<i64>,
    pub target: Target,
    pub next_report: Option<String>,
    /// Yahoo expects the day; the company has not named it.
    pub next_report_guessed: bool,
    /// The currency the forecasts are in, "" if not said.
    pub currency: String,
    pub estimates: Vec<Estimate>,
    pub votes: Vec<Votes>,
    /// Newest first.
    pub ratings: Vec<Rating>,
    /// What was kept, with today's in it.
    pub history: History,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failed {
    /// A fund, or a company no analyst follows.
    #[error("no analyst covers it")]
    NoCoverage,
    #[error("Yahoo asks to wait")]
    Limited,
    #[error("{0}")]
    Other(String),
}

/// What a page or a chart has of a company.
#[derive(Debug, Clone)]
pub enum Slot {
    Loading,
    Ready(std::sync::Arc<Analysts>),
    Failed(Failed),
}

fn month(end: &str) -> &str {
    end.get(..7).unwrap_or(end)
}

fn date(day: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

impl History {
    /// Takes in what was read on `now.day`.
    pub fn add(&mut self, now: &Analysts) {
        self.version = 1;
        if let Some(e) = now.estimates.iter().find(|e| e.period == "0q" && !e.end.is_empty())
            && (e.eps.is_some() || e.revenue.is_some())
        {
            let new = Forecast { day: now.day.clone(), end: e.end.clone(), eps: e.eps, revenue: e.revenue, analysts: e.eps_analysts };
            self.forecasts.retain(|f| f.day != new.day || month(&f.end) != month(&new.end));
            let last = self.forecasts.iter().rfind(|f| month(&f.end) == month(&new.end));
            if last.is_none_or(|l| l.eps != new.eps || l.revenue != new.revenue) {
                self.forecasts.push(new);
            }
        }
        if now.target.mean.is_some() {
            let new = Target { day: now.day.clone(), ..now.target.clone() };
            self.targets.retain(|t| t.day != new.day);
            let same = |l: &Target| (l.low, l.mean, l.high) == (new.low, new.mean, new.high);
            if !self.targets.last().is_some_and(same) {
                self.targets.push(new);
            }
        }
        for r in &now.history.reports {
            self.report(r.clone());
        }
    }

    fn report(&mut self, new: Report) {
        match self.reports.iter_mut().find(|r| month(&r.end) == month(&new.end)) {
            Some(old) => *old = Report { day: new.day.clone().or(old.day.take()), ..new },
            None => self.reports.push(new),
        }
        self.reports.sort_by(|a, b| a.end.cmp(&b.end));
    }

    /// The quarters whose forecast is known on more than one day, oldest first.
    pub fn quarters(&self) -> Vec<String> {
        let mut ends: Vec<&str> = self.forecasts.iter().filter(|f| f.eps.is_some()).map(|f| f.end.as_str()).collect();
        ends.sort_unstable();
        let mut out: Vec<String> = Vec::new();
        for same in ends.chunk_by(|a, b| month(a) == month(b)) {
            if same.len() > 1 {
                out.push(same[0].to_owned());
            }
        }
        out
    }
}

impl Analysts {
    /// How far the average target is above the price.
    pub fn upside(&self) -> Option<f64> {
        let p = self.price.filter(|p| *p > 0.0)?;
        Some(self.target.mean? / p - 1.0)
    }

    pub fn this_quarter(&self) -> Option<&Estimate> {
        self.estimates.iter().find(|e| e.period == "0q")
    }

    /// Earnings expected a share for the quarter to `end`, by day. Yahoo's own
    /// look back fills the days before anything was kept.
    pub fn forecast_line(&self, end: &str) -> Vec<(String, f64)> {
        let mut line: Vec<(String, f64)> = self
            .history
            .forecasts
            .iter()
            .filter(|f| month(&f.end) == month(end))
            .filter_map(|f| Some((f.day.clone(), f.eps?)))
            .collect();
        if let Some(e) = self.this_quarter().filter(|e| month(&e.end) == month(end)) {
            let first = line.first().map(|p| p.0.clone()).unwrap_or_else(|| "9999".into());
            if let Some(today) = date(&self.day) {
                let back = |ago: u64| today.checked_sub_days(Days::new(ago)).map(|d| d.to_string());
                line.extend(e.eps_before.iter().filter_map(|&(ago, v)| Some((back(ago)?, v))).filter(|p| p.0 < first));
            }
            if let Some(v) = e.eps {
                line.retain(|p| p.0 != self.day);
                line.push((self.day.clone(), v));
            }
        }
        line.sort_by(|a, b| a.0.cmp(&b.0));
        line
    }
}

fn raw(v: &Value, key: &str) -> Option<f64> {
    let v = v.get(key)?;
    v.get("raw").unwrap_or(v).as_f64().filter(|v| v.is_finite())
}

fn whole(v: &Value, key: &str) -> Option<i64> {
    raw(v, key).map(|v| v as i64)
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned()
}

fn day_of(seconds: f64) -> Option<String> {
    let at = DateTime::from_timestamp(seconds as i64, 0)?;
    Some(at.with_timezone(&crate::instrument::NEW_YORK).date_naive().to_string())
}

fn list<'a>(v: &'a Value, module: &str, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(module).and_then(|m| m.get(key)).and_then(Value::as_array).into_iter().flatten()
}

fn estimate(v: &Value) -> Estimate {
    let none = Value::Null;
    let (eps, revenue) = (v.get("earningsEstimate").unwrap_or(&none), v.get("revenueEstimate").unwrap_or(&none));
    let trend = v.get("epsTrend").unwrap_or(&none);
    let before = [(7, "7daysAgo"), (30, "30daysAgo"), (60, "60daysAgo"), (90, "90daysAgo")];
    Estimate {
        period: text(v, "period"),
        end: text(v, "endDate"),
        eps: raw(eps, "avg"),
        eps_low: raw(eps, "low"),
        eps_high: raw(eps, "high"),
        eps_year_ago: raw(eps, "yearAgoEps"),
        eps_growth: raw(eps, "growth"),
        eps_analysts: whole(eps, "numberOfAnalysts"),
        eps_before: before.iter().filter_map(|&(ago, key)| Some((ago, raw(trend, key)?))).collect(),
        revenue: raw(revenue, "avg"),
        revenue_low: raw(revenue, "low"),
        revenue_high: raw(revenue, "high"),
        revenue_growth: raw(revenue, "growth"),
    }
}

/// Yahoo's answer, read on `day`.
pub fn parse(answer: &Value, day: &str) -> Result<Analysts, Failed> {
    let v = answer.pointer("/quoteSummary/result/0").ok_or(Failed::NoCoverage)?;
    let none = Value::Null;
    let money = v.get("financialData").unwrap_or(&none);
    let next = v.pointer("/calendarEvents/earnings").unwrap_or(&none);
    let positive = |v: &Value, key: &str| raw(v, key).filter(|p| *p > 0.0);
    let consensus = text(money, "recommendationKey");
    let mut out = Analysts {
        day: day.to_owned(),
        price: positive(money, "currentPrice"),
        consensus: if consensus == "none" { String::new() } else { consensus },
        analysts: whole(money, "numberOfAnalystOpinions"),
        target: Target {
            day: day.to_owned(),
            low: positive(money, "targetLowPrice"),
            mean: positive(money, "targetMeanPrice"),
            median: positive(money, "targetMedianPrice"),
            high: positive(money, "targetHighPrice"),
        },
        next_report: next
            .get("earningsDate")
            .and_then(|d| d.get(0))
            .and_then(|d| d.get("raw").unwrap_or(d).as_f64())
            .and_then(day_of)
            .filter(|d| d.as_str() >= day),
        next_report_guessed: next.get("isEarningsDateEstimate").and_then(Value::as_bool).unwrap_or(false),
        estimates: list(v, "earningsTrend", "trend")
            .map(estimate)
            .filter(|e| matches!(e.period.as_str(), "0q" | "+1q" | "0y" | "+1y") && (e.eps.is_some() || e.revenue.is_some()))
            .collect(),
        ..Default::default()
    };
    out.currency = list(v, "earningsTrend", "trend")
        .filter_map(|t| t.get("earningsEstimate"))
        .map(|e| text(e, "earningsCurrency"))
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    out.votes = list(v, "recommendationTrend", "trend")
        .filter_map(|t| {
            let ago = text(t, "period").trim_start_matches('-').trim_end_matches('m').parse().ok()?;
            let counts = ["strongBuy", "buy", "hold", "sell", "strongSell"].map(|k| whole(t, k).unwrap_or(0).max(0) as u32);
            (counts.iter().sum::<u32>() > 0).then_some(Votes { ago, counts })
        })
        .collect();
    out.ratings = list(v, "upgradeDowngradeHistory", "history")
        .filter_map(|r| {
            Some(Rating {
                day: raw(r, "epochGradeDate").and_then(day_of)?,
                firm: text(r, "firm"),
                action: text(r, "action"),
                from: text(r, "fromGrade"),
                to: text(r, "toGrade"),
                target: positive(r, "currentPriceTarget"),
                target_before: positive(r, "priorPriceTarget"),
            })
        })
        .collect();
    out.ratings.sort_by(|a, b| b.day.cmp(&a.day));
    out.history.reports = list(v, "earningsHistory", "history")
        .filter_map(|r| {
            // the end of a quarter is a date, not a moment in New York
            let end = DateTime::from_timestamp(raw(r, "quarter")? as i64, 0)?.date_naive().to_string();
            Some(Report { end, day: None, expected: raw(r, "epsEstimate"), actual: Some(raw(r, "epsActual")?) })
        })
        .collect();
    if out.target.mean.is_none() && out.estimates.is_empty() && out.ratings.is_empty() {
        return Err(Failed::NoCoverage);
    }
    Ok(out)
}

/// Where Yahoo is asked; tests have their own.
#[derive(Debug, Clone)]
pub struct Hosts {
    pub cookie: String,
    pub api: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self { cookie: "https://fc.yahoo.com/".into(), api: "https://query2.finance.yahoo.com".into() }
    }
}

/// What Yahoo gives an anonymous visitor to ask with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    cookie: String,
    crumb: String,
}

async fn send(http: &Http, url: String, cookie: &str) -> Result<Response, Failed> {
    let mut req = Request::get(url).header("User-Agent", AGENT).timeout(TIMEOUT);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie);
    }
    http.send(req).await.map_err(|e| Failed::Other(e.to_string()))
}

fn escaped(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn visit(http: &Http, hosts: &Hosts) -> Result<Session, Failed> {
    // answers 404, and sets the cookie all the same
    let hello = send(http, hosts.cookie.clone(), "").await?;
    let cookie = hello
        .headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, v)| v.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    let got = send(http, format!("{}/v1/test/getcrumb", hosts.api), &cookie).await?;
    let crumb = got.text().trim().to_owned();
    match got.status {
        429 => Err(Failed::Limited),
        200 if !crumb.is_empty() && crumb.len() < 64 && !crumb.contains(['<', ' ']) => Ok(Session { cookie, crumb }),
        status => Err(Failed::Other(format!("Yahoo: HTTP {status}"))),
    }
}

/// Asks about `ticker`, as Yahoo writes it. The session is kept for the next
/// asking, and made anew once it is refused.
pub async fn fetch(http: &Http, hosts: &Hosts, session: &mut Option<Session>, ticker: &str, day: &str) -> Result<Analysts, Failed> {
    for fresh in [false, true] {
        let had = session.is_some();
        let s = match session.take() {
            Some(s) if !fresh => s,
            _ => visit(http, hosts).await?,
        };
        let url = format!("{}/v10/finance/quoteSummary/{}?modules={MODULES}&crumb={}", hosts.api, escaped(ticker), escaped(&s.crumb));
        let got = send(http, url, &s.cookie).await?;
        match got.status {
            401 | 403 if had && !fresh => continue,
            200 | 404 => *session = Some(s),
            429 => {
                *session = Some(s);
                return Err(Failed::Limited);
            }
            status => return Err(Failed::Other(format!("Yahoo: HTTP {status}"))),
        }
        if got.status == 404 {
            return Err(Failed::NoCoverage);
        }
        let answer = serde_json::from_slice(&got.body).map_err(|e| Failed::Other(format!("Yahoo: {e}")))?;
        return parse(&answer, day);
    }
    unreachable!("the second round returns")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rb_net::Stub;
    use serde_json::json;

    use super::*;

    fn answer(eps: f64, mean: f64) -> Value {
        json!({"quoteSummary": {"result": [{
            "financialData": {"currentPrice": {"raw": 100.0}, "targetLowPrice": {"raw": 80.0}, "targetMeanPrice": {"raw": mean},
                "targetHighPrice": {"raw": 150.0}, "recommendationKey": "buy", "numberOfAnalystOpinions": {"raw": 59}},
            "earningsTrend": {"trend": [
                {"period": "0q", "endDate": "2027-01-31", "earningsEstimate": {"avg": {"raw": eps}, "low": {}, "earningsCurrency": "USD"},
                 "revenueEstimate": {"avg": {"raw": 1e9}}, "epsTrend": {"7daysAgo": {"raw": 2.8}, "30daysAgo": {"raw": 2.7}}},
                {"period": "+5y", "endDate": null}]},
            "calendarEvents": {"earnings": {"earningsDate": [{"raw": 1803502800}], "isEarningsDateEstimate": true}},
            "recommendationTrend": {"trend": [{"period": "0m", "strongBuy": 11, "buy": 40, "hold": 12, "sell": 2, "strongSell": 0}]},
            "upgradeDowngradeHistory": {"history": [
                {"epochGradeDate": 1797521242, "firm": "Old", "toGrade": "Hold", "fromGrade": "", "action": "init", "currentPriceTarget": 0.0},
                {"epochGradeDate": 1798050826, "firm": "New", "toGrade": "Buy", "fromGrade": "Hold", "action": "up", "currentPriceTarget": 360.0, "priorPriceTarget": 425.0}]},
            "earningsHistory": {"history": [{"quarter": {"raw": 1793404800}, "epsActual": {"raw": 2.68}, "epsEstimate": {"raw": 2.5}}]}
        }]}})
    }

    #[test]
    fn yahoos_answer_is_read() {
        let a = parse(&answer(2.9, 130.0), "2026-12-25").unwrap();
        assert!((a.upside().unwrap() - 0.3).abs() < 1e-9);
        assert_eq!(a.next_report.as_deref(), Some("2027-02-24"));
        assert_eq!(a.estimates.len(), 1);
        assert_eq!(a.estimates[0].eps_low, None);
        assert_eq!(a.votes[0].counts, [11, 40, 12, 2, 0]);
        assert_eq!((a.ratings[0].firm.as_str(), a.ratings[1].target), ("New", None));
        assert_eq!(a.history.reports[0].end, "2026-10-31");
        assert!((a.history.reports[0].surprise().unwrap() - 0.072).abs() < 1e-9);
        let line = a.forecast_line("2027-01-31");
        assert_eq!(line, [("2026-11-25".into(), 2.7), ("2026-12-18".into(), 2.8), ("2026-12-25".into(), 2.9)]);
    }

    #[test]
    fn a_fund_has_no_coverage() {
        assert_eq!(parse(&json!({"quoteSummary": {"result": [{"calendarEvents": {}}]}}), "2026-12-25"), Err(Failed::NoCoverage));
        assert_eq!(parse(&json!({"quoteSummary": {"result": null}}), "2026-12-25"), Err(Failed::NoCoverage));
    }

    #[test]
    fn a_history_keeps_the_days_that_changed_something() {
        let mut h = History {
            reports: vec![Report { end: "2026-10-30".into(), day: Some("2026-11-17".into()), ..Default::default() }],
            ..Default::default()
        };
        for (day, eps, mean) in [("2026-12-23", 2.8, 130.0), ("2026-12-24", 2.8, 130.0), ("2026-12-25", 2.9, 130.0), ("2026-12-25", 3.0, 131.0)] {
            h.add(&parse(&answer(eps, mean), day).unwrap());
        }
        let days: Vec<_> = h.forecasts.iter().map(|f| (f.day.as_str(), f.eps.unwrap())).collect();
        assert_eq!(days, [("2026-12-23", 2.8), ("2026-12-25", 3.0)]);
        assert_eq!(h.targets.len(), 2);
        // one quarter, though the two sources end it a day apart, and its day stays
        assert_eq!(h.reports.len(), 1);
        assert_eq!((h.reports[0].day.as_deref(), h.reports[0].actual), (Some("2026-11-17"), Some(2.68)));
        assert_eq!(h.quarters(), ["2027-01-31"]);
        let kept: History = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(kept, h);
    }

    #[tokio::test]
    async fn a_refused_session_is_made_anew_once() {
        let crumbs = std::sync::Arc::new(AtomicUsize::new(0));
        let n = crumbs.clone();
        let http = Stub::http(move |r| {
            let mut out = Response::ok("");
            if r.url.contains("getcrumb") {
                assert_eq!(r.get_header("Cookie"), Some("A3=x"));
                out = Response::ok(format!("crumb{}", n.fetch_add(1, Ordering::SeqCst)));
            } else if r.url.contains("quoteSummary") {
                out = if r.url.ends_with("crumb1") { Response::ok(answer(2.9, 130.0).to_string()) } else { Response::status(401, "") };
            } else {
                out.status = 404;
                out.headers.push(("Set-Cookie".into(), "A3=x; Path=/".into()));
            }
            Ok(out)
        });
        let (hosts, mut s) = (Hosts::default(), Some(Session { cookie: "old".into(), crumb: "old".into() }));
        assert!(fetch(&http, &hosts, &mut s, "NVDA", "2026-12-25").await.is_err(), "crumb0 is refused as well");
        assert!(fetch(&http, &hosts, &mut s, "NVDA", "2026-12-25").await.is_ok());
        assert!(fetch(&http, &hosts, &mut s, "NVDA", "2026-12-25").await.is_ok());
        assert_eq!(crumbs.load(Ordering::SeqCst), 2, "a good session is used again");
    }
}
