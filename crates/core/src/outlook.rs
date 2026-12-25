//! Where a market's price stands in its own past, how far it may move, and how
//! often it really moved that far. It describes the past; it is no advice.

use std::{
    collections::HashMap,
    sync::Arc,
    time::Duration,
};

use rb_market::{self as market, Bar};
use serde::{Deserialize, Serialize};

use crate::{
    app::{err_text, shorten},
    model::Model,
    spawn::Task,
};

pub const DAY: i64 = 86_400_000;
/// The days a move is looked at over, and the years a price is compared with.
pub const HORIZONS: [i64; 5] = [7, 14, 30, 60, 90];
pub const YEARS: [i64; 3] = [1, 3, 5];
/// The bars volatility is read from.
pub const VOL_BARS: usize = 90;
pub const SIGMAS: [f64; 3] = [1.0, 1.5, 2.0];
/// How often a move of [`SIGMAS`] is passed by a price whose volatility never
/// changes: at the end, and at any time on the way.
pub const CLOSED_NORMAL: [f64; 3] = [0.3173, 0.1336, 0.0455];
pub const TOUCHED_NORMAL: [f64; 3] = [0.6292, 0.2672, 0.0910];
const KEEP_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct OutlookPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub years: Option<i64>,
    /// "" the chart's market, "watch" the watchlist, "chains" the stablecoin
    /// chains' coins.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub list: String,
    /// Lines on the chart.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lines: bool,
}

impl OutlookPrefs {
    pub fn days(&self) -> i64 {
        self.days.filter(|d| HORIZONS.contains(d)).unwrap_or(30)
    }

    pub fn years(&self) -> i64 {
        self.years.filter(|y| YEARS.contains(y)).unwrap_or(3)
    }
}

/// The price against its closes over some years.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub mean: f64,
    pub sd: f64,
    /// How many `sd` the price is from the mean.
    pub z: f64,
    /// The share of days that closed below the price.
    pub below: f64,
    /// The first day counted, which may be later than asked for.
    pub from: i64,
    /// The history is shorter than the years asked for.
    pub short: bool,
}

impl Band {
    pub fn at(&self, k: f64) -> f64 {
        self.mean + k * self.sd
    }
}

/// How often the price ended, or got, further than `k` sigmas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hits {
    pub k: f64,
    pub closed: f64,
    pub touched: f64,
    pub up: f64,
    pub down: f64,
}

/// One stretch of the past: its end, top and bottom, in sigmas as the
/// volatility stood when it began.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stretch {
    end: f64,
    top: f64,
    bottom: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moves {
    pub days: i64,
    /// One sigma over the days, in logarithms.
    pub sigma: f64,
    /// Volatility as a year's percent, and the share of the past that was calmer.
    pub year: f64,
    pub calmer: f64,
    pub hits: [Hits; 3],
    /// The size of the moves that came against those expected: 1 as expected,
    /// 1.2 a fifth bigger.
    pub realized: f64,
    /// The sigmas that 68% and 95% of the stretches ended within.
    pub held: [f64; 2],
    pub windows: usize,
    /// Stretches that do not overlap, all that is really independent.
    pub apart: usize,
    past: Vec<Stretch>,
}

impl Moves {
    /// The price `k` sigmas from `now`.
    pub fn price(&self, now: f64, k: f64) -> f64 {
        now * (k * self.sigma).exp()
    }

    /// The share of past stretches that got as far as `target` is from `now`.
    pub fn reached(&self, now: f64, target: f64) -> Option<f64> {
        if !(now > 0.0 && target > 0.0) || self.past.is_empty() {
            return None;
        }
        let k = (target / now).ln() / self.sigma;
        let n = self.past.iter().filter(|s| if k >= 0.0 { s.top >= k } else { s.bottom <= k }).count();
        Some(n as f64 / self.past.len() as f64)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub price: f64,
    pub band: Option<Band>,
    pub moves: Option<Moves>,
}

fn share(n: usize, of: usize) -> f64 {
    n as f64 / of.max(1) as f64
}

/// The report on daily `bars`, the last of which may still be forming.
pub fn report(bars: &[Bar], days: i64, years: i64, now: i64) -> Option<Report> {
    let price = bars.last().filter(|b| b.c > 0.0)?.c;
    let done = if bars.last()?.t + DAY > now { &bars[..bars.len() - 1] } else { bars };
    let from = now - years * 365 * DAY;
    let seen = &done[done.partition_point(|b| b.t < from)..];
    Some(Report { price, band: band(seen, price, from), moves: moves(done, days, years) })
}

fn band(bars: &[Bar], price: f64, from: i64) -> Option<Band> {
    if bars.len() < 60 {
        return None;
    }
    let n = bars.len() as f64;
    let mean = bars.iter().map(|b| b.c).sum::<f64>() / n;
    let sd = (bars.iter().map(|b| (b.c - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    if sd <= 0.0 {
        return None;
    }
    let below = share(bars.iter().filter(|b| b.c < price).count(), bars.len());
    Some(Band { mean, sd, z: (price - mean) / sd, below, from: bars[0].t, short: bars[0].t > from + 14 * DAY })
}

/// Each past day is asked what a trader could have known then: the volatility
/// of the bars before it, against what the days after it brought.
fn moves(bars: &[Bar], days: i64, years: i64) -> Option<Moves> {
    if bars.iter().any(|b| !(b.c > 0.0 && b.l > 0.0 && b.h > 0.0)) || bars.len() < VOL_BARS + 2 {
        return None;
    }
    // Stocks trade five days a week, coins seven.
    let span = (bars[bars.len() - 1].t - bars[0].t) as f64 / DAY as f64;
    let rate = (bars.len() - 1) as f64 / span.max(1.0);
    let ahead = ((days as f64 * rate).round() as usize).max(1);
    let step: Vec<f64> = bars.windows(2).map(|w| (w[1].c / w[0].c).ln().powi(2)).collect();
    // vols[i] is the volatility of one bar known at the close of bar i + VOL_BARS
    let mut sum: f64 = step[..VOL_BARS].iter().sum();
    let mut vols = vec![(sum / VOL_BARS as f64).max(0.0).sqrt()];
    for i in VOL_BARS..step.len() {
        sum += step[i] - step[i - VOL_BARS];
        vols.push((sum / VOL_BARS as f64).max(0.0).sqrt());
    }
    let bar = *vols.last()?;
    if bar <= 0.0 {
        return None;
    }
    let root = (ahead as f64).sqrt();
    let first = bars[bars.len() - 1].t - years * 365 * DAY;
    let mut past = Vec::new();
    for (i, vol) in vols.iter().enumerate() {
        let start = i + VOL_BARS;
        if start + ahead >= bars.len() {
            break;
        }
        if *vol <= 0.0 || bars[start].t < first {
            continue;
        }
        let after = &bars[start + 1..=start + ahead];
        let sigmas = |p: f64| (p / bars[start].c).ln() / (vol * root);
        past.push(Stretch {
            end: sigmas(after[after.len() - 1].c),
            // where it began counts as reached
            top: sigmas(after.iter().map(|b| b.h).fold(bars[start].c, f64::max)),
            bottom: sigmas(after.iter().map(|b| b.l).fold(bars[start].c, f64::min)),
        });
    }
    if past.is_empty() {
        return None;
    }
    let n = past.len();
    let of = |f: &dyn Fn(&Stretch) -> bool| share(past.iter().filter(|s| f(s)).count(), n);
    let hits = SIGMAS.map(|k| Hits {
        k,
        closed: of(&|s| s.end.abs() > k),
        touched: of(&|s| s.top >= k || s.bottom <= -k),
        up: of(&|s| s.end > k),
        down: of(&|s| s.end < -k),
    });
    let mut sizes: Vec<f64> = past.iter().map(|s| s.end.abs()).collect();
    sizes.sort_by(f64::total_cmp);
    let within = |q: f64| sizes[((q * n as f64).ceil() as usize).clamp(1, n) - 1];
    Some(Moves {
        days,
        sigma: bar * root,
        year: bar * (rate * 365.0).sqrt() * 100.0,
        calmer: share(vols.iter().filter(|v| **v < bar).count(), vols.len()),
        hits,
        realized: (past.iter().map(|s| s.end * s.end).sum::<f64>() / n as f64).sqrt(),
        held: [within(0.6827), within(0.9545)],
        windows: n,
        apart: n.div_ceil(ahead),
        past,
    })
}

#[derive(Debug, Clone)]
pub enum Daily {
    Loading,
    Ready(Arc<Vec<Bar>>),
    Failed(String),
}

#[derive(Default)]
pub struct OutlookState {
    pub open: bool,
    /// The row looked at in a list.
    pub picked: String,
    /// The price asked about, as typed.
    pub target: String,
    /// Daily bars by market, and when they were asked for.
    pub daily: HashMap<String, (i64, Daily)>,
    waiting: Vec<String>,
    work: Vec<Task>,
    made: HashMap<(String, i64, i64), Option<Arc<Report>>>,
}

impl Model {
    pub fn open_outlook(&mut self) {
        self.outlook.open = true;
    }

    /// Asks for the daily bars of `sym` unless they are here or on their way;
    /// four markets at a time.
    pub fn want_daily(&mut self, sym: &str) {
        let now = self.now();
        let fresh = self.outlook.daily.get(sym).is_some_and(|(at, d)| match d {
            Daily::Loading => true,
            Daily::Ready(_) => now - at < KEEP_MS,
            Daily::Failed(_) => now - at < 60_000,
        });
        if fresh || sym.is_empty() {
            return;
        }
        // Bars that are old are shown until the new ones come.
        match self.outlook.daily.get_mut(sym) {
            Some((at, Daily::Ready(_))) => *at = now,
            _ => _ = self.outlook.daily.insert(sym.into(), (now, Daily::Loading)),
        }
        self.outlook.waiting.push(sym.into());
        self.load_daily();
    }

    /// Forgets the failures and asks again.
    pub fn retry_daily(&mut self) {
        self.outlook.daily.retain(|_, (_, d)| !matches!(d, Daily::Failed(_)));
    }

    fn load_daily(&mut self) {
        const AT_ONCE: usize = 4;
        while self.outlook.work.len() < AT_ONCE && !self.outlook.waiting.is_empty() {
            let sym = self.outlook.waiting.remove(0);
            let feed = self.bar_feed(&sym);
            let post = self.post();
            let since = self.now() - (YEARS[YEARS.len() - 1] * 365 + 200) * DAY;
            self.outlook.work.push(self.spawn(async move {
                let got = tokio::time::timeout(Duration::from_secs(40), daily_since(&*feed, &sym, since)).await;
                let got = got.map_err(anyhow::Error::from).and_then(|r| r);
                post.post(move |m| {
                    let now = m.now();
                    let o = &mut m.outlook;
                    // which of the four it was does not matter: each ends here
                    let task = o.work.pop();
                    if let Some(task) = task {
                        task.detach();
                    }
                    o.made.retain(|(s, _, _), _| *s != sym);
                    let had = matches!(o.daily.get(&sym), Some((_, Daily::Ready(_))));
                    match got {
                        Ok(bars) if !bars.is_empty() => _ = o.daily.insert(sym, (now, Daily::Ready(Arc::new(bars)))),
                        Ok(_) => _ = o.daily.insert(sym, (now, Daily::Failed(rb_lang::t("没有日线数据")))),
                        Err(e) if !had => _ = o.daily.insert(sym, (now, Daily::Failed(shorten(&err_text(&e), 120)))),
                        Err(_) => {}
                    }
                    m.load_daily();
                });
            }));
        }
    }

    /// The report on `sym` as the settings ask, once its bars are here.
    pub fn outlook_of(&mut self, sym: &str) -> Option<Arc<Report>> {
        let (days, years, now) = (self.set.outlook.days(), self.set.outlook.years(), self.now());
        let key = (sym.to_string(), days, years);
        if let Some(made) = self.outlook.made.get(&key) {
            return made.clone();
        }
        let Some((_, Daily::Ready(bars))) = self.outlook.daily.get(sym) else { return None };
        let made = report(bars, days, years, now).map(Arc::new);
        self.outlook.made.insert(key, made.clone());
        made
    }
}

/// Daily bars back to `since`, or as far as the source goes.
async fn daily_since(feed: &dyn market::Feed, sym: &str, since: i64) -> anyhow::Result<Vec<Bar>> {
    let mut bars: Vec<Bar> = Vec::new();
    for _ in 0..4 {
        let end = bars.first().map_or(0, |b| b.t - 1);
        let mut got = feed.klines(sym, "1d", end, 1000).await?;
        if let Some(first) = bars.first() {
            got.retain(|b| b.t < first.t);
        }
        if got.is_empty() {
            break;
        }
        got.append(&mut bars);
        bars = got;
        if bars[0].t <= since {
            break;
        }
    }
    Ok(bars)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 2000 * DAY;

    fn bars(closes: impl IntoIterator<Item = f64>) -> Vec<Bar> {
        let mut out: Vec<Bar> = closes.into_iter().map(|c| Bar { o: c, h: c, l: c, c, v: 1.0, ..Default::default() }).collect();
        let n = out.len() as i64;
        for (i, b) in out.iter_mut().enumerate() {
            b.t = NOW - (n - i as i64) * DAY;
        }
        out
    }

    /// A walk of steps of one size, up or down by a fixed coin.
    fn walk(n: usize, size: impl Fn(usize) -> f64) -> Vec<Bar> {
        let (mut x, mut p, mut out) = (12345u64, 100.0f64, Vec::new());
        for i in 0..n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            p *= (if x & 1 == 0 { size(i) } else { -size(i) }).exp();
            out.push(p);
        }
        bars(out)
    }

    #[test]
    fn a_price_is_placed_in_its_own_past() {
        // 100 days at 1, 100 at 3, then a price of 4: mean 2, one sigma about 1
        let mut b = bars((0..200).map(|i| if i % 2 == 0 { 1.0 } else { 3.0 }));
        b.push(Bar { t: NOW, o: 4.0, h: 4.0, l: 4.0, c: 4.0, ..Default::default() });
        let r = report(&b, 30, 1, NOW + 1000).unwrap();
        let band = r.band.unwrap();
        assert!((band.mean - 2.0).abs() < 1e-12 && (band.sd - (200.0f64 / 199.0).sqrt()).abs() < 1e-12, "today is not in its own past: {band:?}");
        assert!((band.z - 2.0 / band.sd).abs() < 1e-12 && band.below == 1.0 && band.short && r.price == 4.0);
        assert!((band.at(-2.0) - (2.0 - 2.0 * band.sd)).abs() < 1e-12);
        // only the years asked for
        let mut b = bars((0..800).map(|i| if i < 400 { 50.0 } else { 1.0 + (i % 2) as f64 }));
        b[799].c = 1.5;
        let band = report(&b, 30, 1, NOW).unwrap().band.unwrap();
        assert!(band.mean < 2.0 && !band.short, "{band:?}");
        assert!(report(&bars([1.0; 10]), 30, 1, NOW).unwrap().band.is_none(), "ten days are no past");
        assert!(report(&bars([1.0; 200]), 30, 1, NOW).unwrap().band.is_none(), "a price that never moved has no sigma");
        assert!(report(&[], 30, 1, NOW).is_none());
    }

    #[test]
    fn a_steady_walk_moves_as_expected() {
        let r = report(&walk(1900, |_| 0.02), 30, 5, NOW).unwrap();
        let m = r.moves.unwrap();
        assert!((m.sigma - 0.02 * 30f64.sqrt()).abs() < 1e-9, "{}", m.sigma);
        assert!((m.year - 0.02 * 365f64.sqrt() * 100.0).abs() < 0.1);
        assert!((0.8..1.2).contains(&m.realized), "{}", m.realized);
        assert!((m.hits[0].closed - CLOSED_NORMAL[0]).abs() < 0.1 && (m.hits[0].touched - TOUCHED_NORMAL[0]).abs() < 0.15, "{:?}", m.hits);
        for h in m.hits {
            assert!(h.touched >= h.closed && (h.up + h.down - h.closed).abs() < 1e-12, "{h:?}");
        }
        assert!(m.held[0] < m.held[1] && m.windows == 1900 - 1 - VOL_BARS - 30 + 1 && m.apart == m.windows.div_ceil(30), "{} {}", m.windows, m.apart);
        // reached: any target at the price is, one far off never is
        assert_eq!((m.reached(100.0, 100.0), m.reached(100.0, 1e6)), (Some(1.0), Some(0.0)));
        assert_eq!(m.reached(100.0, 0.0), None);
        assert!((m.reached(100.0, m.price(100.0, 1.0)).unwrap() + m.reached(100.0, m.price(100.0, -1.0)).unwrap() - m.hits[0].touched).abs() < 0.05);
    }

    #[test]
    fn volatility_that_jumps_shows_as_moves_bigger_than_expected() {
        // Calm for most of the time and wild in bursts: what was known at the
        // start of a burst is too low.
        let m = report(&walk(1900, |i| if i % 300 < 40 { 0.08 } else { 0.01 }), 30, 5, NOW).unwrap().moves.unwrap();
        assert!(m.realized > 1.2 && m.held[1] > 2.0, "{} {:?}", m.realized, m.held);
        // Nothing after a day may change what was expected on it.
        let b = walk(600, |_| 0.02);
        let mut changed = b.clone();
        let last = changed.len() - 1;
        changed[last].c *= 3.0;
        let (a, z) = (moves(&b[..599], 7, 5).unwrap(), moves(&changed[..599], 7, 5).unwrap());
        assert_eq!(a, z);
    }

    #[test]
    fn a_stock_trades_five_days_a_week() {
        let mut b = walk(1000, |_| 0.02);
        for (i, bar) in b.iter_mut().enumerate() {
            bar.t = NOW - ((1000 - i as i64) * 7 / 5 + 3) * DAY;
        }
        let m = moves(&b, 30, 5).unwrap();
        assert!((m.sigma - 0.02 * 21f64.sqrt()).abs() < 1e-9, "{}", m.sigma);
    }

    #[test]
    fn a_short_or_broken_history_has_no_moves() {
        assert!(moves(&walk(VOL_BARS + 1, |_| 0.02), 7, 1).is_none());
        assert!(moves(&walk(VOL_BARS + 5, |_| 0.02), 30, 1).is_none(), "no stretch has ended yet");
        let mut b = walk(400, |_| 0.02);
        b[50].l = 0.0;
        assert!(moves(&b, 7, 1).is_none());
    }

    #[test]
    fn prefs_fall_back_to_what_is_offered() {
        let p = OutlookPrefs { days: Some(44), years: Some(0), ..Default::default() };
        assert_eq!((p.days(), p.years()), (30, 3));
    }
}
