//! watchcols.go: the watchlist's columns of numbers. Owner: markets and
//! alerts.

use serde::{Deserialize, Serialize};

use crate::{
    model::Model,
    view::{AMOUNT_COL_W, PCT_COL_W, PRICE_COL_W},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchColumn {
    pub key: &'static str,
    pub label: &'static str,
    pub w: f32,
    pub hidden: bool,
}

pub const VOL_COL_W: f32 = 72.0;
pub const EXT_COL_W: f32 = 62.0;
pub const COL_MIN_W: f32 = 48.0;
pub const COL_MAX_W: f32 = 200.0;
pub const SYM_MIN_W: f32 = 62.0;

pub const WATCH_COLUMNS: [WatchColumn; 5] = [
    WatchColumn { key: "last", label: "最新价", w: PRICE_COL_W, hidden: false },
    WatchColumn { key: "chg", label: "涨跌", w: AMOUNT_COL_W, hidden: false },
    WatchColumn { key: "pct", label: "涨跌%", w: PCT_COL_W, hidden: false },
    WatchColumn { key: "ext", label: "盘前/后", w: EXT_COL_W, hidden: false },
    WatchColumn { key: "vol", label: "成交额", w: VOL_COL_W, hidden: true },
];

fn no(v: &bool) -> bool {
    !*v
}
fn zero(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WatchColPref {
    pub key: String,
    #[serde(skip_serializing_if = "no")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "zero")]
    pub w: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShownCol {
    pub key: &'static str,
    pub label: &'static str,
    pub w: f32,
}

impl Model {}
