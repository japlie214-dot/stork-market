//! How the chart looks (style.go) and the colors it looks with (draw.go's
//! palette). Owner: settings.

use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use rb_lang::t;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{model::Model, tabs::{TAB_MIN_WIDTH, TAB_WIDTH}, view};

/// Straight (not premultiplied) RGBA.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    /// `a` from 0 to 1, as MyGo's `style.RGBA`.
    pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self { r, g, b, a: (a.clamp(0.0, 1.0) * 255.0).round() as u8 }
    }
    /// "#rrggbb" or "#rrggbbaa"; unset (all zero) for anything else.
    pub fn hex(s: &str) -> Self {
        HexColor::parse(s).map_or_else(Self::default, |h| h.color())
    }
    /// The color at alpha `a`, 0 to 1.
    pub fn alpha(self, a: f32) -> Self {
        Self::rgba(self.r, self.g, self.b, a)
    }
    /// `t` of the way from this color to `o`.
    pub fn mix(self, o: Color, t: f32) -> Self {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Self { r: m(self.r, o.r), g: m(self.g, o.g), b: m(self.b, o.b), a: m(self.a, o.a) }
    }
}

/// A color as settings.json keeps it, "#rrggbb" or "#rrggbbaa"; unset, it is
/// "". `set` tells a chosen fully transparent black from unset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct HexColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub set: bool,
}

impl HexColor {
    pub fn is_set(&self) -> bool {
        self.set || self.r != 0 || self.g != 0 || self.b != 0 || self.a != 0
    }
    pub fn color(&self) -> Color {
        Color { r: self.r, g: self.g, b: self.b, a: self.a }
    }
    /// The color, or `def` while it is unset.
    pub fn or(&self, def: Color) -> Color {
        if self.is_set() { self.color() } else { def }
    }
    /// `None` for text that is not a color; "" is the unset color.
    pub fn parse(s: &str) -> Option<HexColor> {
        let s = s.strip_prefix('#').unwrap_or(s);
        if s.is_empty() {
            return Some(HexColor::default());
        }
        if !matches!(s.len(), 6 | 8) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut v = u32::from_str_radix(s, 16).ok()?;
        if s.len() == 6 {
            v = v << 8 | 0xff;
        }
        Some(HexColor { r: (v >> 24) as u8, g: (v >> 16) as u8, b: (v >> 8) as u8, a: v as u8, set: true })
    }
    pub fn text(&self) -> String {
        match () {
            _ if !self.is_set() => String::new(),
            _ if self.a == 255 => format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b),
            _ => format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a),
        }
    }
}

impl From<Color> for HexColor {
    fn from(c: Color) -> Self {
        Self { r: c.r, g: c.g, b: c.b, a: c.a, set: true }
    }
}

impl Serialize for HexColor {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text())
    }
}

impl<'de> Deserialize<'de> for HexColor {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        HexColor::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("color {s:?}")))
    }
}

/// The window's colors, after TradingView's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Palette {
    pub bg: Color,
    pub line: Color,
    pub grid: Color,
    pub field: Color,
    pub chip: Color,
    pub hover: Color,
    pub chosen: Color,
    /// The market shown, in the watchlist: a grey, not the accent.
    pub sel: Color,
    /// The tabs' strip, the tab shown cut out of it in bg.
    pub strip: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    /// Up and down for text, lines and labels, set by with_ink.
    pub up: Color,
    pub down: Color,
    pub amber: Color,
    /// The candles' bodies, rising and falling.
    pub body_up: Color,
    pub body_down: Color,
    pub cross: Color,
    pub label: Color,
    pub on_label: Color,
}

pub fn palette_for(dark: bool) -> Palette {
    let mut k = theme_palette(dark);
    (k.body_up, k.body_down) = (k.up, k.down);
    k
}

/// The theme's palette as the chart's style colors it: its candles, and up and
/// down as text and lines read them on its background.
pub fn chart_palette(dark: bool, st: &Style) -> Palette {
    let mut k = palette_for(dark);
    (k.body_up, k.body_down) = (st.up.or(k.up), st.down.or(k.down));
    k.with_ink(st, st.background.or(k.bg))
}

pub fn theme_palette(dark: bool) -> Palette {
    let h = Color::hex;
    let a = Color::rgba;
    if dark {
        return Palette {
            bg: h("#131722"), sel: h("#1e222d"), strip: h("#0b0e14"), line: h("#2a2e39"), grid: a(255, 255, 255, 0.045),
            field: h("#1e222d"), chip: h("#2a2e39"), hover: a(255, 255, 255, 0.05), chosen: a(41, 98, 255, 0.2),
            text: h("#d1d4dc"), muted: h("#787b86"), accent: h("#2962ff"),
            up: h("#26a69a"), down: h("#ef5350"), amber: h("#f0b90b"),
            cross: h("#9598a1"), label: h("#363a45"), on_label: h("#ffffff"),
            ..Palette::default()
        };
    }
    Palette {
        bg: h("#ffffff"), sel: h("#f0f1f4"), strip: h("#e9ecf2"), line: h("#e0e3eb"), grid: a(0, 0, 0, 0.05),
        field: h("#f0f3fa"), chip: h("#f0f3fa"), hover: a(0, 0, 0, 0.04), chosen: a(41, 98, 255, 0.1),
        text: h("#131722"), muted: h("#787b86"), accent: h("#2962ff"),
        up: h("#089981"), down: h("#f23645"), amber: h("#d39e00"),
        cross: h("#9598a1"), label: h("#131722"), on_label: h("#ffffff"),
        ..Palette::default()
    }
}

/// MyGo's relative luminance of a color, 0 to 1.
pub fn luma(c: Color) -> f32 {
    (0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32) / 255.0
}

fn readable(c: Color, border: Color, bg: Color, text: Color) -> Color {
    let near = |c: Color| {
        let d = luma(c) - luma(bg);
        d < 0.12 && d > -0.12
    };
    if !near(c) {
        c
    } else if !near(border) {
        border
    } else {
        text
    }
}

impl Palette {
    /// The day lines' color unless the settings say otherwise.
    pub fn breaks(&self) -> Color {
        self.accent.alpha(0.55)
    }
    /// The color of text telling a move up or down.
    pub fn mv(&self, v: f64) -> Color {
        if v >= 0.0 { self.up } else { self.down }
    }
    /// The colors labels, text and lines take for up and down, as `st.ink`
    /// says. Automatic, they are up and down, unless one is lost on the
    /// background `bg`: then its border's, then the text's.
    pub fn with_ink(mut self, st: &Style, bg: Color) -> Palette {
        let mut up = readable(self.body_up, st.border_up.or(self.body_up), bg, self.text);
        let mut down = readable(self.body_down, st.border_down.or(self.body_down), bg, self.text);
        match st.ink.as_str() {
            "body" => (up, down) = (self.body_up, self.body_down),
            "custom" => (up, down) = (st.ink_up.or(up), st.ink_down.or(down)),
            _ => {}
        }
        (self.up, self.down) = (up, down);
        self
    }
}

fn is_zero_f(v: &f64) -> bool {
    *v == 0.0
}
fn not(v: &bool) -> bool {
    !*v
}

/// How the chart looks, as the settings dialog sets it. The empty string is
/// the default of each choice, and an unset color follows the theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Style {
    // 商品
    /// "" candles, "hollow", "heikin", "renko", "bars", "line", "area",
    /// "baseline", "footprint".
    #[serde(rename = "Type")]
    pub kind: String,
    /// Renko brick size; 0 for automatic ATR(14).
    #[serde(skip_serializing_if = "is_zero_f")]
    pub renko_box: f64,
    /// Renko bricks show how far the price went the other way.
    #[serde(skip_serializing_if = "not")]
    pub renko_wicks: bool,
    pub up: HexColor,
    pub down: HexColor,
    pub body: bool,
    pub borders: bool,
    pub wick: bool,
    /// Unset, the body's, these four.
    pub border_up: HexColor,
    pub border_down: HexColor,
    pub wick_up: HexColor,
    pub wick_down: HexColor,
    /// Up and down for labels, text and lines: "" the body's unless lost on
    /// the background, then the border's; "body"; "custom".
    pub ink: String,
    /// Ink "custom"'s; unset, as for "".
    pub ink_up: HexColor,
    pub ink_down: HexColor,
    /// Of line and area charts.
    pub line: HexColor,
    /// A bar's color by its move from the last close.
    pub prev_close: bool,
    pub volume: bool,
    /// Decimals, -1 the market's.
    pub precision: i64,
    /// IANA, "" this machine's.
    pub zone: String,
    /// A click on a day's candle opens its minutes, as a double click does.
    pub click_intraday: bool,

    // 状态行
    pub title: bool,
    pub values: bool,
    pub change: bool,
    pub volume_value: bool,
    /// The coin's icon before its name.
    pub logo: bool,
    pub ind_titles: bool,
    pub ind_inputs: bool,
    pub ind_legend_values: bool,

    // 坐标
    /// "", "percent", "log".
    pub scale: String,
    /// The auto scale fits the candles alone, not the indicators over them.
    pub price_only: bool,
    /// Opens a chart with its price axis fixed at the prices it first shows,
    /// in place of scaling itself to the bars in sight.
    #[serde(skip_serializing_if = "not")]
    pub hold_scale: bool,
    /// The 自动 and 对数 switches: "" while the pointer is on the axis,
    /// "always", "never".
    pub buttons: String,
    pub no_overlap: bool,
    /// "" label and line, "value", "line", "none".
    pub last_price: String,
    /// The indicators' newest values on the axes.
    pub ind_values: bool,
    pub countdown: bool,
    /// The highest and lowest prices in sight, labeled on the price axis.
    pub high_low: bool,
    /// Labels them beside their bars, at the tips of the wicks, as TradingView
    /// and 同花顺 do.
    pub high_low_marks: bool,
    pub weekday: bool,
    /// A Go layout.
    pub date_format: String,
    pub clock12: bool,

    // 版面
    /// "", "light", "dark".
    pub theme: String,
    pub background: HexColor,
    pub vert_grid: bool,
    pub horz_grid: bool,
    pub vert_color: HexColor,
    pub horz_color: HexColor,
    /// A line where each day begins, on bars under a day.
    pub breaks: bool,
    /// Unset, the theme's.
    pub break_color: HexColor,
    /// "" dashed, "dotted", "solid".
    pub break_style: String,
    /// In pixels, 1–4.
    pub break_width: i64,
    /// When a day begins: "" midnight in the chart's zone, "utc" midnight UTC,
    /// as Binance's daily bars.
    pub break_zone: String,
    pub cross: HexColor,
    /// "" dashed, "dotted", "solid".
    pub cross_style: String,
    pub watermark: bool,
    /// Unset, the theme's text, faint.
    pub watermark_color: HexColor,
    /// Its font size, 0 [`WATERMARK_SIZE`].
    pub watermark_size: f64,
    pub text_size: f64,
    pub text_color: HexColor,
    /// Percent of the plot left above and below the candles.
    pub top_margin: f64,
    pub bottom_margin: f64,
    /// Room right of the newest bar, in bars.
    pub right_bars: f64,
    /// Keeps scrolling and zooming within the first and last bars.
    #[serde(skip_serializing_if = "not")]
    pub lock_edges: bool,
    /// Where the search and the watchlist go: "" in a column right of the
    /// charts, "bottom" in a band under them `watch_h` high, "hidden" nowhere.
    pub watchlist: String,
    pub watch_h: f64,
    /// The column's width on the right, dragged by its left edge.
    pub watch_w: f64,
    /// Shows the chart's market under the column, `watch_detail_h` high.
    pub watch_detail: bool,
    pub watch_detail_h: f64,
    /// The column folded away to a strip on its edge, which opens it again.
    #[serde(skip_serializing_if = "not")]
    pub watch_folded: bool,
    /// Zooms the whole window: 0 is 1.
    pub zoom: f64,
    /// How wide a tab is while the strip has room: 0 is [`TAB_WIDTH`].
    #[serde(skip_serializing_if = "is_zero_f")]
    pub tab_width: f64,
}

/// One choice of a drop-down: what settings.json keeps, and what it reads
/// (the Chinese key of the words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub key: &'static str,
    pub label: &'static str,
}

/// `opt("key", "label")`.
pub const fn opt(key: &'static str, label: &'static str) -> Choice {
    Choice { key, label }
}

pub fn label_of(opts: &[Choice], key: &str) -> &'static str {
    opts.iter().find(|o| o.key == key).unwrap_or(&opts[0]).label
}

/// The tab widths the settings offer, "" the default.
pub const TAB_WIDTHS: [Choice; 4] = [opt("120", "窄"), opt("", "标准"), opt("220", "宽"), opt("280", "很宽")];
pub const WATERMARK_SIZE: f64 = 56.0;
pub const WATERMARK_SIZES: [Choice; 6] = [opt("32", "32"), opt("44", "44"), opt("", "56"), opt("72", "72"), opt("96", "96"), opt("128", "128")];
/// The zooms 放大 and 缩小 step through, as a browser's.
pub const ZOOM_STEPS: [f64; 10] = [0.85, 0.9, 1.0, 1.1, 1.15, 1.25, 1.35, 1.5, 1.75, 2.0];

pub const INK_MODES: [Choice; 3] = [opt("", "自动（太浅时换边框色）"), opt("body", "跟实体颜色"), opt("custom", "自定义")];
pub const CHART_TYPES: [Choice; 9] = [opt("", "K线"), opt("hollow", "空心K线"), opt("heikin", "平均K线"), opt("renko", "砖形图"), opt("bars", "美国线"), opt("line", "折线"), opt("area", "面积"), opt("baseline", "基线"), opt("footprint", "足迹图")];
pub const SCALE_MODES: [Choice; 3] = [opt("", "常规"), opt("percent", "百分比"), opt("log", "对数")];
pub const BUTTON_MODES: [Choice; 3] = [opt("", "鼠标移到价格坐标上时显示"), opt("always", "总是显示"), opt("never", "总是隐藏")];
pub const LAST_PRICES: [Choice; 4] = [opt("", "价格标签和价格线"), opt("value", "只显示价格标签"), opt("line", "只显示价格线"), opt("none", "隐藏")];
pub const CLOCKS: [Choice; 2] = [opt("", "24 小时"), opt("12", "12 小时")];
pub const THEMES: [Choice; 3] = [opt("", "跟随系统"), opt("light", "浅色"), opt("dark", "深色")];
pub const WATCH_PLACES: [Choice; 3] = [opt("", "放在图表右边"), opt("bottom", "放在图表下方"), opt("hidden", "隐藏")];
pub const CROSS_STYLES: [Choice; 3] = [opt("", "虚线"), opt("dotted", "点线"), opt("solid", "实线")];
pub const LINE_WIDTHS: [Choice; 4] = [opt("1", "1 像素"), opt("2", "2 像素"), opt("3", "3 像素"), opt("4", "4 像素")];
pub const TEXT_SIZES: [Choice; 7] = [opt("10", "10"), opt("11", "11"), opt("12", "12"), opt("13", "13"), opt("14", "14"), opt("15", "15"), opt("16", "16")];
pub const TIME_ZONES: [Choice; 8] = [
    opt("", "本机时区"), opt("UTC", "UTC"), opt("Asia/Shanghai", "上海"), opt("Asia/Tokyo", "东京"), opt("Asia/Singapore", "新加坡"),
    opt("Europe/London", "伦敦"), opt("America/New_York", "纽约"), opt("America/Los_Angeles", "洛杉矶"),
];
pub const PRECISIONS: [Choice; 10] = [
    opt("-1", "默认（跟交易对）"), opt("0", "1"), opt("1", "0.1"), opt("2", "0.01"), opt("3", "0.001"), opt("4", "0.0001"),
    opt("5", "0.00001"), opt("6", "0.000001"), opt("7", "0.0000001"), opt("8", "0.00000001"),
];
/// The date layouts offered; each reads as 1997-09-29 written its way.
pub const DATE_FORMATS: [Choice; 6] = [
    opt("2006-01-02", "1997-09-29"), opt("2006/01/02", "1997/09/29"), opt("2006年1月2日", "1997年9月29日"),
    opt("02/01/2006", "29/09/1997"), opt("01/02/2006", "09/29/1997"), opt("02.01.2006", "29.09.1997"),
];

pub fn default_style() -> Style {
    Style {
        body: true, borders: true, wick: true, volume: true, precision: -1,
        title: true, values: true, change: true, volume_value: true, logo: true, ind_titles: true, ind_inputs: true, ind_legend_values: true,
        no_overlap: true, ind_values: true, countdown: true, high_low_marks: true, weekday: true, date_format: "2006-01-02".into(),
        vert_grid: true, horz_grid: true, break_width: 1, text_size: 12.0, top_margin: 8.0, bottom_margin: 22.0, right_bars: 6.0,
        watch_h: 220.0, watch_w: view::WATCH_W as f64, watch_detail: true, watch_detail_h: 212.0,
        ..Style::default()
    }
}

/// The next of [`ZOOM_STEPS`] from `z`, up for dir 1, down for -1, or back to
/// 1 for 0.
pub fn zoomed(z: f64, dir: i32) -> f64 {
    let z = if z == 0.0 { 1.0 } else { z };
    if dir > 0 {
        ZOOM_STEPS.iter().copied().find(|&s| s > z + 0.001).unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1])
    } else if dir < 0 {
        ZOOM_STEPS.iter().rev().copied().find(|&s| s < z - 0.001).unwrap_or(ZOOM_STEPS[0])
    } else {
        1.0
    }
}

/// The zone a chart tells time in: a named one, or this machine's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Local,
    Named(Tz),
}

impl Zone {
    pub fn of(name: &str) -> Zone {
        match name {
            "" | "Local" => Zone::Local,
            _ => name.parse().map_or(Zone::Local, Zone::Named),
        }
    }
    /// `ms` as the date and time it is in this zone.
    pub fn at(self, ms: i64) -> chrono::NaiveDateTime {
        let utc: DateTime<Utc> = DateTime::from_timestamp_millis(ms).unwrap_or_default();
        match self {
            Zone::Local => utc.with_timezone(&chrono::Local).naive_local(),
            Zone::Named(tz) => utc.with_timezone(&tz).naive_local(),
        }
    }
    /// The Unix ms of a local date and time, as Go's `time.Date` resolves a
    /// time that does not exist or comes twice.
    pub fn ms(self, t: chrono::NaiveDateTime) -> i64 {
        fn resolve<Z: TimeZone>(tz: &Z, t: chrono::NaiveDateTime) -> i64 {
            match tz.from_local_datetime(&t).earliest() {
                Some(d) => d.timestamp_millis(),
                None => tz.from_local_datetime(&(t + chrono::Duration::hours(1))).earliest().map_or_else(|| t.and_utc().timestamp_millis(), |d| d.timestamp_millis()),
            }
        }
        match self {
            Zone::Local => resolve(&chrono::Local, t),
            Zone::Named(tz) => resolve(&tz, t),
        }
    }
}

const WEEKDAYS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

/// `t`'s day of the week, short: 周一, Mon.
pub fn weekday(t: chrono::NaiveDateTime) -> String {
    if rb_lang::is_english() {
        return t.format("%a").to_string();
    }
    format!("周{}", WEEKDAYS[t.weekday().num_days_from_sunday() as usize])
}

/// A date as a Go layout of [`DATE_FORMATS`] writes it.
pub fn format_date(t: chrono::NaiveDateTime, layout: &str) -> String {
    let mut out = String::new();
    let mut rest = layout;
    while !rest.is_empty() {
        let (text, n) = if rest.starts_with("2006") {
            (format!("{:04}", t.year()), 4)
        } else if rest.starts_with("01") {
            (format!("{:02}", t.month()), 2)
        } else if rest.starts_with("02") {
            (format!("{:02}", t.day()), 2)
        } else if rest.starts_with('1') {
            (t.month().to_string(), 1)
        } else if rest.starts_with('2') {
            (t.day().to_string(), 1)
        } else {
            let c = rest.chars().next().unwrap_or_default();
            (c.to_string(), c.len_utf8())
        };
        out += &text;
        rest = &rest[n..];
    }
    out
}

pub fn clock_text(t: chrono::NaiveDateTime, twelve: bool) -> String {
    let h12 = (t.hour() + 11) % 12 + 1;
    if !twelve {
        format!("{:02}:{:02}", t.hour(), t.minute())
    } else if rb_lang::is_english() {
        format!("{h12}:{:02} {}", t.minute(), if t.hour() < 12 { "AM" } else { "PM" })
    } else if t.hour() < 12 {
        format!("上午{h12}:{:02}", t.minute())
    } else {
        format!("下午{h12}:{:02}", t.minute())
    }
}

/// [`clock_text`] to the second: 15:04:05, or 下午3:04:05.
pub fn clock_seconds_text(t: chrono::NaiveDateTime, twelve: bool) -> String {
    if !twelve {
        return format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second());
    }
    let h12 = (t.hour() + 11) % 12 + 1;
    let short = format!("{h12}:{:02}", t.minute());
    clock_text(t, true).replacen(&short, &format!("{short}:{:02}", t.second()), 1)
}

impl Style {
    /// How wide a tab is while the strip has room.
    pub fn tab_width_or_default(&self) -> f64 {
        if self.tab_width == 0.0 { TAB_WIDTH as f64 } else { self.tab_width }
    }

    /// Puts back what a damaged file leaves out of range.
    pub fn fix(&mut self) {
        let d = default_style();
        if !matches!(self.kind.as_str(), "" | "hollow" | "heikin" | "renko" | "bars" | "line" | "area" | "baseline" | "footprint") {
            self.kind.clear();
        }
        if self.renko_box < 0.0 || !self.renko_box.is_finite() {
            self.renko_box = 0.0;
        }
        if self.text_size < 9.0 || self.text_size > 16.0 {
            self.text_size = d.text_size;
        }
        if self.top_margin < 0.0 || self.top_margin > 40.0 {
            self.top_margin = d.top_margin;
        }
        if self.bottom_margin < 0.0 || self.bottom_margin > 60.0 {
            self.bottom_margin = d.bottom_margin;
        }
        if self.right_bars < 0.0 || self.right_bars > 200.0 {
            self.right_bars = d.right_bars;
        }
        if self.precision < -1 || self.precision > 10 {
            self.precision = -1;
        }
        if self.date_format.is_empty() {
            self.date_format = d.date_format;
        }
        if self.break_width < 1 || self.break_width > 4 {
            self.break_width = d.break_width;
        }
        if !matches!(self.watchlist.as_str(), "" | "bottom" | "hidden") {
            self.watchlist.clear();
        }
        if self.watch_h < view::WATCH_MIN_H as f64 || self.watch_h > 4000.0 {
            self.watch_h = d.watch_h;
        }
        if self.watch_w == 0.0 {
            self.watch_w = d.watch_w;
        }
        self.watch_w = rb_lang::go::min(rb_lang::go::max(self.watch_w, view::WATCH_MIN_W as f64), view::WATCH_MAX_W as f64);
        // 176, the default before, cut a perpetual's last row of figures: a
        // height never dragged takes the one now.
        if self.watch_detail_h == 0.0 || self.watch_detail_h == 176.0 {
            self.watch_detail_h = d.watch_detail_h;
        }
        self.watch_detail_h = rb_lang::go::min(rb_lang::go::max(self.watch_detail_h, view::DETAIL_MIN_H as f64), view::DETAIL_MAX_H as f64);
        if self.zoom != 0.0 {
            self.zoom = rb_lang::go::min(rb_lang::go::max(self.zoom, ZOOM_STEPS[0]), ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
        }
        if self.tab_width != 0.0 && !(self.tab_width >= TAB_MIN_WIDTH as f64 && self.tab_width <= 400.0) {
            self.tab_width = 0.0;
        }
        if self.watermark_size != 0.0 && !(self.watermark_size >= 16.0 && self.watermark_size <= 200.0) {
            self.watermark_size = 0.0;
        }
    }

    /// Sets the bars' colors as a quick scheme of the settings does: bodies up
    /// and down, borders and wicks `edge` or, unset, the bodies', and the
    /// labels and text as the bodies have them.
    pub fn colors(&mut self, up: HexColor, down: HexColor, edge: HexColor) {
        (self.up, self.down) = (up, down);
        (self.border_up, self.border_down, self.wick_up, self.wick_down) = (edge, edge, edge, edge);
        (self.ink, self.ink_up, self.ink_down) = (String::new(), HexColor::default(), HexColor::default());
    }

    /// 白涨黑跌: rising bars white, falling black, both edged in the theme's
    /// text color, which keeps the white ones on a white background and the
    /// black ones on a dark one; the labels, the legend and the moves keep the
    /// theme's green and red, which a glance reads faster than a sign.
    pub fn mono(&mut self, dark: bool) {
        let k = theme_palette(dark);
        self.colors(Color::hex("#ffffff").into(), Color::hex("#000000").into(), k.text.into());
        (self.ink, self.ink_up, self.ink_down) = ("custom".into(), k.up.into(), k.down.into());
    }

    /// The stretch of a plot's height, as fractions from its top, that the
    /// candles take.
    pub fn band(&self) -> (f32, f32) {
        let top = (self.top_margin / 100.0) as f32;
        (top, (1.0 - (self.bottom_margin / 100.0) as f32).max(top + 0.1))
    }

    /// The zone the chart tells time in.
    pub fn loc(&self) -> Zone {
        Zone::of(&self.zone)
    }

    /// The zone whose midnight begins a day for the day lines.
    pub fn break_loc(&self) -> Zone {
        if self.break_zone == "utc" { Zone::Named(Tz::UTC) } else { self.loc() }
    }

    /// The full time of a bar `iv_ms` long opening at `ms`, as the crosshair's
    /// label shows it.
    pub fn cross_time(&self, ms: i64, iv_ms: i64) -> String {
        let at = self.loc().at(ms);
        let mut s = format_date(at, &self.date_format);
        if self.weekday {
            s = format!("{} {s}", weekday(at));
        }
        if iv_ms < 60_000 {
            s = format!("{s} {}", clock_seconds_text(at, self.clock12));
        } else if iv_ms < 86_400_000 {
            s = format!("{s} {}", clock_text(at, self.clock12));
        }
        s
    }

    /// The label of one of `opts`, in the language shown.
    pub fn label(opts: &[Choice], key: &str) -> String {
        t(label_of(opts, key))
    }
}

impl Model {}
