//! What analysts expect (`rb_market::analyst`), asked for once a company is
//! looked at, and what was read kept by day beside the settings, in
//! `analysts/<TICKER>.json`. New in Stork Market.

use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::Arc};

use rb_market::{analyst::{self, Analysts, Failed, History, Hosts, Session, Slot}, instrument_of};

use crate::{kline_cache::atomic_kline_write, model::Model};

const FRESH_MS: i64 = 6 * 3_600_000;
/// How long Yahoo is left alone about a company after a failure.
const REST_MS: i64 = 15 * 60_000;

#[derive(Default)]
pub struct AnalystState {
    slots: HashMap<String, (i64, Slot)>,
    asking: HashSet<String>,
    session: Option<Session>,
    pub hosts: Hosts,
}

impl AnalystState {
    pub fn get(&self, symbol: &str) -> Option<&Slot> {
        self.slots.get(symbol).map(|(_, slot)| slot)
    }

    pub fn put(&mut self, symbol: &str, at: i64, slot: Slot) {
        self.slots.insert(symbol.into(), (at, slot));
    }
}

/// The history kept in `file`: none is an empty one, a broken one an error,
/// so that it is never written over.
fn load(file: &Path) -> std::io::Result<History> {
    match std::fs::read(file) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(History::default()),
        Err(e) => Err(e),
    }
}

/// Puts what was kept under `now`, and `now` into the file.
fn keep(file: Option<&Path>, now: &mut Analysts) {
    let old = match file.map(load) {
        Some(Ok(h)) => Some(h),
        _ => None,
    };
    let mut history = old.clone().unwrap_or_default();
    history.add(now);
    if let (Some(file), Some(old)) = (file, &old)
        && *old != history
        && let Ok(data) = serde_json::to_vec_pretty(&history)
    {
        let _ = atomic_kline_write(file, &data);
    }
    now.history = history;
}

impl Model {
    fn analysts_file(&self, ticker: &str) -> Option<PathBuf> {
        let dir = self.file.parent().filter(|d| !d.as_os_str().is_empty())?;
        let plain = ticker.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !ticker.starts_with('.');
        plain.then(|| dir.join("analysts").join(format!("{ticker}.json")))
    }

    /// Asks about a US stock, unless what is known is fresh; `force` asks
    /// regardless. What is known stays while a newer answer is awaited.
    pub fn want_analysts(&mut self, symbol: &str, force: bool) {
        if !symbol.starts_with("US:") || self.analysts.asking.contains(symbol) {
            return;
        }
        let now = self.now();
        if let Some((at, slot)) = self.analysts.slots.get(symbol).filter(|_| !force) {
            let rest = if matches!(slot, Slot::Failed(_)) { REST_MS } else { FRESH_MS };
            if now - at < rest {
                return;
            }
        }
        let ticker = instrument_of(symbol).map(|i| i.ticker.to_string()).filter(|t| !t.is_empty());
        let ticker = ticker.unwrap_or_else(|| symbol[3..].replace('.', "-"));
        let day = chrono::DateTime::from_timestamp_millis(now).unwrap_or_default().with_timezone(&rb_market::instrument::NEW_YORK);
        let day = day.date_naive().to_string();
        self.analysts.asking.insert(symbol.into());
        if !matches!(self.analysts.get(symbol), Some(Slot::Ready(_))) {
            self.analysts.put(symbol, now, Slot::Loading);
        }
        let (http, hosts, mut session) = (self.http.clone(), self.analysts.hosts.clone(), self.analysts.session.clone());
        let (post, symbol, file) = (self.post(), symbol.to_string(), self.analysts_file(&ticker));
        self.spawn(async move {
            let mut got = analyst::fetch(&http, &hosts, &mut session, &ticker, &day).await;
            if let Ok(a) = &mut got {
                keep(file.as_deref(), a);
            }
            post.post(move |m| m.take_analysts(&symbol, session, got));
        })
        .detach();
    }

    fn take_analysts(&mut self, symbol: &str, session: Option<Session>, got: Result<Analysts, Failed>) {
        let now = self.now();
        let s = &mut self.analysts;
        s.session = session;
        s.asking.remove(symbol);
        let slot = match got {
            Ok(a) => Slot::Ready(Arc::new(a)),
            // a lost connection does not take away what was read before
            Err(_) if matches!(s.get(symbol), Some(Slot::Ready(_))) => {
                if let Some((at, _)) = s.slots.get_mut(symbol) {
                    *at = now - FRESH_MS + REST_MS;
                }
                return;
            }
            Err(e) => Slot::Failed(e),
        };
        s.put(symbol, now, slot);
        self.publish_ui();
    }
}

#[cfg(test)]
mod tests {
    use rb_market::analyst::{Estimate, Forecast, Target};

    use super::*;

    fn read(day: &str, eps: f64) -> Analysts {
        Analysts {
            day: day.into(),
            target: Target { mean: Some(eps * 50.0), ..Default::default() },
            estimates: vec![Estimate { period: "0q".into(), end: "2027-01-31".into(), eps: Some(eps), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn what_was_read_is_kept_by_day() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("analysts").join("NVDA.json");
        keep(Some(&file), &mut read("2026-12-24", 2.8));
        let mut now = read("2026-12-25", 2.9);
        keep(Some(&file), &mut now);
        let line = [("2026-12-24".into(), 2.8), ("2026-12-25".into(), 2.9)];
        assert_eq!(now.forecast_line("2027-01-31"), line);
        assert_eq!(load(&file).unwrap(), now.history);
    }

    #[test]
    fn a_broken_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("NVDA.json");
        std::fs::write(&file, "{ half").unwrap();
        let mut now = read("2026-12-25", 2.9);
        keep(Some(&file), &mut now);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ half");
        assert_eq!(now.history.forecasts, [Forecast { day: "2026-12-25".into(), end: "2027-01-31".into(), eps: Some(2.9), ..Default::default() }]);
    }

    #[test]
    fn a_ticker_names_no_other_folder() {
        let mut m = Model::test();
        m.file = PathBuf::from("home/settings.json");
        assert_eq!(m.analysts_file("BRK-B"), Some(PathBuf::from("home/analysts/BRK-B.json")));
        assert_eq!(m.analysts_file("../x"), None);
        m.file = PathBuf::new();
        assert_eq!(m.analysts_file("NVDA"), None);
    }

    #[test]
    fn a_failure_keeps_what_was_known() {
        let mut m = Model::test();
        m.take_analysts("US:NVDA", None, Ok(read("2026-12-25", 2.9)));
        m.take_analysts("US:NVDA", None, Err(Failed::Limited));
        assert!(matches!(m.analysts.get("US:NVDA"), Some(Slot::Ready(_))));
        m.take_analysts("US:SPY", None, Err(Failed::NoCoverage));
        assert!(matches!(m.analysts.get("US:SPY"), Some(Slot::Failed(Failed::NoCoverage))));
    }
}
