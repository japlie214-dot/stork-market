//! security_feed.go: the bars a script's request.security asks for that its
//! chart has not: another market's, or a shorter bar size's. Asking starts
//! their load and live stream; each time they change the scripts run again,
//! from `sec.rev` in their environment's key. A replay sees only the bars
//! closed by its bar. Owner: indicators.

use std::{collections::HashMap, sync::Arc, time::Duration};

use parking_lot::Mutex;
use rb_lang::{t, tf};
use rb_market::{self as market, Bar};
use rb_pine::{SecurityError, SecurityFn};

use crate::{
    app::{err_text, seconds_key, shorten},
    model::Model,
    spawn::Task,
};

pub const SECURITY_IDLE_MS: i64 = 5 * 60_000;
const SECURITY_PAGE: usize = 1000;

/// One market's bars at one bar size.
#[derive(Default)]
pub struct SecurityFeed {
    pub bars: Arc<Vec<Bar>>,
    pub loading: bool,
    pub err: String,
    pub used: i64,
    pub stop: Option<Task>,
    /// Which start of the key it is: what an older one posts is dropped.
    pub id: u64,
}

#[derive(Default)]
pub struct SecurityState {
    /// By "symbol interval".
    pub feeds: HashMap<String, SecurityFeed>,
    /// Grows as any of them changes.
    pub rev: u64,
    pub started: u64,
}

/// The markets and bar sizes a run of a script asked for, as (symbol,
/// interval key).
pub type SecurityAsks = Arc<Mutex<Vec<(String, String)>>>;

impl Model {
    /// What answers request.security during one run of a script, from the
    /// feeds as they stand; `end` cuts the bars to those closed by a replay's.
    /// What it asked for is noted, for [`Model::security_take`].
    pub fn security_source(&self, end: Option<i64>) -> (SecurityFn, SecurityAsks) {
        let asks = SecurityAsks::default();
        let held: HashMap<String, (Arc<Vec<Bar>>, bool, String)> =
            self.sec.feeds.iter().map(|(k, f)| (k.clone(), (f.bars.clone(), f.loading, f.err.clone()))).collect();
        let noted = asks.clone();
        let source: SecurityFn = Arc::new(move |sym: &str, size: &str| {
            let Some(iv) = rb_pine::interval_key(size) else {
                return Err(SecurityError::Failed(tf!("认不出周期 %s", size)));
            };
            noted.lock().push((sym.to_string(), iv.clone()));
            let Some((bars, loading, err)) = held.get(&format!("{sym} {iv}")) else {
                return Err(SecurityError::Pending);
            };
            if !err.is_empty() {
                return Err(SecurityError::Failed(err.clone()));
            }
            if *loading {
                return Err(SecurityError::Pending);
            }
            let Some(end) = end else { return Ok(bars.clone()) };
            let ms = market::parse_interval(&iv).map_or(0, |v| v.ms());
            let n = bars.iter().rposition(|b| b.t + ms <= end).map_or(0, |i| i + 1);
            if n == 0 {
                return Err(SecurityError::Failed(t("回放到的时间之前没有这些 K 线")));
            }
            Ok(Arc::new(bars[..n].to_vec()))
        });
        (source, asks)
    }

    /// Starts the feeds a run asked for that are not up, and keeps those it
    /// used from going idle.
    pub fn security_take(&mut self, asks: &SecurityAsks) {
        let asked = std::mem::take(&mut *asks.lock());
        for (sym, iv) in asked {
            let key = format!("{sym} {iv}");
            if !self.sec.feeds.contains_key(&key) {
                self.start_security_feed(key.clone(), sym, iv);
            }
            let now = self.now();
            if let Some(f) = self.sec.feeds.get_mut(&key) {
                f.used = now;
            }
        }
    }

    fn start_security_feed(&mut self, key: String, sym: String, iv: String) {
        let now = self.now();
        self.sec.feeds.retain(|_, f| now - f.used <= SECURITY_IDLE_MS);
        self.sec.started += 1;
        let id = self.sec.started;
        let mut feed = SecurityFeed { loading: true, used: now, id, ..Default::default() };
        if seconds_key(&iv) && !self.has_seconds(&sym) {
            (feed.loading, feed.err) = (false, tf!("%s 没有秒级 K 线", sym));
            self.sec.feeds.insert(key, feed);
            self.sec.rev += 1;
            return;
        }
        let source = match &self.compare_feed {
            Some(f) => f(&sym),
            None => self.bar_feed(&sym),
        };
        let post = self.post();
        let held = key.clone();
        feed.stop = Some(self.spawn(async move {
            let got = source.klines(&sym, &iv, 0, SECURITY_PAGE).await;
            let failed = got.is_err();
            let k = held.clone();
            post.post(move |m| {
                m.security_land(&k, id, |f| {
                    f.loading = false;
                    match got {
                        Ok(bars) => f.bars = Arc::new(bars),
                        Err(e) => f.err = shorten(&err_text(&e), 160),
                    }
                });
            });
            if failed {
                return;
            }
            let mut pause = Duration::from_secs(1);
            loop {
                let mut heard = false;
                {
                    let mut on_bar = |bar: Bar, _closed: bool, _event: i64| {
                        heard = true;
                        let k = held.clone();
                        post.post(move |m| {
                            m.security_land(&k, id, |f| {
                                crate::chart::merge(Arc::make_mut(&mut f.bars), &[bar]);
                            });
                        });
                    };
                    // a stream only ends with an error: it is followed again
                    let _ = source.stream(&sym, &iv, &mut on_bar).await;
                }
                if heard {
                    pause = Duration::from_secs(1);
                }
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(30));
                if let Ok(got) = source.klines(&sym, &iv, 0, SECURITY_PAGE).await
                    && !got.is_empty()
                {
                    let k = held.clone();
                    post.post(move |m| {
                        m.security_land(&k, id, |f| {
                            crate::chart::merge(Arc::make_mut(&mut f.bars), &got);
                        });
                    });
                }
            }
        }));
        self.sec.feeds.insert(key, feed);
    }

    fn security_land(&mut self, key: &str, id: u64, apply: impl FnOnce(&mut SecurityFeed)) {
        let Some(f) = self.sec.feeds.get_mut(key).filter(|f| f.id == id) else { return };
        apply(f);
        self.sec.rev += 1;
        for tab in &mut self.tabs {
            for cell in &mut tab.cells {
                cell.legend_revision += 1;
            }
        }
        self.publish_ui();
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use super::*;
    use crate::spawn::Spawner;

    /// Another market's bars: whatever is asked for, noted.
    struct Other {
        bars: Vec<Bar>,
        asked: Mutex<Vec<String>>,
    }

    struct Handle(Arc<Other>);

    #[async_trait::async_trait]
    impl market::Feed for Handle {
        async fn klines(&self, symbol: &str, interval: &str, _end: i64, _limit: usize) -> anyhow::Result<Vec<Bar>> {
            self.0.asked.lock().push(format!("{symbol} {interval}"));
            Ok(self.0.bars.clone())
        }
        async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
            std::future::pending().await
        }
        async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
            Ok(Vec::new())
        }
        async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
            Ok(())
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    /// TestSecurityOtherMarketOnTheChart: a script reading another market asks
    /// for its bars, and once they come runs again and plots them, each hour
    /// the other market's hour closed with it. A replay sees no bar of the
    /// other market after its own.
    #[tokio::test]
    async fn another_markets_bars_reach_the_script() {
        let mut eth = crate::model::fake_bars(600, 3_600_000);
        for (i, b) in eth.iter_mut().enumerate() {
            b.c = 1000.0 + i as f64;
        }
        let other = Arc::new(Other { bars: eth.clone(), asked: Mutex::default() });
        let mut m = Model::test();
        m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
        let feed = other.clone();
        m.compare_feed = Some(Arc::new(move |_| Arc::new(Handle(feed.clone())) as Arc<dyn market::Feed>));

        let script = rb_pine::compile("//@version=6\nindicator(\"ETH\")\nplot(request.security(\"BINANCE:ETHUSDT\", \"60\", close), \"ETH\")\n").unwrap();
        let kind = crate::scripts::script_kind("pine:eth", script, "自定义", "eth");
        let chart = m.c().unwrap().bars.clone();
        let mut series = crate::indicator::Series::default();
        let run = |m: &mut Model, series: &mut crate::indicator::Series, bars: &[Bar], end: Option<i64>| {
            let (source, asks) = m.security_source(end);
            let env = rb_pine::Env { interval_ms: 3_600_000, period: "60".into(), ticker: "BTCUSDT".into(), last_closed: true, security: Some(source), ..Default::default() };
            let key = format!("{} {end:?}", m.sec.rev);
            series.update(&kind, &[], "", bars, 0, env, &key, None);
            m.security_take(&asks);
        };
        run(&mut m, &mut series, &chart, None);
        assert!(series.at(0, 599).is_nan());
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            m.drain();
            if m.sec.feeds.get("ETHUSDT 1h").is_some_and(|f| !f.loading) {
                break;
            }
        }
        run(&mut m, &mut series, &chart, None);
        assert!(series.vm.as_ref().is_some_and(|v| v.err.is_none()));
        for i in [0usize, 299, 599] {
            assert_eq!(series.at(0, i as i64), eth[i].c, "bar {i}");
        }
        assert_eq!(*other.asked.lock(), ["ETHUSDT 1h"]);

        // a replay cut at bar 300 sees the other market only up to it
        let end = chart[300].t + 3_600_000;
        let (source, _) = m.security_source(Some(end));
        let cut = source("ETHUSDT", "60").unwrap();
        assert_eq!((cut.len(), cut[300].t), (301, chart[300].t));
        run(&mut m, &mut series, &chart[..301], Some(end));
        assert_eq!((series.at(0, 300), series.out[0].len()), (eth[300].c, 301));
        assert!(matches!(source("ETHUSDT", "nope"), Err(SecurityError::Failed(_))));
    }

    /// A script's alert reading another market asks for its bars, and once
    /// they come is worked out on them.
    #[tokio::test]
    async fn another_markets_bars_reach_script_alerts() {
        let mut eth = crate::model::fake_bars(600, 3_600_000);
        eth.iter_mut().for_each(|b| b.c = 1000.0);
        let other = Arc::new(Other { bars: eth, asked: Mutex::default() });
        let mut m = Model::test();
        m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
        let feed = other.clone();
        m.compare_feed = Some(Arc::new(move |_| Arc::new(Handle(feed.clone())) as Arc<dyn market::Feed>));
        let script = rb_pine::compile("//@version=6\nindicator(\"ETH\")\nplot(request.security(\"BINANCE:ETHUSDT\", \"60\", close), \"ETH\")\n").unwrap();
        let kind = crate::scripts::script_kind("pine:eth-alert", script, "自定义", "eth");
        let al = crate::alerts::PriceAlert { id: 7, symbol: "BTCUSDT".into(), interval: "1h".into(), ind_kind: kind.key.clone(), active: true, ..Default::default() };
        m.set.alerts.push(al.clone());
        let chart = m.c().unwrap().bars.clone();
        assert!(m.eval_ind_alert_series(&al, &kind, &chart, false).at(0, 599).is_nan());
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            m.drain();
            if m.sec.feeds.get("ETHUSDT 1h").is_some_and(|f| !f.loading) {
                break;
            }
        }
        assert_eq!(m.eval_ind_alert_series(&al, &kind, &chart, false).at(0, 599), 1000.0);
        assert_eq!(*other.asked.lock(), ["ETHUSDT 1h"]);
    }
}
