//! The settings dialog (settings_view.go), the chart's picture and CSV
//! (topbar.go, agent_api.go), and taking over another setup: OpenBar's on the
//! first run, or an exported file. Owner: settings.

use std::{path::PathBuf, sync::Arc};

use egui::{Event, Key, Modifiers, ScrollArea, Ui, ViewportCommand, vec2};
use parking_lot::Mutex;
use rb_core::{
    agent_api::{DEFAULT_LOCAL_API_PORT, SnapshotReply, format_bars_csv, local_api_port, validate_port_input},
    host::FileKind,
    keys::{COMMANDS, CmdId, FIXED_KEYS, bind_key, key_of, key_taken, key_text},
    kline_cache::{DEFAULT_KLINE_CACHE_MB, MAX_KLINE_CACHE_MB, normalized_kline_cache_mb},
    kline_cache_view::{SharedKlineView, kline_bytes, kline_period_name, validate_kline_cache_input},
    settings_view::{LANGUAGES, OANDA_ENVS},
    strategy_live::{DEFAULT_SIGNAL_MESSAGE, SIGNAL_PLACEHOLDERS},
    style::{
        BUTTON_MODES, CHART_TYPES, CLOCKS, CROSS_STYLES, Choice, Color as CoreColor, DATE_FORMATS, HexColor, LINE_WIDTHS, INK_MODES, LAST_PRICES, PRECISIONS, SCALE_MODES,
        Style, TAB_WIDTHS, TEXT_SIZES, THEMES, TIME_ZONES, WATCH_PLACES, WATERMARK_SIZES, ZOOM_STEPS, default_style, theme_palette,
    },
};
use rb_lang::{t, tf};
use rb_market as market;
use rb_ui::kit::{Button, Checkbox, Color, Dialog, NumberField, Select, TextField, footer, theme};

use crate::app::App;

pub const PAGES: [&str; 12] = ["外观", "K线", "图表", "坐标", "数据源", "历史数据", "缓存管理", "本地接口", "同步", "交易", "快捷键", "关于"];

/// What the window starts again with.
#[derive(Debug)]
pub enum Reload {
    /// The settings as saved, for what only a new start reads.
    Same,
    /// Another setup's settings file.
    Settings(Vec<u8>),
    /// The sync folder's setup, as a settings file.
    Synced(Vec<u8>),
}

/// What 取消 puts back beside the chart's style.
#[derive(Default)]
struct Before {
    ashare: market::AShareSource,
    tq: [String; 2],
    oanda: rb_core::settings::OandaSettings,
    twelve: rb_core::twelve::TwelveSettings,
    sec: rb_core::settings::SecContact,
    marks_off: bool,
    analyst_lines: bool,
    keys: rb_core::keys::KeyBinds,
    lang: String,
    /// The strategy signal webhook: on, its address and its message.
    hook: (bool, String, String),
    confirms: rb_core::settings::OrderConfirmSettings,
}

#[derive(Default)]
pub struct SettingsUi {
    before: Before,
    /// The language as chosen, "" the system's.
    lang: String,
    /// The command whose key is waited for.
    binding: Option<CmdId>,
    /// The key refused for it: what has it already.
    refused: Option<(CmdId, &'static str)>,
    /// What the EDGAR service last answered.
    service: Arc<Mutex<String>>,
    /// A picture asked for: whether it is copied, and the frames until the
    /// menu it was asked from is gone.
    shot: Option<(bool, u8)>,
    /// OpenBar's folder, offered on the first run.
    pub offer: Option<PathBuf>,
    /// The window starts again with this (run.rs).
    pub reload: Option<Reload>,
    /// What the bar cache holds, as last listed.
    pub klines: SharedKlineView,
    /// The bars kept for good, as last listed.
    pub kept: std::sync::Arc<parking_lot::Mutex<Option<Vec<rb_core::bar_history::Kept>>>>,
}

fn lang_file(app: &App) -> Option<PathBuf> {
    if app.m.file.as_os_str().is_empty() {
        return None;
    }
    app.m.file.parent().map(|d| d.join("language"))
}

/// Shows the language of `tag` from now on, and keeps the choice.
fn choose_language(app: &mut App, tag: &str) {
    app.settings_ui.lang = tag.into();
    if let Some(file) = lang_file(app) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&file, tag) {
            app.toasts.error(e.to_string());
        }
    }
    let system = if tag.is_empty() { sys_locale::get_locale().unwrap_or_default() } else { tag.into() };
    rb_lang::set(&system);
}

/// Opens the settings, at the page labeled `page` ("" the first).
pub fn open(app: &mut App, page: &str) {
    let at = PAGES.iter().position(|p| *p == page);
    if app.m.settings_dialog.dialog {
        if let Some(at) = at {
            app.m.settings_dialog.page = at;
        }
        return;
    }
    let lang = lang_file(app).and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default().trim().to_string();
    let s = &app.m.set;
    let before = Before {
        ashare: s.ashare_source,
        tq: [s.tq_user.clone(), s.tq_pass.clone()],
        oanda: s.oanda.clone(),
        twelve: s.twelve_data.clone(),
        sec: s.sec_contact.clone(),
        marks_off: s.edgar_marks_off,
        analyst_lines: s.analyst_lines,
        keys: s.keys.clone(),
        lang: lang.clone(),
        hook: (s.auto_trade.signal_hook, s.auto_trade.signal_webhook.clone(), s.auto_trade.signal_message.clone()),
        confirms: s.order_confirm,
    };
    app.settings_ui.before = before;
    app.settings_ui.lang = lang;
    app.settings_ui.binding = None;
    let style = app.m.set.chart.clone();
    let (on, port, ai) = (app.m.set.local_api, app.m.set.local_api_port, app.m.set.ai_scripts);
    let d = &mut app.m.settings_dialog;
    (d.dialog, d.editing) = (true, true);
    (d.before_api, d.before_api_port, d.ai_scripts_before) = (on, port, ai);
    d.api_port_input = local_api_port(port).to_string();
    d.kline_cache_input = normalized_kline_cache_mb(app.m.set.kline_cache_mb).to_string();
    d.before = style;
    d.page = at.unwrap_or(0);
    app.m.refresh_kline_cache(&app.settings_ui.klines);
    app.m.sync_history();
    let (history, kept, post) = (app.m.history.clone(), app.settings_ui.kept.clone(), app.m.post());
    std::thread::spawn(move || {
        *kept.lock() = Some(history.list());
        post.post(|_| {});
    });
    app.m.publish_ui();
}

/// How the SEC is told who asks: "name e-mail", "" for neither.
pub fn sec_identity(app: &App) -> String {
    let c = &app.m.set.sec_contact;
    format!("{} {}", c.name.trim(), c.email.trim()).trim().to_string()
}

/// Keeps the settings, or puts back what they were.
fn close(app: &mut App, keep: bool) {
    (app.m.settings_dialog.dialog, app.m.settings_dialog.editing) = (false, false);
    app.settings_ui.binding = None;
    let b = std::mem::take(&mut app.settings_ui.before);
    if !keep {
        app.m.set.chart = app.m.settings_dialog.before.clone();
        app.m.host.apply_theme(&app.m.set.chart.theme);
        let s = &mut app.m.set;
        s.ashare_source = b.ashare;
        [s.tq_user, s.tq_pass] = b.tq;
        s.oanda = b.oanda;
        s.twelve_data = b.twelve;
        s.sec_contact = b.sec;
        s.edgar_marks_off = b.marks_off;
        s.analyst_lines = b.analyst_lines;
        s.keys = b.keys;
        (s.auto_trade.signal_hook, s.auto_trade.signal_webhook, s.auto_trade.signal_message) = b.hook;
        s.order_confirm = b.confirms;
        let d = &app.m.settings_dialog;
        (s.local_api, s.local_api_port, s.ai_scripts) = (d.before_api, d.before_api_port, d.ai_scripts_before);
        if app.settings_ui.lang != b.lang {
            choose_language(app, &b.lang);
        }
        app.m.save();
        return;
    }
    match validate_kline_cache_input(&app.m.settings_dialog.kline_cache_input) {
        Some(mb) => {
            app.m.set.kline_cache_mb = mb;
            app.m.klines.set_limit_mb(mb);
        }
        None => app.m.say(&t("缓存上限无效，已保留原值")),
    }
    let before_port = app.m.settings_dialog.before_api_port;
    match validate_port_input(&app.m.settings_dialog.api_port_input) {
        // the default left alone stays unset
        Some(port) => app.m.set.local_api_port = if port == DEFAULT_LOCAL_API_PORT && before_port == 0 { 0 } else { port },
        None => {
            app.m.set.local_api_port = before_port;
            app.toasts.error(t("API 端口无效（需为 1024–65535），已保留原端口"));
        }
    }
    app.m.save();
    app.m.sync_local_api();
    if app.m.set.ashare_source != b.ashare {
        app.m.east.a_share_source = app.m.set.ashare_source;
        app.m.reopen(market::is_a_share);
    }
    if [app.m.set.tq_user.clone(), app.m.set.tq_pass.clone()] != b.tq {
        app.m.tq.set_login(&app.m.set.tq_user, &app.m.set.tq_pass);
        app.m.reopen(market::is_cn_future);
    }
    if app.m.set.oanda != b.oanda || app.m.set.twelve_data != b.twelve {
        app.settings_ui.reload = Some(Reload::Same);
    }
    if app.m.set.sec_contact != b.sec {
        crate::company::set_identity(app);
    }
}

fn dropdown(ui: &mut Ui, name: &str, options: &[(String, String)], cur: &str) -> Option<String> {
    tipped_dropdown(ui, name, options, cur, String::new())
}

/// A dropdown that says more about itself on hover ("" nothing).
fn tipped_dropdown(ui: &mut Ui, name: &str, options: &[(String, String)], cur: &str, tip: String) -> Option<String> {
    let words: Vec<String> = options.iter().map(|o| o.1.clone()).collect();
    let mut at = options.iter().position(|o| o.0 == cur).unwrap_or(0);
    let mut shown = ui.add(Select::new(&mut at, &words, t(name)).width(240.0));
    if !tip.is_empty() {
        shown = shown.on_hover_text(tip);
    }
    let changed = shown.changed();
    changed.then(|| options[at].0.clone())
}

fn choices(options: &[Choice]) -> Vec<(String, String)> {
    options.iter().map(|o| (o.key.to_string(), t(o.label))).collect()
}

fn row(ui: &mut Ui, name: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        let (r, _) = ui.allocate_exact_size(vec2(130.0, 20.0), egui::Sense::hover());
        let k = theme::palette(ui.ctx());
        rb_ui::kit::text::paint(ui.painter(), r.left_center(), egui::Align2::LEFT_CENTER, t(name), 13.0, 400, k.text);
        controls(ui);
    });
}

fn pick(ui: &mut Ui, name: &str, options: &[Choice], value: &mut String) {
    row(ui, name, |ui| {
        if let Some(v) = dropdown(ui, name, &choices(options), value) {
            *value = v;
        }
    });
}

fn check(ui: &mut Ui, on: &mut bool, name: &str) {
    ui.add(Checkbox::new(on, t(name)));
}

fn section(ui: &mut Ui, title: &str) {
    let k = theme::palette(ui.ctx());
    ui.add_space(10.0);
    ui.label(rb_ui::kit::text::rich(&t(title), 13.0, 600, k.text));
}

fn note(ui: &mut Ui, words: &str) {
    let k = theme::palette(ui.ctx());
    ui.label(rb_ui::kit::text::rich(words, 12.0, 400, k.muted));
}

/// A color well: the value's, else `def`, which leaves it unset until picked.
fn well(ui: &mut Ui, label: &str, value: &mut HexColor, def: CoreColor) {
    let def = Color::from_rgba8(def.r, def.g, def.b, def.a);
    if let Some(c) = crate::drawings::color_well(ui, label.to_string(), *value, def, false) {
        *value = c;
    }
}

/// A switch, and beside it what it colors or sizes.
fn check_row(ui: &mut Ui, on: &mut bool, name: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        let used = ui.add(Checkbox::new(on, t(name))).rect.width();
        ui.add_space((130.0 - used).max(0.0));
        controls(ui);
    });
}

fn narrow(ui: &mut Ui, name: &str, options: &[Choice], cur: &str, width: f32) -> Option<String> {
    let options = choices(options);
    let words: Vec<String> = options.iter().map(|o| o.1.clone()).collect();
    let mut at = options.iter().position(|o| o.0 == cur).unwrap_or(0);
    let changed = ui.add(Select::new(&mut at, &words, t(name)).width(width)).changed();
    changed.then(|| options[at].0.clone())
}

/// Which orders are checked before they go, and where a strategy's signals
/// are sent. No account and no key is set here.
fn trade_page(app: &mut App, ui: &mut Ui) {
    section(ui, "下单确认");
    note(ui, &t("关闭后对应操作不再显示核对对话框，点击即直接提交；总开关关闭时全部跳过。"));
    let c = &mut app.m.set.order_confirm;
    let mut all = !c.skip_all;
    check_row(ui, &mut all, "启用下单确认", |_| {});
    c.skip_all = !all;
    // Each action's own, under the switch that skips them all.
    for (skip, name) in [(&mut c.skip_buy, "买入确认"), (&mut c.skip_sell, "卖出确认"), (&mut c.skip_close, "平仓确认"), (&mut c.skip_stop, "止盈止损确认"), (&mut c.skip_cancel, "撤单确认")] {
        let mut on = !*skip;
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.add_enabled(all, Checkbox::new(&mut on, t(name)));
        });
        *skip = !on;
    }
    section(ui, "策略信号通知");
    note(ui, &t("启用的策略在新收盘 K 线出现信号时，向指定地址发送一条 TradingView 风格的 JSON 警报。"));
    let auto = &mut app.m.set.auto_trade;
    check_row(ui, &mut auto.signal_hook, "启用策略信号 Webhook", |_| {});
    TextField::new(&mut auto.signal_webhook, t("信号 Webhook")).hint("https://").width(ui.available_width()).show(ui);
    note(ui, &t("格式：ticker、action、price、time、strategy 等字段；发送失败不影响下单。"));
    TextField::new(&mut auto.signal_message, t("信号内容")).hint(DEFAULT_SIGNAL_MESSAGE).rows(3).width(ui.available_width()).show(ui);
    note(ui, &tf!("可用参数：%s", SIGNAL_PLACEHOLDERS));
}

fn look_page(app: &mut App, ui: &mut Ui) {
    section(ui, "窗口");
    let was = app.m.set.chart.theme.clone();
    pick(ui, "主题", &THEMES, &mut app.m.set.chart.theme);
    if app.m.set.chart.theme != was {
        app.m.host.apply_theme(&app.m.set.chart.theme);
    }
    let lang = app.settings_ui.lang.clone();
    row(ui, "语言", |ui| {
        // each language names itself
        let options: Vec<(String, String)> =
            LANGUAGES.iter().map(|o| (o.key.into(), if o.key.is_empty() { t(o.label) } else { o.label.into() })).collect();
        if let Some(v) = dropdown(ui, "语言", &options, &lang) {
            choose_language(app, &v);
        }
    });
    let st = &mut app.m.set.chart;
    row(ui, "界面缩放", |ui| {
        let options: Vec<(String, String)> = ZOOM_STEPS.iter().map(|z| (z.to_string(), format!("{:.0}%", z * 100.0))).collect();
        let cur = if st.zoom > 0.0 { st.zoom } else { 1.0 };
        let key = |k| rb_core::keys::key_text(k);
        let tip = tf!("整个窗口的文字、图标和图表一起放大缩小；也可以按 %s 和 %s，%s 回到实际大小", key("Cmd+="), key("Cmd+-"), key("Cmd+0"));
        if let Some(v) = tipped_dropdown(ui, "界面缩放", &options, &cur.to_string(), tip) {
            st.zoom = v.parse().unwrap_or(1.0);
        }
    });
    row(ui, "标签宽度", |ui| {
        let cur = if st.tab_width == 0.0 { String::new() } else { st.tab_width.to_string() };
        let tip = t("顶部每个标签的宽度；标签多到放不下时一起变窄，文字放不下以省略号结尾");
        if let Some(v) = tipped_dropdown(ui, "标签宽度", &choices(&TAB_WIDTHS), &cur, tip) {
            st.tab_width = v.parse().unwrap_or(0.0);
        }
    });
    row(ui, "自选列表", |ui| {
        let tip = t("搜索框和自选列表放在哪里；顶栏右边的按钮也能换，放在下方时拖它的上沿调高度");
        if let Some(v) = tipped_dropdown(ui, "自选列表", &choices(&WATCH_PLACES), &st.watchlist, tip) {
            st.watchlist = v;
        }
    });
}

fn candles_page(app: &mut App, ui: &mut Ui) {
    let dark = app.dark;
    let def = theme_palette(dark);
    let sample = app.m.active_cell().bars.last().map(|b| b.c);
    let step = sample.map_or(0.01, |c| 10f64.powi(-(app.m.chart_decimals(c).clamp(0, 12) as i32)).max(1e-8));
    let st = &mut app.m.set.chart;
    section(ui, "类型");
    pick(ui, "图表类型", &CHART_TYPES[..CHART_TYPES.len() - 1], &mut st.kind);
    if st.kind == "renko" {
        row(ui, "砖块大小", |ui| {
            ui.add(NumberField::new(&mut st.renko_box, t("砖块大小")).range(0.0..=1e12).step(step).width(170.0));
            note(ui, &t("0 为自动 (ATR)"));
        });
        check(ui, &mut st.renko_wicks, "显示影线");
        note(ui, &t("最高价和最低价会含影线，指标、策略回测和正在跑的自动交易都跟着变"));
    }
    section(ui, "颜色");
    let unset = HexColor::default;
    row(ui, "快速配色", |ui| {
        if ui.add(Button::new(t("绿涨红跌"))).clicked() {
            st.colors(unset(), unset(), unset());
        }
        if ui.add(Button::new(t("红涨绿跌"))).clicked() {
            st.colors(def.down.into(), def.up.into(), unset());
        }
        if ui.add(Button::new(t("白涨黑跌"))).clicked() {
            st.mono(dark);
        }
    });
    let pair = |ui: &mut Ui, name: &str, up: &mut HexColor, down: &mut HexColor, defs: (CoreColor, CoreColor)| {
        well(ui, &tf!("%s%s颜色", t(name), t("上涨")), up, defs.0);
        well(ui, &tf!("%s%s颜色", t(name), t("下跌")), down, defs.1);
    };
    check_row(ui, &mut st.body, "实体", |ui| pair(ui, "实体", &mut st.up, &mut st.down, (def.up, def.down)));
    // unset borders and wicks follow the bodies
    let bars = (st.up.or(def.up), st.down.or(def.down));
    check_row(ui, &mut st.borders, "边框", |ui| pair(ui, "边框", &mut st.border_up, &mut st.border_down, bars));
    check_row(ui, &mut st.wick, "影线", |ui| pair(ui, "影线", &mut st.wick_up, &mut st.wick_down, bars));
    row(ui, "折线和面积", |ui| well(ui, &t("折线"), &mut st.line, def.accent));
    row(ui, "标签和文字", |ui| {
        let tip = t("价格标签、图例和涨跌数字用的颜色；实体颜色和背景太接近时，自动换成边框色");
        if let Some(v) = tipped_dropdown(ui, "标签和文字", &choices(&INK_MODES), &st.ink, tip) {
            st.ink = v;
        }
    });
    if st.ink == "custom" {
        let mut palette = def;
        (palette.body_up, palette.body_down) = (st.up.or(def.up), st.down.or(def.down));
        let auto = Style { ink: String::new(), ..st.clone() };
        let shown = palette.with_ink(&auto, st.background.or(def.bg));
        row(ui, "文字颜色", |ui| {
            well(ui, &tf!("%s%s颜色", t("文字"), t("上涨")), &mut st.ink_up, shown.up);
            well(ui, &tf!("%s%s颜色", t("文字"), t("下跌")), &mut st.ink_down, shown.down);
        });
    }
    check(ui, &mut st.prev_close, "按前收盘价着色");
    section(ui, "显示");
    check(ui, &mut st.volume, "成交量");
    row(ui, "价格精度", |ui| {
        if let Some(v) = dropdown(ui, "价格精度", &choices(&PRECISIONS), &st.precision.to_string()) {
            st.precision = v.parse().unwrap_or(-1);
        }
    });
    ui.add(Checkbox::new(&mut st.click_intraday, t("单击 K 线打开分时"))).on_hover_text(t("日线上双击一根 K 线总能打开那天的分时；勾上后单击也行"));
}

fn chart_page(app: &mut App, ui: &mut Ui) {
    let k = theme_palette(app.dark);
    let st = &mut app.m.set.chart;
    section(ui, "背景和网格");
    row(ui, "背景", |ui| well(ui, &t("背景"), &mut st.background, k.bg));
    check_row(ui, &mut st.vert_grid, "垂直网格线", |ui| well(ui, &t("垂直网格线颜色"), &mut st.vert_color, k.grid));
    check_row(ui, &mut st.horz_grid, "水平网格线", |ui| well(ui, &t("水平网格线颜色"), &mut st.horz_color, k.grid));
    check_row(ui, &mut st.breaks, "交易日分隔线", |ui| {
        well(ui, &t("分隔线颜色"), &mut st.break_color, k.breaks());
        if let Some(v) = narrow(ui, "分隔线线型", &CROSS_STYLES, &st.break_style, 110.0) {
            st.break_style = v;
        }
        if let Some(v) = narrow(ui, "分隔线粗细", &LINE_WIDTHS, &st.break_width.to_string(), 90.0) {
            st.break_width = v.parse().unwrap_or(1);
        }
    });
    row(ui, "十字光标", |ui| {
        well(ui, &t("十字光标颜色"), &mut st.cross, k.cross);
        if let Some(v) = narrow(ui, "十字光标线型", &CROSS_STYLES, &st.cross_style, 110.0) {
            st.cross_style = v;
        }
    });
    check_row(ui, &mut st.watermark, "水印", |ui| {
        well(ui, &t("水印颜色"), &mut st.watermark_color, k.text.alpha(0.07));
        let cur = if st.watermark_size == 0.0 { String::new() } else { st.watermark_size.to_string() };
        if let Some(v) = narrow(ui, "水印大小", &WATERMARK_SIZES, &cur, 90.0) {
            st.watermark_size = v.parse().unwrap_or(0.0);
        }
    });
    section(ui, "图例");
    check(ui, &mut st.title, "商品名称和周期");
    if st.title {
        ui.indent("logo", |ui| check(ui, &mut st.logo, "商品图标"));
    }
    check(ui, &mut st.values, "开高低收");
    check(ui, &mut st.change, "K线涨跌");
    check(ui, &mut st.volume_value, "成交量");
    check(ui, &mut st.ind_titles, "指标名称");
    if st.ind_titles {
        ui.indent("inputs", |ui| check(ui, &mut st.ind_inputs, "指标输入"));
    }
    check(ui, &mut st.ind_legend_values, "指标数值");
    section(ui, "边距");
    for (name, v, hi, unit) in [("顶部", &mut st.top_margin, 40.0, "%"), ("底部", &mut st.bottom_margin, 60.0, "%"), ("右侧", &mut st.right_bars, 200.0, "根K线")] {
        row(ui, name, |ui| {
            ui.add(NumberField::new(v, t(name)).range(0.0..=hi).width(170.0));
            note(ui, &t(unit));
        });
    }
    check(ui, &mut st.lock_edges, "拖动和缩放不越过首尾K线");
}

/// When a day may begin for the day lines. UTC's midnight reads in the
/// chart's time too, unless the chart tells time in UTC.
fn day_starts(st: &Style, now: i64) -> [(String, String); 2] {
    let at = st.loc().at(now - now.rem_euclid(86_400_000)).format("%H:%M").to_string();
    let utc = if at == "00:00" { t("UTC 0 点（币安日线开盘）") } else { tf!("UTC 0 点（图表时间 %s，币安日线开盘）", at) };
    [(String::new(), t("图表时区 0 点")), ("utc".into(), utc)]
}

fn scales_page(app: &mut App, ui: &mut Ui) {
    let k = theme_palette(app.dark);
    let now = app.m.now();
    let st = &mut app.m.set.chart;
    section(ui, "价格坐标");
    pick(ui, "坐标模式", &SCALE_MODES, &mut st.scale);
    let mut auto = !st.hold_scale;
    ui.add(Checkbox::new(&mut auto, t("新开图表默认开启")))
        .on_hover_text(t("不勾时，新开的图表和换品种、换周期后，价格坐标固定在第一次显示的范围，不跟着 K 线缩放；右键菜单的「自动缩放价格」随时可以打开"));
    st.hold_scale = !auto;
    check(ui, &mut st.price_only, "仅缩放 K 线");
    pick(ui, "自动和对数按钮", &BUTTON_MODES, &mut st.buttons);
    row(ui, "坐标文字", |ui| {
        well(ui, &t("坐标文字颜色"), &mut st.text_color, k.muted);
        if let Some(v) = narrow(ui, "坐标文字大小", &TEXT_SIZES, &(st.text_size as i64).to_string(), 120.0) {
            st.text_size = v.parse().unwrap_or(12.0);
        }
    });
    check(ui, &mut st.no_overlap, "无重叠标签");
    section(ui, "价格标签和价格线");
    pick(ui, "最新价", &LAST_PRICES, &mut st.last_price);
    row(ui, "可见范围的高低点", |ui| {
        check(ui, &mut st.high_low_marks, "K 线旁");
        check(ui, &mut st.high_low, "价格轴上");
    });
    check(ui, &mut st.countdown, "当前K线结束倒计时");
    check(ui, &mut st.ind_values, "指标最新值");
    section(ui, "时间");
    pick(ui, "时区", &TIME_ZONES, &mut st.zone);
    row(ui, "一天的起点", |ui| {
        if let Some(v) = dropdown(ui, "一天的起点", &day_starts(st, now), &st.break_zone) {
            st.break_zone = v;
        }
    });
    pick(ui, "日期格式", &DATE_FORMATS, &mut st.date_format);
    let mut clock = if st.clock12 { "12".to_string() } else { String::new() };
    pick(ui, "时间格式", &CLOCKS, &mut clock);
    st.clock12 = clock == "12";
    check(ui, &mut st.weekday, "标签上的星期几");
}

fn field(ui: &mut Ui, label: &str, name: &str, value: &mut String, password: bool) {
    row(ui, label, |ui| {
        let mut f = TextField::new(value, t(name)).width(260.0);
        if password {
            f = f.password();
        }
        f.show(ui);
    });
}

/// Asks the EDGAR service who it is, to say whether it runs.
fn check_service(app: &mut App, ctx: &egui::Context) {
    let Some(handle) = app.runtime.clone() else { return };
    let settings = rb_edgar::Settings { identity: sec_identity(app), ..Default::default() };
    let (out, ctx) = (app.settings_ui.service.clone(), ctx.clone());
    *out.lock() = t("正在启动 EDGAR 数据服务…");
    handle.spawn(async move {
        let words = match rb_edgar::Client::new(settings).hello().await {
            Ok(h) => tf!("运行正常：edgartools %s，Python %s", h.edgartools, h.python),
            Err(e) => tf!("启动失败：%s", e.to_string()),
        };
        *out.lock() = words;
        ctx.request_repaint();
    });
}

fn data_page(app: &mut App, ui: &mut Ui) {
    section(ui, "SEC EDGAR");
    note(ui, &t("SEC 要求访问者留下姓名和邮箱；只发给 SEC。"));
    let s = &mut app.m.set;
    field(ui, "姓名", "SEC 联系人姓名", &mut s.sec_contact.name, false);
    field(ui, "邮箱", "SEC 联系邮箱", &mut s.sec_contact.email, false);
    let said = app.settings_ui.service.lock().clone();
    let mut ask = false;
    row(ui, "数据服务", |ui| ask = ui.add(Button::new(t("检查服务"))).clicked());
    if !said.is_empty() {
        note(ui, &said);
    }
    if ask {
        check_service(app, ui.ctx());
    }
    let mut marks = !app.m.set.edgar_marks_off;
    check(ui, &mut marks, "EDGAR 标记");
    app.m.set.edgar_marks_off = !marks;
    check(ui, &mut app.m.set.analyst_lines, "分析师目标价");
    section(ui, "A 股数据源");
    let s = &mut app.m.set;
    row(ui, "A 股数据源", |ui| {
        if let Some(v) = dropdown(ui, "A 股数据源", &choices(&rb_core::ashare_source::ASHARE_SOURCE_OPTIONS), s.ashare_source.as_str()) {
            s.ashare_source = v.as_str().into();
        }
    });
    section(ui, "国内期货");
    let s = &mut app.m.set;
    field(ui, "快期账号", "快期账号", &mut s.tq_user, false);
    field(ui, "密码", "快期密码", &mut s.tq_pass, true);
    section(ui, "Oanda");
    let env = if s.oanda.live { "live" } else { "practice" };
    row(ui, "环境", |ui| {
        if let Some(v) = dropdown(ui, "环境", &choices(&OANDA_ENVS), env) {
            s.oanda.live = v == "live";
        }
    });
    field(ui, "账号", "账号", &mut s.oanda.account, false);
    field(ui, "API Token", "API Token", &mut s.oanda.token, true);
    twelve_section(app, ui);
}

/// twelve.go's section: the user's own Twelve Data key, whether to prefer it,
/// and its test.
fn twelve_section(app: &mut App, ui: &mut Ui) {
    section(ui, "Twelve Data（自带 API Key）");
    note(ui, &t("填上你自己的 Twelve Data API Key，外汇和免费源晚到的市场（欧股、日股、韩股、巴西股）就改从 Twelve Data 取：实时价格和更长的历史 K 线。不填或不勾选时，一切照旧用免费行情源。"));
    let before = app.m.set.twelve_data.key.clone();
    field(ui, "API Key", "Twelve Data API Key", &mut app.m.set.twelve_data.key, true);
    if app.m.set.twelve_data.key != before {
        app.m.twelve_check = Default::default();
    }
    check(ui, &mut app.m.set.twelve_data.first, "优先用于外汇与延迟市场");
    let said = app.m.twelve_check.clone();
    let mut ask = false;
    row(ui, "连接", |ui| {
        ask = ui.add_enabled(!said.busy, Button::new(t("测试连接"))).clicked();
        if !said.text.is_empty() {
            let k = theme::palette(ui.ctx());
            let color = if said.ok { k.up } else if said.busy { k.muted } else { k.down };
            ui.add(egui::Label::new(rb_ui::kit::text::rich(said.text.clone(), 12.0, 400, color)).wrap());
        }
    });
    if ask {
        app.m.check_twelve();
    }
    note(ui, &t("Key 只存在这台电脑的设置文件里，导出和同步都不带走它。免费套餐有外汇的实时行情，每天 800 次额度；欧股等交易所要 Twelve Data 的付费套餐。"));
    if ui.link(t("没有 Key？到 Twelve Data 免费注册")).clicked() {
        app.m.host.open_url("https://twelvedata.com/register");
    }
}

/// The bars kept for good: whether, and what there is.
fn history_page(app: &mut App, ui: &mut Ui) {
    section(ui, "永久保存的历史数据");
    let mut keep = !app.m.set.no_history;
    check(ui, &mut keep, "永久保存看过的行情和自选列表的行情");
    if keep == app.m.set.no_history {
        app.m.set.no_history = !keep;
        app.m.sync_history();
    }
    note(ui, &t("数据源会丢掉旧数据：Yahoo 的 1 分钟线约留 30 天，5 分钟线 60 天，小时线 2 年。这里保存的从不删除；图表往回拖过数据源的尽头时会接着用。应用打开时，自选列表里的品种每天自动补一次。"));
    let kept = app.settings_ui.kept.lock().clone();
    if let Some(kept) = kept {
        let bytes = kept.iter().map(|k| k.bytes).sum();
        let bars: usize = kept.iter().map(|k| k.bars).sum();
        let markets: std::collections::BTreeSet<&str> = kept.iter().map(|k| k.key.symbol.as_str()).collect();
        ui.label(tf!("%d 个标的，%d 根K线，共 %s", markets.len(), bars, kline_bytes(bytes)));
        egui::ScrollArea::vertical().id_salt("kept").max_height(180.0).show(ui, |ui| {
            let day = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| rb_ui::kit::calendar::day_name(d.date_naive())).unwrap_or_default();
            for k in kept.iter() {
                let size = rb_core::chart::interval_of(&k.key.interval).map_or(k.key.interval.clone(), |iv| iv.name());
                note(ui, &format!("{}  {size}  {} – {}  ({})", k.key.symbol, day(k.from), day(k.to), k.bars));
            }
        });
    }
    if ui.add(Button::new(t("打开历史数据文件夹"))).clicked()
        && let Some(dir) = app.m.file.parent()
    {
        app.m.host.open_path(&dir.join("history"));
    }
}

/// The bars kept on this computer: how big a file may get, and what is kept.
fn cache_page(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    section(ui, "本地K线缓存");
    note(ui, &t("按交易所、标的、周期和数据配置分别限制每个 data.json，不是整个缓存目录的总上限。"));
    let input = &mut app.m.settings_dialog.kline_cache_input;
    row(ui, "单文件上限", |ui| {
        TextField::new(input, t("单文件上限")).hint(DEFAULT_KLINE_CACHE_MB.to_string()).width(100.0).show(ui);
        ui.label("MiB");
    });
    if validate_kline_cache_input(input).is_none() {
        ui.label(rb_ui::kit::text::rich(tf!("请输入 1–%d 的整数", MAX_KLINE_CACHE_MB), 12.0, 400, k.down));
    } else {
        note(ui, &tf!("1–%d MiB，留空默认 %d MiB", MAX_KLINE_CACHE_MB, DEFAULT_KLINE_CACHE_MB));
    }
    note(ui, &t("确认后，下次读写文件时应用新上限，保留时间最新的K线；淘汰的历史数据仍可按需下载。"));

    section(ui, "缓存管理");
    note(ui, &t("仅自选列表中的标的保存K线。移出所有列表后保留24小时，重新加入会取消清理。"));
    note(ui, &t("清理立即生效，不受设置确认或取消影响。重新打开自选标的可重新缓存。"));
    let v = app.settings_ui.klines.lock().clone();
    if ui.add(Button::new(t("刷新缓存列表"))).clicked() {
        app.m.refresh_kline_cache(&app.settings_ui.klines);
    }
    if v.loading {
        note(ui, &t("正在读取缓存…"));
        return;
    }
    if !v.err.is_empty() {
        ui.label(rb_ui::kit::text::rich(t("缓存读取或清理失败，请重试"), 13.0, 400, k.down));
        note(ui, &v.err);
    }
    let total = v.rows.iter().map(|r| r.bytes).sum();
    ui.label(tf!("%d 个标的，共 %s", v.rows.len(), kline_bytes(total)));
    if v.rows.is_empty() {
        note(ui, &t("暂无K线缓存"));
    }
    for r in &v.rows {
        let id = &r.identity;
        ui.separator();
        ui.label(rb_ui::kit::text::rich(&id.symbol, 14.0, 600, k.text));
        note(ui, &format!("{} / {}", id.source, id.market));
        let periods: Vec<String> = r.intervals.iter().map(|p| kline_period_name(p)).collect();
        ui.label(tf!("%s · %d 个周期：%s", kline_bytes(r.bytes), r.intervals.len(), periods.join(", ")));
        let status = if r.watched {
            t("自选中")
        } else {
            match chrono::DateTime::from_timestamp_millis(r.deadline).filter(|_| r.deadline != 0) {
                Some(at) => tf!("移出自选，清理时间：%s", at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %Z").to_string()),
                None => t("清理时间待确认"),
            }
        };
        note(ui, &status);
        if v.confirm.as_ref() == Some(id) {
            ui.label(t("清理此标的所有周期和数据配置的缓存？"));
            ui.horizontal(|ui| {
                if ui.add(Button::new(t("取消清理"))).clicked() {
                    app.settings_ui.klines.lock().confirm = None;
                }
                if ui.add(Button::new(t("确认清理")).danger()).clicked() {
                    app.m.clear_kline_cache(&app.settings_ui.klines, id.clone());
                }
            });
        } else if ui.push_id((&id.source, &id.market, &id.symbol), |ui| ui.add(Button::new(t("清理缓存")).name(tf!("清理 %s 缓存", id.symbol)))).inner.clicked() {
            app.settings_ui.klines.lock().confirm = Some(id.clone());
        }
    }
}

/// The local HTTP API that AI assistants and scripts on this machine drive the
/// charts through.
fn api_page(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    section(ui, "本地 AI / Agent 接口");
    note(ui, &t("供本机 AI 助手或脚本读取图表状态、K 线、截图，并切换品种、添加警报、画线与记录交易笔记。仅监听 127.0.0.1 本机回环地址，不会暴露到局域网。"));
    check(ui, &mut app.m.set.local_api, "启用本地 HTTP API（仅限 127.0.0.1）");
    let input = &mut app.m.settings_dialog.api_port_input;
    row(ui, "API 端口", |ui| {
        TextField::new(input, t("API 端口")).width(120.0).show(ui);
    });
    if validate_port_input(input).is_some() {
        note(ui, &t("默认 19837，点「确认」后生效"));
    } else {
        ui.label(rb_ui::kit::text::rich(&t("端口需为 1024–65535 的整数，留空默认 19837"), 12.0, 400, k.down));
    }
    let (color, status) = if app.m.api.server.is_some() {
        (k.up, tf!("运行中：http://%s", app.m.api.addr.as_str()))
    } else if !app.m.api.err.is_empty() {
        (k.down, tf!("启动失败：%s", app.m.api.err.as_str()))
    } else {
        (k.muted, t("未启用"))
    };
    row(ui, "状态", |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, color.to32());
        ui.label(rb_ui::kit::text::rich(&status, 12.5, 400, k.text));
    });
    section(ui, "可用接口");
    for (method, paths) in [
        ("GET", "/api/state  /api/bars  /api/export.csv  /api/snapshot.png  /api/notes  /api/edgar"),
        ("POST", "/api/chart  /api/alert  /api/drawing  /api/notes"),
        ("MCP", "POST /mcp"),
    ] {
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(40.0, 16.0), egui::Sense::hover());
            rb_ui::kit::text::paint(ui.painter(), r.left_center(), egui::Align2::LEFT_CENTER, method, 11.5, 700, k.accent);
            ui.add(egui::Label::new(rb_ui::kit::text::rich(paths, 12.0, 400, k.text)).wrap());
        });
    }
    section(ui, "MCP");
    note(ui, &t("Claude Code 等 MCP 客户端可把 Stork Market 当工具用：读图表状态、K 线、足迹、永续的持仓量与资金费率、爆仓和爆仓价位估算、公司的 SEC EDGAR 数据，也能读你的 Pine 脚本、检查能不能编译。这些工具不下单。先启用上面的本地 API，再点「复制」，到终端粘贴运行："));
    let port = local_api_port(validate_port_input(&app.m.settings_dialog.api_port_input).unwrap_or(app.m.set.local_api_port));
    let command = |key: &str| format!("claude mcp add --transport http rustbar http://127.0.0.1:{port}/mcp --header \"Authorization: Bearer {key}\"");
    ui.add(egui::Label::new(rb_ui::kit::text::rich(&command("••••••"), 12.0, 400, k.text)).wrap());
    if ui.add(Button::new(t("复制"))).clicked() {
        app.m.ensure_local_api_key();
        app.m.host.copy_text(&command(&app.m.set.local_api_key));
        app.toasts.info(t("已复制"));
    }
    note(ui, &tf!("工具：%s", rb_core::mcp::tool_names()));
    check(ui, &mut app.m.set.ai_scripts, "允许 AI 修改脚本");
    note(ui, &t("允许后，AI 可以新建和改写你的 Pine 脚本。改写前的版本留在脚本文件夹的 backup 里；编译不过的不会保存；正在自动交易或往 Webhook 发信号的脚本不能改。以前添加过 OpenBar 的，要先删掉再用上面的命令重新添加。"));
}

fn sync_page(app: &mut App, ui: &mut Ui) {
    section(ui, "配置文件");
    note(ui, &t("自选、版面、指标模板、画线、警报、笔记和自己的指标脚本存成一个文件，在另一台电脑上导入。快期账号和本地接口留在这台电脑上。"));
    ui.horizontal(|ui| {
        if ui.add(Button::new(t("导出配置…"))).clicked() {
            export_bundle(app);
        }
        if ui.add(Button::new(t("导入配置…"))).clicked() {
            import_bundle(app);
        }
    });
    section(ui, "同步文件夹");
    note(ui, &t("每台电脑都选同一个由 iCloud 云盘、OneDrive、Dropbox 或 Syncthing 同步的文件夹：一台改了设置，别的电脑几秒后跟着变。不用账号，也不经过服务器。"));
    row(ui, "文件夹", |ui| {
        let dir = app.m.set.sync_dir.clone();
        note(ui, &if dir.is_empty() { t("未设置") } else { dir.clone() });
        if ui.add(Button::new(t("选择…")).name(t("选择同步文件夹"))).clicked() {
            match app.m.host.pick_dir() {
                Ok(dir) if !dir.is_empty() => app.m.choose_sync_dir(&dir),
                Ok(_) => {}
                Err(e) => app.m.sync.err = e.to_string(),
            }
        }
        if !dir.is_empty() && ui.add(Button::new(t("停止同步"))).clicked() {
            app.m.stop_sync();
        }
    });
    if let Some(saved) = app.m.sync.offer.as_ref().map(|o| o.b.saved.clone()) {
        let at = chrono::DateTime::parse_from_rfc3339(&saved).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or(saved);
        note(ui, &tf!("这个文件夹里已经有一份 %s 存的配置。用哪一份？", at));
        ui.horizontal(|ui| {
            if ui.add(Button::new(t("用文件夹里的")).primary()).clicked()
                && let Some(settings) = app.m.settle_offer(true)
            {
                start_over(app, Reload::Synced(settings));
            }
            if ui.add(Button::new(t("用这台电脑的"))).clicked() {
                app.m.settle_offer(false);
            }
            if ui.add(Button::new(t("取消")).name(t("不同步这个文件夹"))).clicked() {
                app.m.sync.offer = None;
            }
        });
    }
    if !app.m.set.sync_dir.is_empty()
        && let Some(at) = app.m.set.sync_at
    {
        let at = at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string();
        row(ui, "上次同步", |ui| note(ui, &at));
    }
    if !app.m.sync.err.is_empty() {
        let k = theme::palette(ui.ctx());
        ui.label(rb_ui::kit::text::rich(&app.m.sync.err, 12.0, 400, k.down));
    }
}

/// Closes the dialog and has the window start over.
fn start_over(app: &mut App, on: Reload) {
    if app.m.settings_dialog.dialog {
        close(app, false);
    }
    app.settings_ui.reload = Some(on);
}

fn export_bundle(app: &mut App) {
    let day = app.m.set.chart.loc().at(app.m.now()).format("%Y%m%d");
    let name = format!("OpenBar-{day}.json");
    match app.m.bundle().and_then(|data| app.m.host.save_file(FileKind::Config, &name, &data)) {
        Ok(path) if !path.is_empty() => app.toasts.info(tf!("已导出配置：%s", path)),
        Ok(_) => {}
        Err(e) => app.toasts.error(tf!("配置没导出上：%s", e.to_string())),
    }
}

fn import_bundle(app: &mut App) {
    let taken = app.m.host.open_file(FileKind::Config).and_then(|d| d.map(|d| app.m.take_bundle(&d)).transpose());
    match taken {
        Ok(Some(settings)) => start_over(app, Reload::Settings(settings)),
        Ok(None) => {}
        Err(e) => app.toasts.error(tf!("配置没导入：%s", e.to_string())),
    }
}

/// A key press as settings.json writes it.
fn accelerator_text(m: Modifiers, key: Key) -> String {
    let mut s = String::new();
    for (on, word) in [(m.command, "Cmd+"), (m.alt, "Alt+"), (m.shift, "Shift+")] {
        if on {
            s += word;
        }
    }
    s + key.name()
}

/// Takes the key pressed while a command waits for one: Esc gives up,
/// Delete or Backspace unbinds, a key already taken is refused. A letter needs
/// Cmd or Alt, as typing opens the search.
fn take_key(app: &mut App, ctx: &egui::Context) {
    let Some(cmd) = app.settings_ui.binding else { return };
    let pressed = ctx.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            Event::Key { key, pressed: true, modifiers, .. } => Some((*modifiers, *key)),
            _ => None,
        });
        if found.is_some() {
            i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_)));
        }
        found
    });
    let Some((mods, key)) = pressed else { return };
    let Some(command) = COMMANDS.iter().find(|c| c.cmd == cmd) else { return };
    app.settings_ui.refused = None;
    match key {
        Key::Escape => {}
        Key::Backspace | Key::Delete if !(mods.command || mods.alt) => bind_key(&mut app.m.set.keys, command, ""),
        _ if !(mods.command || mods.alt) => return,
        _ => {
            let text = accelerator_text(mods, key);
            match key_taken(&app.m.set.keys, command, &text) {
                Some(by) => {
                    app.settings_ui.refused = Some((cmd, by));
                    return;
                }
                None => bind_key(&mut app.m.set.keys, command, &text),
            }
        }
    }
    app.settings_ui.binding = None;
}

fn key_row(ui: &mut Ui, name: &str, controls: impl FnOnce(&mut Ui)) {
    let k = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        let (r, _) = ui.allocate_exact_size(vec2(230.0, 20.0), egui::Sense::hover());
        rb_ui::kit::text::paint(ui.painter(), r.left_center(), egui::Align2::LEFT_CENTER, t(name), 13.0, 400, k.text);
        controls(ui);
    });
}

fn keys_page(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    section(ui, "可修改的快捷键");
    note(ui, &t("点一下快捷键再按新的组合键；Esc 取消，Delete 清除，已占用的键不接受。"));
    for c in &COMMANDS {
        let key = key_of(&app.m.set.keys, c).to_string();
        let bound = key != c.def;
        let waiting = app.settings_ui.binding == Some(c.cmd);
        let words = if waiting { t("请按键…") } else if key.is_empty() { t("未设置") } else { key_text(&key) };
        key_row(ui, c.name, |ui| {
            if ui.add(Button::new(words).name(tf!("%s的快捷键", t(c.name))).min_width(150.0).selected(waiting)).clicked() {
                (app.settings_ui.binding, app.settings_ui.refused) = (Some(c.cmd), None);
            }
            if bound && ui.add(Button::new(t("重置")).name(tf!("恢复「%s」的默认快捷键", t(c.name)))).clicked() {
                bind_key(&mut app.m.set.keys, c, c.def);
            }
        });
        if let Some((cmd, by)) = app.settings_ui.refused
            && cmd == c.cmd
            && waiting
        {
            ui.label(rb_ui::kit::text::rich(&tf!("已被「%s」占用", t(by)), 12.0, 400, k.down));
        }
    }
    section(ui, "固定快捷键");
    note(ui, &t("这些键跟着正在做的事走：画线、回放、自选列表和窗口缩放，不能修改。"));
    for (group, keys) in FIXED_KEYS {
        note(ui, &t(group));
        for f in keys {
            key_row(ui, f.name, |ui| note(ui, &f.text()));
        }
    }
}

/// The logo, drawn from the picture the window's icon is.
fn logo(ui: &mut Ui) {
    let id = egui::Id::new("app-logo");
    let texture = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let icon = crate::run::icon()?;
        let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        let texture = ui.ctx().load_texture("app-logo", image, egui::TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        ui.add(egui::Image::new(&texture).fit_to_exact_size(egui::vec2(64.0, 64.0)).alt_text("Stork Market"));
    }
}

fn about_page(app: &mut App, ui: &mut Ui) {
    logo(ui);
    section(ui, "Stork Market");
    note(ui, &tf!("版本 %s", env!("CARGO_PKG_VERSION")));
    if let Some(dir) = app.m.file.parent().filter(|d| !d.as_os_str().is_empty()).map(PathBuf::from) {
        note(ui, &dir.display().to_string());
        if ui.add(Button::new(t("打开设置文件夹"))).clicked() {
            app.m.host.open_path(&dir);
        }
    }
}

fn settings_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.settings_dialog.dialog {
        return;
    }
    take_key(app, ctx);
    let height = (ctx.content_rect().height() - 170.0).clamp(240.0, 560.0);
    let out = Dialog::new("settings", t("设置")).width(680.0).show(ctx, |ui| {
        let mut done = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(140.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, label) in PAGES.iter().enumerate() {
                    let chosen = app.m.settings_dialog.page == i;
                    if ui.add(Button::new(t(label)).ghost().selected(chosen).min_width(132.0)).clicked() {
                        app.m.settings_dialog.page = i;
                        app.settings_ui.binding = None;
                    }
                }
            });
            ui.vertical(|ui| {
                let page = app.m.settings_dialog.page.min(PAGES.len() - 1);
                ScrollArea::vertical().id_salt(("settings-page", page)).min_scrolled_height(height).max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let ctx = ui.ctx().clone();
                    crate::drawings::with_colors(app, &ctx, |app| match PAGES[page] {
                        "外观" => look_page(app, ui),
                        "K线" => candles_page(app, ui),
                        "图表" => chart_page(app, ui),
                        "坐标" => scales_page(app, ui),
                        "数据源" => data_page(app, ui),
                        "历史数据" => history_page(app, ui),
                        "缓存管理" => cache_page(app, ui),
                        "本地接口" => api_page(app, ui),
                        "同步" => sync_page(app, ui),
                        "交易" => trade_page(app, ui),
                        "快捷键" => keys_page(app, ui),
                        _ => about_page(app, ui),
                    });
                });
            });
        });
        let page = app.m.settings_dialog.page;
        footer(
            ui,
            |ui| {
                // the style's pages and the keys start over
                if (page < 4 || PAGES.get(page) == Some(&"快捷键")) && ui.add(Button::new(t("恢复默认"))).clicked() {
                    if page < 4 {
                        let theme = std::mem::take(&mut app.m.set.chart.theme);
                        app.m.set.chart = Style { theme, ..default_style() };
                    } else {
                        app.m.set.keys.clear();
                    }
                }
            },
            |ui| {
                if ui.add(Button::new(t("确认")).primary().min_width(56.0)).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::new(t("取消"))).clicked() {
                    done = Some(false);
                }
            },
        );
        done
    });
    // the dialog may have closed itself from a page (an import)
    if !app.m.settings_dialog.dialog {
        return;
    }
    if let Some(keep) = out.inner.or(out.close.then_some(false)) {
        close(app, keep);
    }
}

/// Asks for the charts' picture, copied or saved.
pub fn picture(app: &mut App, copy: bool) {
    app.settings_ui.shot = Some((copy, 2));
}

/// The pixels of `area` (in points) as a PNG.
fn png_of(image: &egui::ColorImage, area: egui::Rect, ppp: f32) -> anyhow::Result<Vec<u8>> {
    let [w, h] = image.size();
    let at = |v: f32, hi: usize| ((v * ppp).round().max(0.0) as usize).min(hi);
    let (x0, y0, x1, y1) = (at(area.min.x, w), at(area.min.y, h), at(area.max.x, w), at(area.max.y, h));
    anyhow::ensure!(x1 > x0 && y1 > y0, "empty picture");
    let data: Vec<u8> = (y0..y1).flat_map(|y| image.pixels()[y * w + x0..y * w + x1].iter().flat_map(|p| [p.r(), p.g(), p.b()])).collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, (x1 - x0) as u32, (y1 - y0) as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&data)?;
    Ok(out)
}

fn file_stem(app: &App) -> String {
    let c = app.m.active_cell();
    let when = app.m.set.chart.loc().at(app.m.now()).format("%Y%m%d-%H%M%S");
    format!("{}-{}-{when}", c.symbol.replace([':', '/'], "-"), c.interval)
}

fn take_picture(app: &mut App, ctx: &egui::Context) {
    let Some((copy, wait)) = app.settings_ui.shot else { return };
    ctx.request_repaint();
    if wait > 0 {
        app.settings_ui.shot = Some((copy, wait - 1));
        return;
    }
    app.settings_ui.shot = None;
    let (area, ppp, post) = (app.area, ctx.pixels_per_point(), app.m.post());
    let name = file_stem(app) + ".png";
    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
        let png = png_of(&image, area, ppp);
        let (post, name) = (post.clone(), name.clone());
        post.post(move |m| {
            let said = png.and_then(|png| {
                if copy {
                    m.host.copy_image(&png).map(|()| t("已复制图表图片到剪贴板"))
                } else {
                    let path = m.host.save_file(FileKind::Image, &name, &png)?;
                    Ok(if path.is_empty() { path } else { tf!("已保存图表图片：%s", path) })
                }
            });
            match said {
                Ok(words) if !words.is_empty() => m.host.notify(&words, ""),
                Ok(_) => {}
                Err(e) if copy => m.host.notify(&tf!("图表图片没复制上：%s", e.to_string()), ""),
                Err(e) => m.host.notify(&tf!("图表图片没保存上：%s", e.to_string()), ""),
            }
        });
    })));
}

/// Writes the chart's bars as CSV where the user picks (agent_api.go).
pub fn export_csv(app: &mut App) {
    let bars = app.m.active_cell().bars.clone();
    if bars.is_empty() {
        app.toasts.info(t("没有可导出的 K 线数据"));
        return;
    }
    let out = format_bars_csv(&bars, app.m.set.chart.loc());
    let name = file_stem(app) + ".csv";
    match app.m.host.save_file(FileKind::Csv, &name, &out) {
        Ok(path) if !path.is_empty() => app.toasts.info(tf!("已导出 CSV：%s", path)),
        Ok(_) => {}
        Err(e) => app.toasts.error(tf!("CSV 没导出上：%s", e.to_string())),
    }
}

/// The first run's offer to take OpenBar's settings along.
fn offer_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(dir) = app.settings_ui.offer.clone() else { return };
    let out = Dialog::new("import-openbar", t("导入 OpenBar 的设置")).width(440.0).show(ctx, |ui| {
        note(ui, &t("找到了 OpenBar 的设置。复制自选、版面、画线和指标脚本到 Stork Market？API 密钥和密码不复制，OpenBar 的文件不会改动。"));
        note(ui, &dir.display().to_string());
        let mut choice = None;
        footer(ui, |_| {}, |ui| {
            if ui.add(Button::new(t("导入")).primary()).clicked() {
                choice = Some(true);
            }
            if ui.add(Button::new(t("不导入"))).clicked() {
                choice = Some(false);
            }
        });
        choice
    });
    let Some(yes) = out.inner.or(out.close.then_some(false)) else { return };
    app.settings_ui.offer = None;
    if !yes {
        app.m.save(); // not a first run any more
        return;
    }
    let file = app.m.file.clone();
    match rb_core::import_openbar::copy(&dir, &file).and_then(|()| Ok(std::fs::read(&file)?)) {
        Ok(settings) => app.settings_ui.reload = Some(Reload::Settings(settings)),
        Err(e) => app.toasts.error(tf!("配置没导入：%s", e.to_string())),
    }
}

/// Gives the local API its picture of a chart (`/api/snapshot.png`): the next
/// frame's pixels of the chart's rectangle.
fn give_snapshots(app: &mut App, ctx: &egui::Context) {
    if app.m.api.snapshot.is_some() {
        return;
    }
    let ctx = ctx.clone();
    app.m.api.snapshot = Some(Arc::new(move |bounds: rb_core::geom::Rect, reply: SnapshotReply| {
        let area = egui::Rect::from_min_size(egui::pos2(bounds.x, bounds.y), vec2(bounds.w, bounds.h));
        let (ppp, reply) = (ctx.pixels_per_point(), Mutex::new(Some(reply)));
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
            if let Some(reply) = reply.lock().take() {
                let _ = reply.send(png_of(&image, area, ppp).map_err(|e| e.to_string()));
            }
        })));
        ctx.request_repaint();
    }));
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    give_snapshots(app, ctx);
    take_picture(app, ctx);
    settings_dialog(app, ctx);
    offer_dialog(app, ctx);
    take_synced(app);
}

/// Takes what another machine wrote to the sync folder, once the user is not
/// in the middle of something.
fn take_synced(app: &mut App) {
    if app.m.sync.incoming.is_none() || app.modal_open() || app.settings_ui.reload.is_some() {
        return;
    }
    let cell = app.m.active_cell();
    if cell.drag != rb_core::cell::DRAG_NONE || cell.draw.creating.is_some() {
        return;
    }
    if let Some(settings) = app.m.take_synced() {
        app.settings_ui.reload = Some(Reload::Synced(settings));
    }
}

#[cfg(test)]
#[path = "settings_view_more_tests.rs"]
mod more_tests;

#[cfg(test)]
#[path = "twelve_tests.rs"]
mod twelve_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use egui::{Key, Modifiers};
    use parking_lot::Mutex;
    use rb_core::kline_cache::{KLINE_CACHE_VERSION, KlineCacheKey, KlineCoverage, KlineSnapshot};
    use rb_core::kline_cache_view::kline_bytes;
    use rb_lang::{t, tf};

    use crate::testing::Harness;

    #[test]
    fn the_settings_keep_the_sec_contact_on_confirm_only() {
        let mut h = Harness::new();
        for (keep, want) in [("取消", ""), ("确认", "Ann")] {
            h.click("图表设置");
            h.click("数据源");
            h.click("SEC 联系人姓名");
            h.type_text("Ann");
            h.click(keep);
            assert_eq!(h.app().m.set.sec_contact.name, want);
            assert!(!h.app().m.settings_dialog.dialog);
        }
    }

    /// A port nothing listens on just now.
    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn the_local_api_page_turns_the_server_on_and_off_on_confirm() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut h = Harness::new();
        h.app_mut().m.spawner = rb_core::spawn::Spawner::Tokio(rt.handle().clone());
        let open = |h: &mut Harness| {
            h.click("工具");
            h.click("本地 AI / API");
            assert!(h.app().m.settings_dialog.dialog);
        };
        open(&mut h);
        assert!(h.has_text("本地 AI / Agent 接口") && h.has_text("未启用"));
        assert!(h.has_text("claude mcp add --transport http rustbar http://127.0.0.1:19837/mcp --header \"Authorization: Bearer ••••••\""));
        assert!(h.has_text(&rb_core::mcp::tool_names()));
        h.click("复制");
        let key = h.app().m.set.local_api_key.clone();
        assert!(!key.is_empty() && h.host.log.lock().texts.last().is_some_and(|t| t.contains(&format!("Bearer {key}"))));
        let port = free_port();
        h.app_mut().m.settings_dialog.api_port_input = port.to_string();
        h.click("启用本地 HTTP API（仅限 127.0.0.1）");
        assert!(h.app().m.api.server.is_none(), "started before 确认");
        h.click("确认");
        assert_eq!(h.app().m.api.addr, format!("127.0.0.1:{port}"), "{}", h.app().m.api.err);
        assert_eq!(h.app().m.set.local_api_port, i64::from(port));

        open(&mut h);
        assert!(h.has_text(&format!("运行中：http://127.0.0.1:{port}")));
        h.click("启用本地 HTTP API（仅限 127.0.0.1）");
        h.click("取消");
        assert!(h.app().m.set.local_api && h.app().m.api.server.is_some(), "取消 changed it");

        open(&mut h);
        h.app_mut().m.settings_dialog.api_port_input = "80".into();
        h.run();
        assert!(h.has_text("端口需为 1024–65535 的整数"));
        h.click("确认");
        assert_eq!(h.app().m.set.local_api_port, i64::from(port), "a bad port was kept");

        open(&mut h);
        h.click("启用本地 HTTP API（仅限 127.0.0.1）");
        h.click("确认");
        assert!(!h.app().m.set.local_api && h.app().m.api.server.is_none());
    }

    #[test]
    fn the_tools_menu_exports_the_bars_as_csv() {
        let mut h = Harness::new();
        h.click("工具");
        h.click("导出 CSV 数据…");
        let log = h.host.log.lock();
        let (_, name, data) = log.saved.last().expect("nothing saved");
        assert!(name.starts_with("BTCUSDT-1h-") && name.ends_with(".csv"), "{name}");
        assert_eq!(String::from_utf8_lossy(data).lines().count(), 601);
    }

    #[test]
    fn the_camera_menu_exports_the_bars_as_csv() {
        let mut h = Harness::new();
        h.click("图表截图");
        h.click("导出 CSV 数据…");
        let log = h.host.log.lock();
        let (_, name, data) = log.saved.last().expect("nothing saved");
        assert!(name.starts_with("BTCUSDT-1h-") && name.ends_with(".csv"), "{name}");
        let text = String::from_utf8_lossy(data);
        assert!(text.starts_with("time,timestamp_ms,open,high,low,close,volume\n"));
        assert_eq!(text.lines().count(), 601);
    }

    // kline_cache_view_test.go and kline_cache_settings_test.go.

    type Held = Arc<Mutex<Vec<rb_core::spawn::Work>>>;

    /// An app whose background work waits to be run, with its cache in `dir`.
    fn cached(dir: &std::path::Path) -> (Harness, Held) {
        let mut h = Harness::new();
        let held = Held::default();
        let m = &mut h.app_mut().m;
        m.spawner = rb_core::spawn::Spawner::Hold(held.clone());
        m.icons.dir = Some(dir.into());
        m.sync_kline_policy();
        (h, held)
    }

    fn flush(h: &mut Harness, held: &Held) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        loop {
            let work: Vec<_> = std::mem::take(&mut *held.lock());
            if work.is_empty() {
                break;
            }
            for w in work {
                // timers and feeds never end: they are left after a moment
                let _ = rt.block_on(async { tokio::time::timeout(std::time::Duration::from_millis(50), w).await });
            }
            h.app_mut().m.drain();
        }
        h.run();
    }

    fn key(symbol: &str, interval: &str) -> KlineCacheKey {
        KlineCacheKey { source: "Binance".into(), market: "spot".into(), symbol: symbol.into(), interval: interval.into(), profile: "default".into() }
    }

    fn seed(h: &Harness, dir: &std::path::Path, key: &KlineCacheKey) {
        let bars = rb_core::model::fake_bars(10, 60_000);
        let coverage = vec![KlineCoverage { from: bars[0].t, to: bars[9].t }];
        let snapshot = KlineSnapshot { version: KLINE_CACHE_VERSION, key: key.clone(), bars, coverage };
        assert!(h.app().m.klines.store(&key.path(&dir.join("klines")), snapshot).is_some());
    }

    fn manager(language: &str) {
        let _lang = rb_lang::scoped(language);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("klines");
        let (mut h, held) = cached(dir.path());
        seed(&h, dir.path(), &key("BTCUSDT", "1m"));
        seed(&h, dir.path(), &key("BTCUSDT", "1h"));
        let file = key("BTCUSDT", "1h").path(&root);
        // what is beside the cache folder stays
        let beside = dir.path().join("keep.txt");
        std::fs::write(&beside, "keep").unwrap();
        crate::settings_view::open(h.app_mut(), "缓存管理");
        h.run();
        assert!(h.has_text(&t("正在读取缓存…")));
        flush(&mut h, &held);
        assert!(h.has_text("BTCUSDT") && h.has_text("Binance / spot") && h.has_text(&t("自选中")));
        let clear = tf!("清理 %s 缓存", "BTCUSDT");
        h.click(&clear);
        assert!(h.has_text(&t("清理此标的所有周期和数据配置的缓存？")));
        h.click(&t("取消清理"));
        assert!(file.exists());
        h.click(&clear);
        h.click(&t("确认清理"));
        flush(&mut h, &held);
        assert!(!key("BTCUSDT", "1h").group().dir(&root).exists() && beside.exists());
        assert!(h.has_text(&t("暂无K线缓存")));
        h.click(&t("取消"));
        crate::settings_view::open(h.app_mut(), "缓存管理");
        flush(&mut h, &held);
        seed(&h, dir.path(), &key("BTCUSDT", "1h"));
        h.click(&t("刷新缓存列表"));
        flush(&mut h, &held);
        assert_eq!(h.app().settings_ui.klines.lock().rows.len(), 1);
        h.app_mut().m.set.watch.clear();
        h.app_mut().m.set.watch_decks.clear();
        h.click(&t("刷新缓存列表"));
        flush(&mut h, &held);
        assert_ne!(h.app().settings_ui.klines.lock().rows[0].deadline, 0, "missing removal deadline");
    }

    #[test]
    fn the_cache_manager_lists_and_clears() {
        manager("zh-Hans");
        manager("en");
    }

    #[test]
    fn the_cache_manager_shows_errors_beside_healthy_rows_and_seconds() {
        let _lang = rb_lang::scoped("en");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("klines");
        let (mut h, held) = cached(dir.path());
        for iv in ["5s", "15s", "30s"] {
            seed(&h, dir.path(), &key("BTCUSDT", iv));
        }
        h.app().m.klines.scan();
        let bad = key("UNKNOWN", "1m").path(&root);
        rb_core::kline_cache::atomic_kline_write(&bad, b"corrupt").unwrap();
        crate::settings_view::open(h.app_mut(), "缓存管理");
        flush(&mut h, &held);
        let v = h.app().settings_ui.klines.lock().clone();
        assert!(!v.err.is_empty() && v.rows.len() == 1, "{v:?}");
        assert!(h.has_text(&t("缓存读取或清理失败，请重试")));
        assert!(h.has_text(&tf!("%s · %d 个周期：%s", kline_bytes(v.rows[0].bytes), 3, "15s, 30s, 5s")));
        h.click(&tf!("清理 %s 缓存", "BTCUSDT"));
        h.click(&t("确认清理"));
        flush(&mut h, &held);
        assert!(!key("BTCUSDT", "5s").path(&root).exists() && bad.exists(), "corrupt data of no known market was deleted");
    }

    fn limited(dir: &std::path::Path) -> Harness {
        let mut h = Harness::new();
        let m = &mut h.app_mut().m;
        m.set.kline_cache_mb = 24;
        m.klines.set_limit_mb(24);
        m.file = dir.join("settings.json");
        m.save();
        h
    }

    fn open_cache(h: &mut Harness) {
        h.click(&t("图表设置"));
        h.click(&t("缓存管理"));
    }

    fn type_limit(h: &mut Harness, input: &str) {
        h.click(&t("单文件上限"));
        h.key_with(Modifiers::COMMAND, Key::A);
        h.key_with(Modifiers::NONE, Key::Backspace);
        h.type_text(input);
        h.run();
    }

    fn check_limit(h: &Harness, want: i64) {
        let m = &h.app().m;
        let saved = rb_core::settings::load_settings(&m.file, None).kline_cache_mb;
        assert_eq!((m.set.kline_cache_mb, saved, m.klines.max_bytes()), (want, want, want * 1024 * 1024));
    }

    #[test]
    fn the_cache_limit_is_kept_on_confirm_only() {
        let dir = tempfile::tempdir().unwrap();
        for (input, want) in [("1", 1), ("1024", 1024), (" 32 ", 32), ("", 10), ("   ", 10)] {
            let mut h = limited(dir.path());
            open_cache(&mut h);
            assert_eq!(h.app().m.settings_dialog.kline_cache_input, "24");
            type_limit(&mut h, input);
            check_limit(&h, 24);
            h.click("确认");
            check_limit(&h, want);
            open_cache(&mut h);
            assert_eq!(h.app().m.settings_dialog.kline_cache_input, want.to_string());
        }
        for how in ["取消", "关闭", "Escape", "backdrop"] {
            let mut h = limited(dir.path());
            open_cache(&mut h);
            type_limit(&mut h, "1");
            match how {
                "Escape" => h.key_with(Modifiers::NONE, Key::Escape),
                "backdrop" => h.click_at(egui::pos2(5.0, 400.0)),
                name => h.click(name),
            }
            h.run();
            assert!(!h.app().m.settings_dialog.dialog, "{how}");
            check_limit(&h, 24);
        }
    }

    #[test]
    fn an_invalid_cache_limit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for input in ["0", "-1", "1025", "1.5", "abc", "10 MiB", "999999999999999999999999"] {
            let mut h = limited(dir.path());
            open_cache(&mut h);
            type_limit(&mut h, input);
            assert!(h.has_text("请输入 1–1024 的整数"), "{input}");
            h.click("确认");
            check_limit(&h, 24);
            assert!(h.has_text("缓存上限无效，已保留原值"));
        }
        for value in [0, -1, 1025] {
            let mut h = Harness::new();
            h.app_mut().m.set.kline_cache_mb = value;
            open_cache(&mut h);
            assert_eq!((h.app().m.settings_dialog.kline_cache_input.as_str(), h.app().m.set.kline_cache_mb), ("10", value));
        }
    }

    #[test]
    fn the_cache_settings_speak_english() {
        let _lang = rb_lang::scoped("en");
        let dir = tempfile::tempdir().unwrap();
        let mut h = limited(dir.path());
        h.click("Chart settings");
        h.click("Cache manager");
        for text in ["Local bar cache", "Per-file limit", "MiB", "1–1024 MiB; blank uses 10 MiB"] {
            assert!(h.has_text(text), "missing {text}");
        }
        type_limit(&mut h, "0");
        assert!(h.has_text("Enter an integer from 1 to 1024"));
        h.click("OK");
        check_limit(&h, 24);
        assert!(h.has_text("Invalid cache limit; kept previous value"));
    }

    #[test]
    fn the_cache_limits_draft_survives_the_pages() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = limited(dir.path());
        h.click("图表设置");
        h.click("数据源");
        assert!(!h.has("单文件上限") && !h.has_text("本地K线缓存"));
        h.click("缓存管理");
        type_limit(&mut h, "32");
        h.click("刷新缓存列表");
        h.click("数据源");
        h.click("缓存管理");
        assert_eq!(h.app().m.settings_dialog.kline_cache_input, "32");
        h.click("确认");
        check_limit(&h, 32);
    }

    // settings_test.go: kept or put back, the defaults, and the chart's menu.

    fn open(h: &mut Harness, page: &str) {
        h.click("图表设置");
        h.click_last(page); // the chart is named 图表 too
    }

    #[test]
    fn settings_are_put_back_by_cancel_and_kept_by_confirm() {
        let mut h = Harness::new();
        h.app_mut().m.set.chart.buttons = "never".into();
        open(&mut h, "图表");
        h.click("水印");
        h.click("外观");
        h.click("主题");
        h.click("深色");
        assert!(h.app().m.set.chart.watermark && h.app().m.set.chart.theme == "dark", "not shown at once");
        h.click("取消");
        assert!(!h.app().m.set.chart.watermark && h.app().m.set.chart.theme.is_empty());
        open(&mut h, "图表");
        h.click("开高低收");
        h.key(Key::Escape);
        assert!(h.app().m.set.chart.values && !h.has("确认"), "Escape did not cancel");
        open(&mut h, "坐标");
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().scale = rb_core::chart::Prices { manual: true, lo: 1.0, hi: 2.0 };
        h.click("坐标模式");
        h.click_last("对数");
        h.click("确认");
        assert_eq!(h.app().m.set.chart.scale, "log");
        assert!(!h.app().m.active_cell().scale.manual && !h.has("确认"));
    }

    #[test]
    fn reset_brings_back_the_defaults_but_not_the_theme() {
        let mut h = Harness::new();
        let st = &mut h.app_mut().m.set.chart;
        (st.kind, st.theme, st.up) = ("bars".into(), "light".into(), rb_core::style::HexColor::parse("#123456").unwrap());
        h.run();
        open(&mut h, "K线");
        h.click("恢复默认");
        let want = rb_core::style::Style { theme: "light".into(), ..rb_core::style::default_style() };
        assert_eq!(h.app().m.set.chart, want);
    }

    #[test]
    fn an_old_settings_file_keeps_the_new_defaults() {
        use rb_core::settings::parse_settings;
        let old = parse_settings(br#"{"Symbol":"ETHUSDT","Interval":"4h","Watch":["ETHUSDT"]}"#);
        assert_eq!(old.chart, rb_core::style::default_style());
        assert_eq!(old.charts[0].symbol, "ETHUSDT");
        let some = parse_settings(br##"{"Chart":{"Type":"line","Up":"#ff0000","TextSize":99,"Volume":false}}"##);
        let d = rb_core::style::default_style();
        assert_eq!((some.chart.kind.as_str(), some.chart.volume, some.chart.body, some.chart.text_size), ("line", false, true, d.text_size));
        assert_eq!(some.chart.up, rb_core::style::HexColor::parse("#ff0000").unwrap());
        assert_eq!(some.auto_trade.signal_message, rb_core::settings::default_settings().auto_trade.signal_message);
    }

    #[test]
    fn colors_are_written_as_hex_with_alpha_only_when_needed() {
        use rb_core::style::{HexColor, Style, default_style};
        let mut st = default_style();
        (st.up, st.cross) = (HexColor::parse("#f23645").unwrap(), HexColor::parse("#11223380").unwrap());
        let data = serde_json::to_string(&st).unwrap();
        for want in [r##""Up":"#f23645""##, r##""Cross":"#11223380""##, r#""Down":"""#] {
            assert!(data.contains(want), "{want} in {data}");
        }
        let back: Style = serde_json::from_str(&data).unwrap();
        assert!(back.up == st.up && back.cross.a == 128 && !back.down.set);
    }

    #[test]
    fn the_right_margin_follows_at_the_newest_bar_only() {
        let mut h = Harness::new();
        h.app_mut().m.set.chart.right_bars = 20.0;
        h.app_mut().m.publish_ui();
        h.run();
        assert_eq!(h.app().m.active_cell().view.offset, 20.0);
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().view.offset = -50.0;
        h.app_mut().m.set.chart.right_bars = 2.0;
        h.app_mut().m.publish_ui();
        h.run();
        assert_eq!(h.app().m.active_cell().view.offset, -50.0);
    }

    #[test]
    fn new_charts_hold_their_scale_once_set_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = Harness::new();
        h.app_mut().m.file = dir.path().join("settings.json");
        let pan = |h: &mut Harness| {
            h.app_mut().m.open("ETHUSDT", "1h");
            let id = h.app().m.active_id();
            let c = h.app_mut().m.cell_mut(id).unwrap();
            (c.bars, c.loading, c.at_start) = (Arc::new(rb_core::model::fake_bars(600, 3_600_000)), false, true);
            c.repaint_data();
            h.run();
            let before = h.app().m.active_cell().shown;
            let c = h.app_mut().m.cell_mut(id).unwrap();
            c.view.offset += 200.0;
            c.repaint_data();
            h.run();
            (before, h.app().m.active_cell().shown)
        };
        let (before, after) = pan(&mut h);
        assert!(!h.app().m.active_cell().scale.manual && before != after);
        open(&mut h, "坐标");
        h.click("新开图表默认开启");
        h.click("确认");
        assert!(rb_core::settings::load_settings(&dir.path().join("settings.json"), None).chart.hold_scale);
        h.app_mut().m.open("BTCUSDT", "1h");
        let (before, after) = pan(&mut h);
        assert!(h.app().m.active_cell().scale.manual && before.hi > before.lo && before == after, "{before:?} {after:?}");
    }

    #[test]
    fn the_chart_menu_sets_the_scale_resets_and_opens_its_dialogs() {
        let mut h = Harness::new();
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().view.offset = -100.0;
        let at = h.xy(400.0, 300.0);
        let choose = |h: &mut Harness, item: &str| {
            h.kit.run_steps(30);
            h.right_click_at(at);
            h.click_last(item);
        };
        choose(&mut h, "百分比坐标");
        assert_eq!(h.app().m.set.chart.scale, "percent");
        choose(&mut h, "重置图表");
        assert_eq!(h.app().m.active_cell().view.offset, h.app().m.home());
        choose(&mut h, "设置…");
        assert!(h.has("确认"), "no settings dialog");
        h.click("取消");
        h.kit.run_steps(30);
        h.right_click_at(at);
        assert!(h.has_text("添加警报"));
    }
}
