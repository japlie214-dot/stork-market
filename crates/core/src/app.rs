//! app.go: opening and feeding the charts, the watchlist's quotes, saving, and
//! what the window calls a market.

use std::{
    collections::HashMap,
    sync::Arc,
    time::Duration,
};

use parking_lot::Mutex;
use rb_lang::{t, tf};
use rb_market as market;
use rb_market::Bar;
use tokio::{sync::Notify, time::sleep};

use crate::{
    cell::{CONNECTING, CellId, DRAG_NONE, LIVE, RECONNECTING, new_page},
    chart::{self, Prices, View},
    intraday_period::{INTRADAY_KEY, intraday_feed_of, intraday_of},
    kline_cache::KlineCacheKey,
    layout::{index_at, time_at},
    model::Model,
    post::Post,
    replay::ReplayState,
    settings::{Settings, save_settings},
    spawn::Task,
    style::Zone,
};

pub const FIRST_PAGE_BARS: usize = 300;
pub const FULL_PAGE_BARS: usize = 1000;
/// Between the hidden tabs' charts asking for their bars.
pub const HIDDEN_TAB_DELAY: Duration = Duration::from_millis(150);
const FOLLOW_FLUSH_DELAY: Duration = Duration::from_millis(crate::app_lists::FOLLOW_FLUSH_DELAY_MS);
const MAX_PAUSE: Duration = Duration::from_secs(30);

/// Loads and follows one market and interval for every subscriber.
pub struct SharedFeed {
    pub id: u64,
    pub key: String,
    pub revision: u64,
    pub cache_group: u64,
    /// The bars shown are the cache's, the live ones still to come.
    pub preview: bool,
    pub cells: Vec<CellId>,
    /// The first page, stream and funding; dropped with the feed.
    pub tasks: Vec<Task>,
}

/// Runs `record` on the model and repaints the charts it is for: those of
/// `owner`, or with none those of `sym`, in hidden tabs too (Go's `postStream`).
pub(crate) fn post_stream(post: &Post, sym: &str, owner: Option<CellId>, record: impl FnOnce(&mut Model) + Send + 'static) {
    let sym = sym.to_string();
    post.post_model(move |m| {
        record(m);
        let mut visible = false;
        for c in m.cells_mut() {
            if c.built && (owner == Some(c.id) || owner.is_none() && c.symbol == sym) {
                c.repaint_data();
                visible = true;
            }
        }
        if visible {
            m.publish_ui();
        }
    });
}

/// The feed's life: the first page (the cache's first, if it has one), then the
/// stream, with the latest page fetched again after every break.
async fn run_feed(post: Post, id: u64, feed: Arc<dyn market::Feed>, sym: String, iv: String) {
    let mut previewed = false;
    let got = {
        let mut preview = |cached: Vec<Bar>| {
            previewed = true;
            post_stream(&post, &sym, None, move |m| m.show_preview(id, cached));
        };
        feed.initial_klines(&sym, &iv, FIRST_PAGE_BARS, &mut preview).await
    };
    let mut have = got.as_ref().is_ok_and(|b| !b.is_empty());
    let failed = got.is_err();
    {
        let (s, v) = (sym.clone(), iv.clone());
        post_stream(&post, &sym, None, move |m| m.first_page(id, got, previewed, &s, &v));
    }
    if failed && !previewed {
        return;
    }
    let mut wait = Duration::from_secs(1);
    while previewed && !have {
        sleep(wait).await;
        wait = (wait * 2).min(MAX_PAUSE);
        if let Ok(bars) = feed.initial_klines(&sym, &iv, FIRST_PAGE_BARS, &mut |_| {}).await
            && !bars.is_empty()
        {
            have = true;
            let (s, v) = (sym.clone(), iv.clone());
            post_stream(&post, &sym, None, move |m| m.refresh_preview(id, &bars, &s, &v));
        }
    }
    let mut pause = Duration::from_secs(1);
    loop {
        let mut heard = false;
        let ended = {
            let mut on_bar = |bar: Bar, closed: bool, _: i64| {
                heard = true;
                let (s, v) = (sym.clone(), iv.clone());
                post_stream(&post, &sym, None, move |m| m.live_bar(id, bar, closed, &s, &v));
            };
            feed.stream(&sym, &iv, &mut on_bar).await
        };
        drop(ended); // a stream only ends with an error: it is followed again
        if heard {
            pause = Duration::from_secs(1);
        }
        post_stream(&post, &sym, None, move |m| {
            m.each(id, |m| {
                if let Some(c) = m.c_mut() {
                    c.stream = RECONNECTING;
                }
            })
        });
        sleep(pause).await;
        pause = (pause * 2).min(MAX_PAUSE);
        if let Ok(bars) = feed.initial_klines(&sym, &iv, FULL_PAGE_BARS, &mut |_| {}).await
            && !bars.is_empty()
        {
            post_stream(&post, &sym, None, move |m| m.receive_bars(id, &bars, true));
        }
    }
}

async fn follow_funding(post: Post, id: u64, feed: Arc<dyn market::Feed>, sym: String) {
    let Some(perp) = feed.funder() else { return };
    // How many hours apart it settles, where the exchange tells it.
    let hours = perp.funding_hours(&sym).await.unwrap_or(0.0);
    loop {
        if let Ok(mut got) = perp.funding(&sym).await {
            got.hours = hours;
            let s = sym.clone();
            post_stream(&post, &sym, None, move |m| {
                m.each(id, |m| {
                    if let Some(c) = m.c_mut() {
                        c.funding = got.clone();
                        c.funding_of = s.clone();
                    }
                })
            });
        }
        sleep(Duration::from_secs(30)).await;
    }
}

/// Follows the quotes of `list`, gathered for half a second at a time; `seq`
/// drops what an earlier watch still has on its way.
async fn follow(post: Post, seq: u64, feed: Arc<dyn market::Feed>, list: Vec<String>) {
    let pending: Arc<Mutex<HashMap<String, market::Ticker>>> = Arc::default();
    let some = Notify::new();
    let flush = async {
        loop {
            some.notified().await;
            sleep(FOLLOW_FLUSH_DELAY).await;
            let batch = std::mem::take(&mut *pending.lock());
            if !batch.is_empty() {
                post.post(move |m| m.quotes_came(seq, batch));
            }
        }
    };
    let watch = async {
        let mut pause = Duration::from_secs(1);
        loop {
            let mut heard = false;
            let mut on_ticker = |q: market::Ticker| {
                heard = true;
                let mut p = pending.lock();
                if p.is_empty() {
                    some.notify_one();
                }
                p.insert(q.symbol.clone(), q);
            };
            let _ = feed.watch(&list, &mut on_ticker).await;
            if heard {
                pause = Duration::from_secs(1);
            }
            sleep(pause).await;
            pause = (pause * 2).min(MAX_PAUSE);
        }
    };
    tokio::join!(flush, watch);
}

/// `names` by the feed each comes from, the exchanges first and in order.
pub fn by_feed(names: &[String]) -> Vec<Vec<String>> {
    fn source(n: &str) -> String {
        let listed = [
            (market::is_yahoo(n), "yahoo"),
            (market::is_eastmoney(n), "east"),
            (market::is_cn_future(n), "cnfuture"),
            (market::is_oanda(n), "oanda"),
            (market::is_biquote(n), "biquote"),
            (market::is_exness(n), "exness"),
            (market::is_mt5(n), "mt5"),
            (market::is_psx(n), "psx"),
            (market::is_moex(n), "moex"),
            (market::is_tadawul(n), "tadawul"),
        ];
        if let Some(&(_, s)) = listed.iter().find(|x| x.0) {
            return s.into();
        }
        let name = market::exchange_of(n).map_or("", |ex| ex.name);
        if market::is_perp(n) { format!("{name}.P") } else { name.into() }
    }
    let mut by: HashMap<String, Vec<String>> = HashMap::new();
    for n in names {
        by.entry(source(n)).or_default().push(n.clone());
    }
    let order = market::EXCHANGES
        .iter()
        .flat_map(|ex| [ex.name.to_string(), format!("{}.P", ex.name)])
        .chain(["yahoo", "east", "cnfuture", "oanda", "biquote", "exness", "mt5", "psx", "moex", "tadawul"].map(String::from));
    order.filter_map(|s| by.remove(&s)).collect()
}

/// Whether `key` is a bar size in seconds.
pub fn seconds_key(key: &str) -> bool {
    market::parse_interval(key).is_some_and(|m| m.unit == 's')
}

/// Fixes `sc`, unless set by hand already, at `shown`, the prices on screen;
/// false before a frame has shown any.
pub fn hold_prices(sc: &mut Prices, shown: Prices) -> bool {
    if !sc.manual {
        if shown.hi <= shown.lo {
            return false;
        }
        *sc = Prices { manual: true, lo: shown.lo, hi: shown.hi };
    }
    true
}

/// The first `n` characters of `s`, and … if it had more.
pub fn shorten(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into(),
    }
}

/// What an error says to the user: the ones OpenBar words itself in the
/// language shown.
pub fn err_text(err: &anyhow::Error) -> String {
    if market::is_throttled(err) {
        return t(market::ERR_THROTTLED);
    }
    for e in err.chain() {
        if let Some(e) = e.downcast_ref::<market::EastmoneyResting>() {
            return t(&e.0);
        }
        if let Some(e) = e.downcast_ref::<market::TqError>() {
            return t(&e.to_string());
        }
        if let Some(e) = e.downcast_ref::<market::TwelveError>() {
            return t(&e.to_string());
        }
    }
    err.to_string()
}

/// "/USDT" after a pair's base, nothing for a market with no quote.
pub fn suffix(quote: &str) -> String {
    if quote.is_empty() { String::new() } else { format!("/{quote}") }
}

/// The names the terminal's and the account's own markets go by.
pub fn exchange_tag(sym: &str) -> &'static str {
    if market::is_oanda(sym) {
        "Oanda"
    } else if market::is_exness(sym) {
        "Exness"
    } else if market::is_mt5(sym) {
        "MT5"
    } else if market::is_biquote(sym) {
        "Biquote"
    } else {
        market::exchange_of(sym).filter(|ex| !ex.prefix.is_empty()).map_or("", |ex| ex.name)
    }
}

/// A perpetual's base without the multiplier some exchanges put before it.
fn icon_coin(base: &str) -> &str {
    ["1000000", "10000", "1000", "1M"]
        .iter()
        .find_map(|p| base.strip_prefix(p).filter(|c| c.starts_with(|ch: char| ch.is_ascii_uppercase())))
        .unwrap_or(base)
}

/// Whose delayed prices these are.
pub fn late_what(sym: &str) -> String {
    let in_ = market::instrument_of(sym).unwrap_or_default();
    if in_.future {
        t("CME 期货")
    } else if in_.index {
        tf!("%s 指数", t(&in_.venue))
    } else {
        tf!("%s股票", t(&in_.venue))
    }
}

pub fn has_volume(sym: &str) -> bool {
    !market::instrument_of(sym).is_some_and(|i| i.fx)
}

/// The session whose start begins a market's day.
pub fn day_session(sym: &str) -> Option<market::Instrument> {
    market::instrument_of(sym).or_else(|| market::spot_session(sym))
}

fn midnights(zone: Zone) -> Box<dyn Fn(i64) -> i64 + Send> {
    Box::new(move |ms| zone.ms(zone.at(ms).date().and_time(chrono::NaiveTime::MIN)))
}

impl Model {
    /// Starts what a window needs: the charts, the watchlist, the lists.
    pub fn start(&mut self) {
        self.start_kline_cache();
        let refresh = self.load_symbol_info_cache();
        if !refresh.is_empty() {
            let work = self.lookup_work(refresh);
            self.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(60), work).await;
            })
            .detach();
        }
        self.opening = true;
        self.open_tab(self.tab_index());
        self.opening = false;
        self.open_hidden_tabs();
        self.watch_quotes();
        self.load_all();
        self.load_perps();
        self.load_exchanges();
        self.load_stocks();
        self.load_oanda();
        self.load_biquote();
        self.load_exness();
        self.load_icons(false);
        self.sync_clock();
        self.watch_scripts();
        self.watch_sync();
        // PORT-GAP: resumeRealTradingProtection sends orders, which RustBar
        // must have no way to do for now.
        if self.set.local_api {
            self.sync_local_api();
        }
    }

    fn open_tab(&mut self, i: usize) {
        let Some(tab) = self.tabs.get(i) else { return };
        let ids: Vec<CellId> = tab
            .cells
            .iter()
            .take(crate::layout::layout_cells(&tab.settings.layout))
            .filter(|c| !c.symbol.is_empty()) // a blank tab, its market not chosen yet
            .map(|c| c.id)
            .collect();
        for id in ids {
            self.open_cell(id);
        }
    }

    /// The other tabs' charts ask for their bars after the ones on screen.
    fn open_hidden_tabs(&mut self) {
        let shown = self.tab_index();
        let pending: Vec<CellId> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != shown)
            .flat_map(|(_, t)| t.cells.iter().take(crate::layout::layout_cells(&t.settings.layout)))
            .filter(|c| !c.symbol.is_empty() && c.share.is_none())
            .map(|c| c.id)
            .collect();
        for (i, id) in pending.into_iter().enumerate() {
            let post = self.post();
            self.spawn(async move {
                sleep(HIDDEN_TAB_DELAY * (i as u32 + 1)).await;
                post.post(move |m| {
                    if m.cell(id).is_some_and(|c| c.share.is_none() && !c.symbol.is_empty()) {
                        m.open_cell(id); // unless the user got here first
                    }
                });
            })
            .detach();
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_kline_cache = Task::none();
        self.collecting = Task::none();
        for id in self.all_cell_ids() {
            self.on(id, Model::park);
        }
        self.books.feeds.clear();
        self.liqs.feeds.clear();
        self.stop_watch.clear();
        self.watch_seq += 1;
        self.close_screener();
        self.close_rupiah();
        self.stop_order_book();
        self.stop_gex();
        self.stop_local_api();
        self.stop_trading();
        self.shutdown_real_trading();
    }

    pub fn refresh_quote_context(&mut self) {
        let sym = self.active_cell().symbol.clone();
        let mut syms = self.watched_symbols();
        syms.push(sym.clone());
        syms.extend(self.tab_symbols());
        let day = self.day_start(self.now());
        self.day_opens.retain(|_, o| o.day == day);
        self.ask_day_opens(&syms);
        self.ask_extended(&sym);
        self.ask_watch_ext();
        const EXT_LIMIT: usize = 128;
        if self.ext.len() > EXT_LIMIT {
            let mut keep: std::collections::HashSet<String> = syms.into_iter().collect();
            keep.extend(self.all_cells().map(|c| c.symbol.clone()));
            self.ext.retain(|s, _| keep.contains(s));
        }
    }

    /// Keeps the settings, and tells what follows them that they changed.
    pub fn save(&mut self) {
        self.sync_kline_policy();
        self.sync_indicator_alerts();
        if self.windowed {
            self.refresh_quote_context();
            self.on(self.active_id(), Model::strategy_signal_hook);
            self.sync_books();
            self.sync_liqs();
            let built: Vec<CellId> = self.cells().iter().filter(|c| c.built).map(|c| c.id).collect();
            for id in built {
                self.on(id, |m| {
                    m.sync_chart();
                    if let Some(c) = m.c_mut() {
                        c.legend_revision += 1;
                        c.repaint_data();
                    }
                });
            }
        }
        self.refresh_watch();
        let current = self.current();
        match save_settings(&self.file, &current, self.vault.as_deref()) {
            Err(e) => {
                self.save_err = e.to_string();
                if !self.save_retry {
                    self.save_retry = true;
                    let post = self.post();
                    self.spawn(async move {
                        sleep(Duration::from_secs(5)).await;
                        post.post(|m| {
                            m.save_retry = false;
                            if !m.save_err.is_empty() {
                                m.save();
                            }
                        });
                    })
                    .detach();
                }
            }
            Ok(()) => {
                self.save_err.clear();
                self.push_soon();
            }
        }
        self.publish_ui();
    }

    /// The settings as the file should keep them now: what a dialog is still
    /// trying out is left as it was.
    pub fn current(&mut self) -> Settings {
        if self.opening {
            return self.set.clone();
        }
        self.set.charts = self.cells().iter().map(crate::cell::Cell::saved).collect();
        self.set.active = self.active as i64;
        self.capture_tab();
        self.capture_auto_runs();
        self.remember_real_stops();
        self.remember_real_size();
        let mut s = self.set.clone();
        let d = &self.settings_dialog;
        if d.editing {
            s.chart = d.before.clone();
            s.ashare_source = d.ashare_before;
            s.ai_scripts = d.ai_scripts_before;
        }
        let tab = self.tab_index();
        if self.ind.editing
            && let Some(ind) = s.charts.get_mut(s.active as usize).and_then(|c| c.indicators.iter_mut().find(|i| i.id == self.ind.edit))
        {
            *ind = self.ind.before.clone();
            if let Some(t) = s.tabs.get_mut(tab) {
                t.charts = s.charts.clone();
            }
        }
        if self.draw.draw_editing {
            s.drawings.insert(self.active_cell().symbol.clone(), self.draw.draw_before.clone());
        }
        s
    }

    /// Shows `sym` in bars of `iv` on the cell, from a feed another cell has
    /// for them or one of its own.
    pub fn open(&mut self, sym: &str, iv: &str) {
        let mut iv = iv;
        if seconds_key(iv) && !self.has_seconds(sym) {
            iv = "1m"; // a market without seconds' bars shows minutes'
        }
        self.park();
        let Some(c) = self.c_mut() else { return };
        if sym != c.symbol {
            // undo stays with the market it was done on
            c.draw.undo.clear();
            c.draw.redo.clear();
            c.draw.last_edit.clear();
        }
        // A replay is of the market it cut, kept to another bar size of it.
        let carried = sym == c.symbol && iv != c.interval && c.replay.active && c.replay.lead.is_none();
        let replay = if carried { self.carried_replay(iv) } else { ReplayState::default() };
        let home = self.home();
        let hold = self.set.chart.hold_scale;
        let Some(c) = self.c_mut() else { return };
        c.symbol = sym.into();
        c.interval = iv.into();
        c.bars = Default::default();
        (c.loading, c.older, c.at_start, c.stream, c.drag) = (true, false, false, CONNECTING, DRAG_NONE);
        c.err.clear();
        c.replay = replay;
        c.ruler = Default::default();
        c.glide = Default::default();
        // Held, the axis is fixed with no range yet: the first frame with bars gives it.
        c.scale = Prices { manual: hold, ..Default::default() };
        c.pane_views.clear();
        c.draw.sel = 0;
        c.draw.creating = None;
        c.older_failed = 0;
        c.reset_pine_history();
        c.pending_fit.clear();
        c.pending_span = None;
        c.goto_at = 0;
        c.view.offset = home;
        let compares = c.compares.len();
        c.compares.retain(|cs| cs.symbol != sym);
        if compares > 0 && c.compares.is_empty() {
            self.restore_compare_scale();
        }
        if !self.opening {
            // starting up: the settings on disk are already this
            self.save();
        }
        self.load_compares();
        if self.cur == self.active_id() {
            self.sync_order_book();
            self.sync_gex();
        }
        self.subscribe(sym, iv);
        // A replay of the market left, or come to, is followed or let go of.
        self.sync_replays();
    }

    /// Where the kept bars of `sym` in `iv` are, if this computer keeps any.
    fn cache_of(&self, sym: &str, iv: &str) -> Option<(KlineCacheKey, std::path::PathBuf)> {
        let dir = self.icons.dir.as_ref()?;
        let (source, kind, profile) = self.kline_profile(sym);
        let key = KlineCacheKey { source, market: kind, symbol: sym.into(), interval: intraday_of(iv).into(), profile };
        Some((key, dir.join("klines")))
    }

    fn subscribe(&mut self, sym: &str, iv: &str) {
        let key = self.feed_key(sym, iv);
        let mut deleted = false;
        let mut cache_group = 0;
        if let Some((cache_key, root)) = self.cache_of(sym, iv) {
            deleted = self.klines.was_cached(&cache_key, &root) && !self.klines.has(&cache_key, &root);
            cache_group = self.klines.ticket(&cache_key.group()).group;
            if self.feed_keys.get(&key).and_then(|id| self.feeds.get(id)).is_some_and(|f| f.cache_group != cache_group) {
                deleted = true;
            }
        }
        if !deleted && self.join_feed(&key) {
            let preview = self.c().and_then(|c| c.share).and_then(|id| self.feeds.get(&id)).is_some_and(|f| f.preview);
            if let Some(c) = self.c_mut()
                && preview
                && c.replay.restoring()
            {
                // cut once the live bars come, as for its own feed
                c.bars = Default::default();
                c.loading = true;
            } else {
                self.resume_replay();
            }
            return;
        }
        self.feed_seq += 1;
        let id = self.feed_seq;
        let cur = self.cur;
        let feed = self.bar_feed(sym);
        let mut tasks = Vec::new();
        if !self.infos.contains_key(sym) {
            tasks.push(self.lookup(vec![sym.to_string()]));
        }
        tasks.push(self.spawn(run_feed(self.post(), id, feed, sym.into(), iv.into())));
        if market::is_perp(sym) {
            let funder = self.bar_feed_of(sym);
            if funder.funder().is_some() {
                tasks.push(self.spawn(follow_funding(self.post(), id, funder, sym.into())));
            }
        }
        self.feeds.insert(id, SharedFeed { id, key: key.clone(), revision: 0, cache_group, preview: false, cells: vec![cur], tasks });
        self.feed_keys.insert(key, id);
        if let Some(c) = self.c_mut() {
            c.share = Some(id);
        }
    }

    /// Stops what the cell's chart asked for, and its feed feeding it.
    pub fn park(&mut self) {
        self.stop_compares();
        self.stop_liq_map();
        self.stop_derivs();
        let Some(c) = self.c_mut() else { return };
        c.r#gen += 1; // Discard callbacks already posted by the old subscriptions.
        c.tasks.clear();
        c.older_task = Task::none();
        c.sp = None;
        if let Some(mut fp) = c.fp.take() {
            self.save_footprint(&mut fp);
        }
        self.leave_feed();
    }

    /// Tells feeds apart: the market, the interval and, for a CME future,
    /// whether in the regular hours only; and Twelve Data's from the free
    /// source's.
    pub fn feed_key(&self, sym: &str, iv: &str) -> String {
        let mut key = format!("{sym} {iv}");
        if sym.starts_with("CME:") && self.set.futures_rth {
            key += " rth";
        }
        if market::is_us_stock(sym) && self.set.stocks_eth {
            key += " eth";
        }
        if market::is_eastmoney(sym) {
            match self.price_adjustment(sym, iv) {
                market::PriceAdjustment::None => key += " raw",
                market::PriceAdjustment::Backward => key += " hfq",
                _ => {}
            }
        }
        if market::is_a_share(sym) && self.east.a_share_source != market::AShareSource::Auto {
            key = key + " " + self.east.a_share_source.as_str();
        }
        if self.twelve_serves(sym) {
            key += " twelve";
        }
        key
    }

    /// Runs `f` on each cell feed `id` brings bars to, as answers for it come.
    pub fn each(&mut self, id: u64, mut f: impl FnMut(&mut Model)) {
        let Some(feed) = self.feeds.get(&id) else { return };
        for cell in feed.cells.clone() {
            self.on(cell, &mut f);
        }
    }

    /// Stops the cell's feed feeding it, and the feed itself when no other cell
    /// takes it.
    pub fn leave_feed(&mut self) {
        let cur = self.cur;
        let Some(c) = self.c_mut() else { return };
        let Some(id) = c.share.take() else { return };
        c.feed_page = None;
        let Some(f) = self.feeds.get_mut(&id) else { return };
        f.cells.retain(|&x| x != cur);
        if f.cells.is_empty()
            && let Some(f) = self.feeds.remove(&id)
            && self.feed_keys.get(&f.key) == Some(&id)
        {
            self.feed_keys.remove(&f.key);
        }
    }

    /// Has the cell take the bars another already has from a feed for its market
    /// and interval, and what comes after; false when there is no such feed.
    pub fn join_feed(&mut self, key: &str) -> bool {
        let Some(&id) = self.feed_keys.get(key) else { return false };
        let cur = self.cur;
        let Some(f) = self.feeds.get_mut(&id) else { return false };
        f.cells.push(cur);
        let peers = f.cells.clone();
        let had = peers.iter().filter(|&&p| p != cur).filter_map(|&p| self.cell(p)).find(|p| !p.loading).map(|p| {
            let page = p.feed_page.clone();
            let bars = page.as_ref().map_or_else(|| p.live().clone(), |pg| pg.lock().bars.clone());
            (page, bars, p.at_start, p.err.clone(), p.stream, p.funding.clone(), p.funding_of.clone())
        });
        if let Some(c) = self.c_mut() {
            c.share = Some(id);
            if let Some((page, bars, at_start, err, stream, funding, funding_of)) = had {
                (c.feed_page, c.bars, c.at_start, c.err) = (page, bars, at_start, err);
                (c.stream, c.funding, c.funding_of, c.loading) = (stream, funding, funding_of, false);
            }
        }
        true
    }

    /// The cache's bars, shown while the feed fetches.
    fn show_preview(&mut self, id: u64, cached: Vec<Bar>) {
        let Some(f) = self.feeds.get_mut(&id) else { return };
        f.preview = true;
        let at_start = cached.len() < FIRST_PAGE_BARS;
        let bars = Arc::new(cached);
        let page = new_page(bars.clone());
        self.each(id, |m| {
            let Some(c) = m.c_mut() else { return };
            c.feed_page = Some(page.clone());
            if c.replay.restoring() {
                return; // its cut waits for the live bars: the cached go past it
            }
            (c.bars, c.loading, c.at_start) = (bars.clone(), false, at_start);
            m.history_changed();
        });
    }

    fn first_page(&mut self, id: u64, got: anyhow::Result<Vec<Bar>>, previewed: bool, sym: &str, iv: &str) {
        if previewed && got.is_err() {
            self.each(id, |m| {
                if let Some(c) = m.c_mut() {
                    c.stream = RECONNECTING;
                }
            });
            return;
        }
        // A feed that failed is not joined: the next to open it asks again.
        if got.is_err()
            && let Some(f) = self.feeds.get(&id)
            && self.feed_keys.get(&f.key) == Some(&id)
        {
            self.feed_keys.remove(&f.key);
        }
        if previewed {
            if let Ok(bars) = got {
                self.refresh_preview(id, &bars, sym, iv);
            }
            return;
        }
        match got {
            Err(e) => {
                let text = shorten(&err_text(&e), 160);
                self.each(id, |m| {
                    if let Some(c) = m.c_mut() {
                        c.loading = false;
                        c.err = text.clone();
                    }
                });
            }
            Ok(bars) => {
                let at_start = bars.len() < FIRST_PAGE_BARS;
                let bars = Arc::new(bars);
                let page = new_page(bars.clone());
                self.each(id, |m| {
                    let Some(c) = m.c_mut() else { return };
                    c.loading = false;
                    (c.feed_page, c.bars, c.at_start) = (Some(page.clone()), bars.clone(), at_start);
                    m.resume_replay();
                    m.history_changed();
                    if m.cur == m.active_id() {
                        m.strategy_signal_hook();
                    }
                });
                self.seed_indicator_alerts(sym, iv, &bars);
            }
        }
    }

    /// The live page in place of the cache's.
    fn refresh_preview(&mut self, id: u64, bars: &[Bar], sym: &str, iv: &str) {
        if bars.is_empty() {
            return;
        }
        self.each(id, |m| {
            if let Some(page) = m.c().and_then(|c| c.feed_page.clone()) {
                let mut p = page.lock();
                if crate::kline_cache::revised_klines(&p.bars, bars) {
                    p.bars = Default::default(); // the cached are of another adjustment
                }
            }
        });
        self.receive_bars(id, bars, true);
        let Some(f) = self.feeds.get_mut(&id) else { return };
        f.preview = false;
        self.each(id, |m| {
            if let Some(c) = m.c_mut() {
                c.err.clear();
                c.loading = false;
            }
            m.history_changed();
            if m.cur == m.active_id() {
                m.resync_signal_time();
            }
        });
        self.resync_auto_runs(id);
        self.seed_indicator_alerts(sym, iv, bars);
    }

    fn live_bar(&mut self, id: u64, bar: Bar, closed: bool, sym: &str, iv: &str) {
        self.receive_bars(id, &[bar], false);
        let mut live = None;
        self.each(id, |m| {
            let Some(c) = m.c_mut() else { return };
            c.stream = LIVE;
            if m.cur == m.active_id() {
                m.strategy_signal_hook();
            }
            let Some(bars) = m.c().map(|c| c.live().clone()) else { return };
            // The watchlist's quote keeps up with the chart's newest bar.
            if m.quotes.contains_key(sym) && bars.last().is_some_and(|b| b.t == bar.t) && m.fresher_than_quote(&bar) {
                if let Some(q) = m.quotes.get_mut(sym) {
                    q.last = bar.c;
                }
                m.refresh_watch();
            }
            live = Some(bars);
        });
        if self.bar_prices_are_quotes(sym, iv) {
            self.on_price(sym, bar.c);
        }
        if let Some(bars) = live.filter(|b| !b.is_empty()) {
            self.check_indicator_alerts(sym, iv, &bars, closed);
        }
    }

    /// Bars from feed `id`: live ones, or with `refetch` a page fetched again.
    /// The shared page merges them once, whoever shows it.
    pub fn receive_bars(&mut self, id: u64, got: &[Bar], refetch: bool) {
        if got.is_empty() {
            return;
        }
        let Some(f) = self.feeds.get_mut(&id) else { return };
        f.revision += 1;
        let (revision, cells) = (f.revision, f.cells.clone());
        let page_size = if f.preview { FIRST_PAGE_BARS } else { FULL_PAGE_BARS };
        let renko = self.set.chart.kind == "renko";
        // How many bricks each scrolled renko chart had.
        let mut bricks: HashMap<CellId, usize> = HashMap::new();
        if renko {
            for &cell in &cells {
                if self.cell(cell).is_some_and(|c| c.view.offset < 0.0 && !c.replay.active && (c.feed_page.is_some() || refetch)) {
                    let n = self.on(cell, |m| m.display_bars().0.len()).unwrap_or(0);
                    bricks.insert(cell, n);
                }
            }
        }
        let mut reset = false;
        for cell in cells {
            self.on(cell, |m| {
                let home = m.home();
                let Some(c) = m.c_mut() else { return };
                if c.feed_page.is_none() && !refetch {
                    m.add_bars(got);
                } else {
                    let live = c.live().clone();
                    let page = c.feed_page.get_or_insert_with(|| new_page(live)).clone();
                    let (bars, added, replaced) = {
                        let mut p = page.lock();
                        p.update(revision, got, refetch);
                        (p.bars.clone(), p.added, p.reset)
                    };
                    if replaced && c.replay.restoring() {
                        // a timeframe switched to in a replay
                        c.replay.full = bars;
                        c.at_start = got.len() < page_size;
                        m.restore_replay();
                    } else if replaced {
                        reset |= c.replay.active;
                        c.replay = Default::default();
                        c.glide = Default::default();
                        (c.bars, c.at_start, c.view.offset) = (bars, got.len() < page_size, home);
                    } else if c.replay.active {
                        c.replay.full = bars;
                        m.restore_replay();
                    } else {
                        c.bars = bars;
                        m.scroll_after_merge(added, bricks.get(&cell).copied().unwrap_or(0));
                    }
                }
                let hidden = !m.cells().iter().any(|c| c.id == cell);
                if renko
                    && hidden
                    && let Some(c) = m.c_mut()
                    && c.view.offset < 0.0
                {
                    c.disp_cache = Default::default();
                }
            });
        }
        if reset {
            // a replay ended by the refetch: the charts following it, or one
            // that followed, sync again
            self.sync_replays();
        }
    }

    /// Merges `got` into a history of the cell's own.
    fn add_bars(&mut self, got: &[Bar]) {
        let renko = self.set.chart.kind == "renko";
        let Some(c) = self.c_mut() else { return };
        if c.replay.active {
            chart::merge(Arc::make_mut(&mut c.replay.full), got);
            self.restore_replay();
            return;
        }
        let scrolled = c.view.offset < 0.0 && renko;
        let before = if scrolled { self.display_bars().0.len() } else { 0 };
        let Some(c) = self.c_mut() else { return };
        let added = chart::merge(Arc::make_mut(&mut c.bars), got);
        self.scroll_after_merge(added, before);
    }

    /// A chart looking back stays on the bars it shows as new ones come.
    fn scroll_after_merge(&mut self, added: usize, before: usize) {
        if !self.c().is_some_and(|c| c.view.offset < 0.0) {
            return;
        }
        let added = if self.set.chart.kind != "renko" {
            added as f32
        } else if before > 0 {
            self.display_bars().0.len() as f32 - before as f32
        } else {
            0.0
        };
        if let Some(c) = self.c_mut() {
            c.view.offset -= added;
        }
    }

    pub fn manual_scale(&mut self) -> bool {
        self.c_mut().is_some_and(|c| {
            let shown = c.shown;
            hold_prices(&mut c.scale, shown)
        })
    }

    /// Asks for a page further back when the chart comes near its first bar.
    pub fn load_older(&mut self) {
        if !self.c().is_some_and(|c| c.replay.active) {
            self.load_older_compares();
        }
        let n = self.display_bars().0.len();
        let now = self.now();
        let Some(c) = self.c() else { return };
        if n == 0
            || c.replay.active
            || c.loading
            || c.older
            || c.at_start
            || c.plot_w <= 0.0
            || c.bars.is_empty()
            || (c.older_failed != 0 && now - c.older_failed < 5_000)
        {
            return;
        }
        let (mut v, plot_w) = (c.view, c.plot_w);
        let (cell, generation, sym, iv, end) = (c.id, c.r#gen, c.symbol.clone(), c.interval.clone(), c.bars[0].t - 1);
        self.clamp_view(&mut v, plot_w, n);
        if v.span(plot_w, n).0 > 200 {
            return;
        }
        let feed = self.bar_feed(&sym);
        let post = self.post();
        let task = self.spawn(async move {
            let got = feed.klines(&sym, &iv, end, FULL_PAGE_BARS).await;
            post_stream(&post, &sym, Some(cell), move |m| {
                if m.cell(cell).is_none_or(|c| c.r#gen != generation) {
                    return;
                }
                m.on(cell, |m| {
                    if m.c().is_some_and(|c| c.bars.first().is_none_or(|b| b.t != end + 1)) {
                        if let Some(c) = m.c_mut() {
                            c.older = false;
                        }
                        m.history_changed();
                        return;
                    }
                    m.older_came(got);
                });
            });
        });
        if let Some(c) = self.c_mut() {
            c.older = true;
            c.older_task = task;
        }
    }

    /// The page asked for behind the cell's first bar.
    pub fn older_came(&mut self, got: anyhow::Result<Vec<Bar>>) {
        let ok = got.is_ok();
        self.put_older(got);
        if ok {
            self.history_changed();
        }
    }

    fn put_older(&mut self, got: anyhow::Result<Vec<Bar>>) {
        let now = self.now();
        let renko = self.set.chart.kind == "renko";
        let Some(c) = self.c_mut() else { return };
        c.older = false;
        if c.replay.active {
            return; // asked before the cut: asked again after the replay
        }
        let mut got = match got {
            Ok(got) => got,
            Err(_) => {
                c.older_failed = now;
                return;
            }
        };
        c.at_start = got.len() < FULL_PAGE_BARS;
        if let Some(first) = c.bars.first() {
            got.truncate(got.partition_point(|b| b.t < first.t));
        }
        if got.is_empty() {
            return;
        }
        // A scrolled renko chart keeps the time at its right edge.
        let mut edge = None;
        if renko && c.view.offset < 0.0 && !c.bars.is_empty() {
            let (mut v, plot_w) = (c.view, c.plot_w);
            let before = self.display_bars().0;
            if !before.is_empty() {
                if plot_w > 0.0 {
                    self.clamp_view(&mut v, plot_w, before.len());
                }
                edge = Some(time_at(&before, v.right(before.len()), self.interval_ms()));
            }
        }
        let Some(c) = self.c_mut() else { return };
        got.extend_from_slice(&c.bars);
        c.bars = Arc::new(got);
        if c.share.is_some() {
            c.feed_page = Some(new_page(c.bars.clone()));
        }
        let Some(edge) = edge else { return };
        let after = self.display_bars().0;
        if after.is_empty() {
            return;
        }
        let Some(c) = self.c() else { return };
        let (mut v, plot_w) = (c.view, c.plot_w);
        v.offset = index_at(&after, edge, self.interval_ms()) - (after.len() - 1) as f32;
        if plot_w > 0.0 {
            self.clamp_view(&mut v, plot_w, after.len());
        }
        if let Some(c) = self.c_mut() {
            c.view = v;
        }
    }

    /// Follows the quotes of every market shown in a list, anew.
    pub fn watch_quotes(&mut self) {
        self.stop_watch.clear();
        self.watch_seq += 1;
        let list = self.quoted_symbols();
        if list.is_empty() {
            return;
        }
        let missing: Vec<String> = list.iter().filter(|s| !self.infos.contains_key(*s)).cloned().collect();
        if !missing.is_empty() {
            let task = self.lookup(missing);
            self.stop_watch.push(task);
        }
        for group in self.feed_groups(&list) {
            let feed = self.feed_of(&group[0]);
            let task = self.spawn(follow(self.post(), self.watch_seq, feed, group));
            self.stop_watch.push(task);
        }
    }

    fn quotes_came(&mut self, seq: u64, batch: HashMap<String, market::Ticker>) {
        if seq != self.watch_seq {
            return;
        }
        let prices: Vec<(String, f64)> = batch.values().map(|q| (q.symbol.clone(), q.last)).collect();
        self.quotes.extend(batch);
        self.refresh_watch();
        for (sym, last) in prices {
            self.on_price(&sym, last);
        }
    }

    fn lookup_work(&self, names: Vec<String>) -> impl Future<Output = ()> + Send + use<> {
        let groups: Vec<_> = self.feed_groups(&names).into_iter().map(|g| (self.feed_of(&g[0]), g)).collect();
        let post = self.post();
        async move {
            let mut syms = Vec::new();
            for (feed, group) in groups {
                match feed.symbols(&group).await {
                    Ok(got) => syms.extend(got),
                    // One unknown name fails the lot: ask one by one.
                    Err(_) if group.len() > 1 => {
                        for n in &group {
                            if let Ok(got) = feed.symbols(std::slice::from_ref(n)).await {
                                syms.extend(got);
                            }
                        }
                    }
                    Err(_) => {}
                }
            }
            if syms.is_empty() {
                return;
            }
            post.post(move |m| {
                for s in syms {
                    m.infos.insert(s.name.clone(), s);
                }
                m.lists.search_gen += 1;
                m.refresh_watch();
                m.write_symbol_info();
            });
        }
    }

    /// Asks for the price steps and names of `names`.
    pub fn lookup(&self, names: Vec<String>) -> Task {
        self.spawn(self.lookup_work(names))
    }

    /// Opens the search over the charts, `seed` typed in it already.
    pub fn open_sym_search(&mut self, seed: &str) {
        if self.search.open {
            return;
        }
        self.clear_search();
        self.set_search_query(seed);
        (self.search.open, self.search.compare) = (true, false);
        (self.search.seed, self.search.seeded) = (seed.into(), self.now());
        self.publish_ui();
    }

    /// The market picked in the search: compared, opened in the tab the search
    /// was for, or on the chart.
    pub fn choose(&mut self, sym: &str) {
        let (compare, tab) = (self.search.compare, self.search.tab);
        (self.search.open, self.search.compare, self.search.tab) = (false, false, -1);
        self.clear_search();
        if compare {
            self.add_compare(sym);
        } else if let Some(ts) = self.search.pend_tab.take() {
            // the new tab the search was asked for, made now
            self.add_tab(ts);
            let c = self.active_cell();
            if sym != c.symbol {
                let iv = c.interval.clone();
                self.open_synced(sym, &iv);
            }
            self.watch_quotes();
        } else {
            if tab >= 0 && (tab as usize) < self.tabs.len() {
                self.show_tab(tab as usize);
            }
            let c = self.active_cell();
            if sym != c.symbol {
                let iv = c.interval.clone();
                self.open_synced(sym, &iv);
            }
            if tab >= 0 {
                self.watch_quotes(); // the tab's new market is followed, as tab_symbols says
            }
        }
        self.publish_ui();
    }

    /// The source of `sym`'s bars and quotes.
    pub fn feed_of(&self, sym: &str) -> Arc<dyn market::Feed> {
        match &self.feed_override {
            Some(feed) => feed(sym),
            None => self.market_feed(sym),
        }
    }

    fn market_feed(&self, sym: &str) -> Arc<dyn market::Feed> {
        if self.twelve_serves(sym) {
            Arc::new(self.twelve.clone())
        } else if market::is_yahoo(sym) {
            Arc::new(self.yahoo.clone())
        } else if market::is_eastmoney(sym) {
            Arc::new(self.east.clone())
        } else if market::is_cn_future(sym) {
            Arc::new(self.tq.clone())
        } else if market::is_oanda(sym) {
            Arc::new(self.oanda.clone())
        } else if market::is_biquote(sym) {
            Arc::new(self.bq.clone())
        } else if market::is_exness(sym) {
            Arc::new(self.exness_feed())
        } else if market::is_mt5(sym) {
            Arc::new(self.mt5_feed())
        } else if market::is_psx(sym) {
            Arc::new(self.dps.clone())
        } else if market::is_moex(sym) {
            Arc::new(self.iss.clone())
        } else if market::is_tadawul(sym) {
            Arc::new(self.tdw.clone())
        } else {
            let ex = market::exchange_of(sym).unwrap_or(&market::EXCHANGES[0]);
            if ex.prefix.is_empty() && !market::is_perp(sym) {
                return Arc::new(self.bin.clone()); // its hosts as set
            }
            let feed: Arc<dyn market::Crypto> = Arc::from(ex.feed(self.http.clone(), sym));
            feed
        }
    }

    pub fn has_seconds(&self, sym: &str) -> bool {
        if market::is_exness(sym) {
            return true;
        }
        let feed = self.market_feed(sym);
        let any = feed.as_any();
        any.is::<market::Binance>() || any.downcast_ref::<market::TqSdk>().is_some_and(market::TqSdk::has_login)
    }

    /// The feed a chart's bars come through: kept on this computer, and for 分时
    /// by the day.
    pub fn bar_feed(&mut self, sym: &str) -> Arc<dyn market::Feed> {
        let mut f = self.bar_feed_of(sym);
        let iv = self.c().map(|c| c.interval.clone()).unwrap_or_default();
        // MT5's are on this computer already, and what is kept of them would
        // outlive a change of broker or of its server time.
        if let Some(root) = self.icons.dir.as_ref().map(|d| d.join("klines"))
            && !market::is_mt5(sym)
        {
            self.sync_kline_policy();
            self.klines.set_limit_mb(self.set.kline_cache_mb);
            let (source, kind, profile) = self.kline_profile(sym);
            let key = KlineCacheKey { source, market: kind, symbol: sym.into(), profile, ..Default::default() };
            let ticket = self.klines.ticket(&key.group());
            self.sync_history();
            f = self.keeping_feed(f, &key);
            f = self.cached_bar_feed(f, key, root, ticket);
        }
        intraday_feed_of(f, &iv)
    }

    /// `feed_of` with the settings' trading hours and price adjustment.
    pub fn bar_feed_of(&self, sym: &str) -> Arc<dyn market::Feed> {
        if self.feed_override.is_some() {
            return self.feed_of(sym);
        }
        if market::is_yahoo(sym) && !self.twelve_serves(sym) {
            let mut y = self.yahoo.clone();
            (y.rth, y.eth) = (self.set.futures_rth, self.set.stocks_eth);
            return Arc::new(y);
        }
        if market::is_eastmoney(sym) {
            let mut e = self.east.clone();
            e.adjustment = self.set.adjustment;
            return Arc::new(e);
        }
        self.feed_of(sym)
    }

    /// The cell shows a CME future's regular hours only.
    pub fn rth(&self) -> bool {
        self.c().is_some_and(|c| c.symbol.starts_with("CME:")) && self.set.futures_rth && self.interval_ms() < 86_400_000
    }

    /// The cell's bar length.
    pub fn interval_ms(&self) -> i64 {
        self.c().and_then(|c| chart::interval_of(&c.interval)).map_or(0, |iv| iv.ms)
    }

    /// The base and the quote `sym` reads as.
    pub fn names(&self, sym: &str) -> (String, String) {
        if let Some(s) = self.infos.get(sym)
            && !s.base.is_empty()
        {
            return (s.base.clone(), s.quote.clone());
        }
        if let Some(i) = market::instrument_of(sym) {
            return (i.code, String::new());
        }
        // the account's own code (XAUUSD, XAUUSDm), the terminal's (EURUSD.a)
        if let Some(code) = sym.strip_prefix("EXNESS:").or_else(|| sym.strip_prefix("MT5:")) {
            return (code.into(), String::new());
        }
        let (base, quote) = chart::split_pair(market::code(sym)); // a perpetual: as its pair
        (base.into(), quote.into())
    }

    /// `sym`'s smallest price step, 0 unknown.
    pub fn tick(&self, sym: &str) -> f64 {
        if let Some(s) = self.infos.get(sym)
            && s.tick > 0.0
        {
            return s.tick;
        }
        let l = &self.lists;
        // the search knows its markets' steps before they are opened
        for (list, by_id) in [(&l.oanda, &l.oanda_by_id), (&l.exness, &l.exness_by_id), (&l.mt5, &l.mt5_by_id), (&l.bq, &l.bq_by_id)] {
            if let Some(i) = by_id.get(sym).and_then(|&i| list.get(i))
                && i.tick > 0.0
            {
                return i.tick;
            }
        }
        market::instrument_of(sym).map_or(0.0, |i| i.tick)
    }

    pub fn price_decimals(&self, sym: &str, sample: f64) -> i64 {
        let tick = self.tick(sym);
        if tick > 0.0 { chart::decimals(tick) } else { chart::auto_decimals(sample) }
    }

    /// The cell's prices' decimals: the settings', else the market's.
    pub fn chart_decimals(&self, sample: f64) -> i64 {
        if self.set.chart.precision >= 0 {
            return self.set.chart.precision;
        }
        self.price_decimals(self.c().map_or("", |c| &c.symbol), sample)
    }

    /// Where the newest bar rests: the settings' room right of it.
    pub fn home(&self) -> f32 {
        self.set.chart.right_bars as f32
    }

    pub fn clamp_view(&self, v: &mut View, w: f32, n: usize) {
        v.clamp(w, n, self.widest());
        if self.set.chart.lock_edges && n > 0 && w > 0.0 {
            v.lock(w, n, self.home(), self.c().is_some_and(|c| c.at_start));
        }
    }

    /// Whether the cell's newest bar counts down to its close.
    pub fn counts_down(&self, iv_ms: i64) -> bool {
        !self.c().is_some_and(|c| market::is_listed(&c.symbol)) || iv_ms < 86_400_000
    }

    /// How late the cell's market's prices are.
    pub fn delay(&self) -> Duration {
        self.feed_meta(self.c().map_or("", |c| &c.symbol)).delay
    }

    /// The start of the day a time is in, for the cell's market.
    pub fn day_of(&self) -> Box<dyn Fn(i64) -> i64 + Send> {
        let (sym, iv) = self.c().map_or(("", ""), |c| (&c.symbol, &c.interval));
        let intraday = iv == INTRADAY_KEY; // 分时's day is the one its bars are of
        match day_session(sym) {
            Some(i) => Box::new(move |t| i.session_start(t)),
            None if intraday => midnights(Zone::Named(chrono_tz::Tz::UTC)),
            None => midnights(self.set.chart.break_loc()),
        }
    }

    /// What a perpetual is: 永续, or what its exchange calls its kind.
    pub fn perp_kind(&self, sym: &str) -> String {
        if let Some(s) = self.infos.get(sym)
            && !s.desc.is_empty()
        {
            return t(&s.desc);
        }
        // PORT-GAP: Go also loads Gate's list here when it has none yet; the
        // icons' loader has to.
        if market::exchange_of(sym).is_some_and(|ex| ex.name == "Gate")
            && market::is_perp(sym)
            && let Some(info) = &self.icons.gate_info
        {
            match info.perps.get(icon_coin(&self.names(sym).0)).map(String::as_str) {
                Some("stocks") => return t("股票永续"),
                Some("metals" | "commodities") => return t("商品永续"),
                _ => {}
            }
        }
        t("永续")
    }

    /// What follows a market's base in the legend: its quote, or its name.
    pub fn after(&self, sym: &str) -> String {
        let (_, quote) = self.names(sym);
        let l = &self.lists;
        let desc = self.infos.get(sym).map_or("", |s| s.desc.as_str());
        if market::is_perp(sym) {
            return format!("{} {}", suffix(&quote), self.perp_kind(sym));
        }
        if market::is_exness(sym) {
            // what the account calls it
            return if desc.is_empty() { String::new() } else { format!(" {desc}") };
        }
        if market::is_mt5(sym) {
            // what the broker calls it: "Euro vs US Dollar"
            let mut desc = desc;
            if desc.is_empty()
                && let Some(i) = l.mt5_by_id.get(sym).and_then(|&i| l.mt5.get(i))
            {
                desc = &i.name;
            }
            // Deriv's "Volatility 75 Index" is described as itself
            return if desc.is_empty() || market::mt5_name(desc) == sym { String::new() } else { format!(" {desc}") };
        }
        if market::is_oanda(sym) {
            // what it is, as OANDA names it: "Gold/USD"
            if !desc.is_empty() {
                return format!(" {}", t(desc));
            }
            return match l.oanda_by_id.get(sym).and_then(|&i| l.oanda.get(i)) {
                Some(i) if !i.name.is_empty() => format!(" {}", t(&i.name)),
                _ => String::new(),
            };
        }
        if !market::is_listed(sym) {
            return suffix(&quote);
        }
        let mut found = market::popular_only().into_iter().find(|i| i.id == sym);
        for d in [&l.us, &l.nse, &l.psx, &l.moex, &l.saudi] {
            if let Some(i) = d.by_id.get(sym).and_then(|&i| d.list.as_ref()?.get(i)) {
                found = Some(i.clone());
            }
        }
        let found = found.unwrap_or_default();
        if !rb_lang::is_english() {
            // 英伟达, as the futures read in Chinese
            if let Some(zh) = found.alias.split(' ').next().filter(|z| !z.is_empty()) {
                return format!(" {zh}");
            }
            if let Some(zh) = l.zh_names.get(sym).filter(|z| !z.is_empty()) {
                return format!(" {zh}"); // 闪迪, as Eastmoney calls it
            }
        }
        if !desc.is_empty() {
            return format!(" {}", t(desc));
        }
        if !found.name.is_empty() {
            return format!(" {}", t(&found.name));
        }
        if let Some(n) = l.us_names.get(sym).filter(|n| !n.is_empty()) {
            return format!(" {n}");
        }
        match market::instrument_of(sym) {
            Some(i) if !i.name.is_empty() => format!(" {}", t(&i.name)),
            _ => String::new(),
        }
    }

    /// Where a market trades, and how late its prices are.
    pub fn venue(&self, sym: &str) -> String {
        for (is, name) in [
            (market::is_oanda(sym), "Oanda"),
            (market::is_exness(sym), "Exness"),
            (market::is_mt5(sym), "MT5"),
            (market::is_biquote(sym), "Biquote"),
        ] {
            if is {
                return name.into();
            }
        }
        let found = market::instrument_of(sym);
        let ex = market::exchange_of(sym);
        let perp = market::is_perp(sym);
        let Some(i) = found else {
            return match ex {
                Some(ex) if perp && !ex.prefix.is_empty() => tf!("%s 永续", ex.name),
                _ if perp => t("币安永续"),
                _ => ex.map_or("", |ex| ex.name).into(),
            };
        };
        let mut place = t(if i.venue.is_empty() { "美股" } else { &i.venue });
        if i.future && sym.starts_with("CME:") {
            place = "CME".into();
        } else if i.future && !i.venue.is_empty() {
            place = t(&i.venue);
        }
        if !i.currency.is_empty() {
            place = place + " · " + &i.currency;
        }
        let late = self.feed_meta(sym).delay;
        if !late.is_zero() {
            return tf!("%s · 晚 %d 分钟", place, late.as_secs() / 60);
        }
        place
    }

    /// What a market's volume counts.
    pub fn volume_unit(&self, sym: &str) -> String {
        match market::instrument_of(sym) {
            Some(i) if i.future => t("手"),
            Some(i) if i.index => String::new(),
            Some(_) => t("股"),
            None => self.names(sym).0,
        }
    }
}

