//! SEC EDGAR data (new in RustBar; docs/edgar-contract.md): the client of the
//! service and the events marked on the price chart, asked for once a symbol.

use std::collections::HashMap;

use rb_edgar::{Client, Params, Response, Settings};

use crate::model::Model;

/// One event of `chart_events`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartEvent {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `earnings`, `report` or `split`.
    pub kind: String,
    /// The filing's form, "" for a split.
    pub form: String,
    pub title: String,
    /// The filing on SEC's site, "" for none.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Events {
    Loading,
    Ready(Vec<ChartEvent>),
    Failed(String),
}

#[derive(Default)]
pub struct EdgarState {
    client: Option<Client>,
    /// By chart symbol: an answer lands only where it was asked for.
    events: HashMap<String, Events>,
}

impl EdgarState {
    /// The one client, made with `settings` when there is none.
    pub fn client(&mut self, settings: Settings) -> Client {
        self.client.get_or_insert_with(|| Client::new(settings)).clone()
    }

    /// Another transport, for tests.
    pub fn set_client(&mut self, client: Client) {
        self.client = Some(client);
    }

    /// New settings take a new process, and what failed is asked again.
    pub fn set_settings(&mut self, settings: Settings) {
        if let Some(client) = &self.client {
            client.set_settings(settings);
        }
        self.events.retain(|_, e| matches!(e, Events::Ready(_)));
    }

    pub fn events(&self, symbol: &str) -> Option<&Events> {
        self.events.get(symbol)
    }

    fn answer(&mut self, symbol: &str, answer: rb_edgar::Result<Response>) {
        // forgotten since it was asked: the answer is late
        if self.events.get(symbol) != Some(&Events::Loading) {
            return;
        }
        let events = match answer.and_then(|r| read(&r)) {
            Ok(events) => Events::Ready(events),
            Err(e) => Events::Failed(e.to_string()),
        };
        self.events.insert(symbol.into(), events);
    }
}

fn read(answer: &Response) -> rb_edgar::Result<Vec<ChartEvent>> {
    let table = answer.dataset()?;
    let at = |key: &str| table.column_index(key);
    let (date, kind, label, url) = (at("date"), at("kind"), at("label"), at("url"));
    Ok(table
        .rows
        .iter()
        .map(|row| {
            let text = |column: Option<usize>| column.and_then(|c| row.cell(c).as_str()).unwrap_or_default().to_string();
            let form = row.src.first().and_then(|&i| table.sources.get(i)).and_then(|s| s.form.clone());
            ChartEvent { date: text(date), kind: text(kind), form: form.unwrap_or_default(), title: text(label), url: text(url) }
        })
        .collect())
}

impl Model {
    /// Asks for the events of a US symbol, once.
    pub fn want_chart_events(&mut self, symbol: &str, settings: Settings) {
        let Some(company) = symbol.strip_prefix("US:") else { return };
        if self.edgar.events.contains_key(symbol) {
            return;
        }
        let client = self.edgar.client(settings);
        let params = Params::new().set("company", company).set("kinds", vec!["earnings", "report", "split"]);
        self.edgar.events.insert(symbol.into(), Events::Loading);
        let (post, symbol) = (self.post(), symbol.to_string());
        self.spawn(async move {
            let answer = client.call("chart_events", params).send().await;
            post.post(move |m| m.edgar.answer(&symbol, answer));
        })
        .detach();
    }
}
