//! Go's `application`, without the screen: everything that can be true or done
//! with no window. The app crate derefs to it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, mpsc},
};

use rb_market as market;
use rb_market::Bar;
use rb_net::Http;

use crate::{
    agent_api::ApiState,
    alerts::AlertsState,
    app::SharedFeed,
    app_lists::ListsState,
    book::BooksState,
    bottombar::GotoState,
    bundle::Syncer,
    calendar::CalendarState,
    cell::{Cell, CellId},
    clock::Clock,
    custom::CustomState,
    dayopen::DayOpen,
    drawing::DrawState,
    edgar::EdgarState,
    extended::{ExtState, WatchExt},
    gex_view::GexState,
    host::{Host, NullHost},
    icons::IconsState,
    indicator::IndState,
    bar_history::BarHistory,
    kline_cache::KlineCache,
    liqs::LiqsState,
    marketmap::MktState,
    analysts::AnalystState,
    news::NewsState,
    notes::NotesState,
    orderbook::OrderBookState,
    paper_live::PaperForm,
    post::{self, Job, Post},
    real_trading::RealTradingState,
    outlook::OutlookState,
    rupiah::RupiahState,
    stables::StablesState,
    screener::ScreenerState,
    security_feed::SecurityState,
    settings::{Settings, default_settings},
    settings_view::SettingsDialog,
    share::ShareState,
    spawn::{Spawner, Task},
    strategy_runs::AutoAccountState,
    strategy_view::StrategyState,
    symsearch::SearchState,
    tabs::Tab,
    timeframes::{IvNew, IvQuick},
    trading_view::TradingState,
    watchlist::WatchState,
};

/// A shared feed's name in `Model::feeds`.
pub type FeedId = u64;

/// Makes a feed for a market in place of the real one (tests).
pub type FeedOverride = Arc<dyn Fn(&str) -> Arc<dyn market::Feed> + Send + Sync>;

/// Where the crosshair is: on which chart, at what bar's time and price, for
/// the other charts to show it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CrossPoint {
    pub from: Option<CellId>,
    pub t: i64,
    pub price: f64,
}

pub struct Model {
    // Where markets come from. Every one of them sends through `http`.
    pub http: Http,
    pub bin: market::Binance,
    /// CME futures and US stocks.
    pub yahoo: market::Yahoo,
    /// The market map's boards and logos.
    pub tv: market::TVScan,
    /// The search by Chinese names, and China's shares.
    pub east: market::Eastmoney,
    pub oanda: market::Oanda,
    pub bq: market::Biquote,
    /// China's futures, with a 快期 account.
    pub tq: market::TqSdk,
    pub twelve: market::TwelveData,
    /// The settings' 测试连接 of its key.
    pub twelve_check: crate::twelve::TwelveCheck,
    pub dps: market::PSX,
    pub iss: market::MOEX,
    pub tdw: market::Tadawul,
    /// Stands in for every bar feed: set by tests.
    pub feed_override: Option<FeedOverride>,
    pub compare_feed: Option<FeedOverride>,

    pub(crate) post: Post,
    jobs: mpsc::Receiver<Job>,
    pub spawner: Spawner,
    pub clock: Clock,
    /// What leaves the window.
    pub host: Box<dyn Host>,
    /// The system's vault for passwords; `None` keeps them nowhere.
    pub vault: Option<Box<dyn rb_secret::Store>>,
    /// A window draws this model: saving then also asks for what it shows.
    pub windowed: bool,
    pub watch_revision: u64,
    /// Which watch of the quotes is the newest.
    pub watch_seq: u64,
    /// Grows as something the window shows changed.
    pub ui_revision: u64,

    /// The settings file; empty keeps nothing on disk.
    pub file: PathBuf,
    pub set: Settings,
    /// Why the settings last failed to save, "" once they do; while it is not,
    /// the chart says so and saving is tried again.
    pub save_err: String,
    pub save_retry: bool,

    /// The chart area's tabs, each with its charts; `set.tab` is the one
    /// shown, and `set.layout`, `set.active` and `set.sync` are that one's.
    pub tabs: Vec<Tab>,
    /// The cell being built, drawn or handled (Go's embedded `*cell`);
    /// between frames the active one. See `c`, `on`.
    pub cur: CellId,
    /// The chart of the layout the toolbar, the watchlist and the keys act on.
    pub active: usize,
    /// The chart maximized.
    pub maxed: Option<usize>,
    /// The live feeds by id, and those a new cell may join by their key.
    pub feeds: HashMap<u64, SharedFeed>,
    pub feed_keys: HashMap<String, u64>,
    pub feed_seq: u64,
    pub cross: CrossPoint,
    /// While the tabs' charts first ask for their bars.
    pub opening: bool,
    /// Binance's clock minus this machine's, ms.
    pub binance_offset: i64,

    // The watchlist and the search.
    pub infos: HashMap<String, market::Symbol>,
    pub quotes: HashMap<String, market::Ticker>,
    /// What is typed in the search box.
    pub query: String,
    pub lists: ListsState,
    pub search: SearchState,
    pub watch_ui: WatchState,
    /// Following the watchlist's quotes.
    pub stop_watch: Vec<Task>,
    pub icons: IconsState,
    pub klines: KlineCache,
    pub stop_kline_cache: Task,
    /// Bars kept for good, and the fetching of the watchlist's.
    pub history: BarHistory,
    pub collecting: Task,
    /// Binance's markets' prices as the day began, by symbol.
    pub day_opens: HashMap<String, DayOpen>,
    /// US stocks' pre-market and after-hours prices, by symbol.
    pub ext: HashMap<String, ExtState>,
    /// The watchlist's, for its Ext column.
    pub watch_ext: WatchExt,

    /// The live paper trading bar's order being made.
    pub paper: PaperForm,
    pub trading: TradingState,
    /// Real trading.
    pub real: RealTradingState,
    /// Strategy accounts, keyed by profile ID.
    pub auto_accounts: HashMap<String, AutoAccountState>,
    /// request.security's bars of other markets and bar sizes.
    pub sec: SecurityState,

    pub draw: DrawState,
    pub ind: IndState,
    pub strategy: StrategyState,
    pub screener: ScreenerState,
    pub rupiah: RupiahState,
    pub outlook: OutlookState,
    pub stables: StablesState,
    pub mkt: MktState,
    pub ob: OrderBookState,
    pub gex: GexState,
    pub books: BooksState,
    pub liqs: LiqsState,
    pub iv_new: IvNew,
    pub iv_quick: IvQuick,

    /// The user's scripts.
    pub custom: CustomState,
    pub settings_dialog: SettingsDialog,
    pub share: ShareState,
    pub alerts: AlertsState,
    pub goto: GotoState,
    pub notes: NotesState,
    pub news: NewsState,
    pub analysts: AnalystState,
    pub cal: CalendarState,
    pub edgar: EdgarState,
    pub api: ApiState,
    pub sync: Syncer,
}

impl Model {
    /// Go's `newApplication`: the settings' tabs and cells, nothing asked for
    /// yet (see `start`). `file` empty keeps nothing on disk.
    pub fn new(mut set: Settings, file: PathBuf, http: Http, spawner: Spawner) -> Model {
        set.tabs = crate::tabs::tabs_of(&set); // settings from before the tabs have the one chart area

        let mut tabs = Vec::new();
        for ts in &set.tabs {
            let mut tab = Tab { settings: ts.clone(), cells: Vec::new() };
            if tab.settings.charts.is_empty() {
                // a tab the file left empty
                tab.settings.charts = vec![crate::settings::ChartSettings::new("BTCUSDT", "1h")];
            }
            tab.cells = tab.settings.charts.iter().map(|cs| Cell::new(cs.clone(), &set.chart)).collect();
            tabs.push(tab);
        }
        set.tab = set.tab.clamp(0, tabs.len() as i64 - 1);
        let shown = &tabs[set.tab as usize].cells;
        let active = set.active.clamp(0, shown.len() as i64 - 1) as usize;
        let cur = shown[active].id;

        let (post, jobs) = post::channel();
        let tq = market::TqSdk::new(http.clone());
        tq.set_login(&set.tq_user, &set.tq_pass);
        let mut east = market::Eastmoney::new(http.clone());
        east.a_share_source = set.ashare_source;
        east.adjustment = set.adjustment;

        let mut m = Model {
            bin: market::Binance::new(http.clone()),
            yahoo: market::Yahoo::new(http.clone()),
            tv: market::TVScan { http: http.clone(), ..Default::default() },
            east,
            oanda: market::Oanda {
                http: http.clone(),
                token: set.oanda.token.clone(),
                account: set.oanda.account.clone(),
                live: set.oanda.live,
                ..Default::default()
            },
            bq: market::Biquote { http: http.clone(), ..Default::default() },
            tq,
            twelve_check: Default::default(),
            twelve: market::TwelveData { http: http.clone(), key: set.twelve_data.key(), ..Default::default() },
            dps: market::PSX { http: http.clone(), ..Default::default() },
            iss: market::MOEX { http: http.clone(), ..Default::default() },
            tdw: market::Tadawul { http: http.clone(), ..Default::default() },
            http,
            feed_override: None,
            compare_feed: None,
            post,
            jobs,
            spawner,
            clock: Clock::default(),
            host: Box::new(NullHost),
            vault: None,
            windowed: false,
            watch_revision: 0,
            watch_seq: 0,
            ui_revision: 0,
            file,
            save_err: String::new(),
            save_retry: false,
            tabs,
            cur,
            active,
            maxed: None,
            feeds: HashMap::new(),
            feed_keys: HashMap::new(),
            feed_seq: 0,
            cross: CrossPoint::default(),
            opening: false,
            binance_offset: 0,
            infos: HashMap::new(),
            quotes: HashMap::new(),
            query: String::new(),
            lists: ListsState::default(),
            search: SearchState::default(),
            watch_ui: WatchState::default(),
            stop_watch: Vec::new(),
            icons: IconsState::default(),
            klines: KlineCache::default(),
            stop_kline_cache: Task::none(),
            history: BarHistory::default(),
            collecting: Task::none(),
            day_opens: HashMap::new(),
            ext: HashMap::new(),
            watch_ext: WatchExt::default(),
            paper: PaperForm::default(),
            trading: TradingState::default(),
            real: RealTradingState::default(),
            auto_accounts: HashMap::new(),
            sec: SecurityState::default(),
            draw: DrawState::default(),
            ind: IndState::default(),
            strategy: StrategyState::default(),
            screener: ScreenerState::default(),
            rupiah: RupiahState::default(),
            outlook: OutlookState::default(),
            stables: StablesState::default(),
            mkt: MktState::default(),
            ob: OrderBookState::default(),
            gex: GexState::default(),
            books: BooksState::default(),
            liqs: LiqsState::default(),
            iv_new: IvNew::default(),
            iv_quick: IvQuick::default(),
            custom: CustomState::default(),
            settings_dialog: SettingsDialog::default(),
            share: ShareState::default(),
            alerts: AlertsState::default(),
            goto: GotoState::default(),
            notes: NotesState::default(),
            news: NewsState::default(),
            analysts: AnalystState::default(),
            cal: CalendarState::default(),
            edgar: EdgarState::default(),
            api: ApiState::default(),
            sync: Syncer::default(),
            set,
        };
        m.draw.next_id = crate::drawing::max_drawing_id(&m.set.drawings);
        m.search.tab = -1;
        m.restore_auto_runs();
        m
    }

    /// Go's `testApp()`: offline, BTCUSDT 1h with 600 fake bars, quotes and
    /// infos of the watchlist. Started work is dropped unrun.
    pub fn test() -> Model {
        Model::test_from(default_settings())
    }

    /// `test` started on `set`, as from a settings file.
    pub fn test_from(set: Settings) -> Model {
        let http = rb_net::Stub::offline();
        let mut m = Model::new(set, PathBuf::new(), http, Spawner::Drop);
        m.set.draw_tools = true; // the tests draw from the column, which starts folded away
        m.open("BTCUSDT", "1h");
        let bars = Arc::new(fake_bars(600, 3_600_000));
        let last = bars[599].c;
        if let Some(c) = m.c_mut() {
            c.loading = false;
            c.bars = bars;
            c.at_start = true;
            c.stream = crate::cell::LIVE;
        }
        for (i, s) in m.set.watch.clone().into_iter().enumerate() {
            let base = s.strip_suffix("USDT").unwrap_or(&s).to_string();
            m.infos.insert(s.clone(), market::Symbol { name: s.clone(), base, quote: "USDT".into(), tick: 0.0001, ..Default::default() });
            m.quotes.insert(
                s.clone(),
                market::Ticker { symbol: s.clone(), open: 1.0, last: 1.0 + ((i % 3) as f64 - 1.0) * 0.021, quote_volume: 1e6, ..Default::default() },
            );
        }
        m.infos.insert("BTCUSDT".into(), market::Symbol { name: "BTCUSDT".into(), base: "BTC".into(), quote: "USDT".into(), tick: 0.01, ..Default::default() });
        m.quotes.insert("BTCUSDT".into(), market::Ticker { symbol: "BTCUSDT".into(), open: 79000.0, last, quote_volume: 2e9, ..Default::default() });
        let t = |s: &str, open, last, quote_volume| market::Ticker { symbol: s.into(), open, last, quote_volume, ..Default::default() };
        m.lists.all = vec![
            t("PEPEUSDT", 0.000004, 0.00000412, 5e7),
            t("PEPEFDUSD", 0.000004, 0.00000411, 1e6),
            t("BTCUSDT", 79000.0, 80000.0, 2e9),
        ];
        m.lists.all_state = 2;
        m
    }

    /// The handle background work keeps.
    pub fn post(&self) -> Post {
        self.post.clone()
    }

    /// Runs what background work has posted; returns how many ran.
    pub fn drain(&mut self) -> usize {
        let mut n = 0;
        while let Ok(job) = self.jobs.try_recv() {
            job(self);
            n += 1;
        }
        n
    }

    /// Starts background work; it stops when the `Task` drops.
    pub fn spawn(&self, work: impl std::future::Future<Output = ()> + Send + 'static) -> Task {
        self.spawner.spawn(work)
    }

    /// Unix ms.
    pub fn now(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Something the window shows changed (Go's `publishUI`).
    pub fn publish_ui(&mut self) {
        self.ui_revision += 1;
    }

    /// The shown tab, by `set.tab`.
    pub fn tab_index(&self) -> usize {
        (self.set.tab.max(0) as usize).min(self.tabs.len().saturating_sub(1))
    }

    /// The shown tab's charts, those its layout hides too.
    pub fn cells(&self) -> &[Cell] {
        &self.tabs[self.tab_index()].cells
    }

    pub fn cells_mut(&mut self) -> &mut Vec<Cell> {
        let i = self.tab_index();
        &mut self.tabs[i].cells
    }

    /// The shown tab's charts by id, to walk them while changing the model.
    pub fn cell_ids(&self) -> Vec<CellId> {
        self.cells().iter().map(|c| c.id).collect()
    }

    /// Every tab's charts.
    pub fn all_cells(&self) -> impl Iterator<Item = &Cell> {
        self.tabs.iter().flat_map(|t| t.cells.iter())
    }

    pub fn all_cells_mut(&mut self) -> impl Iterator<Item = &mut Cell> {
        self.tabs.iter_mut().flat_map(|t| t.cells.iter_mut())
    }

    pub fn all_cell_ids(&self) -> Vec<CellId> {
        self.all_cells().map(|c| c.id).collect()
    }

    /// A chart of any tab.
    pub fn cell(&self, id: CellId) -> Option<&Cell> {
        self.all_cells().find(|c| c.id == id)
    }

    pub fn cell_mut(&mut self, id: CellId) -> Option<&mut Cell> {
        self.all_cells_mut().find(|c| c.id == id)
    }

    /// The cell being built, drawn or handled.
    pub fn c(&self) -> Option<&Cell> {
        self.cell(self.cur)
    }

    pub fn c_mut(&mut self) -> Option<&mut Cell> {
        self.cell_mut(self.cur)
    }

    /// The chart the toolbar, the watchlist and the keys act on.
    pub fn active_id(&self) -> CellId {
        let cells = self.cells();
        cells[self.active.min(cells.len() - 1)].id
    }

    pub fn active_cell(&self) -> &Cell {
        let cells = self.cells();
        &cells[self.active.min(cells.len() - 1)]
    }

    /// Runs `f` with cell `id` as the cell; `None` if it is gone. After it the
    /// cell is the one before, or the active one if that was: `f` may have made
    /// another active.
    pub fn on<R>(&mut self, id: CellId, f: impl FnOnce(&mut Model) -> R) -> Option<R> {
        self.cell(id)?;
        let (was, active) = (self.cur, self.active_id());
        self.cur = id;
        let r = f(self);
        self.cur = if was == active || self.cell(was).is_none() { self.active_id() } else { was };
        Some(r)
    }

    /// Makes cell `i` the one the toolbar, the watchlist and the keys act on.
    /// What it was doing on the one before, a drawing being drawn, ends.
    pub fn set_active(&mut self, i: usize) {
        if i == self.active || i >= self.cells().len() {
            return;
        }
        let old = self.active_id();
        if let Some(c) = self.cell_mut(old) {
            c.draw.creating = None;
            c.drag = crate::cell::DRAG_NONE;
        }
        if self.cur == old {
            self.cur = self.cells()[i].id;
        }
        self.active = i;
        self.sync_order_book();
        self.sync_gex();
        self.save();
    }
}

/// Go's `fakeBars`: `n` bars of `iv` ms ending at a million seconds, a random
/// walk from the same PCG seeds (1, 2), so the Go tests' numbers hold.
pub fn fake_bars(n: usize, iv: i64) -> Vec<Bar> {
    let mut state: u128 = (1u128 << 64) | 2;
    let mut float = move || {
        const MUL: u128 = (2_549_297_995_355_413_924u128 << 64) | 4_865_540_595_714_422_341;
        const INC: u128 = (6_364_136_223_846_793_005u128 << 64) | 1_442_695_040_888_963_407;
        state = state.wrapping_mul(MUL).wrapping_add(INC);
        let (mut hi, lo) = ((state >> 64) as u64, state as u64);
        hi ^= hi >> 32;
        hi = hi.wrapping_mul(0xda94_2042_e4dd_58b5);
        hi ^= hi >> 48;
        hi = hi.wrapping_mul(lo | 1);
        (hi & ((1u64 << 53) - 1)) as f64 / (1u64 << 53) as f64
    };
    let end = 1_000_000_000 / iv * iv;
    let mut price = 80000.0_f64;
    (0..n)
        .map(|i| {
            let o = price;
            let c = o * (1.0 + (float() - 0.5) * 0.012);
            let h = o.max(c) * (1.0 + float() * 0.004);
            let l = o.min(c) * (1.0 - float() * 0.004);
            let v = 200.0 + float() * 1800.0;
            price = c;
            Bar { t: end - (n - 1 - i) as i64 * iv, o, h, l, c, v, ..Default::default() }
        })
        .collect()
}
