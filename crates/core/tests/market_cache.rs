//! market_cache_test.go: the lists and price steps kept for the next session.

use std::{any::Any, collections::HashMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use rb_core::{Model, market_cache::*, spawn::Spawner};
use rb_market as market;
use rb_net::{Response, Stub};
use serde_json::json;

fn app(dir: &tempfile::TempDir) -> Model {
    let mut m = Model::test();
    m.icons.dir = Some(dir.path().into());
    m
}

fn symbol(name: &str, base: &str) -> market::Symbol {
    market::Symbol { name: name.into(), base: base.into(), quote: "USDT".into(), tick: 0.01, ..Default::default() }
}

fn write_at(dir: &tempfile::TempDir, at_ms: i64, list: &HashMap<String, market::Symbol>, key: String) {
    let at = chrono::DateTime::from_timestamp_millis(at_ms).unwrap().to_rfc3339();
    let data = serde_json::to_vec(&CachedSymbols { cache: key, at, list: list.clone().into_iter().collect() }).unwrap();
    write_file(&dir.path().join("symbol-info.json"), &data);
}

#[test]
fn symbol_cache_day_ttl() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(&dir);
    let list = HashMap::from([("BTCUSDT".to_string(), symbol("BTCUSDT", "BTC"))]);
    a.infos = list.clone();
    a.write_symbol_info();
    let got = |a: &Model| a.read_symbol_cache("symbol-info.json").map(|(l, fresh)| (l.into_iter().collect::<HashMap<_, _>>(), fresh));
    assert_eq!(got(&a), Some((list.clone(), true)));
    write_at(&dir, a.now() - MARKET_CACHE_AGE_MS - 3_600_000, &list, market_cache_key());
    assert_eq!(got(&a), Some((list.clone(), false)), "usable but not fresh");
    write_at(&dir, a.now(), &list, "before-Bitget".into());
    assert_eq!(got(&a), None, "a cache from another exchange list must be ignored");
    // A damaged file is nothing at all.
    write_file(&dir.path().join("symbol-info.json"), b"{\"cache\":");
    assert!(got(&a).is_none() && a.load_symbol_info_cache().is_empty());
}

#[test]
fn symbol_info_cache_loads_before_startup_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(&dir);
    let cached = HashMap::from([("CACHEDUSDT".to_string(), symbol("CACHEDUSDT", "CACHED"))]);
    write_at(&dir, a.now(), &cached, market_cache_key());
    assert!(a.load_symbol_info_cache().is_empty(), "a fresh cache asked for a refresh");
    assert_eq!(a.infos["CACHEDUSDT"].tick, 0.01);
    a.set.watch = vec!["CACHEDUSDT".into()];
    a.set.watch_decks.clear();
    write_at(&dir, a.now() - MARKET_CACHE_AGE_MS - 3_600_000, &cached, market_cache_key());
    assert_eq!(a.load_symbol_info_cache(), ["CACHEDUSDT"]);
}

async fn until(m: &mut Model, done: impl Fn(&Model) -> bool) {
    for _ in 0..1000 {
        m.drain();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened");
}

fn live(m: &mut Model) {
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
}

/// The list fetched this session is what the next one searches at once, its
/// day-old prices and moves left out, fetched again or not.
#[tokio::test]
async fn load_all_caches_the_fetched_list() {
    let dir = tempfile::tempdir().unwrap();
    let ticker = market::Ticker { symbol: "NEWT".into(), open: 1.0, last: 2.0, quote_volume: 3.0, ..Default::default() };
    let mut a = app(&dir);
    live(&mut a);
    (a.lists.all_state, a.lists.all) = (0, Vec::new());
    let got = ticker.clone();
    a.lists.all_fetch = Some(Arc::new(move || {
        let got = got.clone();
        Box::pin(async move { Ok(vec![got]) })
    }));
    a.load_all();
    until(&mut a, |m| !m.lists.all.is_empty()).await;

    let mut b = app(&dir);
    live(&mut b);
    (b.lists.all_state, b.lists.all) = (0, Vec::new());
    b.lists.all_fetch = Some(Arc::new(|| Box::pin(async { anyhow::bail!("offline") })));
    b.load_all();
    assert_eq!(b.lists.all, [market::Ticker { open: 0.0, last: 0.0, ..ticker }]);
}

struct Lookup(market::Binance);

#[async_trait]
impl market::Feed for Lookup {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<market::Bar>> {
        anyhow::bail!("offline")
    }
    async fn stream(&self, _: &str, _: &str, _: market::OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        market::Feed::symbols(&self.0, names).await
    }
    async fn watch(&self, _: &[String], _: market::OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Charts, compares and the watchlist look symbols up at once; the next
/// session knows the price step of every one of them.
#[tokio::test]
async fn concurrent_lookups_all_reach_next_session() {
    const N: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(&dir);
    live(&mut a);
    let bin = market::Binance::new(Stub::http(|req| {
        let url = url::Url::parse(&req.url).unwrap();
        let name = url.query_pairs().find(|p| p.0 == "symbol").map(|p| p.1.into_owned()).unwrap_or_default();
        let base = name.trim_end_matches("USDT").to_string();
        let body = json!({"symbols": [{"symbol": name, "baseAsset": base, "quoteAsset": "USDT", "filters": [{"filterType": "PRICE_FILTER", "tickSize": "0.01"}]}]});
        Ok(Response::ok(body.to_string()))
    }));
    a.feed_override = Some(Arc::new(move |_| Arc::new(Lookup(bin.clone())) as Arc<dyn market::Feed>));
    for i in 0..N {
        a.lookup(vec![format!("C{i}USDT")]).detach();
    }
    until(&mut a, |m| (0..N).all(|i| m.infos.contains_key(&format!("C{i}USDT")))).await;

    let mut next = app(&dir);
    next.load_symbol_info_cache();
    for i in 0..N {
        let name = format!("C{i}USDT");
        assert_eq!(next.infos.get(&name).map(|s| s.tick), Some(0.01), "{name}");
    }
}
