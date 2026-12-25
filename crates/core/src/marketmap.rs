//! marketmap.go: the market heat map's data, filters and table. Owner:
//! markets and alerts.
//!
//! PORT-GAP: TradingView's logos (SVG) are not fetched or drawn: there is no
//! SVG renderer to draw them with.

use std::collections::{HashMap, HashSet};

use rb_lang::{is_english, t};
use rb_market as market;
use serde::{Deserialize, Serialize};

use crate::{
    geom::Pos,
    model::Model,
    spawn::Task,
    treemap::{MktGroup, MktTile},
};

fn no(v: &bool) -> bool {
    !*v
}

/// The map's choices as last made, kept in the settings. "" is each one's
/// first choice.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MktPrefs {
    /// A [`MKT_BOARDS`] key.
    #[serde(rename = "Board", skip_serializing_if = "String::is_empty")]
    pub board: String,
    /// "" market cap, "amount" turnover.
    #[serde(rename = "Size", skip_serializing_if = "String::is_empty")]
    pub size: String,
    /// The table rather than the map.
    #[serde(rename = "List", skip_serializing_if = "no")]
    pub list: bool,
    /// The filters' keys, by group.
    #[serde(rename = "Move", skip_serializing_if = "String::is_empty")]
    pub mv: String,
    #[serde(rename = "PE", skip_serializing_if = "String::is_empty")]
    pub pe: String,
    #[serde(rename = "Turn", skip_serializing_if = "String::is_empty")]
    pub turn: String,
    /// An [`MKT_COLS`] key, "" the market cap.
    #[serde(rename = "SortCol", skip_serializing_if = "String::is_empty")]
    pub sort_col: String,
    #[serde(rename = "SortAsc", skip_serializing_if = "no")]
    pub sort_asc: bool,
}

/// How often the board shown is asked for again.
pub const MKT_EVERY_MS: i64 = 60_000;

/// (key, label, the largest asked for)
pub const MKT_BOARDS: [(&str, &str, usize); 4] = [("", "美股", 500), ("cn", "A股", 500), ("hk", "港股", 300), ("crypto", "加密货币", 150)];

pub const MKT_LEGEND: f32 = 26.0;

#[derive(Default)]
pub struct MktState {
    pub open: bool,
    pub rows: Vec<market::Stock>,
    /// Whose `rows` are.
    pub board: String,
    pub loading: bool,
    pub err: String,
    /// When the rows came.
    pub at: i64,
    /// The one sector shown, "" all.
    pub sector: String,
    pub generation: u64,
    pub stop: Option<Task>,
    pub timer: Option<Task>,
    /// The pointer on the map, and tiles where its stocks were last drawn,
    /// for the click.
    pub pointer: Pos,
    pub over: bool,
    pub tiles: Vec<MktTile>,
    pub groups: Vec<MktGroup>,
    pub shown: Vec<market::Stock>,
    /// By board.
    pub snaps: HashMap<String, MktSnap>,
    /// TradingView's logos (SVG) by logoid, `None` for one that failed.
    pub logos: HashMap<String, Option<Vec<u8>>>,
    pub logo_busy: HashSet<String>,
}

/// A board as it last came. It is kept on disk too, so that the map shows at
/// once, and while Eastmoney does not answer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MktSnap {
    /// Unix ms, written as Go writes its time.Time (RFC3339).
    #[serde(with = "rfc3339")]
    pub at: i64,
    pub rows: Vec<market::Stock>,
}

mod rfc3339 {
    use chrono::{DateTime, SecondsFormat};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(ms: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&DateTime::from_timestamp_millis(*ms).unwrap_or_default().to_rfc3339_opts(SecondsFormat::Millis, true))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let at = String::deserialize(d)?;
        Ok(DateTime::parse_from_rfc3339(&at).map_or(0, |t| t.timestamp_millis()))
    }
}

type Keeps = fn(&market::Stock) -> bool;

/// A filter's group: (name, only for stocks, the choices).
pub struct MktFilter {
    pub name: &'static str,
    pub stocks: bool,
    pub opts: &'static [(&'static str, &'static str, Option<Keeps>)],
}

pub const MKT_FILTERS: [MktFilter; 3] = [
    MktFilter {
        name: "涨跌",
        stocks: false,
        opts: &[("", "不限", None), ("up", "上涨", Some(|s| s.change > 0.0)), ("down", "下跌", Some(|s| s.change < 0.0)), ("up3", "涨超 3%", Some(|s| s.change >= 3.0)), ("down3", "跌超 3%", Some(|s| s.change <= -3.0))],
    },
    MktFilter {
        name: "市盈率",
        stocks: true,
        opts: &[("", "不限", None), ("lt15", "15 以下", Some(|s| s.pe > 0.0 && s.pe < 15.0)), ("15-30", "15–30", Some(|s| (15.0..=30.0).contains(&s.pe))), ("gt30", "30 以上", Some(|s| s.pe > 30.0)), ("loss", "亏损", Some(|s| s.pe < 0.0))],
    },
    MktFilter {
        name: "换手率",
        stocks: true,
        opts: &[("", "不限", None), ("gt3", "3% 以上", Some(|s| s.turnover >= 3.0)), ("gt10", "10% 以上", Some(|s| s.turnover >= 10.0))],
    },
];

/// The table's columns after the name and the sector: (key, label, only for
/// stocks). "" is the market cap.
pub const MKT_COLS: [(&str, &str, bool); 8] = [
    ("last", "最新价", false), ("change", "涨跌", false), ("", "市值", false), ("amount", "成交额", false),
    ("turn", "换手率", true), ("pe", "市盈率", true), ("pb", "市净率", true), ("ytd", "年初至今", true),
];

pub fn mkt_value(col: &str, s: &market::Stock) -> f64 {
    match col {
        "last" => s.last,
        "change" => s.change,
        "amount" => s.amount,
        "turn" => s.turnover,
        "pe" => s.pe,
        "pb" => s.pb,
        "ytd" => s.ytd,
        _ => s.cap,
    }
}

pub fn signed_pct(v: f64) -> String {
    let sign = if v > 0.0 { "+" } else { "" };
    format!("{sign}{v:.2}%")
}

/// A market cap or turnover: 1.25万亿 or 1.25T.
pub fn format_money(v: f64) -> String {
    let units: &[(f64, &str)] = if is_english() { &[(1e12, "T"), (1e9, "B"), (1e6, "M")] } else { &[(1e12, "万亿"), (1e8, "亿"), (1e4, "万")] };
    units.iter().find(|u| v >= u.0).map_or_else(|| format!("{v:.0}"), |u| format!("{:.2}{}", v / u.0, u.1))
}

impl MktPrefs {
    pub fn crypto(&self) -> bool {
        self.board == "crypto"
    }

    /// How large a stock is drawn: by turnover where it has no market cap.
    pub fn weight(&self, s: &market::Stock) -> f64 {
        if self.size == "amount" || s.cap == 0.0 { s.amount } else { s.cap }
    }

    /// The key picked in filter group `i`.
    pub fn filter_mut(&mut self, i: usize) -> &mut String {
        match i {
            0 => &mut self.mv,
            1 => &mut self.pe,
            _ => &mut self.turn,
        }
    }

    pub fn keeps(&self, s: &market::Stock) -> bool {
        let keys = [&self.mv, &self.pe, &self.turn];
        MKT_FILTERS.iter().zip(keys).all(|(f, key)| {
            f.stocks && self.crypto() || f.opts.iter().filter(|o| o.0 == key).all(|o| o.2.is_none_or(|k| k(s)))
        })
    }
}

/// The Binance coins most traded against USDT, stablecoins left out, for when
/// TradingView does not answer.
pub fn crypto_stocks(all: &[market::Ticker], n: usize) -> Vec<market::Stock> {
    let mut out: Vec<market::Stock> = all
        .iter()
        .filter_map(|t| {
            let base = t.symbol.strip_suffix("USDT")?;
            let coin = !base.is_empty() && !base.contains("USD") && base != "DAI" && base != "EUR" && t.quote_volume > 0.0;
            coin.then(|| market::Stock { id: t.symbol.clone(), code: base.into(), name: base.into(), last: t.last, change: t.change() * 100.0, amount: t.quote_volume, ..Default::default() })
        })
        .collect();
    out.sort_by(|x, y| y.amount.total_cmp(&x.amount));
    out.truncate(n);
    out
}

/// A board from TradingView, or from Eastmoney, or Binance for the coins, when
/// it does not answer.
async fn fetch_board(tv: market::TVScan, east: market::Eastmoney, all: Vec<market::Ticker>, board: String) -> anyhow::Result<Vec<market::Stock>> {
    let n = MKT_BOARDS.iter().find(|b| b.0 == board).unwrap_or(&MKT_BOARDS[0]).2;
    let b = match board.as_str() {
        "cn" => market::Board::Cn,
        "hk" => market::Board::Hk,
        "crypto" => market::Board::Crypto,
        _ => market::Board::Us,
    };
    if b == market::Board::Crypto {
        // A tile opens Binance's chart: coins it does not trade are left out.
        return match tv.snapshot(b, 3 * n).await {
            Ok(mut coins) => {
                if !all.is_empty() {
                    let traded: HashSet<&str> = all.iter().filter(|t| t.quote_volume > 0.0).map(|t| t.symbol.as_str()).collect();
                    coins.retain(|s| traded.contains(s.id.as_str()));
                }
                coins.truncate(n);
                Ok(coins)
            }
            Err(_) if !all.is_empty() => Ok(crypto_stocks(&all, n)),
            Err(e) => Err(e),
        };
    }
    match tv.snapshot(b, n).await {
        Ok(stocks) => Ok(stocks),
        Err(_) => east.snapshot(b, n).await,
    }
}

impl Model {
    /// The stocks the filters and the sector leave, in the table's order.
    pub fn mkt_shown(&self) -> Vec<market::Stock> {
        let p = &self.set.market;
        let mut out: Vec<market::Stock> = self.mkt.rows.iter().filter(|s| p.keeps(s) && (self.mkt.sector.is_empty() || s.sector == self.mkt.sector)).cloned().collect();
        let col = MKT_COLS.iter().find(|c| c.0 == p.sort_col && !(c.2 && p.crypto())).map_or("", |c| c.0);
        // A ratio there is none for is 0, and sorts last.
        let missing = col == "pe" || col == "pb";
        out.sort_by(|x, y| {
            let (vx, vy) = (mkt_value(col, x), mkt_value(col, y));
            if missing && (vx == 0.0) != (vy == 0.0) {
                return (vx == 0.0).cmp(&(vy == 0.0));
            }
            if p.sort_asc { vx.total_cmp(&vy) } else { vy.total_cmp(&vx) }
        });
        out
    }

    pub fn open_market_map(&mut self) {
        self.mkt.open = true;
        self.run_market_map(false);
        self.publish_ui();
    }

    pub fn close_market_map(&mut self) {
        self.mkt.open = false;
        self.mkt.generation += 1;
        self.mkt.stop = None;
        self.mkt.timer = None;
        self.publish_ui();
    }

    /// Shows the board picked as it last came, and asks for it when that is a
    /// minute old or `force` says to, then each minute while the map is open.
    pub fn run_market_map(&mut self, force: bool) {
        self.mkt.generation += 1;
        self.mkt.stop = None;
        self.mkt.timer = None;
        let generation = self.mkt.generation;
        let board = self.set.market.board.clone();
        if self.mkt.board != board {
            self.mkt.board = board.clone();
            self.mkt.sector.clear();
            self.mkt.err.clear();
        }
        // kept on disk, so that the map shows at once
        let file = self.icons.dir.as_ref().map(|d| d.join(format!("market-map-{}.json", if board.is_empty() { "us" } else { &board })));
        if !self.mkt.snaps.contains_key(&board)
            && let Some(data) = file.as_ref().and_then(|f| std::fs::read(f).ok())
            && let Ok(snap) = serde_json::from_slice::<MktSnap>(&data)
        {
            self.mkt.snaps.insert(board.clone(), snap);
        }
        let snap = self.mkt.snaps.get(&board).cloned().unwrap_or_default();
        let age = self.now() - snap.at;
        (self.mkt.rows, self.mkt.at) = (snap.rows, snap.at);
        if !force && age < MKT_EVERY_MS {
            self.mkt_after(generation, MKT_EVERY_MS - age);
            return;
        }
        self.mkt.loading = true;
        let (tv, east, all, post) = (self.tv.clone(), self.east.clone(), self.lists.all.clone(), self.post());
        self.mkt.stop = Some(self.spawn(async move {
            let got = tokio::time::timeout(std::time::Duration::from_secs(30), fetch_board(tv, east, all, board.clone())).await;
            let got = got.map_err(anyhow::Error::from).and_then(|r| r);
            post.post(move |m| {
                if m.mkt.generation != generation {
                    return;
                }
                m.mkt.loading = false;
                match got {
                    Ok(rows) => {
                        let snap = MktSnap { at: m.now(), rows };
                        (m.mkt.rows, m.mkt.at) = (snap.rows.clone(), snap.at);
                        m.mkt.err.clear();
                        if let (Some(file), Ok(data)) = (&file, serde_json::to_vec(&snap)) {
                            crate::market_cache::write_file(file, &data);
                        }
                        m.mkt.snaps.insert(board, snap);
                    }
                    Err(e) => m.mkt.err = e.to_string().chars().take(80).collect(),
                }
                m.mkt_after(generation, MKT_EVERY_MS);
            });
        }));
    }

    fn mkt_after(&mut self, generation: u64, ms: i64) {
        let post = self.post();
        self.mkt.timer = Some(self.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
            post.post(move |m| {
                if m.mkt.generation == generation && m.mkt.open {
                    m.run_market_map(true);
                }
            });
        }));
    }

    pub fn set_market_prefs(&mut self, change: impl FnOnce(&mut MktPrefs)) {
        let was = self.set.market.board.clone();
        change(&mut self.set.market);
        self.save();
        if self.set.market.board != was {
            self.run_market_map(false);
        }
        self.publish_ui();
    }

    /// The sector's name as shown.
    pub fn sector_name(&self, s: &str) -> String {
        if s.is_empty() {
            return t("其他");
        }
        match market::TV_SECTORS.get(s) {
            Some(zh) if !is_english() => (*zh).to_string(),
            _ => t(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_sort_choose_what_is_shown() {
        let s = |id: &str, change, cap, pe| market::Stock { id: id.into(), change, cap, pe, ..Default::default() };
        let mut m = Model::test();
        m.mkt.rows = vec![s("a", 4.0, 1.0, 0.0), s("b", -1.0, 3.0, 10.0), s("c", 1.0, 2.0, 40.0)];
        let ids = |m: &Model| m.mkt_shown().iter().map(|s| s.id.clone()).collect::<String>();
        assert_eq!(ids(&m), "bca");
        m.set.market.sort_col = "pe".into();
        m.set.market.sort_asc = true;
        assert_eq!(ids(&m), "bca");
        m.set.market.mv = "up".into();
        assert_eq!(ids(&m), "ca");
        assert_eq!((signed_pct(1.234), format_money(1.25e12).len() > 4), ("+1.23%".into(), true));
    }
}
