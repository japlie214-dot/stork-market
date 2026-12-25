//! symsearch.go: the symbol search over the charts, what of it is logic.
//! Owner: markets and alerts.
//!
//! `Model::open_sym_search` and `choose` (app.go) are in app.rs.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use rb_market as market;

use crate::{
    app_lists::{FoundCache, HitGroup, SEARCH_US_DELAY_MS, SEARCH_ZH_DELAY_MS},
    model::Model,
    tabs::TabSettings,
    watchlist::{SECTIONS, WatchSection, section_of},
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilter {
    pub query: String,
    pub kind: String,
    pub exchange: String,
}

/// An exchange the search can be narrowed to, and the kinds it has.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchVenue {
    pub key: String,
    pub label: String,
    pub kinds: String,
}

/// OANDA's own sections: (key, label).
pub const OANDA_SECTIONS: [(&str, &str); 3] = [("oanda_forex", "Oanda 外汇"), ("oanda_index", "Oanda 指数"), ("oanda_commodity", "Oanda 商品")];
/// biquote's kinds, in the order the filters show them.
pub const BQ_SECTIONS: [(&str, &str); 5] = [("bq_forex", "Biquote 外汇"), ("bq_stock", "Biquote 股票"), ("bq_crypto", "Biquote 加密"), ("bq_commodity", "Biquote 商品"), ("bq_index", "Biquote 指数")];

pub const PICK_ROW_H: f32 = 80.0;
pub const PICK_ICON_W: f32 = 48.0;

#[derive(Default)]
pub struct SearchState {
    /// The search over the charts is open, was shown last frame, and whether
    /// it is adding a comparison overlay instead of switching the main symbol.
    pub open: bool,
    pub shown: bool,
    pub compare: bool,
    /// The menu of exchanges is open.
    pub ex_menu: bool,
    /// The tab the search makes once it picks a market.
    pub pend_tab: Option<TabSettings>,
    /// The tab the search was opened for, -1 for the chart itself.
    pub tab: i64,
    /// What is typed.
    pub query: String,
    /// What a key that opened the search typed, and when.
    pub seed: String,
    pub seeded: i64,
    pub idx: usize,
    pub reveal: bool,
    pub filtered: SearchFilter,
    pub visible_hits: Vec<market::Ticker>,
}

impl Model {
    /// Go's `setSearchQuery` (searchbox.go).
    pub fn set_search_query(&mut self, q: &str) {
        self.search.query = q.to_string();
    }

    /// Empties the search, as picking a market or the box's ✕ does, the
    /// symbol search's filters kept (searchbox.go).
    pub fn clear_search(&mut self) {
        (self.search.idx, self.search.reveal) = (0, false);
        self.search.filtered = SearchFilter::default();
        self.search.visible_hits.clear();
        self.set_search_query("");
    }
}

/// The section biquote's kind goes in, `None` for a kind we do not know.
pub fn bq_kind_section(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "Forex" => "bq_forex",
        "Stock" => "bq_stock",
        "Crypto" => "bq_crypto",
        "Commodity" => "bq_commodity",
        "Index" => "bq_index",
        _ => return None,
    })
}

/// The name a section shows under, in Chinese.
pub fn section_label(key: &str) -> String {
    let own = SECTIONS.iter().chain(&OANDA_SECTIONS).chain(&BQ_SECTIONS).chain(&crate::watchlist::VENUE_SECTIONS);
    own.into_iter().find(|s| s.0 == key).map_or_else(|| key.to_string(), |s| s.1.to_string())
}

/// The exchanges the search can be narrowed to: (key, label, kinds).
pub fn search_venues() -> Vec<SearchVenue> {
    const OWN: [(&str, &str, &str); 26] = [
        ("Binance", "Binance", "crypto perp"), ("Bybit", "Bybit", "crypto perp"), ("MEXC", "MEXC", "crypto perp"),
        ("Bitget", "Bitget", "crypto perp"), ("Hyperliquid", "Hyperliquid", "perp"), ("Bitstamp", "Bitstamp", "crypto perp"),
        ("Gate", "Gate", "crypto perp"), ("CME", "CME", "futures"), ("SHFE", "上期所", "futures"), ("DCE", "大商所", "futures"),
        ("CZCE", "郑商所", "futures"), ("CFFEX", "中金所", "futures"), ("GFEX", "广期所", "futures"), ("INE", "上期能源", "futures"),
        ("US", "美股", "us"), ("CBOE", "Cboe", "us"), ("SSE", "上交所", "cn"), ("SZSE", "深交所", "cn"), ("HKEX", "港交所", "hk"),
        ("KRX", "韩国交易所", "kr"), ("TSE", "东京证券交易所", "jp"), ("NSE", "印度国家证券交易所", "in"), ("BMFBOVESPA", "B3", "br"),
        ("PSX", "巴基斯坦证券交易所", "pk"), ("MOEX", "莫斯科交易所", "ru"), ("TADAWUL", "沙特交易所", "sa"),
    ];
    const DATA: [(&str, &str, &str); 4] = [("Oanda", "Oanda", "oanda"), ("Biquote", "Biquote", "bq"), ("Exness", "Exness", "exness"), ("MT5", "MT5", "mt5")];
    let v = |k: &str, l: &str, kinds: &str| SearchVenue { key: k.into(), label: l.into(), kinds: kinds.into() };
    let mut out: Vec<SearchVenue> = OWN.iter().map(|x| v(x.0, x.1, x.2)).collect();
    out.extend(market::europe_venues().iter().map(|e| v(e.prefix, e.name, e.section)));
    out.extend(DATA.iter().map(|x| v(x.0, x.1, x.2)));
    out
}

pub fn symbol_exchange(sym: &str) -> &str {
    if market::is_oanda(sym) {
        "Oanda"
    } else if market::is_exness(sym) {
        "Exness"
    } else if market::is_mt5(sym) {
        "MT5"
    } else if market::is_biquote(sym) {
        "Biquote"
    } else if let Some(ex) = market::exchange_of(sym) {
        ex.name
    } else {
        sym.split_once(':').map_or(sym, |p| p.0)
    }
}

/// The money Binance's pairs are priced in, the stablecoins first.
const QUOTE_ASSETS: [&str; 22] = ["FDUSD", "USDT", "USDC", "TUSD", "USD1", "DAI", "BTC", "ETH", "BNB", "EUR", "TRY", "BRL", "JPY", "IDR", "ARS", "MXN", "PLN", "RON", "ZAR", "UAH", "COP", "CZK"];

/// A pair's coin and its money: BTCIDR is BTC in IDR, Gate's BTC_USDT BTC in
/// USDT.
pub fn split_pair(code: &str) -> (&str, &str) {
    if let Some((b, q)) = code.split_once('_')
        && !b.is_empty()
        && !q.is_empty()
    {
        return (b, q);
    }
    QUOTE_ASSETS.iter().find_map(|q| code.strip_suffix(q).filter(|b| !b.is_empty()).map(|b| (b, *q))).unwrap_or((code, ""))
}

/// A pair's day's trading in dollars, its money priced against USDT by the
/// pairs; money with no price counts nothing.
fn dollars<'a>(pairs: &'a [market::Ticker]) -> impl Fn(&market::Ticker) -> f64 + 'a {
    let price: HashMap<&str, f64> = pairs.iter().filter(|t| !market::is_perp(&t.symbol)).map(|t| (t.symbol.as_str(), t.last)).collect();
    move |t| {
        let (_, quote) = split_pair(market::code(&t.symbol));
        if matches!(quote, "USDT" | "USDC" | "FDUSD" | "TUSD" | "USD1" | "DAI") {
            return t.quote_volume;
        }
        match (price.get(format!("{quote}USDT").as_str()), price.get(format!("USDT{quote}").as_str())) {
            (Some(&p), _) if p > 0.0 => t.quote_volume * p,
            (_, Some(&p)) if p > 0.0 => t.quote_volume / p,
            _ => 0.0,
        }
    }
}

/// The pinyin of a market's Chinese names in their initials, or spelled from a
/// syllable on, has `q` (two letters or more); with `start`, begins with it.
fn pinyin_match(py: &str, q: &str, start: bool) -> bool {
    if q.len() < 2 || py.is_empty() || !q.bytes().all(|c| c.is_ascii_uppercase()) {
        return false;
    }
    let q = q.to_lowercase();
    let syl: Vec<&str> = py.split_whitespace().collect();
    let initials: String = syl.iter().filter_map(|s| s.chars().next()).collect();
    if start {
        return initials.starts_with(&q) || syl.concat().starts_with(&q);
    }
    initials.contains(&q) || (0..syl.len()).any(|i| syl[i..].concat().starts_with(&q))
}

/// The Chinese names, their pinyin, and whether they are a followed stock's,
/// of a pair's coin or a perpetual's underlying.
// PORT-GAP: a coin the exchange itself names in Chinese has no pinyin (Go
// makes it with go-pinyin).
fn zh_names_of(base: &str, perp: bool, found: &HashMap<String, String>) -> (String, String, bool) {
    if let Some(z) = market::ZH_NAMES.get(base) {
        return (z.zh.into(), z.py.into(), false);
    }
    if market::has_han(base) {
        return (base.into(), String::new(), false);
    }
    if !perp {
        return Default::default();
    }
    let (mut names, mut py) = (String::new(), String::new());
    if let Some(p) = market::POPULAR.iter().find(|p| p.0.replace('-', "") == base) {
        (names, py) = (p.1.into(), p.2.into());
    }
    if let Some(f) = found.get(base)
        && !names.contains(f.as_str())
    {
        names = format!("{names} {f}").trim().to_string();
    }
    let stock = !names.is_empty();
    (names, py, stock)
}

struct Hit {
    t: market::Ticker,
    rank: i32,
    from: i32,
    pop: usize,
    at: i64,
    usd: f64,
    pair: String,
    ex: usize,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '/' | '-' | ' ' | '_')).collect::<String>().to_uppercase()
}

/// Finds markets of every source by name. The code itself comes first, then
/// codes starting with the query, then those holding it or a Chinese name or
/// pinyin holding it, then names starting with it, then names with another
/// word starting with it. On a par, pairs before futures before stocks; USDT
/// pairs before others, busiest first; the stocks looked up most first, then
/// the shortest codes.
pub fn search_all(query: &str, pairs: &[market::Ticker], futures: &[&market::Instrument], stocks: &[market::Instrument], found: &[market::Instrument]) -> Vec<market::Ticker> {
    let q = norm(query);
    if q.is_empty() {
        return Vec::new();
    }
    let words = query.split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase();
    let cjk = q.chars().any(|c| c >= '\u{2e80}');
    let rank_of = |code: &str| {
        let code = norm(code);
        if code == q {
            0
        } else if code.starts_with(&q) {
            1
        } else if code.contains(&q) {
            2
        } else {
            -1
        }
    };
    // A future's or a stock's: by its code, its Chinese names, its name.
    let market_rank = |x: &market::Instrument, zh: &str| -> i32 {
        let mut r = rank_of(&x.code);
        for a in zh.split_whitespace() {
            let a = a.to_uppercase();
            if a == q {
                return 0;
            }
            if (a.starts_with(&q) || (cjk && a.contains(&q))) && !(0..=1).contains(&r) {
                r = 1;
            }
        }
        if !(0..=1).contains(&r) && pinyin_match(&x.pinyin, &q, false) {
            r = 1;
        }
        if r >= 0 || x.future {
            return r;
        }
        let name = x.name.to_uppercase();
        let mut at = 0;
        while let Some(i) = name[at..].find(&words) {
            let i = i + at;
            if i == 0 {
                return 3;
            }
            if !name.as_bytes()[i - 1].is_ascii_alphanumeric() {
                return 4;
            }
            at = i + name[i..].chars().next().map_or(1, char::len_utf8);
        }
        -1
    };
    let usd = dollars(pairs);
    let pair_of = |id: &str| {
        let prefix = market::exchange_of(id).map_or("", |e| e.prefix);
        let ex = market::EXCHANGES.iter().position(|e| e.prefix == prefix).unwrap_or(0);
        (id.strip_prefix(prefix).unwrap_or(id).replace('_', ""), ex)
    };
    let mut busiest: HashMap<String, f64> = HashMap::new();
    for t in pairs {
        let e = busiest.entry(pair_of(&t.symbol).0).or_insert(0.0);
        *e = e.max(usd(t));
    }
    let found_zh: HashMap<String, String> = found.iter().filter(|x| !x.alias.is_empty()).map(|x| (x.code.replace('-', ""), x.alias.clone())).collect();
    // How well a pair's coin or a perpetual's underlying matches by its
    // Chinese names.
    let zh_rank = |base: &str, perp: bool| {
        let (names, py, stock) = zh_names_of(base, perp, &found_zh);
        let mut r = -1;
        for w in names.split_whitespace() {
            let w = w.to_uppercase();
            if w == q {
                return 0;
            }
            if cjk && w.contains(&q) {
                r = 1;
            }
        }
        if r < 0 && pinyin_match(&py, &q, true) {
            r = if q.len() < 3 { 2 } else { 1 };
        }
        if r > 0 && stock { 2 } else { r }
    };
    let mut hits = Vec::new();
    for t in pairs {
        let code = market::code(&t.symbol);
        let perp = market::is_perp(&t.symbol);
        let mut r = rank_of(code);
        let (base, _) = split_pair(code);
        let coin = base.strip_prefix("1000").filter(|b| !b.is_empty()).unwrap_or(base);
        if base == q || coin == q {
            r = 0;
        }
        let z = zh_rank(coin, perp);
        if z >= 0 && (r < 0 || z < r) {
            r = z;
        }
        if r < 0 {
            continue;
        }
        if r > 0 && !code.ends_with("USDT") {
            r += 2;
        }
        let (p, ex) = pair_of(&t.symbol);
        hits.push(Hit { t: t.clone(), rank: r, from: i32::from(perp), pop: 0, at: 0, usd: busiest.get(&p).copied().unwrap_or(0.0), pair: p, ex });
    }
    let other = |id: &str, rank: i32, from: i32, pop: usize, at: i64| Hit {
        t: market::Ticker { symbol: id.into(), ..Default::default() },
        rank,
        from,
        pop,
        at,
        usd: 0.0,
        pair: String::new(),
        ex: 0,
    };
    for (i, x) in futures.iter().enumerate() {
        let r = market_rank(x, &format!("{} {}", x.name, x.alias));
        if r >= 0 {
            // the code itself before a name's word
            let at = if rank_of(&x.code) == 0 { i as i64 - futures.len() as i64 } else { i as i64 };
            hits.push(other(&x.id, r, 2, 0, at));
        }
    }
    let mut place: HashMap<&str, usize> = HashMap::new();
    for (i, x) in found.iter().enumerate() {
        place.entry(&x.id).or_insert(i);
    }
    let mut stock = |x: &market::Instrument, zh: &str, at: Option<usize>| {
        let mut r = market_rank(x, zh);
        if r < 0 && at.is_some() {
            r = 5; // Eastmoney knows why
        }
        if r < 0 {
            return;
        }
        let pop = match (x.rank, at) {
            (0, Some(at)) => market::POPULAR.len() + 1 + at,
            (0, None) => usize::MAX,
            (rank, _) => rank,
        };
        let from = if r == 0 && (x.rank > 0 || cjk) { -1 } else { 3 };
        hits.push(other(&x.id, r, from, pop, x.code.len() as i64));
    };
    for x in stocks {
        let at = place.remove(x.id.as_str());
        let zh = match at {
            Some(i) => format!("{} {}", x.alias, found[i].alias).trim().to_string(),
            None => x.alias.clone(),
        };
        stock(x, &zh, at);
    }
    for (i, x) in found.iter().enumerate() {
        if place.get(x.id.as_str()) == Some(&i) {
            stock(x, &x.alias, Some(i));
        }
    }
    hits.sort_by(|a, b| {
        a.rank.cmp(&b.rank).then(a.from.cmp(&b.from)).then(b.usd.total_cmp(&a.usd)).then(a.pair.cmp(&b.pair)).then(a.ex.cmp(&b.ex)).then(a.pop.cmp(&b.pop)).then(a.at.cmp(&b.at)).then(a.t.symbol.cmp(&b.t.symbol))
    });
    hits.into_iter().map(|h| h.t).collect()
}

/// The markets the search finds without asking anyone.
fn local_markets() -> impl Iterator<Item = &'static market::Instrument> {
    market::FUTURES.iter().chain(market::CN_FUTURES.iter()).chain(market::FOREX.iter()).chain(market::INDICES.iter()).chain(market::EUROPE.iter())
}

/// What the search shows with nothing typed: the watchlist, the markets known
/// without asking, then the pairs busiest first.
fn browse_hits(pairs: &[market::Ticker], watch: &[String], extra: &[&[market::Instrument]]) -> Vec<market::Ticker> {
    let by: HashMap<&str, &market::Ticker> = pairs.iter().map(|p| (p.symbol.as_str(), p)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut hits = Vec::new();
    let mut add = |id: &str| {
        if seen.insert(id.to_string()) {
            hits.push(by.get(id).map_or_else(|| market::Ticker { symbol: id.into(), ..Default::default() }, |t| (*t).clone()));
        }
    };
    watch.iter().for_each(|s| add(s));
    local_markets().for_each(|x| add(&x.id));
    extra.iter().flat_map(|l| l.iter()).for_each(|x| add(&x.id));
    market::popular_only().iter().for_each(|x| add(&x.id));
    let usd = dollars(pairs);
    let mut sorted: Vec<(f64, &str)> = pairs.iter().map(|p| (usd(p), p.symbol.as_str())).collect();
    sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
    sorted.iter().for_each(|p| add(p.1));
    hits
}

/// Parts hits, best first, by section, the section of the best first. `kinds`
/// file a venue's markets under its own sections.
fn group_hits(hits: &[market::Ticker], kinds: &[&HashMap<String, String>]) -> Vec<HitGroup> {
    let mut out: Vec<HitGroup> = Vec::new();
    let mut at: BTreeMap<String, usize> = BTreeMap::new();
    for h in hits {
        let mut key = section_of(&h.symbol).to_string();
        for m in kinds {
            if let Some(k) = m.get(&h.symbol) {
                key = k.clone();
            }
        }
        let i = *at.entry(key.clone()).or_insert_with(|| {
            out.push(HitGroup { sec: WatchSection { label: section_label(&key), key: key.clone() }, hits: Vec::new() });
            out.len() - 1
        });
        out[i].hits.push(h.clone());
    }
    out
}

/// Whether `q` is a stock's code in digits, three or more.
fn code_query(q: &str) -> bool {
    q.len() >= 3 && q.bytes().all(|c| c.is_ascii_digit())
}

impl Model {
    /// What the search finds for `query`, all of it best first and by section,
    /// searched once a query.
    pub fn found_for(&mut self, query: &str) -> &FoundCache {
        let q = query.trim().to_string();
        let watch = if q.is_empty() { self.watched_symbols() } else { Vec::new() };
        let l = &self.lists;
        let f = &l.found;
        if !f.done || f.q != q || f.generation != l.search_gen || f.watch != watch {
            let pairs: Vec<market::Ticker> = [&l.all[..], &l.perps, &l.others].concat();
            let hits = if q.is_empty() {
                browse_hits(&pairs, &watch, &[&l.oanda, &l.bq, &l.exness, &l.mt5])
            } else {
                // a month of China's futures, a B3 or a European ticker
                let more: Vec<market::Instrument> = [market::cn_contract(&q), market::b3_share(&q), market::eu_share(&q).map(|mut x| {
                    x.alias = q.clone();
                    x
                })]
                .into_iter()
                .flatten()
                .collect();
                let mut futures: Vec<&market::Instrument> = Vec::new();
                for x in local_markets() {
                    futures.push(x);
                }
                futures.extend(more.iter());
                for list in [&l.oanda, &l.bq, &l.exness, &l.mt5] {
                    futures.extend(list.iter());
                }
                for d in [&l.nse, &l.psx, &l.moex, &l.saudi] {
                    futures.extend(d.list.iter().flatten());
                }
                let abroad = l.us_found.get(&q).cloned().unwrap_or_default();
                let stocks = match &l.us.list {
                    Some(us) => us.iter().cloned().chain(abroad.into_iter().filter(|x| !market::is_us_stock(&x.id))).collect(),
                    None => market::with_popular(abroad),
                };
                search_all(&q, &pairs, &futures, &stocks, l.zh_found.get(&q).map_or(&[][..], Vec::as_slice))
            };
            let groups = group_hits(&hits, &[&l.oanda_kinds, &l.bq_kinds]);
            self.lists.found = FoundCache { done: true, q, generation: self.lists.search_gen, watch, hits, groups };
        }
        &self.lists.found
    }

    /// The findings by section, narrowed to the category and exchange picked.
    pub fn search_groups(&mut self, query: &str) -> Vec<HitGroup> {
        let (kind, exchange) = (self.set.search_kind.clone(), self.set.search_exchange.clone());
        let groups = &self.found_for(query).groups;
        groups
            .iter()
            .filter(|g| kind.is_empty() || g.sec.key == kind)
            .filter_map(|g| {
                let hits: Vec<market::Ticker> = g.hits.iter().filter(|h| exchange.is_empty() || symbol_exchange(&h.symbol) == exchange).cloned().collect();
                (!hits.is_empty()).then(|| HitGroup { sec: g.sec.clone(), hits })
            })
            .collect()
    }

    /// Asks Yahoo for the US stocks and European shares `query` names, a
    /// moment after the typing stops, while Nasdaq's list is not in, or for a
    /// query nothing on the computer finds.
    pub fn search_us(&mut self, query: &str) {
        let q = query.trim().to_string();
        if q.is_empty() || self.lists.us_found.contains_key(&q) || self.lists.us_asking == q {
            return;
        }
        if self.lists.us.list.is_some() && !self.found_for(&q).hits.is_empty() {
            return;
        }
        self.lists.us_asking = q.clone();
        let (yahoo, twelve, post) = (self.yahoo.clone(), self.twelve.clone(), self.post.clone());
        self.spawn(async move {
            tokio::time::sleep(Duration::from_millis(SEARCH_US_DELAY_MS)).await;
            // typed on: that query asks
            let query = q.clone();
            post.post(move |m| {
                if m.search.query.trim() != query {
                    if m.lists.us_asking == query {
                        m.lists.us_asking.clear();
                    }
                    return;
                }
                let post = m.post.clone();
                m.spawn(async move {
                    use market::Searcher as _;
                    let ask = async {
                        let mut found = yahoo.search(&query).await;
                        if !twelve.key.is_empty()
                            && let Ok(more) = twelve.search(&query).await
                        {
                            let mut all = found.unwrap_or_default();
                            for x in more {
                                if !all.iter().any(|f| f.id == x.id) {
                                    all.push(x);
                                }
                            }
                            found = Ok(all);
                        }
                        found
                    };
                    let got = tokio::time::timeout(Duration::from_secs(20), ask).await;
                    post.post(move |m| {
                        if m.lists.us_asking == query {
                            m.lists.us_asking.clear();
                        }
                        let Ok(Ok(found)) = got else { return };
                        if m.lists.us_found.len() > 200 {
                            m.lists.us_found.clear();
                        }
                        for x in &found {
                            m.lists.us_names.insert(x.id.clone(), x.name.clone());
                        }
                        m.lists.us_found.insert(query, found);
                        m.lists.search_gen += 1;
                    });
                })
                .detach();
            });
        })
        .detach();
    }

    /// Asks Eastmoney's search for the stocks a query in Chinese or in digits
    /// names, a moment after the typing stops.
    pub fn search_zh(&mut self, query: &str) {
        let q = query.trim().to_string();
        if (!market::has_han(&q) && !code_query(&q)) || self.lists.zh_found.contains_key(&q) || self.lists.zh_asking == q {
            return;
        }
        self.lists.zh_asking = q.clone();
        let (east, post) = (self.east.clone(), self.post.clone());
        self.spawn(async move {
            tokio::time::sleep(Duration::from_millis(SEARCH_ZH_DELAY_MS)).await;
            let query = q.clone();
            post.post(move |m| {
                if m.search.query.trim() != query {
                    if m.lists.zh_asking == query {
                        m.lists.zh_asking.clear();
                    }
                    return;
                }
                let post = m.post.clone();
                m.spawn(async move {
                    let got = tokio::time::timeout(Duration::from_secs(10), east.suggest(&query, 30)).await;
                    post.post(move |m| {
                        if m.lists.zh_asking == query {
                            m.lists.zh_asking.clear();
                        }
                        let Ok(Ok(got)) = got else { return };
                        if m.lists.zh_found.len() > 200 {
                            m.lists.zh_found.clear();
                        }
                        let found = market::found(&got);
                        for x in found.iter().filter(|x| !x.alias.is_empty()) {
                            m.lists.zh_names.insert(x.id.clone(), x.alias.clone());
                        }
                        m.lists.zh_found.insert(query, found);
                        m.lists.search_gen += 1;
                    });
                })
                .detach();
            });
        })
        .detach();
    }
}
