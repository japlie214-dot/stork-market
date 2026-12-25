//! screener.go: the technical screener over the watched markets. Owner:
//! markets and alerts.
//!

use std::cmp::Ordering;

use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{
    chart::interval_of,
    indicator_calc::{calc_boll, calc_ema, calc_macd, calc_rsi},
    model::Model,
    spawn::Task,
    style::{Choice, opt},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScreenerRating {
    StrongSell = -2,
    Sell = -1,
    #[default]
    Neutral = 0,
    Buy = 1,
    StrongBuy = 2,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenerRow {
    pub symbol: String,
    pub last: f64,
    pub change_pct: f64,
    pub rsi: f64,
    pub macd_hist: f64,
    pub rvol: f64,
    pub bb_pos: f64,
    pub macd_cross: i32,
    pub ema_trend: i32,
    pub score: i32,
    pub rating: ScreenerRating,
    pub ready: bool,
    pub loading: bool,
    pub err: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ScreenerPrefs {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub interval: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filter: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sort_col: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sort_desc: bool,
}

#[derive(Default)]
pub struct ScreenerState {
    pub open: bool,
    pub rows: Vec<ScreenerRow>,
    pub generation: u64,
    pub revision: u64,
    /// The scan running.
    pub stop: Option<Task>,
}

pub const SCREENER_INTERVALS: [&str; 5] = ["5m", "15m", "1h", "4h", "1d"];
pub const SCREENER_FILTERS: [Choice; 6] = [opt("", "全部"), opt("buy", "买入"), opt("sell", "卖出"), opt("oversold", "超卖 RSI<30"), opt("overbought", "超买 RSI>70"), opt("rvol", "放量 >1.5x")];
/// (key, label, width: 0 takes the rest, align: -1 start, 0 center, 1 end)
pub const SCREENER_COLS: [(&str, &str, f32, i8); 8] = [
    ("sym", "品种", 0.0, -1), ("last", "最新价", 96.0, 1), ("chg", "涨跌", 72.0, 1), ("rsi", "RSI(14)", 66.0, 1),
    ("macd", "MACD", 88.0, 0), ("ema", "EMA 趋势", 92.0, 0), ("rvol", "量比", 64.0, 1), ("rating", "综合评级", 104.0, 0),
];

impl ScreenerRow {
    fn blank(sym: &str) -> ScreenerRow {
        let n = f64::NAN;
        ScreenerRow { symbol: sym.into(), last: n, change_pct: n, rsi: n, macd_hist: n, rvol: n, bb_pos: n, ..Default::default() }
    }
}

/// `sym`'s technicals and rating from bars of `iv_ms` at time `now_ms`. While
/// the newest bar is early in its period and below the one before, the volume
/// ratio uses the completed one, so scans at the top of the hour are not 0.0x.
pub fn evaluate_screener_row_at(sym: &str, bars: &[Bar], iv_ms: i64, now_ms: i64) -> ScreenerRow {
    let mut row = ScreenerRow { ready: true, ..ScreenerRow::blank(sym) };
    let n = bars.len();
    let Some(last) = bars.last() else { return row };
    row.last = last.c;
    if n >= 2 && bars[n - 2].c != 0.0 {
        row.change_pct = (last.c - bars[n - 2].c) / bars[n - 2].c * 100.0;
    }
    let close = |i: usize| bars[i].c;
    let out = |k: usize| vec![vec![0.0; n]; k];
    let mut rsi = out(3);
    calc_rsi(bars, &close, &[14.0], &mut rsi, 0);
    row.rsi = rsi[0][n - 1];
    let mut e20 = out(1);
    calc_ema(bars, &close, &[20.0], &mut e20, 0);
    let mut e50 = out(1);
    calc_ema(bars, &close, &[50.0], &mut e50, 0);
    let (e20, e50) = (e20[0][n - 1], e50[0][n - 1]);
    if !e20.is_nan() {
        row.ema_trend = if last.c > e20 {
            if e20 > e50 { 2 } else { 1 }
        } else if last.c < e20 {
            if e20 < e50 { -2 } else { -1 }
        } else {
            0
        };
    }
    let mut macd = out(5);
    calc_macd(bars, &close, &[12.0, 26.0, 9.0], &mut macd, 0);
    let hist = &macd[2];
    row.macd_hist = hist[n - 1];
    for i in n.saturating_sub(3).max(1)..n {
        let (prev, cur) = (hist[i - 1], hist[i]);
        if prev <= 0.0 && cur > 0.0 {
            row.macd_cross = 1;
        } else if prev >= 0.0 && cur < 0.0 {
            row.macd_cross = -1;
        }
    }
    let mut at = n - 1;
    if iv_ms > 0 && now_ms > 0 && n >= 22 {
        let elapsed = now_ms - last.t;
        if elapsed >= 0 && elapsed < iv_ms * 15 / 100 && last.v < bars[n - 2].v {
            at = n - 2;
        }
    }
    if at >= 20 {
        let avg = bars[at - 20..at].iter().map(|b| b.v).sum::<f64>() / 20.0;
        if avg > 0.0 {
            row.rvol = bars[at].v / avg;
        }
    }
    let mut boll = out(3);
    calc_boll(bars, &close, &[20.0, 2.0], &mut boll, 0);
    let (upper, lower) = (boll[1][n - 1], boll[2][n - 1]);
    if upper > lower {
        row.bb_pos = (last.c - lower) / (upper - lower);
    }
    let mut score = row.ema_trend;
    if row.macd_hist > 0.0 {
        score += 1;
    } else if row.macd_hist < 0.0 {
        score -= 1;
    }
    score += row.macd_cross;
    if row.rsi < 35.0 || (55.0..=70.0).contains(&row.rsi) {
        score += 1;
    } else if row.rsi > 75.0 || (30.0..=45.0).contains(&row.rsi) {
        score -= 1;
    }
    row.score = score;
    row.rating = match score {
        3.. => ScreenerRating::StrongBuy,
        1.. => ScreenerRating::Buy,
        ..=-3 => ScreenerRating::StrongSell,
        ..=-1 => ScreenerRating::Sell,
        _ => ScreenerRating::Neutral,
    };
    row
}

pub fn matches_screener_filter(r: &ScreenerRow, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    if !r.ready {
        return false;
    }
    match filter {
        "buy" => r.rating >= ScreenerRating::Buy,
        "sell" => r.rating <= ScreenerRating::Sell,
        "oversold" => r.rsi < 30.0,
        "overbought" => r.rsi > 70.0,
        "rvol" => r.rvol >= 1.5,
        _ => true,
    }
}

fn macd_rank(r: &ScreenerRow) -> (i32, f64) {
    let rank = if r.macd_cross != 0 {
        2 * r.macd_cross.signum()
    } else if r.macd_hist > 0.0 {
        1
    } else if r.macd_hist < 0.0 {
        -1
    } else {
        0
    };
    let norm = if r.last != 0.0 { r.macd_hist / r.last } else { f64::NAN };
    (rank, norm)
}

fn directed(o: Ordering, desc: bool) -> Ordering {
    if desc { o.reverse() } else { o }
}

fn nan_last(x: f64, y: f64, desc: bool) -> Ordering {
    match (x.is_nan(), y.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => directed(x.partial_cmp(&y).unwrap_or(Ordering::Equal), desc),
    }
}

impl Model {
    pub fn open_screener(&mut self) {
        self.screener.open = true;
        let interval = self.active_cell().interval.clone();
        let p = &mut self.set.screener;
        if p.interval.is_empty() {
            p.interval = if SCREENER_INTERVALS.contains(&interval.as_str()) { interval } else { "1h".into() };
        }
        if p.sort_col.is_empty() {
            p.sort_col = "rating".into();
            p.sort_desc = true;
        }
        self.run_screener();
        self.publish_ui();
    }

    pub fn close_screener(&mut self) {
        self.screener.open = false;
        self.screener.rows.clear();
        self.screener.revision += 1;
        self.screener.generation += 1;
        self.screener.stop = None;
    }

    /// Scans the chart's market and the watched ones, those already on a chart
    /// at once, the rest four at a time.
    pub fn run_screener(&mut self) {
        self.screener.stop = None;
        self.screener.generation += 1;
        let generation = self.screener.generation;
        if self.set.screener.interval.is_empty() {
            self.set.screener.interval = "1h".into();
        }
        let iv = self.set.screener.interval.clone();
        let watched = self.watched_symbols();
        let sym = self.active_cell().symbol.clone();
        let mut syms: Vec<String> = Vec::new();
        if !sym.is_empty() && !watched.contains(&sym) {
            syms.push(sym);
        }
        for s in watched {
            if !s.is_empty() && !syms.contains(&s) {
                syms.push(s);
            }
        }
        let iv_ms = interval_of(&iv).map_or(0, |i| i.ms);
        let offset = self.binance_offset;
        let now = self.now() + offset;
        let mut jobs = Vec::new();
        let mut rows = Vec::new();
        for (i, sym) in syms.into_iter().enumerate() {
            let cached = self.cells().iter().find(|c| c.symbol == sym && c.interval == iv && !c.loading && !c.bars.is_empty());
            if let Some(c) = cached {
                rows.push(evaluate_screener_row_at(&sym, &c.bars, iv_ms, now));
                continue;
            }
            rows.push(ScreenerRow { loading: true, ..ScreenerRow::blank(&sym) });
            let feed = self.bar_feed(&sym);
            jobs.push((i, sym, feed));
        }
        self.screener.rows = rows;
        self.screener.revision += 1;
        if jobs.is_empty() {
            return;
        }
        let post = self.post();
        let clock = self.clock.clone();
        self.screener.stop = Some(self.spawn(async move {
            use futures_util::StreamExt;
            futures_util::stream::iter(jobs)
                .for_each_concurrent(4, |(i, sym, feed)| {
                    let (post, iv, clock) = (post.clone(), iv.clone(), clock.clone());
                    async move {
                        let got = tokio::time::timeout(std::time::Duration::from_secs(12), feed.klines(&sym, &iv, 0, 120)).await;
                        let row = match got.map_err(anyhow::Error::from).and_then(|r| r) {
                            Ok(bars) => evaluate_screener_row_at(&sym, &bars, iv_ms, clock.now_ms() + offset),
                            Err(e) => ScreenerRow { err: e.to_string().chars().take(80).collect(), ..ScreenerRow::blank(&sym) },
                        };
                        post.post(move |m| {
                            if m.screener.generation == generation && i < m.screener.rows.len() {
                                m.screener.rows[i] = row;
                                m.screener.revision += 1;
                            }
                        });
                    }
                })
                .await;
        }));
    }

    /// The rows the filter leaves, in the order chosen.
    pub fn screener_visible_rows(&self) -> Vec<ScreenerRow> {
        let p = &self.set.screener;
        let mut out: Vec<ScreenerRow> = self.screener.rows.iter().filter(|r| matches_screener_filter(r, &p.filter)).cloned().collect();
        let desc = p.sort_desc;
        if p.sort_col.is_empty() {
            return out;
        }
        out.sort_by(|x, y| {
            if x.ready != y.ready {
                return y.ready.cmp(&x.ready);
            }
            if !x.ready {
                return y.loading.cmp(&x.loading).then_with(|| x.symbol.cmp(&y.symbol));
            }
            let d = match p.sort_col.as_str() {
                "sym" => directed(x.symbol.cmp(&y.symbol), desc),
                "last" => nan_last(x.last, y.last, desc),
                "chg" => nan_last(x.change_pct, y.change_pct, desc),
                "rsi" => nan_last(x.rsi, y.rsi, desc),
                "macd" => {
                    let ((rx, nx), (ry, ny)) = (macd_rank(x), macd_rank(y));
                    directed(rx.cmp(&ry), desc).then_with(|| nan_last(nx, ny, desc))
                }
                "ema" => directed(x.ema_trend.cmp(&y.ema_trend), desc),
                "rvol" => nan_last(x.rvol, y.rvol, desc),
                "rating" => directed(x.rating.cmp(&y.rating), desc)
                    .then_with(|| directed(x.score.cmp(&y.score), desc))
                    .then_with(|| nan_last(x.change_pct, y.change_pct, desc)),
                _ => Ordering::Equal,
            };
            d.then_with(|| x.symbol.cmp(&y.symbol))
        });
        out
    }

    pub fn toggle_screener_sort(&mut self, col: &str) {
        let p = &mut self.set.screener;
        if p.sort_col == col {
            p.sort_desc = !p.sort_desc;
        } else {
            p.sort_col = col.into();
            p.sort_desc = col != "sym";
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hourly bars of `closes`, each opening at the close before, of volume
    /// 100 where `vols` has none.
    fn made(closes: &[f64], vols: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let o = if i > 0 { closes[i - 1] } else { c };
                Bar { t: 1_700_000_000_000 + i as i64 * 3_600_000, o, h: f64::max(o, c) * 1.003, l: f64::min(o, c) * 0.997, c, v: vols.get(i).copied().unwrap_or(100.0), ..Default::default() }
            })
            .collect()
    }

    /// An accelerating trend with pullbacks, `dir` 1 up and -1 down.
    fn trend(start: f64, last_vol: f64, dir: f64) -> Vec<Bar> {
        let mut p = if dir > 0.0 { start } else { start * 1.4 };
        let closes: Vec<f64> = (0..90)
            .map(|i| {
                let (with, against) = if i >= 70 { (0.0095 * start, 0.0055 * start) } else { (0.0070 * start, 0.0045 * start) };
                if i % 2 == 1 { p += dir * with } else { p -= dir * against }
                p
            })
            .collect();
        let mut vols = vec![100.0; 90];
        vols[89] = last_vol;
        made(&closes, &vols)
    }

    /// Flat for 72 bars, then `step` a bar.
    fn late(start: f64, step: f64, vols: &[f64]) -> Vec<Bar> {
        let mut p = start;
        let closes: Vec<f64> = (0..90)
            .map(|i| {
                p *= if i >= 72 { step } else if i % 2 == 0 { 1.002 } else { 0.998 };
                p
            })
            .collect();
        made(&closes, vols)
    }

    /// Three legs of 60, 26 and 4 bars.
    fn legs(start: f64, steps: [f64; 3]) -> Vec<Bar> {
        let mut p = start;
        let closes: Vec<f64> = (0..90)
            .map(|i| {
                p *= steps[if i < 60 { 0 } else if i < 86 { 1 } else { 2 }];
                p
            })
            .collect();
        made(&closes, &[])
    }

    fn row(sym: &str, bars: &[Bar]) -> ScreenerRow {
        evaluate_screener_row_at(sym, bars, 0, 0)
    }

    /// TestEvaluateScreenerRow
    #[test]
    fn rows_are_evaluated_and_rated() {
        let r = row("BTCUSDT", &trend(80000.0, 250.0, 1.0));
        assert!(r.ready && r.ema_trend == 2 && r.macd_hist > 0.0, "{r:?}");
        assert!((55.0..=70.0).contains(&r.rsi) && r.score >= 3 && r.rating == ScreenerRating::StrongBuy, "{r:?}");
        assert!((r.rvol - 2.5).abs() < 1e-6 && r.bb_pos > 0.5, "{r:?}");
        assert!(matches_screener_filter(&r, "buy") && matches_screener_filter(&r, "rvol") && !matches_screener_filter(&r, "sell"));

        let r = row("XRPUSDT", &trend(100.0, 100.0, -1.0));
        assert!(r.ready && r.ema_trend == -2 && r.macd_hist < 0.0, "{r:?}");
        assert!((30.0..=45.0).contains(&r.rsi) && r.score <= -3 && r.rating == ScreenerRating::StrongSell, "{r:?}");
        assert!(matches_screener_filter(&r, "sell") && !matches_screener_filter(&r, "buy"));

        let r = row("SOLUSDT", &late(180.0, 0.982, &[]));
        assert!(r.rsi < 30.0 && matches_screener_filter(&r, "oversold") && !matches_screener_filter(&r, "overbought"), "{r:?}");
        let mut vols = vec![100.0; 90];
        vols[89] = 180.0;
        let r = row("BNBUSDT", &late(600.0, 1.018, &vols));
        assert!(r.rsi > 70.0 && matches_screener_filter(&r, "overbought") && matches_screener_filter(&r, "rvol"), "{r:?}");

        let gold = row("ETHUSDT", &legs(3000.0, [1.001, 0.994, 1.022]));
        assert_eq!(gold.macd_cross, 1, "golden cross, hist {}", gold.macd_hist);
        let death = row("DOGEUSDT", &legs(0.2, [0.999, 1.006, 0.978]));
        assert_eq!(death.macd_cross, -1, "death cross, hist {}", death.macd_hist);

        let closes: Vec<f64> = (0..40).map(|i| 1.08 + i as f64 * 0.001).collect();
        assert!(row("FX:EURUSD", &made(&closes, &[0.0; 40])).rvol.is_nan(), "no volume, no ratio");

        let empty = row("EMPTY", &[]);
        assert!(empty.ready && empty.rating == ScreenerRating::Neutral && empty.last.is_nan() && empty.rsi.is_nan(), "{empty:?}");
        let one = row("ONE", &made(&[42.5], &[]));
        assert!(one.last == 42.5 && one.change_pct.is_nan() && one.rsi.is_nan() && one.rating == ScreenerRating::Neutral, "{one:?}");
        let short = row("SHORT", &made(&[10.0, 11.0, 12.0, 11.5, 13.0], &[]));
        assert!(short.last == 13.0 && !short.change_pct.is_nan() && short.rsi.is_nan() && short.rvol.is_nan(), "{short:?}");

        // a bar just opened: the completed one's volume, unless it already spikes
        let closes: Vec<f64> = (0..30).map(|i| 100.0 + i as f64 * 0.5).collect();
        let mut vols = vec![100.0; 30];
        (vols[28], vols[29]) = (220.0, 4.0);
        let mut bars = made(&closes, &vols);
        let early = bars[29].t + 2 * 60_000;
        let r = evaluate_screener_row_at("BTCUSDT", &bars, 3_600_000, early);
        assert!((r.rvol - 2.2).abs() < 1e-6, "completed volume ratio 2.2, got {}", r.rvol);
        bars[29].v = 300.0;
        let r = evaluate_screener_row_at("BTCUSDT", &bars, 3_600_000, early);
        let want = 300.0 / ((19.0 * 100.0 + 220.0) / 20.0);
        assert!((r.rvol - want).abs() < 1e-6, "the live spike {want}, got {}", r.rvol);
    }

    #[test]
    fn a_scan_lists_the_watchlist() {
        let mut m = Model::test();
        m.open_screener();
        assert_eq!(m.screener.rows.len(), m.watched_symbols().len());
        assert!(m.screener_visible_rows().iter().any(|r| r.ready && r.symbol == "BTCUSDT"));
        m.toggle_screener_sort("sym");
        assert!(!m.set.screener.sort_desc);
        m.close_screener();
        assert!(m.screener.rows.is_empty());
    }
}
