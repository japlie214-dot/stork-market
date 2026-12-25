//! chart.go: bar sizes, the chart's view and price axis, and the numbers
//! drawn along them. Owner: chart math.
//!
//! Ported by the lead: `Interval`, `interval_of`, `intervals_with`,
//! `parse_interval`, `bar_close`, `View`, `Axis`, `Prices`, `Glide`, the
//! number formats, `price_ticks`, `price_range`, `nice_step`, `split_pair`,
//! `merge`. Left to the owner: time ticks and label steps, day breaks,
//! `popular_by_code`, `dollars`, `is_alnum`, `midnights`.

use rb_lang::{t, tf};
use rb_market as market;
use rb_market::Bar;

use crate::model::Model;

/// A bar size, as Binance names it, in the group the menu of them lists it
/// under: one of [`intervals`], or one of the user's own, typed over the
/// chart. A month is 30 days to the chart: its bars' places, not their closes
/// ([`bar_close`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interval {
    pub key: String,
    pub label: String,
    pub group: &'static str,
    pub ms: i64,
}

/// (key, label, group, ms)
pub const INTERVALS: [(&str, &str, &str, i64); 16] = [
    ("5s", "5秒", "秒", 5000), ("15s", "15秒", "秒", 15_000), ("30s", "30秒", "秒", 30_000),
    ("分时", "分时", "分钟", 60_000),
    ("1m", "1分", "分钟", 60_000), ("3m", "3分", "分钟", 180_000), ("5m", "5分", "分钟", 300_000),
    ("15m", "15分", "分钟", 900_000), ("30m", "30分", "分钟", 1_800_000),
    ("1h", "1小时", "小时", 3_600_000), ("2h", "2小时", "小时", 7_200_000),
    ("4h", "4小时", "小时", 14_400_000), ("12h", "12小时", "小时", 43_200_000),
    ("1d", "日线", "天 · 周 · 月", 86_400_000), ("1w", "周线", "天 · 周 · 月", 604_800_000),
    ("1M", "月线", "天 · 周 · 月", 30 * 86_400_000),
];

/// The bar sizes built in, in the menu's order.
pub fn intervals() -> Vec<Interval> {
    INTERVALS.iter().map(|&(key, label, group, ms)| Interval { key: key.into(), label: label.into(), group, ms }).collect()
}

/// The bar sizes the top bar shows until the stars say otherwise.
pub const DEFAULT_FAV_INTERVALS: [&str; 7] = ["1m", "5m", "15m", "1h", "4h", "1d", "1w"];

pub fn default_fav_intervals() -> Vec<String> {
    DEFAULT_FAV_INTERVALS.iter().map(|s| s.to_string()).collect()
}

/// The menu's groups of bar sizes, in order.
pub const INTERVAL_GROUPS: [&str; 4] = ["秒", "分钟", "小时", "天 · 周 · 月"];

/// The bar size `key` names: one of [`intervals`], or any other TradingView
/// takes, "6m", "3h", "2d", "2w", "3M".
pub fn interval_of(key: &str) -> Option<Interval> {
    if let Some(&(k, label, group, ms)) = INTERVALS.iter().find(|i| i.0 == key) {
        return Some(Interval { key: k.into(), label: label.into(), group, ms });
    }
    let m = market::parse_interval(key)?;
    let n = m.n;
    let (label, group) = match m.unit {
        's' => (format!("{n}秒"), INTERVAL_GROUPS[0]),
        'm' => (format!("{n}分"), INTERVAL_GROUPS[1]),
        'h' => (format!("{n}小时"), INTERVAL_GROUPS[2]),
        'd' => (format!("{n}日线"), INTERVAL_GROUPS[3]),
        'w' => (format!("{n}周"), INTERVAL_GROUPS[3]),
        'M' => (format!("{n}个月"), INTERVAL_GROUPS[3]),
        _ => (String::new(), INTERVAL_GROUPS[3]),
    };
    Some(Interval { key: key.into(), label, group, ms: m.ms() })
}

impl Interval {
    /// Whether it is one of the user's own, not one of [`intervals`].
    pub fn custom(&self) -> bool {
        !INTERVALS.iter().any(|p| p.0 == self.key)
    }
    /// The label in the user's language.
    pub fn name(&self) -> String {
        if !self.custom() {
            return t(&self.label);
        }
        let Some(m) = market::parse_interval(&self.key) else { return t(&self.label) };
        match m.unit {
            's' => tf!("%d秒", m.n),
            'm' => tf!("%d分", m.n),
            'h' => tf!("%d小时", m.n),
            'd' => tf!("%d日线", m.n),
            'w' => tf!("%d周", m.n),
            _ => tf!("%d个月", m.n),
        }
    }
}

/// [`intervals`] and those of `custom` that are bar sizes, by group, then by
/// length.
pub fn intervals_with(custom: &[String]) -> Vec<Interval> {
    let mut out = intervals();
    for k in custom {
        if let Some(iv) = interval_of(k)
            && iv.custom()
            && !out.iter().any(|o| o.key == *k)
        {
            out.push(iv);
        }
    }
    let group = |g: &str| INTERVAL_GROUPS.iter().position(|&x| x == g);
    out.sort_by(|x, y| group(x.group).cmp(&group(y.group)).then(x.ms.cmp(&y.ms)));
    out
}

/// A bar size typed as TradingView takes it: minutes as a number (5, 60,
/// 240), or a number and a unit, the number 1 left out: 15s, 4h, 1d or d, 2D,
/// 5日, 1w or w, 1M or M.
pub fn parse_interval(s: &str) -> Option<Interval> {
    let s = s.trim();
    if s == crate::intraday_period::INTRADAY_KEY {
        return interval_of(s); // 分时 is typed as its name
    }
    let num = s.trim_end_matches(|c: char| !c.is_ascii_digit());
    let mut unit = match s[num.len()..].trim() {
        "s" | "S" | "秒" => 's',
        "" | "m" | "分" | "分钟" => 'm',
        "h" | "H" | "时" | "小时" => 'h',
        "d" | "D" | "日" | "天" => 'd',
        "w" | "W" | "周" => 'w',
        "M" | "月" | "个月" => 'M',
        _ => return None,
    };
    if unit == 'm' && num.is_empty() {
        return None;
    }
    let mut n: i64 = if num.is_empty() { 1 } else { num.parse().ok().filter(|&v| v > 0)? };
    if unit == 's' && n % 60 == 0 {
        (n, unit) = (n / 60, 'm');
    }
    if unit == 'm' && n % 60 == 0 {
        (n, unit) = (n / 60, 'h');
    }
    interval_of(&format!("{n}{unit}"))
}

/// When a bar of `iv` opening at `t` (Unix ms) closes: a month's on the 1st of
/// the next, in UTC as the exchanges count them.
pub fn bar_close(t: i64, iv: &Interval) -> i64 {
    if let Some(m) = market::parse_interval(&iv.key)
        && m.unit == 'M'
        && let Some(at) = chrono::DateTime::from_timestamp_millis(t)
        && let Some(next) = at.checked_add_months(chrono::Months::new(m.n))
    {
        return next.timestamp_millis();
    }
    t + iv.ms
}

/// The price axis on the right.
pub const AXIS_W: f32 = 80.0;
/// The time axis at the bottom.
pub const TIME_H: f32 = 28.0;
pub const MIN_SPACING: f32 = 0.25;
pub const MAX_SPACING: f32 = 48.0;
/// Bars that stay in sight however far it is scrolled.
pub const KEEP_BARS: i64 = 4;

/// Where the chart looks: how many points a bar takes and how far, in bars,
/// the newest bar sits from the right edge. Counting from the newest bar keeps
/// the view still as older pages arrive in front.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct View {
    pub spacing: f32,
    pub offset: f32,
}

pub fn default_view() -> View {
    View { spacing: 8.0, offset: 6.0 }
}

impl View {
    /// The index of the bar at the right edge, fractional.
    pub fn right(&self, n: usize) -> f32 {
        (n as i64 - 1) as f32 + self.offset
    }
    /// The center of bar `i` in a plot `w` wide.
    pub fn x(&self, i: i64, w: f32, n: usize) -> f32 {
        self.xf(i as f32, w, n)
    }
    /// [`View::x`] for a fractional bar.
    pub fn xf(&self, i: f32, w: f32, n: usize) -> f32 {
        w - (self.right(n) - i) * self.spacing - self.spacing / 2.0
    }
    /// The bar at `x`, fractional: the inverse of [`View::x`].
    pub fn index(&self, x: f32, w: f32, n: usize) -> f32 {
        self.right(n) - (w - self.spacing / 2.0 - x) / self.spacing
    }
    /// The first and last bar in sight, inclusive; `to < from` when none is.
    pub fn span(&self, w: f32, n: usize) -> (i64, i64) {
        let from = (self.index(0.0, w, n).floor() as i64).max(0);
        let to = (self.index(w, w, n).ceil() as i64).min(n as i64 - 1);
        (from, to)
    }
    /// Moves the bars `dx` points to the right, toward older ones.
    pub fn pan(&mut self, dx: f32) {
        self.offset -= dx / self.spacing;
    }
    /// Widens the bars by `f`, to at most `widest` points each, keeping the
    /// bar under `x` where it is, without growing empty future margin on the
    /// right when zooming out.
    pub fn zoom(&mut self, f: f32, x: f32, w: f32, n: usize, widest: f32) {
        let right_margin = (self.offset + 0.5) * self.spacing;
        let at = self.index(x, w, n);
        self.spacing = (self.spacing * f).max(MIN_SPACING).min(widest);
        self.offset = at + (w - self.spacing / 2.0 - x) / self.spacing - (n as i64 - 1) as f32;
        if f < 1.0 && right_margin >= 0.0 {
            self.offset = self.offset.min(right_margin.max(w * 0.18) / self.spacing - 0.5);
        }
    }
    /// Keeps a few bars in sight, however far it is scrolled either way, and
    /// each bar at most `widest` points wide.
    pub fn clamp(&mut self, w: f32, n: usize, widest: f32) {
        self.spacing = self.spacing.max(MIN_SPACING).min(widest);
        let (lo, hi) = ((KEEP_BARS - n as i64) as f32, w / self.spacing - KEEP_BARS as f32);
        self.offset = self.offset.max(lo).min(hi.max(lo));
    }
    /// Keeps the bars within the plot's edges: the newest no further left than
    /// `right` bars from the right edge and, `start` (the market's first bar
    /// loaded), nothing left empty on the left, the bars no narrower than fill
    /// the plot. Too few bars to fill it at the default width, as a market
    /// just listed has, the oldest stays at the left edge and the room is on
    /// the right.
    pub fn lock(&mut self, w: f32, n: usize, right: f32, start: bool) {
        if !start {
            self.offset = self.offset.min(right);
            return;
        }
        self.spacing = self.spacing.max((w / (n as f32 + right)).min(default_view().spacing));
        self.offset = self.offset.min(right).max(w / self.spacing - n as f32);
    }
}

/// A mouse wheel's notches easing in: the zoom still to come, as its
/// logarithm, around `x`, and the points still to pan, each frame taking
/// 1-e^(-dt/[`GLIDE_TAU_MS`]) of them, the rest at once when too little is
/// left to see. `last` is the view the glide left: moved since by anything
/// else, a drag, a reset or another chart synced, the glide ends.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Glide {
    pub zoom: f64,
    pub x: f32,
    pub pan: f32,
    pub at: i64,
    pub last: View,
}

pub const GLIDE_TAU_MS: i64 = 45;

impl Glide {
    pub fn moving(&self) -> bool {
        self.zoom != 0.0 || self.pan != 0.0
    }
}

/// How a plot lays prices out: its height, the band the candles take as
/// fractions of it from the top, and whether the scale is logarithmic.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Axis {
    pub h: f32,
    pub top: f32,
    pub bottom: f32,
    pub log: bool,
}

impl Axis {
    pub fn band(&self) -> f32 {
        self.h * (self.bottom - self.top)
    }
    /// Where price `p` sits along the scale: `p`, or its logarithm.
    pub fn t(&self, p: f64) -> f64 {
        if self.log { rb_lang::go::max(p, 1e-12).log10() } else { p }
    }
    /// The inverse of [`Axis::t`].
    pub fn price(&self, t: f64) -> f64 {
        if self.log { 10f64.powf(t) } else { t }
    }
}

/// The range the candle band spans. Left automatic it fits the bars in sight;
/// scaled or moved by hand (`manual`) it stays where it is put.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Prices {
    pub manual: bool,
    pub lo: f64,
    pub hi: f64,
}

impl Prices {
    /// The height of price `p` in the plot.
    pub fn y(&self, p: f64, m: Axis) -> f32 {
        let (lo, hi) = (m.t(self.lo), m.t(self.hi));
        m.h * m.top + ((hi - m.t(p)) / (hi - lo)) as f32 * m.band()
    }
    /// The price at height `y` in the plot: the inverse of [`Prices::y`].
    pub fn at(&self, y: f32, m: Axis) -> f64 {
        let (lo, hi) = (m.t(self.lo), m.t(self.hi));
        m.price(hi - ((y - m.h * m.top) / m.band()) as f64 * (hi - lo))
    }
    /// Widens the range by `f` along the scale, keeping price `p` where it is:
    /// at least a hundred-thousandth of the prices, at most twenty times them,
    /// or eight decades on a log scale.
    pub fn zoom(&mut self, f: f64, p: f64, m: Axis) {
        use rb_lang::go::{max, min};
        let (lo, hi, tp) = (m.t(self.lo), m.t(self.hi), m.t(p));
        let r = max(self.lo.abs(), self.hi.abs());
        let (mut least, mut most) = (r * 1e-5, r * 20.0);
        if m.log {
            (least, most) = (1e-5 / std::f64::consts::LN_10, 8.0);
        }
        let f = min(max((hi - lo) * f, least), most) / (hi - lo);
        (self.lo, self.hi) = (m.price(tp - (tp - lo) * f), m.price(tp + (hi - tp) * f));
    }
    /// Moves the prices `dy` points down the plot, following the pointer.
    pub fn pan(&mut self, dy: f32, m: Axis) {
        let (lo, hi) = (m.t(self.lo), m.t(self.hi));
        let d = (dy / m.band()) as f64 * (hi - lo);
        (self.lo, self.hi) = (m.price(lo + d), m.price(hi + d));
    }
}

/// Round prices from `lo` to `hi`, about `n` of them: evenly apart, or on a
/// log scale 1, 2 and 5 of a decade, thinner or denser as they fit. A log
/// scale spanning little is near enough even to take even steps.
pub fn price_ticks(lo: f64, hi: f64, n: usize, log: bool) -> Vec<f64> {
    let mut out = Vec::new();
    if !log || lo <= 0.0 || n as f64 / (hi / lo).log10() > 12.0 {
        let step = nice_step(hi - lo, n);
        let mut i = (lo / step).ceil();
        while i * step <= hi {
            let mut v = i * step;
            if v == 0.0 {
                v = 0.0; // not -0, which reads "-0"
            }
            out.push(v);
            i += 1.0;
        }
        return out;
    }
    let per = n as f64 / (hi / lo).log10(); // ticks a decade has room for
    let mut every = 1;
    let marks: &[f64] = if per >= 7.0 {
        &[1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 7.0]
    } else if per >= 4.0 {
        &[1.0, 2.0, 3.0, 5.0]
    } else if per >= 2.5 {
        &[1.0, 2.0, 5.0]
    } else if per >= 1.5 {
        &[1.0, 3.0]
    } else {
        every = (1.0 / per).ceil() as i32;
        &[1.0]
    };
    for d in lo.log10().floor() as i32..=hi.log10().ceil() as i32 {
        if d % every != 0 {
            continue;
        }
        for m in marks {
            let p = m * 10f64.powi(d);
            if p >= lo && p <= hi {
                out.push(p);
            }
        }
    }
    out
}

/// How many decimals show `step` whole.
pub fn step_decimals(step: f64) -> i64 {
    (0..10).find(|&d| {
        let v = step * 10f64.powi(d);
        (v - v.round()).abs() < 1e-6 * rb_lang::go::max(v, 1.0)
    }).map_or(10, i64::from)
}

/// The lowest low and the highest high, widened when flat.
pub fn price_range(bars: &[Bar]) -> (f64, f64) {
    use rb_lang::go::{max, min};
    let (mut lo, mut hi) = (bars[0].l, bars[0].h);
    for b in bars {
        (lo, hi) = (min(lo, b.l), max(hi, b.h));
    }
    if hi <= lo {
        let d = max(hi.abs() * 0.01, 1e-8);
        (lo, hi) = (lo - d, hi + d);
    }
    (lo, hi)
}

/// The round step (1, 2, 2.5 or 5 times a power of ten) that cuts `span` into
/// at most `n` parts.
pub fn nice_step(span: f64, n: usize) -> f64 {
    let raw = span / n.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    for m in [1.0, 2.0, 2.5, 5.0] {
        if m * mag >= raw * (1.0 - 1e-9) {
            return m * mag;
        }
    }
    10.0 * mag
}

/// How many decimals prices with this smallest step show.
pub fn decimals(tick: f64) -> i64 {
    // 0.25 takes two, as 0.01 does.
    (0..10).find(|&d| {
        let v = tick * 10f64.powi(d);
        (v - v.round()).abs() < 1e-9 * rb_lang::go::max(1.0, v)
    }).map_or(10, i64::from)
}

/// Guesses, from a price, the decimals of a market whose step is not known
/// yet: about five significant digits, two to ten decimals.
pub fn auto_decimals(p: f64) -> i64 {
    if p <= 0.0 {
        return 2;
    }
    (4 - p.log10().floor() as i64).clamp(2, 10)
}

pub fn format_price(p: f64, d: i64) -> String {
    rb_lang::go::format_float(p, 'f', d as i32)
}

pub fn format_signed(v: f64, d: i64) -> String {
    if v < 0.0 { format!("-{}", format_price(-v, d)) } else { format!("+{}", format_price(v, d)) }
}

/// A volume in a few characters: 1.25M, 340. A delta's below zero keeps its
/// sign.
pub fn format_volume(v: f64) -> String {
    if v < 0.0 {
        return format!("-{}", format_volume(-v)); // a change, or the longs' liquidations
    }
    for (n, suffix) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if v >= n {
            return rb_lang::go::format_float(v / n, 'f', 2) + suffix;
        }
    }
    rb_lang::go::format_float(v, 'f', if v >= 100.0 { 0 } else { 2 })
}

/// The time left until a bar closes.
pub fn countdown(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (d, h, m, sec) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        tf!("%d天%02d时", d, h)
    } else if h > 0 {
        format!("{h:02}:{m:02}:{sec:02}")
    } else {
        format!("{m:02}:{sec:02}")
    }
}

/// A month as the time axis names it: 3月, Mar. `m` is 1 to 12.
pub fn month_text(m: u32) -> String {
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if rb_lang::is_english() {
        return EN[(m.clamp(1, 12) - 1) as usize].to_string();
    }
    format!("{m}月")
}

/// The money Binance's pairs are priced in, the stablecoins first, for telling
/// a pair's coin from its money by the name's end.
pub const QUOTE_ASSETS: [&str; 22] = ["FDUSD", "USDT", "USDC", "TUSD", "USD1", "DAI", "BTC", "ETH", "BNB",
    "EUR", "TRY", "BRL", "JPY", "IDR", "ARS", "MXN", "PLN", "RON", "ZAR", "UAH", "COP", "CZK"];

/// A pair's coin and its money: BTCIDR is BTC in IDR, and Gate's BTC_USDT is
/// BTC in USDT.
pub fn split_pair(code: &str) -> (&str, &str) {
    if let Some((b, q)) = code.split_once('_')
        && !b.is_empty()
        && !q.is_empty()
    {
        return (b, q);
    }
    for q in QUOTE_ASSETS {
        if let Some(b) = code.strip_suffix(q)
            && !b.is_empty()
        {
            return (b, &code[b.len()..]);
        }
    }
    (code, "")
}

/// Puts `got` into `have` by open time, replacing bars it already has, and
/// reports how many went past the end.
pub fn merge(have: &mut Vec<Bar>, got: &[Bar]) -> usize {
    let mut added = 0;
    for &b in got {
        match have.last().map(|l| l.t) {
            None => {
                have.push(b);
                added += 1;
            }
            Some(last) if b.t > last => {
                have.push(b);
                added += 1;
            }
            Some(last) if b.t == last => {
                if let Some(l) = have.last_mut() {
                    *l = b;
                }
            }
            _ => match have.binary_search_by_key(&b.t, |x| x.t) {
                Ok(i) => have[i] = b,
                Err(i) => have.insert(i, b),
            },
        }
    }
    added
}

impl Model {}
