//! settings.go: what is kept between runs in RustBar's settings.json, with
//! OpenBar's JSON names so an OpenBar file loads. Owner: settings.
//!
//! Ported by the lead: all of settings.go.

use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::Duration,
};

use chrono::{DateTime, FixedOffset};
use rb_market as market;
use rb_secret::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    alerts::PriceAlert,
    chart::{self, interval_of},
    compare::{CompareSpec, fix_compares},
    drawing::{DrawTool, Drawing, star_tool_of, tool_of},
    indicator::{Indicator, fix_indicators},
    keys::KeyBinds,
    kline_cache::{DEFAULT_KLINE_CACHE_MB, normalized_kline_cache_mb},
    layout::{MAX_CELLS, SyncSettings},
    marketmap::MktPrefs,
    model::Model,
    notes::ChartNote,
    paper::{PAPER_DEFAULT_CAPITAL, new_paper_account},
    paper_live::PaperSettings,
    outlook::OutlookPrefs,
    rupiah::RupiahPrefs,
    screener::ScreenerPrefs,
    strategy_live::{AutoRunSettings, DEFAULT_SIGNAL_MESSAGE},
    style::{HexColor, Style, default_style},
    tabs::{TabSettings, fix_tabs},
    twelve::TwelveSettings,
    view::SortBy,
    watchcols::WatchColPref,
    watchlist::WatchDeck,
    workspace::{IndTemplate, Workspace, fix_kept},
};

fn no(v: &bool) -> bool {
    !*v
}
fn zi(v: &i64) -> bool {
    *v == 0
}
fn zf(v: &f64) -> bool {
    *v == 0.0
}
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Who asks, as SEC wants to be told. Never filled in by the app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecContact {
    #[serde(rename = "Name", skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(rename = "Email", skip_serializing_if = "String::is_empty")]
    pub email: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Which of TradingView's layouts shows the charts, "" for one chart.
    /// `charts` are the layout's charts, in TradingView's order, those a
    /// layout with fewer hides too; `active` is the one the toolbar acts on.
    #[serde(rename = "Layout", skip_serializing_if = "String::is_empty")]
    pub layout: String,
    #[serde(rename = "Charts")]
    pub charts: Vec<ChartSettings>,
    #[serde(rename = "Active")]
    pub active: i64,
    #[serde(rename = "Sync")]
    pub sync: SyncSettings,
    /// The shares of the parts of each layout as dragged, by layout and its
    /// splits' node: `None` for alike.
    #[serde(rename = "Splits", skip_serializing_if = "BTreeMap::is_empty")]
    pub splits: BTreeMap<String, Vec<Option<Vec<f64>>>>,
    /// The chart area's tabs, each a layout with its charts, and `tab` is the
    /// one shown: the fields above are that one's. A file from before the
    /// tabs has none, and the fields above make the one tab.
    #[serde(rename = "Tabs", skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<TabSettings>,
    #[serde(rename = "Tab", skip_serializing_if = "zi")]
    pub tab: i64,
    #[serde(rename = "Watch")]
    pub watch: Vec<String>,
    #[serde(rename = "Chart")]
    pub chart: Style,
    /// By market.
    #[serde(rename = "Drawings")]
    pub drawings: BTreeMap<String, Vec<Drawing>>,
    #[serde(rename = "DrawColors", skip_serializing_if = "Vec::is_empty")]
    pub draw_colors: Vec<HexColor>,
    /// Snaps drawings' points to prices, weak or, with `strong_magnet`,
    /// strong; `snap_indicators` to the overlays' values too. Both are kept
    /// with the magnet off, for when it comes back on.
    #[serde(rename = "Magnet")]
    pub magnet: bool,
    #[serde(rename = "StrongMagnet", skip_serializing_if = "no")]
    pub strong_magnet: bool,
    #[serde(rename = "SnapIndicators", skip_serializing_if = "no")]
    pub snap_indicators: bool,
    /// Check for a new version now and then (RustBar does not update itself).
    #[serde(rename = "AutoUpdate")]
    pub auto_update: bool,
    /// Per data.json, in MiB.
    #[serde(rename = "KlineCacheMB")]
    pub kline_cache_mb: i64,
    /// Do not keep the bars seen for good.
    #[serde(rename = "NoHistory", skip_serializing_if = "no")]
    pub no_history: bool,
    /// Futures' intraday bars in the regular trading hours only (RTH), not
    /// the whole electronic session (ETH).
    #[serde(rename = "FuturesRTH", skip_serializing_if = "no")]
    pub futures_rth: bool,
    /// US stocks' intraday bars with the pre-market and the after-hours (ETH),
    /// not the regular hours only (RTH).
    #[serde(rename = "StocksETH", skip_serializing_if = "no")]
    pub stocks_eth: bool,
    /// Prices A shares' and Hong Kong's daily and longer bars.
    #[serde(rename = "Adjustment", skip_serializing_if = "is_default")]
    pub adjustment: market::PriceAdjustment,
    #[serde(rename = "AShareSource", skip_serializing_if = "is_default")]
    pub ashare_source: market::AShareSource,
    /// The 快期 account China's futures come with. With a credential store the
    /// file keeps the password there: `tq_pass_in` names it, `tq_pass` blank.
    /// In memory `tq_pass_in` is set only while the store could not give the
    /// password back, so a save keeps the entry.
    #[serde(rename = "TqUser", skip_serializing_if = "String::is_empty")]
    pub tq_user: String,
    #[serde(rename = "TqPass", skip_serializing_if = "String::is_empty")]
    pub tq_pass: String,
    #[serde(rename = "TqPassIn", skip_serializing_if = "String::is_empty")]
    pub tq_pass_in: String,
    /// The user's own Twelve Data account.
    #[serde(rename = "TwelveData", skip_serializing_if = "is_default")]
    pub twelve_data: TwelveSettings,
    /// The watchlist's sections in the order they show, by key; `folded`
    /// those folded away.
    #[serde(rename = "Sections", skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<String>,
    #[serde(rename = "Folded", skip_serializing_if = "Vec::is_empty")]
    pub folded: Vec<String>,
    /// The colored flags on the watchlist's markets, by market.
    #[serde(rename = "Flags", skip_serializing_if = "BTreeMap::is_empty")]
    pub flags: BTreeMap<String, String>,
    #[serde(rename = "WatchDecks", skip_serializing_if = "Vec::is_empty")]
    pub watch_decks: Vec<WatchDeck>,
    /// The one shown, "" for watch by market.
    #[serde(rename = "ActiveDeck", skip_serializing_if = "String::is_empty")]
    pub active_deck: String,
    /// The symbol search's filters as last picked: "" for every one.
    #[serde(rename = "SearchKind", skip_serializing_if = "String::is_empty")]
    pub search_kind: String,
    #[serde(rename = "SearchExchange", skip_serializing_if = "String::is_empty")]
    pub search_exchange: String,
    #[serde(rename = "Screener", skip_serializing_if = "is_default")]
    pub screener: ScreenerPrefs,
    #[serde(rename = "Rupiah", skip_serializing_if = "is_default")]
    pub rupiah: RupiahPrefs,
    #[serde(rename = "Outlook", skip_serializing_if = "is_default")]
    pub outlook: OutlookPrefs,
    #[serde(rename = "Market", skip_serializing_if = "is_default")]
    pub market: MktPrefs,
    #[serde(rename = "WatchSort", skip_serializing_if = "is_default")]
    pub watch_sort: SortBy,
    /// "" all, "any" or a flag's key.
    #[serde(rename = "FlagFilter", skip_serializing_if = "String::is_empty")]
    pub flag_filter: String,
    #[serde(rename = "HideDrawings", skip_serializing_if = "no")]
    pub hide_drawings: bool,
    #[serde(rename = "TextTool", skip_serializing_if = "String::is_empty")]
    pub text_tool: String,
    #[serde(rename = "BrushTool", skip_serializing_if = "String::is_empty")]
    pub brush_tool: String,
    #[serde(rename = "ShapeTool", skip_serializing_if = "String::is_empty")]
    pub shape_tool: String,
    #[serde(rename = "FibTool", skip_serializing_if = "String::is_empty")]
    pub fib_tool: String,
    #[serde(rename = "LineTool", skip_serializing_if = "String::is_empty")]
    pub line_tool: String,
    #[serde(rename = "ProjTool", skip_serializing_if = "String::is_empty")]
    pub proj_tool: String,
    #[serde(rename = "OrderBook", skip_serializing_if = "no")]
    pub order_book: bool,
    /// The options gamma panel open.
    #[serde(rename = "GEX", skip_serializing_if = "no")]
    pub gex: bool,
    #[serde(rename = "NotesAll", skip_serializing_if = "no")]
    pub notes_all: bool,
    #[serde(rename = "AlertsEvery", skip_serializing_if = "no")]
    pub alerts_every: bool,
    #[serde(rename = "ReplaySpeed", skip_serializing_if = "zf")]
    pub replay_speed: f64,
    /// The watchlist's columns of numbers as set from its header, empty as
    /// they start.
    #[serde(rename = "WatchCols", skip_serializing_if = "Vec::is_empty")]
    pub watch_cols: Vec<WatchColPref>,
    /// The drawing tools on the bar of favorites, which floats over the chart,
    /// its top left `fav_x` and `fav_y` of the way across and down it, or with
    /// `fav_top` sits in the top bar; `fav_bar` shows it.
    #[serde(rename = "FavTools")]
    pub fav_tools: Vec<String>,
    #[serde(rename = "FavBar")]
    pub fav_bar: bool,
    #[serde(rename = "FavTop")]
    pub fav_top: bool,
    #[serde(rename = "FavX")]
    pub fav_x: f64,
    #[serde(rename = "FavY")]
    pub fav_y: f64,
    /// Shows the column of drawing tools left of the charts.
    #[serde(rename = "DrawTools", skip_serializing_if = "no")]
    pub draw_tools: bool,
    /// Keeps a drawing tool in hand once it has drawn; `lock_drawings` keeps
    /// every drawing put.
    #[serde(rename = "StayDrawing", skip_serializing_if = "no")]
    pub stay_drawing: bool,
    #[serde(rename = "LockDrawings", skip_serializing_if = "no")]
    pub lock_drawings: bool,
    /// How the tools draw, by kind.
    #[serde(rename = "DrawDefaults", skip_serializing_if = "BTreeMap::is_empty")]
    pub draw_defaults: BTreeMap<String, Drawing>,
    #[serde(rename = "DrawBarX")]
    pub draw_bar_x: f64,
    #[serde(rename = "DrawBarY")]
    pub draw_bar_y: f64,
    /// The name and e-mail the SEC asks clients to send with their requests.
    #[serde(rename = "SecContact", skip_serializing_if = "is_default")]
    pub sec_contact: SecContact,
    /// Hides the marks of EDGAR's events above the time axis.
    #[serde(rename = "EdgarMarksOff", skip_serializing_if = "no")]
    pub edgar_marks_off: bool,
    /// Draws the analysts' price targets on a US stock's chart.
    #[serde(rename = "AnalystLines", skip_serializing_if = "no")]
    pub analyst_lines: bool,
    /// The keys the user bound to commands in place of theirs.
    #[serde(rename = "Keys", skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: KeyBinds,
    #[serde(rename = "Templates", skip_serializing_if = "Vec::is_empty")]
    pub templates: Vec<IndTemplate>,
    #[serde(rename = "Workspaces", skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    /// The one opened or saved last.
    #[serde(rename = "Workspace", skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    /// The bar sizes starred in the menu; `custom_intervals` those of the
    /// user's own.
    #[serde(rename = "FavIntervals")]
    pub fav_intervals: Vec<String>,
    /// The indicators starred in their dialog, by key.
    #[serde(rename = "FavKinds", skip_serializing_if = "Vec::is_empty")]
    pub fav_kinds: Vec<String>,
    #[serde(rename = "CustomIntervals", skip_serializing_if = "Vec::is_empty")]
    pub custom_intervals: Vec<String>,
    /// The price alerts, of every market.
    #[serde(rename = "Alerts", skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<PriceAlert>,
    /// The user's OANDA account.
    #[serde(rename = "Oanda")]
    pub oanda: OandaSettings,
    /// The per-symbol trade journal notes.
    #[serde(rename = "Notes", skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, Vec<ChartNote>>,
    /// The loopback-only HTTP JSON bridge (127.0.0.1). Strictly opt-in.
    #[serde(rename = "LocalAPI", skip_serializing_if = "no")]
    pub local_api: bool,
    #[serde(rename = "LocalAPIPort", skip_serializing_if = "zi")]
    pub local_api_port: i64,
    /// What an MCP client shows to use the script tools, and `ai_scripts`
    /// lets those save.
    #[serde(rename = "LocalAPIKey", skip_serializing_if = "String::is_empty")]
    pub local_api_key: String,
    #[serde(rename = "AIScripts", skip_serializing_if = "no")]
    pub ai_scripts: bool,
    /// The folder this machine shares its setup through; `sync_at` the stamp
    /// of the bundle there it last wrote or took.
    #[serde(rename = "SyncDir", skip_serializing_if = "String::is_empty")]
    pub sync_dir: String,
    #[serde(rename = "SyncAt", skip_serializing_if = "Option::is_none")]
    pub sync_at: Option<DateTime<FixedOffset>>,
    /// The live paper trading's.
    #[serde(rename = "Paper")]
    pub paper: PaperSettings,
    // Where the floating bars were dragged, as fractions of the room across
    // and down the chart; (0.5, 1) docks them bottom-centre.
    #[serde(rename = "RealBarX")]
    pub real_bar_x: f64,
    #[serde(rename = "RealBarY")]
    pub real_bar_y: f64,
    #[serde(rename = "PaperBarX")]
    pub paper_bar_x: f64,
    #[serde(rename = "PaperBarY")]
    pub paper_bar_y: f64,
    #[serde(rename = "ReplayBarX")]
    pub replay_bar_x: f64,
    #[serde(rename = "ReplayBarY")]
    pub replay_bar_y: f64,
    /// Hides the chart's live order/PnL pills while keeping their price lines.
    #[serde(rename = "RealTagsHidden", skip_serializing_if = "no")]
    pub real_tags_hidden: bool,
    /// The toolbar's entry stop/target levels per venue and symbol.
    #[serde(rename = "RealStopPresets", skip_serializing_if = "BTreeMap::is_empty")]
    pub real_stop_presets: BTreeMap<String, RealStopPreset>,
    /// The toolbar's order size per venue and symbol.
    #[serde(rename = "RealSizePresets", skip_serializing_if = "BTreeMap::is_empty")]
    pub real_size_presets: BTreeMap<String, RealSizePreset>,
    /// Mirrors a strategy chart's signals onto the connected live API account.
    /// The webhook is this machine's alone.
    #[serde(rename = "AutoTrade")]
    pub auto_trade: AutoTradeSettings,
    /// A desktop notification and an optional webhook for every live order's
    /// result.
    #[serde(rename = "TradeNotify")]
    pub trade_notify: NotifySettings,
    /// The per-action switches for live trade review dialogs, stored as
    /// "skip" flags so a file from an older build keeps asking.
    #[serde(rename = "OrderConfirm")]
    pub order_confirm: OrderConfirmSettings,
}

/// What it takes to ask OANDA: the token and the account it belongs to, and
/// whether that account is the live one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OandaSettings {
    #[serde(rename = "Token", skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(rename = "Account", skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(rename = "Live", skip_serializing_if = "no")]
    pub live: bool,
}

/// Each true skips that action's confirmation and submits at once. The default
/// keeps every confirmation on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrderConfirmSettings {
    /// Master: skip every action below.
    #[serde(rename = "SkipAll", skip_serializing_if = "no")]
    pub skip_all: bool,
    #[serde(rename = "SkipBuy", skip_serializing_if = "no")]
    pub skip_buy: bool,
    #[serde(rename = "SkipSell", skip_serializing_if = "no")]
    pub skip_sell: bool,
    #[serde(rename = "SkipClose", skip_serializing_if = "no")]
    pub skip_close: bool,
    /// Set / cancel protection.
    #[serde(rename = "SkipStop", skip_serializing_if = "no")]
    pub skip_stop: bool,
    #[serde(rename = "SkipCancel", skip_serializing_if = "no")]
    pub skip_cancel: bool,
}

/// The live order notification config, shared by manual and strategy-mirrored
/// orders. The webhook stays on this machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifySettings {
    /// Desktop notification on each result.
    #[serde(rename = "On", skip_serializing_if = "no")]
    pub on: bool,
    /// JSON POST on each result.
    #[serde(rename = "Webhook", skip_serializing_if = "String::is_empty")]
    pub webhook: String,
}

/// The strategy → live bridge's persisted configuration. Arming is per
/// session: a saved run must never start placing real orders on its own after
/// a restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoTradeSettings {
    /// The strategy's chart indicator id.
    #[serde(rename = "IndID", skip_serializing_if = "zi")]
    pub ind_id: i64,
    /// Saved API profile used by auto runs; blank follows the toolbar only at
    /// arm time.
    #[serde(rename = "AccountID", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// "percent" or "fixed".
    #[serde(rename = "SizeMode", skip_serializing_if = "String::is_empty")]
    pub size_mode: String,
    /// Fraction of equity, 0..1.
    #[serde(rename = "SizePct", skip_serializing_if = "zf")]
    pub size_pct: f64,
    /// Fixed base quantity.
    #[serde(rename = "Amount", skip_serializing_if = "String::is_empty")]
    pub amount: String,
    /// Absolute overrides, blank to use the strategy's.
    #[serde(rename = "SL", skip_serializing_if = "String::is_empty")]
    pub sl: String,
    #[serde(rename = "TP", skip_serializing_if = "String::is_empty")]
    pub tp: String,
    /// Mirror short entries too; off unless the user turns it on.
    #[serde(rename = "AllowShort", skip_serializing_if = "no")]
    pub allow_short: bool,
    /// Per session, 0 for unlimited.
    #[serde(rename = "MaxOrders", skip_serializing_if = "zi")]
    pub max_orders: i64,
    /// Posts a TradingView-style alert when the armed strategy produces a
    /// signal on a newly closed bar. The URL and message stay local.
    #[serde(rename = "SignalHook", skip_serializing_if = "no")]
    pub signal_hook: bool,
    #[serde(rename = "SignalWebhook", skip_serializing_if = "String::is_empty")]
    pub signal_webhook: String,
    /// Message template, {{placeholders}} filled on send.
    #[serde(rename = "SignalMessage", skip_serializing_if = "String::is_empty")]
    pub signal_message: String,
    /// The manager's bindings across a restart. The armed flag, account
    /// credentials, per-run parameters and poll cursors are not stored.
    #[serde(rename = "Runs", skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<AutoRunState>,
}

/// The durable binding of a run. A restart never re-arms a run, and the user
/// must arm it again with the account and settings they want at that time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoRunState {
    /// Stable binding id for in-flight callbacks.
    #[serde(rename = "RunID", skip_serializing_if = "String::is_empty")]
    pub run_id: String,
    #[serde(rename = "Key", skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(rename = "IndID", skip_serializing_if = "zi")]
    pub ind_id: i64,
    #[serde(rename = "Symbol", skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(rename = "Interval", skip_serializing_if = "String::is_empty")]
    pub interval: String,
    #[serde(rename = "Strategy", skip_serializing_if = "String::is_empty")]
    pub strategy: String,
    #[serde(rename = "Native", skip_serializing_if = "String::is_empty")]
    pub native: String,
    #[serde(rename = "Orders", skip_serializing_if = "zi")]
    pub orders: i64,
    #[serde(rename = "LastAt", skip_serializing_if = "Option::is_none")]
    pub last_at: Option<DateTime<FixedOffset>>,
    #[serde(rename = "LastMessage", skip_serializing_if = "String::is_empty")]
    pub last_message: String,
    #[serde(rename = "Primary", skip_serializing_if = "no")]
    pub primary: bool,
    /// Selected API account; blank runs migrate to the default account.
    #[serde(rename = "AccountID", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Per-run settings for the next arm; credentials are never stored.
    #[serde(rename = "Edit", skip_serializing_if = "Option::is_none")]
    pub edit: Option<AutoRunSettings>,
}

/// A chart's: its market, its bars, its indicators and its comparisons.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSettings {
    #[serde(rename = "Symbol")]
    pub symbol: String,
    #[serde(rename = "Interval")]
    pub interval: String,
    #[serde(rename = "Indicators")]
    pub indicators: Vec<Indicator>,
    #[serde(rename = "Compares", skip_serializing_if = "Vec::is_empty")]
    pub compares: Vec<CompareSpec>,
    /// Folds away the rows of the indicators over the candles;
    /// `compare_auto_pct` is that a comparison switched the scale to percent,
    /// which taking the last one off switches back.
    #[serde(rename = "IndCollapsed", skip_serializing_if = "no")]
    pub ind_collapsed: bool,
    #[serde(rename = "CompareAutoPct", skip_serializing_if = "no")]
    pub compare_auto_pct: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RealStopPreset {
    #[serde(rename = "SL")]
    pub sl: String,
    #[serde(rename = "TP")]
    pub tp: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RealSizePreset {
    pub size_mode: String,
    pub amount: String,
    pub size_pct: f64,
}

impl ChartSettings {
    pub fn new(symbol: &str, interval: &str) -> Self {
        Self { symbol: symbol.into(), interval: interval.into(), ..Default::default() }
    }

    /// Gives a chart missing its market or its bars the default ones.
    pub fn fix(&mut self) {
        if interval_of(&self.interval).is_none() {
            self.interval = "1h".into();
        }
        if self.symbol.is_empty() {
            self.symbol = "BTCUSDT".into();
        }
        self.indicators = fix_indicators(std::mem::take(&mut self.indicators));
        self.compares = fix_compares(&self.compares, &self.symbol);
    }
}

pub const DEFAULT_WATCH: [&str; 8] = ["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT", "DOGEUSDT", "SUIUSDT", "ADAUSDT"];
/// The vault's key for the 快期 password.
pub const TQ_PASS_KEY: &str = "tq-pass";

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

pub fn default_settings() -> Settings {
    Settings {
        charts: vec![ChartSettings::new("BTCUSDT", "1h")],
        sync: SyncSettings { crosshair: true, ..Default::default() },
        watch: strings(&DEFAULT_WATCH),
        chart: default_style(),
        magnet: true,
        auto_update: true,
        kline_cache_mb: DEFAULT_KLINE_CACHE_MB,
        fav_tools: strings(&["trend", "hline", "rect", "fib", "long", "short"]),
        fav_bar: true,
        fav_x: 1.0,
        fav_y: 0.01,
        draw_bar_x: 0.5,
        fav_intervals: chart::default_fav_intervals(),
        paper: PaperSettings { acct: new_paper_account(PAPER_DEFAULT_CAPITAL, 1.0), ..Default::default() },
        real_bar_x: 0.5,
        real_bar_y: 1.0,
        paper_bar_x: 0.5,
        paper_bar_y: 1.0,
        replay_bar_x: 0.5,
        replay_bar_y: 1.0,
        auto_trade: AutoTradeSettings { size_mode: "percent".into(), size_pct: 0.5, signal_message: DEFAULT_SIGNAL_MESSAGE.into(), ..Default::default() },
        ..Default::default()
    }
}

/// Go's decoder leaves what a null stands for as it was, but empties a list.
fn without_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, v| !v.is_null());
            m.values_mut().for_each(without_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(without_nulls),
        _ => {}
    }
}

/// Puts `over` into `base` as Go's decoder fills a struct already holding the
/// defaults: objects merge, the rest replaces.
fn overlay(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, mut v) in o {
                match b.get_mut(&k) {
                    Some(at) if v.is_null() => {
                        if at.is_array() {
                            *at = Value::Array(Vec::new());
                        }
                    }
                    Some(at) => overlay(at, v),
                    None if v.is_null() => {}
                    None => {
                        without_nulls(&mut v);
                        b.insert(k, v);
                    }
                }
            }
        }
        (base, mut over) => {
            without_nulls(&mut over);
            *base = over;
        }
    }
}

/// What a file is read over: the defaults, but no chart yet.
fn blank() -> Value {
    let mut start = default_settings();
    start.charts = Vec::new();
    serde_json::to_value(&start).unwrap_or(Value::Null)
}

/// Whether every value of `data` can be read.
fn reads_whole(data: &[u8]) -> bool {
    let Ok(file @ Value::Object(_)) = serde_json::from_slice::<Value>(data) else { return false };
    let mut merged = blank();
    overlay(&mut merged, file);
    Settings::deserialize(&merged).is_ok()
}

/// `v`, the file's value at `path` (`None` a list's element), without what
/// `Settings` cannot take, as Go's decoder passes over a value of the wrong
/// type and reads on. Each value is tried alone over `start`, so one bad
/// drawing, alert or trade costs itself and not its neighbours.
fn salvage(start: &Value, path: &mut Vec<Option<String>>, v: &Value) -> Option<Value> {
    let reads = |path: &[Option<String>], v: Value| {
        let file = path.iter().rev().fold(v, |v, step| match step {
            Some(key) => Value::Object([(key.clone(), v)].into_iter().collect()),
            None => Value::Array(vec![v]),
        });
        let mut tried = start.clone();
        overlay(&mut tried, file);
        Settings::deserialize(&tried).is_ok()
    };
    if reads(path, v.clone()) {
        return Some(v.clone());
    }
    let mut at = |step: Option<String>, v: &Value| {
        path.push(step);
        let kept = salvage(start, path, v);
        path.pop();
        kept
    };
    let kept = match v {
        Value::Object(m) => Value::Object(m.iter().filter_map(|(k, v)| Some((k.clone(), at(Some(k.clone()), v)?))).collect()),
        Value::Array(a) => Value::Array(a.iter().filter_map(|v| at(None, v)).collect()),
        _ => return None,
    };
    reads(path, kept.clone()).then_some(kept)
}

/// The settings `data` holds, as a settings file or a bundle has them; what is
/// missing or damaged keeps its default. Data from before the layouts has the
/// one chart.
pub fn parse_settings(data: &[u8]) -> Settings {
    let start = blank();
    let file: Value = serde_json::from_slice(data).unwrap_or(Value::Null);
    let mut merged = start.clone();
    if file.is_object() {
        overlay(&mut merged, file.clone());
    }
    let mut s: Settings = Settings::deserialize(&merged).unwrap_or_else(|_| {
        // A damaged value keeps its default; the rest are read.
        let mut kept = start.clone();
        if let Some(sound) = salvage(&start, &mut Vec::new(), &file) {
            overlay(&mut kept, sound);
        }
        Settings::deserialize(&kept).unwrap_or_else(|_| default_settings())
    });
    if file.get("Adjustment").is_none_or(Value::is_null) && file.get("Unadjusted") == Some(&Value::Bool(true)) {
        s.adjustment = market::PriceAdjustment::None;
    }
    s.kline_cache_mb = normalized_kline_cache_mb(s.kline_cache_mb);
    if s.charts.is_empty() {
        let text = |k: &str| file.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let mut indicators = file.get("Indicators").cloned().unwrap_or(Value::Null);
        without_nulls(&mut indicators);
        s.charts = vec![ChartSettings {
            symbol: text("Symbol"),
            interval: text("Interval"),
            indicators: serde_json::from_value(indicators).unwrap_or_default(),
            ..Default::default()
        }];
    }
    s.charts.truncate(MAX_CELLS);
    s.charts.iter_mut().for_each(ChartSettings::fix);
    s.active = s.active.clamp(0, s.charts.len() as i64 - 1);
    s.chart.fix();
    for ds in s.drawings.values_mut() {
        // What a damaged file holds that cannot be drawn.
        ds.retain(|d| match tool_of(&d.kind) {
            None => false,
            // A brush's stroke, a path: two points at least.
            Some(DrawTool { points, .. }) if points <= 0 => d.pts.len() >= 2,
            Some(t) => d.pts.len() == t.points as usize,
        });
    }
    let mut seen = HashSet::new();
    s.fav_tools.retain(|k| star_tool_of(k).is_some() && seen.insert(k.clone()));
    for f in [&mut s.fav_x, &mut s.fav_y, &mut s.draw_bar_x, &mut s.draw_bar_y, &mut s.real_bar_x, &mut s.real_bar_y, &mut s.paper_bar_x, &mut s.paper_bar_y, &mut s.replay_bar_x, &mut s.replay_bar_y] {
        *f = f.clamp(0.0, 1.0);
    }
    s.custom_intervals.retain(|k| interval_of(k).is_some_and(|iv| iv.custom()));
    s.custom_intervals.sort();
    s.custom_intervals.dedup();
    s.fav_intervals = fav_intervals(&s.fav_intervals, &s.custom_intervals);
    s.alerts.retain(PriceAlert::valid);
    s.notes.retain(|_, ns| {
        ns.retain(ChartNote::valid);
        !ns.is_empty()
    });
    if s.local_api_port != 0 && !(1..=65535).contains(&s.local_api_port) {
        s.local_api_port = crate::agent_api::DEFAULT_LOCAL_API_PORT;
    }
    if s.auto_trade.signal_message.trim().is_empty() {
        s.auto_trade.signal_message = DEFAULT_SIGNAL_MESSAGE.into();
    }
    s.paper.acct.fix();
    fix_kept(&mut s);
    fix_tabs(&mut s);
    s
}

/// `keys` as the top bar shows them: bar sizes of the built-in or custom ones,
/// once each, in the menu's order; none starred, the default ones.
pub fn fav_intervals(keys: &[String], custom: &[String]) -> Vec<String> {
    let out: Vec<String> = chart::intervals_with(custom).into_iter().map(|iv| iv.key).filter(|k| keys.contains(k)).collect();
    if out.is_empty() { chart::default_fav_intervals() } else { out }
}

/// Reads the file; what is missing or damaged keeps its default. The 快期
/// password comes from the vault, and a file from before the vault has its
/// password moved there, and out of the file, as it is read.
pub fn load_settings(file: &Path, vault: Option<&dyn Store>) -> Settings {
    let data = std::fs::read(file).unwrap_or_default();
    if !data.is_empty() && !reads_whole(&data) {
        // The next save writes over what could not be read: a copy stays.
        let mut name = file.as_os_str().to_owned();
        name.push(".damaged");
        let _ = write_atomic(Path::new(&name), &data, 0o600);
    }
    let mut s = parse_settings(&data);
    if let Some(vault) = vault {
        if !s.tq_pass_in.is_empty() {
            if let Ok(pass) = vault.get(TQ_PASS_KEY) {
                (s.tq_pass, s.tq_pass_in) = (pass, String::new());
            }
        } else if !s.tq_pass.is_empty() {
            let _ = save_settings(file, &s, Some(vault));
        }
    }
    s
}

/// Writes beside the file and renames over it, so a crash halfway leaves the
/// old one. An empty name saves nothing, for the tests. The file and its
/// folder are the user's alone (0600, 0700), and the 快期 password goes into
/// the vault when there is one.
pub fn save_settings(file: &Path, s: &Settings, vault: Option<&dyn Store>) -> anyhow::Result<()> {
    if file.as_os_str().is_empty() {
        return Ok(());
    }
    if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
        set_mode(dir, 0o700)?;
    }
    let mut saved = s.clone();
    if let Some(vault) = vault {
        if !s.tq_pass.is_empty() {
            if vault.set(TQ_PASS_KEY, &s.tq_pass).is_ok() {
                (saved.tq_pass, saved.tq_pass_in) = (String::new(), vault.backend_name().into());
            }
        } else if s.tq_pass_in.is_empty() {
            let _ = vault.delete(TQ_PASS_KEY);
        }
    }
    let mut value = serde_json::to_value(&saved)?;
    // The active chart, as versions before the layouts kept the one chart.
    if let Value::Object(m) = &mut value {
        let cs = (!s.charts.is_empty()).then(|| &s.charts[s.active.clamp(0, s.charts.len() as i64 - 1) as usize]);
        m.insert("Symbol".into(), cs.map_or("", |c| c.symbol.as_str()).into());
        m.insert("Interval".into(), cs.map_or("", |c| c.interval.as_str()).into());
        m.insert("Indicators".into(), serde_json::to_value(cs.map(|c| &c.indicators))?);
    }
    write_atomic(file, &serde_json::to_vec_pretty(&value)?, 0o600)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Writes `data` beside `file` and renames it over `file`, tried a few times:
/// on Windows an antivirus or a synced folder can hold the file a moment,
/// failing the rename. The file ends with `perm`.
pub fn write_atomic(file: &Path, data: &[u8], perm: u32) -> anyhow::Result<()> {
    use std::io::Write;
    let mut name = file.as_os_str().to_owned();
    name.push(".tmp");
    let tmp = std::path::PathBuf::from(name);
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        set_mode(&tmp, perm)?;
        f.write_all(data)?;
        // on disk before the rename: a power cut must not leave an empty file
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let mut wait = Duration::from_millis(10);
    loop {
        match std::fs::rename(&tmp, file) {
            Ok(()) => return Ok(()),
            Err(e) if wait > Duration::from_millis(80) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            Err(_) => std::thread::sleep(wait),
        }
        wait *= 2;
    }
}

impl Model {}
