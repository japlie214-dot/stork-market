//! calendar.go: the week's economic calendar. Owner: markets and alerts.

use rb_net::Http;
use serde_json::Value;

use crate::{model::Model, news::get_json};

pub const CALENDAR_URL: &str = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";
pub const CALENDAR_TTL_MS: i64 = 30 * 60_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Impact {
    /// A holiday, a speech of no rating.
    #[default]
    None,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EconEvent {
    pub at: i64,
    pub currency: String,
    pub title: String,
    pub impact: Impact,
    pub actual: String,
    pub forecast: String,
    pub previous: String,
}

pub struct CalendarState {
    pub open: bool,
    pub events: Vec<EconEvent>,
    pub loading: bool,
    pub err: String,
    pub high_only: bool,
    /// "" every one.
    pub currency: String,
    pub at: i64,
    pub rev: u64,
    pub generation: u64,
    pub url: String,
}

impl Default for CalendarState {
    fn default() -> Self {
        Self {
            open: false, events: Vec::new(), loading: false, err: String::new(), high_only: false, currency: String::new(), at: 0,
            rev: 0, generation: 0, url: CALENDAR_URL.into(),
        }
    }
}

fn impact_of(s: &str) -> Impact {
    match s.to_ascii_lowercase().as_str() {
        "high" => Impact::High,
        "medium" => Impact::Medium,
        "low" => Impact::Low,
        _ => Impact::None,
    }
}

/// The feed's events in time order; one that cannot be placed in time is left
/// out.
pub async fn fetch_calendar(http: &Http, url: &str) -> anyhow::Result<Vec<EconEvent>> {
    let raw = get_json(http, url).await?;
    let list = raw.as_array().ok_or_else(|| anyhow::anyhow!("not a list"))?;
    let mut out: Vec<EconEvent> = list
        .iter()
        .filter_map(|r| {
            let f = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let at = chrono::DateTime::parse_from_rfc3339(&f("date")).ok()?.timestamp_millis();
            (!f("title").is_empty()).then(|| EconEvent {
                at,
                currency: f("country").to_uppercase(),
                title: f("title"),
                impact: impact_of(&f("impact")),
                actual: f("actual"),
                forecast: f("forecast"),
                previous: f("previous"),
            })
        })
        .collect();
    out.sort_by_key(|e| e.at);
    Ok(out)
}

impl CalendarState {
    /// The events the filters let through.
    pub fn shown_events(&self) -> Vec<EconEvent> {
        self.events
            .iter()
            .filter(|e| (!self.high_only || e.impact == Impact::High) && (self.currency.is_empty() || e.currency == self.currency))
            .cloned()
            .collect()
    }

    pub fn currencies(&self) -> Vec<String> {
        let set: std::collections::BTreeSet<&str> = self.events.iter().map(|e| e.currency.as_str()).filter(|c| !c.is_empty()).collect();
        set.into_iter().map(String::from).collect()
    }
}

impl Model {
    pub fn open_calendar(&mut self) {
        self.cal.open = true;
        self.cal.rev += 1;
        self.publish_ui();
        if self.cal.loading || !self.cal.events.is_empty() && self.now() - self.cal.at < CALENDAR_TTL_MS {
            return;
        }
        self.refresh_calendar();
    }

    pub fn refresh_calendar(&mut self) {
        let s = &mut self.cal;
        s.generation += 1;
        let (generation, url) = (s.generation, s.url.clone());
        s.loading = true;
        s.err.clear();
        s.rev += 1;
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let got = fetch_calendar(&http, &url).await;
            post.post(move |m| {
                let now = m.now();
                let s = &mut m.cal;
                if generation != s.generation {
                    return;
                }
                s.loading = false;
                s.rev += 1;
                match got {
                    Ok(events) => (s.events, s.at) = (events, now),
                    Err(e) => s.err = e.to_string(),
                }
            });
        })
        .detach();
    }
}
