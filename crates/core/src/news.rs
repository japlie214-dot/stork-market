//! news.go: the news of the chart's market. Owner: markets and alerts.

use std::{collections::HashMap, time::Duration};

use rb_market as market;
use rb_net::{Http, Request};
use serde_json::Value;

use crate::model::Model;

pub const YAHOO_NEWS_URL: &str = "https://query2.finance.yahoo.com/v1/finance/search";
pub const NEWS_TTL_MS: i64 = 5 * 60_000;
pub const FEED_TIMEOUT_MS: i64 = 12_000;
pub const MAX_FEED_BODY: usize = 4 << 20;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewsItem {
    pub title: String,
    pub publisher: String,
    pub link: String,
    pub at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NewsCached {
    pub at: i64,
    pub items: Vec<NewsItem>,
}

pub struct NewsState {
    pub open: bool,
    /// What the list shown was asked for.
    pub query: String,
    pub items: Vec<NewsItem>,
    pub loading: bool,
    pub err: String,
    /// Bumped by each change the dialog shows.
    pub rev: u64,
    /// The fetch whose answer is awaited.
    pub generation: u64,
    pub cache: HashMap<String, NewsCached>,
    pub url: String,
}

impl Default for NewsState {
    fn default() -> Self {
        Self {
            open: false, query: String::new(), items: Vec::new(), loading: false, err: String::new(), rev: 0, generation: 0,
            cache: HashMap::new(), url: YAHOO_NEWS_URL.into(),
        }
    }
}

/// GET `url` as JSON, for the news and the calendar.
pub(crate) async fn get_json(http: &Http, url: &str) -> anyhow::Result<Value> {
    let req = Request::get(url).header("User-Agent", "Mozilla/5.0 (RustBar)").header("Accept", "application/json");
    let res = tokio::time::timeout(Duration::from_millis(FEED_TIMEOUT_MS as u64), http.send(req)).await??;
    anyhow::ensure!(res.status == 200, "HTTP {}", res.status);
    let text = res.text();
    anyhow::ensure!(text.len() <= MAX_FEED_BODY, "response too large");
    Ok(serde_json::from_str(&text)?)
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// Yahoo's news for `query`; only web links are kept.
pub async fn fetch_news(http: &Http, base: &str, query: &str) -> anyhow::Result<Vec<NewsItem>> {
    let q: String = query.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    let body = get_json(http, &format!("{base}?enableFuzzyQuery=false&newsCount=20&q={q}&quotesCount=0")).await?;
    let list = body.get("news").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(list
        .iter()
        .filter(|n| !field(n, "title").is_empty() && (field(n, "link").starts_with("https://") || field(n, "link").starts_with("http://")))
        .map(|n| NewsItem {
            title: field(n, "title").into(),
            publisher: field(n, "publisher").into(),
            link: field(n, "link").into(),
            at: n.get("providerPublishTime").and_then(Value::as_i64).unwrap_or(0) * 1000,
        })
        .collect())
}

impl Model {
    /// What Yahoo knows `sym` by: a listed market's own ticker, a coin as its
    /// dollar pair.
    pub fn news_query(&self, sym: &str) -> String {
        if let Some(i) = market::instrument_of(sym)
            && !i.ticker.is_empty()
        {
            return i.ticker.to_string();
        }
        let base = self.names(sym).0.trim().to_uppercase();
        let trimmed = base.trim_start_matches(|c: char| c.is_ascii_digit());
        let base = if trimmed.is_empty() { base.as_str() } else { trimmed };
        if let Some(code) = sym.strip_prefix("EXNESS:") {
            return code.into();
        }
        if let Some(code) = sym.strip_prefix("MT5:") {
            // without the broker's marks: #AAPL, EURUSD.a
            let code = code.strip_prefix('#').unwrap_or(code);
            return code.split('.').next().unwrap_or(code).into();
        }
        if base.is_empty() || market::is_oanda(sym) {
            return market::code(sym).into();
        }
        format!("{base}-USD")
    }

    pub fn open_news(&mut self) {
        self.news.open = true;
        self.refresh_news(false);
        self.publish_ui();
    }

    /// Asks for the active market's news, unless the list shown is of it and
    /// fresh, or being fetched.
    pub fn refresh_news(&mut self, force: bool) {
        let q = self.news_query(&self.active_cell().symbol.clone());
        let now = self.now();
        let s = &mut self.news;
        if !force && q == s.query && (s.loading || s.err.is_empty() && !s.items.is_empty()) {
            return;
        }
        s.rev += 1;
        if let Some(c) = s.cache.get(&q)
            && !force
            && now - c.at < NEWS_TTL_MS
        {
            s.items = c.items.clone();
            s.query = q;
            s.err.clear();
            s.loading = false;
            return;
        }
        s.generation += 1;
        let (generation, url) = (s.generation, s.url.clone());
        s.query = q.clone();
        s.items.clear();
        s.err.clear();
        s.loading = true;
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let got = fetch_news(&http, &url, &q).await;
            post.post(move |m| {
                let now = m.now();
                let s = &mut m.news;
                if generation != s.generation {
                    return;
                }
                s.loading = false;
                s.rev += 1;
                match got {
                    Ok(items) => {
                        s.cache.insert(q, NewsCached { at: now, items: items.clone() });
                        s.items = items;
                    }
                    Err(e) => s.err = e.to_string(),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_market_is_asked_for_by_what_yahoo_knows() {
        let m = Model::test();
        for (sym, want) in [("BTCUSDT", "BTC-USD"), ("US:AAPL", "AAPL"), ("MT5:#AAPL.a", "AAPL"), ("EXNESS:EURUSD", "EURUSD")] {
            assert_eq!(m.news_query(sym), want, "{sym}");
        }
    }
}
