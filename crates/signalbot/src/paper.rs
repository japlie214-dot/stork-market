//! Paper trades and the records that keep them (paper.go).

use std::{path::Path, time::Duration};

use chrono::{TimeDelta, Timelike};
use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{Signal, Time, scanner::write_whole, unix_ms, zero_time};

// The owner's fees on Binance, from their fills: a market order (entry, the
// stop, a close at the time limit) pays taker, the target's limit order maker.
const TAKER_FEE: f64 = 0.0004;
const MAKER_FEE: f64 = 0.0;
/// What a paper trade loses at its stop, before fees: under the owner's cap of
/// 30 U a trade.
pub const RISK: f64 = 20.0;
/// How long a trade may run before it is closed at the market, as the lab
/// measured them.
pub const HOLD: Duration = Duration::from_secs(24 * 3600);

/// A signal and all that came of it; sent/<id>.json keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    #[serde(flatten)]
    pub signal: Signal,
    /// The Telegram message.
    #[serde(skip_serializing_if = "is_zero")]
    pub msg: i64,
    /// The plan as first sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub caption: String,
    pub until: Time,
    /// do, skip, wait, expired; "" while it waits.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub choice: String,
    /// The owner's words on it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// How the plan itself ended, whatever the choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Exit>,
    /// The paper order 下单 placed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paper: Option<Paper>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Default for Record {
    fn default() -> Self {
        Self {
            signal: Signal::default(),
            msg: 0,
            caption: String::new(),
            until: zero_time(),
            choice: String::new(),
            note: String::new(),
            plan: None,
            paper: None,
        }
    }
}

/// A market order filled at the price of the moment 下单 was pressed, with the
/// plan's stop and target.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Paper {
    pub fill: f64,
    pub at: Time,
    pub qty: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<Exit>,
}

impl Default for Paper {
    fn default() -> Self {
        Self { fill: 0.0, at: zero_time(), qty: 0.0, exit: None }
    }
}

/// How a trade ended: win at the target, loss at the stop, timeout at the close
/// after [`HOLD`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exit {
    pub kind: String,
    pub price: f64,
    pub at: Time,
}

impl Default for Exit {
    fn default() -> Self {
        Self { kind: String::new(), price: 0.0, at: zero_time() }
    }
}

impl Record {
    pub(crate) fn dir(&self) -> f64 {
        if self.signal.short { -1.0 } else { 1.0 }
    }

    /// Whether nothing more can happen to it.
    pub(crate) fn done(&self) -> bool {
        !self.choice.is_empty() && self.plan.is_some() && self.paper.as_ref().is_none_or(|p| p.exit.is_some())
    }
}

/// A trade's result in what its stop risked, after fees (Go's `R`).
pub fn r_multiple(short: bool, entry: f64, stop: f64, x: &Exit) -> f64 {
    let dir = if short { -1.0 } else { 1.0 };
    let fee = TAKER_FEE * entry + if x.kind == "win" { MAKER_FEE } else { TAKER_FEE } * x.price;
    ((x.price - entry) * dir - fee) / (entry - stop).abs()
}

/// Walks closed 1m bars from the minute after `from`: the stop or the target,
/// whichever the price reaches first (the stop when one bar reaches both, as
/// nothing tells which came first), or the close once [`HOLD`] is up. `None`
/// while none of these has happened.
pub(crate) fn follow(short: bool, stop: f64, target: f64, from: Time, bars: &[Bar]) -> Option<Exit> {
    let minute = from - TimeDelta::seconds(i64::from(from.second())) - TimeDelta::nanoseconds(i64::from(from.nanosecond()));
    let start = (minute + TimeDelta::minutes(1)).timestamp_millis();
    let limit = from.timestamp_millis() + HOLD.as_millis() as i64;
    for b in bars.iter().filter(|b| b.t >= start) {
        let (hit_stop, hit_target) =
            if short { (b.h >= stop, b.l <= target) } else { (b.l <= stop, b.h >= target) };
        let (kind, price) = if hit_stop {
            ("loss", stop)
        } else if hit_target {
            ("win", target)
        } else if b.t + 60_000 >= limit {
            ("timeout", b.c)
        } else {
            continue;
        };
        return Some(Exit { kind: kind.into(), price, at: unix_ms(b.t + 60_000) });
    }
    None
}

/// An exit in words: 止盈 +1.9R（47 分钟后）.
pub(crate) fn outcome(short: bool, entry: f64, stop: f64, from: Time, x: &Exit) -> String {
    let kind = match x.kind.as_str() {
        "win" => "止盈",
        "loss" => "止损",
        "timeout" => "24 小时没走完，平在",
        _ => "",
    };
    format!("{kind} {:+.1}R（{}后）", r_multiple(short, entry, stop, x), span(x.at - from))
}

fn span(d: TimeDelta) -> String {
    if d < TimeDelta::hours(1) {
        format!("{} 分钟", d.num_minutes())
    } else {
        format!("{:.1} 小时", d.num_milliseconds() as f64 / 3_600_000.0)
    }
}

/// The records in dir/sent sent since `since`, oldest first.
pub(crate) fn load(dir: &Path, since: Option<Time>) -> Vec<Record> {
    let mut out: Vec<Record> = files(&dir.join("sent"), "json")
        .into_iter()
        .filter_map(|f| {
            let mut r: Record = serde_json::from_slice(&std::fs::read(&f).ok()?).ok()?;
            if since.is_some_and(|s| r.signal.at < s) {
                return None;
            }
            if r.signal.id.is_empty() {
                r.signal.id = f.file_stem()?.to_string_lossy().into_owned();
            }
            Some(r)
        })
        .collect();
    out.sort_by_key(|r| r.signal.at);
    out
}

/// The files of `dir` with the extension `ext`, by name.
pub(crate) fn files(dir: &Path, ext: &str) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == ext)).collect();
    out.sort();
    out
}

/// Writes `r` whole, so a reader never sees half of it.
pub(crate) fn save(dir: &Path, r: &Record) -> anyhow::Result<()> {
    let data = serde_json::to_vec_pretty(r)?;
    write_whole(&dir.join("sent").join(format!("{}.json", r.signal.id)), &data)
}
