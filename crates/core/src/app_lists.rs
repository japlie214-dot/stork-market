//! The rest of app.go: symbol info lookup, the search's lists (Binance, the
//! other exchanges, the stock directories, OANDA, Biquote), the search's
//! findings and the watchlist's add and remove. Owner: feeds and caches.
//!
//! Ported by the lead: `lookup` (in app.rs). The `impl Model` methods below
//! are calls the lead's code makes into this file: port them.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use rb_market as market;

use crate::{
    market_cache::{market_cache_key, write_file},
    icons::{ICON_LIST_AGE_MS, ICON_RETRY_MS},
    market_cache::CachedTickers,
    model::Model,
    watchlist::WatchSection,
};

/// A fetch a test can replace; `None` where it is kept means the real one.
pub type Fetch<T> = Arc<dyn Fn() -> BoxFuture<'static, anyhow::Result<T>> + Send + Sync>;

/// Which exchange's list of stocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StockList {
    #[default]
    Us,
    Nse,
    Psx,
    Moex,
    Saudi,
}

impl StockList {
    /// Its copy's name in the cache folder.
    pub fn file(self) -> &'static str {
        match self {
            StockList::Us => "us-symbols.txt",
            StockList::Nse => "nse-symbols.csv",
            StockList::Psx => "psx-symbols.json",
            StockList::Moex => "moex-symbols.json",
            StockList::Saudi => "tadawul-symbols.json",
        }
    }
}

/// An exchange's list of stocks the search looks through on the computer, kept
/// in the cache folder.
#[derive(Default)]
pub struct StockDir {
    pub kind: StockList,
    pub fetch: Option<Fetch<Vec<u8>>>,
    pub list: Option<Vec<market::Instrument>>,
    /// Where in `list` each ID is.
    pub by_id: HashMap<String, usize>,
    pub loading: bool,
    /// When the list last did not come.
    pub failed: i64,
}

impl StockDir {
    pub fn new(kind: StockList) -> Self {
        Self { kind, ..Default::default() }
    }
}

/// The search's last results, for the query, the generation of what it looked
/// through and the watchlist.
#[derive(Debug, Clone, Default)]
pub struct FoundCache {
    pub done: bool,
    pub q: String,
    pub generation: u64,
    pub watch: Vec<String>,
    pub hits: Vec<market::Ticker>,
    pub groups: Vec<HitGroup>,
}

/// The search's findings in a section of the watchlist's, best first.
#[derive(Debug, Clone, Default)]
pub struct HitGroup {
    pub sec: WatchSection,
    pub hits: Vec<market::Ticker>,
}

/// Timers for quote batching and search debouncing.
pub const FOLLOW_FLUSH_DELAY_MS: u64 = 500;
pub const SEARCH_US_DELAY_MS: u64 = 200;
pub const SEARCH_ZH_DELAY_MS: u64 = 150;

/// The search's lists and what was found (Go's `all`, `perps`, `us`,
/// `oandaList`, `bqList`…). Not asked, loading, loaded, failed are 0 to 3.
pub struct ListsState {
    pub all: Vec<market::Ticker>,
    pub all_state: u8,
    /// Every perpetual.
    pub perps: Vec<market::Ticker>,
    pub perp_state: u8,
    /// The other exchanges' markets.
    pub others: Vec<market::Ticker>,
    /// Grows as what the search looks through changes.
    pub search_gen: u64,
    pub found: FoundCache,
    /// Yahoo's answers for US stocks, by query, until the list is in; the
    /// stocks' names from those answers; the query being asked.
    pub us_found: HashMap<String, Vec<market::Instrument>>,
    pub us_names: HashMap<String, String>,
    pub us_asking: String,
    /// What Eastmoney's search found for queries in Chinese, the US stocks'
    /// Chinese names from those, and the query being asked.
    pub zh_found: HashMap<String, Vec<market::Instrument>>,
    pub zh_names: HashMap<String, String>,
    pub zh_asking: String,
    pub us: StockDir,
    pub nse: StockDir,
    pub psx: StockDir,
    pub moex: StockDir,
    pub saudi: StockDir,
    // The markets the OANDA account has, read with its token, and the section
    // of the search each is filed under. The generation grows when the
    // account changes; a load from before it is dropped.
    pub oanda: Vec<market::Instrument>,
    pub oanda_by_id: HashMap<String, usize>,
    pub oanda_kinds: HashMap<String, String>,
    pub oanda_loaded: bool,
    pub oanda_loading: bool,
    pub oanda_gen: u64,
    pub oanda_failed: i64,
    pub oanda_fetch: Option<Fetch<Vec<u8>>>,
    /// The instruments the Exness trading account may trade.
    pub exness: Vec<market::Instrument>,
    pub exness_by_id: HashMap<String, usize>,
    pub exness_loaded: bool,
    pub exness_loading: bool,
    pub exness_gen: u64,
    /// biquote's markets, quoted in the last week.
    pub bq: Vec<market::Instrument>,
    pub bq_by_id: HashMap<String, usize>,
    pub bq_kinds: HashMap<String, String>,
    pub bq_loaded: bool,
    pub bq_loading: bool,
    pub bq_failed: i64,
    pub bq_fetch: Option<Fetch<Vec<u8>>>,
    /// The symbols of the MetaTrader 5 terminal, and why the last load did
    /// not come.
    pub mt5: Vec<market::Instrument>,
    pub mt5_by_id: HashMap<String, usize>,
    pub mt5_loading: bool,
    pub mt5_err: String,
    pub all_fetch: Option<Fetch<Vec<market::Ticker>>>,
    pub perp_fetch: Option<Fetch<Vec<market::Ticker>>>,
    pub others_fetch: Option<Fetch<Vec<market::Ticker>>>,
}

impl Default for ListsState {
    fn default() -> Self {
        Self {
            all: Vec::new(), all_state: 0, perps: Vec::new(), perp_state: 0, others: Vec::new(), search_gen: 0, found: FoundCache::default(),
            us_found: HashMap::new(), us_names: HashMap::new(), us_asking: String::new(), zh_found: HashMap::new(), zh_names: HashMap::new(),
            zh_asking: String::new(),
            us: StockDir::new(StockList::Us), nse: StockDir::new(StockList::Nse), psx: StockDir::new(StockList::Psx),
            moex: StockDir::new(StockList::Moex), saudi: StockDir::new(StockList::Saudi),
            oanda: Vec::new(), oanda_by_id: HashMap::new(), oanda_kinds: HashMap::new(), oanda_loaded: false, oanda_loading: false,
            oanda_gen: 0, oanda_failed: 0, oanda_fetch: None,
            exness: Vec::new(), exness_by_id: HashMap::new(), exness_loaded: false, exness_loading: false, exness_gen: 0,
            bq: Vec::new(), bq_by_id: HashMap::new(), bq_kinds: HashMap::new(), bq_loaded: false, bq_loading: false, bq_failed: 0, bq_fetch: None,
            mt5: Vec::new(), mt5_by_id: HashMap::new(), mt5_loading: false, mt5_err: String::new(),
            all_fetch: None, perp_fetch: None, others_fetch: None,
        }
    }
}

impl Model {
    /// Yesterday's price steps; returns the watched markets that need a
    /// refresh.
    pub fn load_symbol_info_cache(&mut self) -> Vec<String> {
        let Some((cached, fresh)) = self.read_symbol_cache("symbol-info.json") else { return Vec::new() };
        let refresh = if fresh { Vec::new() } else { self.quoted_symbols().into_iter().filter(|n| cached.contains_key(n)).collect() };
        self.infos.extend(cached);
        refresh
    }

    /// Fetches every Binance market once, for the search, the last session's
    /// list searchable until it comes.
    pub fn load_all(&mut self) {
        if self.lists.all_state == 1 || self.lists.all_state == 2 {
            return;
        }
        self.lists.all_state = 1;
        if let Some(c) = self.read_ticker_cache("search-all.json") {
            self.lists.all = c;
            self.lists.search_gen += 1;
        }
        let fetch: Fetch<Vec<market::Ticker>> = self.lists.all_fetch.clone().unwrap_or_else(|| {
            let http = self.http.clone();
            Arc::new(move || {
                let feed = market::EXCHANGES[0].spot.map(|f| f(http.clone()));
                Box::pin(async move {
                    match feed {
                        Some(f) => f.tickers().await,
                        None => anyhow::bail!("no spot market"),
                    }
                })
            })
        });
        self.fetch_list(fetch, |m, got| match got {
            Ok(all) => {
                m.lists.all_state = 2;
                m.write_ticker_cache("search-all.json", &all);
                m.lists.all = all;
                m.lists.search_gen += 1;
            }
            Err(_) => m.lists.all_state = 3,
        });
    }

    /// Every perpetual of Binance's.
    pub fn load_perps(&mut self) {
        if self.lists.perp_state == 1 || self.lists.perp_state == 2 {
            return;
        }
        self.lists.perp_state = 1;
        if let Some(c) = self.read_ticker_cache("search-perps.json") {
            self.lists.perps = c;
            self.lists.search_gen += 1;
        }
        let fetch: Fetch<Vec<market::Ticker>> = self.lists.perp_fetch.clone().unwrap_or_else(|| {
            let http = self.http.clone();
            Arc::new(move || {
                let feed = (market::EXCHANGES[0].perp)(http.clone());
                Box::pin(async move { feed.tickers().await })
            })
        });
        self.fetch_list(fetch, |m, got| match got {
            Ok(all) => {
                m.lists.perp_state = 2;
                m.write_ticker_cache("search-perps.json", &all);
                m.lists.perps = all;
                m.lists.search_gen += 1;
            }
            Err(_) => m.lists.perp_state = 3,
        });
    }

    /// Every market of the exchanges after Binance, once, for the search. Each
    /// list comes on its own; a venue that is down is simply left out.
    pub fn load_exchanges(&mut self) {
        if let Some(c) = self.read_ticker_cache("search-others.json") {
            self.lists.others = c;
            self.lists.search_gen += 1;
        }
        let fetch: Fetch<Vec<market::Ticker>> = self.lists.others_fetch.clone().unwrap_or_else(|| {
            let http = self.http.clone();
            Arc::new(move || {
                let mut feeds = Vec::new();
                for ex in &market::EXCHANGES[1..] {
                    if let Some(spot) = ex.spot {
                        feeds.push(spot(http.clone()));
                    }
                    feeds.push((ex.perp)(http.clone()));
                }
                Box::pin(async move {
                    let got = futures_util::future::join_all(feeds.iter().map(|f| f.tickers())).await;
                    let mut seen = std::collections::HashSet::new();
                    let out: Vec<market::Ticker> = got.into_iter().flatten().flatten().filter(|t| seen.insert(t.symbol.clone())).collect();
                    anyhow::ensure!(!out.is_empty(), "no exchange lists");
                    Ok(out)
                })
            })
        });
        self.fetch_list(fetch, |m, got| {
            // the old list stays until the venues answer
            if let Ok(all) = got {
                m.write_ticker_cache("search-others.json", &all);
                m.lists.others = all;
                m.lists.search_gen += 1;
            }
        });
    }

    fn fetch_list(&mut self, fetch: Fetch<Vec<market::Ticker>>, done: impl FnOnce(&mut Model, anyhow::Result<Vec<market::Ticker>>) + Send + 'static) {
        let post = self.post.clone();
        self.spawn(async move {
            let got = match tokio::time::timeout(Duration::from_secs(60), fetch()).await {
                Ok(got) => got,
                Err(e) => Err(e.into()),
            };
            post.post(move |m| done(m, got));
        })
        .detach();
    }

    /// The last session's list without its prices: they are as old as the
    /// file.
    fn read_ticker_cache(&self, name: &str) -> Option<Vec<market::Ticker>> {
        let data = std::fs::read(self.icons.dir.as_ref()?.join(name)).ok()?;
        let mut c: CachedTickers = serde_json::from_slice(&data).ok()?;
        if c.cache != market_cache_key() || c.list.is_empty() {
            return None;
        }
        for t in &mut c.list {
            (t.open, t.last) = (0.0, 0.0);
        }
        Some(c.list)
    }

    fn write_ticker_cache(&self, name: &str, list: &[market::Ticker]) {
        let Some(dir) = self.icons.dir.as_ref() else { return };
        if list.is_empty() {
            return;
        }
        if let Ok(data) = serde_json::to_vec(&CachedTickers { cache: market_cache_key(), list: list.to_vec() }) {
            write_file(&dir.join(name), &data);
        }
    }

    /// The lists of stocks: Nasdaq's, the NSE's, the PSX's, the Moscow
    /// Exchange's and the Saudi Exchange's.
    pub fn load_stocks(&mut self) {
        for kind in [StockList::Us, StockList::Nse, StockList::Psx, StockList::Moex, StockList::Saudi] {
            self.load_dir(kind);
        }
    }

    pub fn stock_dir(&mut self, kind: StockList) -> &mut StockDir {
        match kind {
            StockList::Us => &mut self.lists.us,
            StockList::Nse => &mut self.lists.nse,
            StockList::Psx => &mut self.lists.psx,
            StockList::Moex => &mut self.lists.moex,
            StockList::Saudi => &mut self.lists.saudi,
        }
    }

    /// Reads a list from the cache folder or, a week old or missing, from the
    /// exchange, keeping the old one if the exchange does not answer.
    fn load_dir(&mut self, kind: StockList) {
        let now = self.now();
        let file = self.icons.dir.as_ref().map(|d| d.join(kind.file()));
        let http = self.http.clone();
        let d = self.stock_dir(kind);
        if d.list.is_some() || d.loading || (d.failed > 0 && now - d.failed < ICON_RETRY_MS) {
            return;
        }
        d.loading = true;
        let fetch: Fetch<Vec<u8>> = d.fetch.clone().unwrap_or_else(|| {
            Arc::new(move || {
                let http = http.clone();
                Box::pin(async move {
                    match kind {
                        StockList::Us => market::us_list(&http).await,
                        StockList::Nse => market::nse_list(&http).await,
                        StockList::Psx => market::psx_list(&http).await,
                        StockList::Moex => market::moex_list(&http).await,
                        StockList::Saudi => market::tadawul_list(&http).await,
                    }
                })
            })
        });
        let parse = move |data: &[u8]| match kind {
            StockList::Us => market::parse_us_list(data),
            StockList::Nse => market::parse_nse_list(data),
            StockList::Psx => market::parse_psx_list(data),
            StockList::Moex => market::parse_moex_list(data),
            StockList::Saudi => market::parse_tadawul_list(data),
        };
        let post = self.post.clone();
        self.spawn(async move {
            let list = cached_or_fetched(file, fetch, |data| parse(data).ok()).await;
            post.post(move |m| {
                let now = m.now();
                let d = m.stock_dir(kind);
                d.loading = false;
                let Some(list) = list else {
                    d.failed = now;
                    return;
                };
                d.by_id = by_id(&list);
                d.list = Some(list);
                m.lists.search_gen += 1;
            });
        })
        .detach();
    }

    /// The markets the OANDA account has. With no token, or an account that
    /// does not read as one, there is nothing to ask.
    pub fn load_oanda(&mut self) {
        let now = self.now();
        let l = &self.lists;
        if l.oanda_loaded
            || l.oanda_loading
            || self.oanda.token.is_empty()
            || !oanda_account_ok(&self.oanda.account)
            || (l.oanda_failed > 0 && now - l.oanda_failed < ICON_RETRY_MS)
        {
            return;
        }
        self.lists.oanda_loading = true;
        let generation = self.lists.oanda_gen;
        let file = self.icons.dir.as_ref().map(|d| d.join(format!("oanda-symbols-{}.json", self.oanda.account)));
        let fetch: Fetch<Vec<u8>> = self.lists.oanda_fetch.clone().unwrap_or_else(|| {
            let (http, o) = (self.http.clone(), self.oanda.clone());
            Arc::new(move || {
                let (http, o) = (http.clone(), o.clone());
                Box::pin(async move { market::oanda_list(&http, &o).await })
            })
        });
        let post = self.post.clone();
        self.spawn(async move {
            let got = cached_or_fetched(file, fetch, |data| market::parse_oanda_list(data).ok()).await;
            post.post(move |m| {
                if generation != m.lists.oanda_gen {
                    return; // the account changed while this was loading
                }
                m.lists.oanda_loading = false;
                let Some((list, kinds)) = got else {
                    m.lists.oanda_failed = m.now();
                    return;
                };
                m.lists.oanda_by_id = by_id(&list);
                (m.lists.oanda, m.lists.oanda_kinds, m.lists.oanda_loaded) = (list, kinds, true);
                m.lists.search_gen += 1;
            });
        })
        .detach();
    }

    /// The markets biquote quotes.
    pub fn load_biquote(&mut self) {
        let now = self.now();
        let l = &self.lists;
        if l.bq_loaded || l.bq_loading || (l.bq_failed > 0 && now - l.bq_failed < ICON_RETRY_MS) {
            return;
        }
        self.lists.bq_loading = true;
        let file = self.icons.dir.as_ref().map(|d| d.join("biquote-symbols.json"));
        let fetch: Fetch<Vec<u8>> = self.lists.bq_fetch.clone().unwrap_or_else(|| {
            let http = self.http.clone();
            Arc::new(move || {
                let http = http.clone();
                Box::pin(async move { market::biquote_list(&http).await })
            })
        });
        let post = self.post.clone();
        self.spawn(async move {
            let got = cached_or_fetched(file, fetch, |data| market::parse_biquote_list(data).ok()).await;
            post.post(move |m| {
                m.lists.bq_loading = false;
                let Some((list, kinds)) = got else {
                    m.lists.bq_failed = m.now();
                    return;
                };
                m.lists.bq_by_id = by_id(&list);
                m.lists.bq_kinds = kinds.into_iter().filter_map(|(id, kind)| crate::symsearch::bq_kind_section(&kind).map(|s| (id, s.to_string()))).collect();
                (m.lists.bq, m.lists.bq_loaded) = (list, true);
                m.lists.search_gen += 1;
            });
        })
        .detach();
    }

    /// Keeps `sym` on the watchlist shown, new at the bottom of its market's
    /// section, or in a list of the user's own of its first, and opens the
    /// section it is in and scrolls to it.
    pub fn watch(&mut self, sym: &str) {
        let mut sec = crate::watchlist::section_of(sym).to_string();
        if let Some(d) = self.deck_mut() {
            if d.groups.is_empty() {
                d.groups.push(crate::watchlist::WatchGroup { name: rb_lang::t("自选"), symbols: Vec::new() });
            }
            let g = d.groups.iter().find(|g| g.symbols.iter().any(|s| s == sym)).unwrap_or(&d.groups[0]);
            sec = g.name.clone();
        }
        let folded = self.folded_list_mut();
        if folded.contains(&sec) {
            folded.retain(|s| *s != sec);
            self.save();
        }
        if self.watched(sym) {
            return;
        }
        match self.deck_mut() {
            Some(d) => d.groups[0].symbols.push(sym.into()),
            None => self.set.watch.push(sym.into()),
        }
        self.watch_ui.reveal = sym.into();
        self.save();
        self.watch_quotes();
        self.refresh_watch();
    }

    /// Takes `sym` off the watchlist shown, from every section of it.
    pub fn unwatch(&mut self, sym: &str) {
        match self.deck_mut() {
            Some(d) => d.groups.iter_mut().for_each(|g| g.symbols.retain(|s| s != sym)),
            None => self.set.watch.retain(|s| s != sym),
        }
        self.save();
        self.watch_quotes();
        self.refresh_watch();
    }

    /// How far this computer's clock is from Binance's.
    pub fn sync_clock(&mut self) {
        let (bin, clock, post) = (self.bin.clone(), self.clock.clone(), self.post());
        self.spawn(async move {
            let t0 = clock.now_ms();
            let Ok(Ok(server)) = tokio::time::timeout(Duration::from_secs(15), bin.server_time()).await else { return };
            let offset = server - (t0 + (clock.now_ms() - t0) / 2);
            post.post(move |m| m.binance_offset = offset);
        })
        .detach();
    }
}

fn by_id(list: &[market::Instrument]) -> HashMap<String, usize> {
    list.iter().enumerate().map(|(i, x)| (x.id.clone(), i)).collect()
}

/// Tells an account number OANDA hands out from anything else: the account
/// names a cache file and rides in OANDA's URLs.
pub fn oanda_account_ok(s: &str) -> bool {
    (12..=24).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit() || c == b'-')
}

/// A list from its copy in the cache folder or, a week old or missing, from
/// where it comes, the old copy kept if that does not answer.
async fn cached_or_fetched<T>(file: Option<PathBuf>, fetch: Fetch<Vec<u8>>, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let mut list = None;
    let mut fresh = false;
    if let Some(f) = &file
        && let Ok(data) = std::fs::read(f)
    {
        list = parse(&data);
        let age = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        fresh = list.is_some() && age.is_some_and(|a| (a.as_millis() as i64) < ICON_LIST_AGE_MS);
    }
    if !fresh
        && let Ok(Ok(data)) = tokio::time::timeout(Duration::from_secs(60), fetch()).await
        && let Some(got) = parse(&data)
    {
        list = Some(got);
        if let Some(f) = &file {
            write_file(f, &data);
        }
    }
    list
}
