//! timeframes.go: the bar sizes' menu, the user's own, and the box a typed
//! digit opens. Owner: chart math.

use rb_lang::t;

use crate::{
    app::seconds_key,
    chart::{Interval, interval_of, intervals_with, parse_interval},
    model::Model,
    settings::fav_intervals,
    style::{Choice, opt},
};

/// The units the new bar size's field takes.
pub const IV_UNITS: [Choice; 5] = [opt("m", "分"), opt("h", "时"), opt("d", "日"), opt("w", "周"), opt("M", "月")];
/// IV_UNITS' days, chosen as the menu opens.
pub const IV_DAYS: usize = 2;

/// The bar size being made at the foot of the menu of them.
#[derive(Debug, Clone, Default)]
pub struct IvNew {
    pub n: String,
    pub unit: usize,
    pub err: String,
}

/// The box a digit typed opens, to switch the bar size.
#[derive(Debug, Clone, Default)]
pub struct IvQuick {
    pub open: bool,
    pub shown: bool,
    pub text: String,
    pub seed: String,
    pub seeded: i64,
}

/// Whether digits typed over the chart are a stock's code, not a bar size: a 0
/// and more (000001, 00700), five digits or more, or more minutes than a day
/// has (6007 on the way to 600795).
pub fn stock_code(s: &str) -> bool {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let n = s.parse::<i64>().unwrap_or(i64::MAX);
    s.len() >= 2 && s.starts_with('0') || s.len() >= 5 || n > 1440
}

impl Model {
    /// Whether the chart's market has bars of `key`.
    pub fn has_bars(&self, key: &str) -> bool {
        !seconds_key(key) || self.has_seconds(&self.active_cell().symbol)
    }

    /// The bar sizes the chart's market has bars of: all of them, the user's own
    /// among them, but seconds where its feed has none.
    pub fn chart_intervals(&self) -> Vec<Interval> {
        let mut ivs = intervals_with(&self.set.custom_intervals);
        ivs.retain(|iv| self.has_bars(&iv.key));
        ivs
    }

    /// Keeps `key`, a bar size typed over the chart or made at the menu's foot
    /// that the menu lacks, among the user's own.
    pub fn add_interval(&mut self, key: &str) {
        if interval_of(key).is_some_and(|iv| iv.custom()) && !self.set.custom_intervals.iter().any(|k| k == key) {
            self.set.custom_intervals.push(key.into());
            self.save();
        }
    }

    /// Deletes `key`, one of the user's own, from the menu and from the top bar;
    /// a chart showing it keeps it till it shows another.
    pub fn drop_interval(&mut self, key: &str) {
        self.set.custom_intervals.retain(|k| k != key);
        let favs: Vec<String> = self.set.fav_intervals.iter().filter(|k| *k != key).cloned().collect();
        self.set.fav_intervals = fav_intervals(&favs, &self.set.custom_intervals);
        self.save();
    }

    /// Puts `key` on the top bar's row, or takes it off; the last stays.
    pub fn star_interval(&mut self, key: &str, on: bool) {
        let mut favs: Vec<String> = self.set.fav_intervals.iter().filter(|k| *k != key).cloned().collect();
        if on {
            favs.push(key.into());
        }
        if favs.is_empty() {
            return;
        }
        self.set.fav_intervals = fav_intervals(&favs, &self.set.custom_intervals);
        self.save();
    }

    /// Keeps the bar size made at the menu's foot among the user's own, unless
    /// the menu has it already, and shows it; false, with the word of what was
    /// wrong, for one there is no such.
    pub fn new_interval(&mut self) -> bool {
        let n = self.iv_new.n.trim().to_string();
        let unit = IV_UNITS[self.iv_new.unit.min(IV_UNITS.len() - 1)].key;
        let Some(iv) = parse_interval(&format!("{n}{unit}")).filter(|_| !n.is_empty()) else {
            self.iv_new.err = t("没有这个周期：最多 1440 分、24 小时、365 日、52 周、12 个月");
            return false;
        };
        self.add_interval(&iv.key);
        if iv.key != self.active_cell().interval {
            let sym = self.active_cell().symbol.clone();
            self.open_synced(&sym, &iv.key);
        }
        true
    }
}
