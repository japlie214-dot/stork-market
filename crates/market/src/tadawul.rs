//! The Saudi Exchange's, from CNBC (tadawul.go).
//!
//! Tadawul reads the Saudi Exchange's shares and its TASI (#172) from the chart
//! service of CNBC's site, ts-api.cnbc.com: no key; days, weeks and months back
//! to each share's listing (TASI's to 1998), and 1- and 5-minute bars back about
//! a hundred days. CNBC stamps each minute 15 minutes after it traded, so its
//! bars are moved back 15 minutes, and they are 15 minutes late. Its own
//! 10-minute, half-hour and hour bars are not used: they are cut by the late
//! stamps, an hour's from 9:45 to 10:45. Its days come a session late, so the
//! sessions since its last day are made of 5-minute bars, and the last two weeks
//! or months of days; the minutes' volumes are lower than the days' (2026-12-20,
//! Aramco: 0.76M shares, 3.95M in its day). The service now and then answers 503
//! after ten seconds, for a while; it is asked twice more.
//!
//! OpenBar names its markets TADAWUL:2222, TADAWUL:TASI, as TradingView does.
//! They trade Sunday to Thursday on Riyadh's clock, from 10:00 to 15:00, then the
//! closing auction to 15:10 and trade at last, at the closing price, to 15:20;
//! the auction's and the last trades are the day's last bars. Holidays are not
//! known: on one, the last bars stand.

use std::{any::Any, collections::HashMap, time::Duration};

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use chrono::{Datelike, FixedOffset, NaiveDate, NaiveTime, Weekday};
use chrono_tz::Tz;
use rb_net::{Http, Request};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    binance::{Symbol, Ticker},
    exchange::join_bar,
    feed::*,
    instrument::{Instrument, instrument_of},
    interval::{Grouping, Interval, local, local_ms, parse_interval},
    listed::{digits, hm},
    market::{Bar, get, send, null_default},
    rest::status_error,
};

pub const RIYADH: Tz = chrono_tz::Asia::Riyadh;
pub(crate) const CNBC_LATE: Duration = hm(0, 15);

const TADAWUL_BASE: &str = "https://ts-api.cnbc.com/harmony/app/bars";

const DAY_MS: i64 = 86_400_000;
const MIN_MS: i64 = 60_000;

/// Reads Tadawul.
#[derive(Debug, Clone, Default)]
pub struct Tadawul {
    pub http: Http,
    /// CNBC's chart service, "" for CNBC's; for the tests.
    pub base: String,
    /// How often Stream and Watch ask while Tadawul trades; 0, 30 seconds.
    pub every: Duration,
}

pub(crate) fn tadawul_stock(code: &str) -> Instrument {
    Instrument {
        id: format!("TADAWUL:{code}"),
        code: code.into(),
        ticker: format!("{code}-SA"),
        tick: 0.01,
        loc: Some(RIYADH),
        opens: hm(10, 0),
        closes: hm(15, 20),
        delay: CNBC_LATE,
        currency: "SAR".into(),
        venue: "沙特交易所".into(),
        ..Default::default()
    }
}

pub(crate) fn tadawul_index(code: &str, ticker: &str, name: &str, alias: &str) -> Instrument {
    Instrument { ticker: ticker.into(), name: name.into(), alias: alias.into(), pinyin: "sha te".into(), index: true, ..tadawul_stock(code) }
}

/// Whether code can be a Saudi share's: four digits.
pub(crate) fn tadawul_code(code: &str) -> bool {
    digits(code, 4)
}

/// Whether OpenBar's name for a market is the Saudi Exchange's.
pub fn is_tadawul(id: &str) -> bool {
    id.starts_with("TADAWUL:")
}

/// Whether Tadawul trades at `t` (Unix ms), or has within CNBC's delay.
fn tadawul_trading(t: i64) -> bool {
    let n = local(RIYADH, t);
    if matches!(n.weekday(), Weekday::Fri | Weekday::Sat) {
        return false;
    }
    let tod = t - riyadh_midnight(t, 0);
    tod >= dur_ms(hm(10, 0)) && tod < dur_ms(hm(15, 20) + CNBC_LATE + Duration::from_secs(5 * 60))
}

fn dur_ms(d: Duration) -> i64 {
    d.as_millis() as i64
}

/// The midnight in Riyadh before `t`, after `days` more days (Unix ms).
fn riyadh_midnight(t: i64, days: i64) -> i64 {
    let d = local(RIYADH, t).date_naive() + chrono::TimeDelta::days(days);
    local_ms(RIYADH, d.and_time(NaiveTime::MIN))
}

/// How many of `bars` open at or before `t`; they are oldest first.
fn up_to(bars: &[Bar], t: i64) -> usize {
    bars.partition_point(|b| b.t < t + 1)
}

fn cnbc_stamp(ms: i64) -> String {
    let est = FixedOffset::west_opt(5 * 3600).expect("EST");
    chrono::DateTime::from_timestamp_millis(ms).expect("time").with_timezone(&est).format("%Y%m%d%H%M%S").to_string()
}

/// Whether `to` is within the week before now, when CNBC's days may not have
/// its last session yet.
fn cnbc_recent(to: i64) -> bool {
    chrono::Utc::now().timestamp_millis() - to < 7 * DAY_MS
}

/// When the bar of `iv` holding `t` opens: minutes and hours from 10:00, a bar
/// after the trade at last (an index's settling prints) in the day's last; a
/// day's at 10:00, a week's at 10:00 on its Sunday, a month's on its first, as
/// CNBC's own.
fn tadawul_bucket(t: i64, iv: Interval) -> i64 {
    let d = local(RIYADH, t);
    let date = d.date_naive();
    let midnight = |d: NaiveDate| local_ms(RIYADH, d.and_time(NaiveTime::MIN));
    let open = dur_ms(hm(10, 0));
    let close = dur_ms(hm(15, 20));
    match iv.unit {
        'd' => midnight(date) + open,
        'w' => midnight(date - chrono::TimeDelta::days(i64::from(date.weekday().num_days_from_sunday()))) + open,
        'M' => midnight(date.with_day(1).unwrap_or(date)) + open,
        _ => {
            let day = midnight(date);
            let step = iv.ms();
            let tod = (t - day).max(open).min(close - MIN_MS);
            day + open + (tod - open) / step * step
        }
    }
}

/// Merges bars into `iv`'s buckets on Tadawul's day.
fn tadawul_group(bars: &[Bar], iv: Interval) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    let mut key = 0;
    for &b in bars {
        let k = tadawul_bucket(b.t, iv);
        if let Some(last) = out.last_mut()
            && k == key
        {
            *last = join_bar(*last, b);
            continue;
        }
        key = k;
        out.push(Bar { t: k, ..b });
    }
    out
}

/// How days, weeks and months more than one are made of single ones: days
/// counted on trading days, weeks from Sunday.
fn tadawul_grouping(iv: Interval) -> Option<Grouping> {
    if iv.intraday() || iv.n == 1 {
        return None;
    }
    let mut g = Grouping::new(iv, format!("1{}", iv.unit), iv.n as usize, RIYADH);
    g.shift = 12 * 3_600_000;
    g.weekdays = true;
    if iv.unit == 'w' {
        // Sunday to Thursday, moved on to Monday to Friday, are one of the Monday weeks.
        g.shift = 36 * 3_600_000;
    }
    Some(g)
}

impl Tadawul {
    fn base(&self) -> String {
        if self.base.is_empty() { TADAWUL_BASE.into() } else { self.base.clone() }
    }

    fn market(&self, symbol: &str) -> anyhow::Result<Instrument> {
        match instrument_of(symbol) {
            Some(i) if is_tadawul(symbol) => Ok(i),
            _ => bail!("tadawul: no market {}", rb_lang::go::quote(symbol)),
        }
    }

    /// `in_`'s bars of `size`, CNBC's "1M" or "5M", or its "1D", "1W" or
    /// "1MO", from the midnight before `from` to the one after `to`, in Riyadh:
    /// the same address all day, which CNBC's cache keeps (days for two hours).
    /// A failed address fails again for a while, so another is asked, a second
    /// later. Oldest first; a minute's opens at the minute it traded, a day's,
    /// a week's (from Sunday, a holiday too) and a month's at 10:00 on their
    /// first day.
    async fn bars(&self, in_: &Instrument, size: &str, from: i64, to: i64) -> anyhow::Result<Vec<Bar>> {
        let mut err: anyhow::Error = anyhow!("no attempt");
        for attempt in 0..3i64 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
            }
            let u = format!(
                "{}/{}/{size}/{}/{}/adjusted/EST5EDT.json",
                self.base(),
                in_.ticker,
                cnbc_stamp(riyadh_midnight(from, 0)),
                cnbc_stamp(riyadh_midnight(to, 1) + attempt * 1000)
            );
            match get(&self.http, &u).await {
                Ok(body) => match cnbc_bars(in_, &body, !size.ends_with('M')) {
                    Ok(bars) => return Ok(bars),
                    Err(e) => err = e,
                },
                Err(e) => {
                    let quit = status_error(&e).is_some_and(|s| s.code < 500);
                    err = e;
                    if quit {
                        break;
                    }
                }
            }
        }
        Err(err).with_context(|| format!("tadawul {}", in_.code))
    }

    /// `in_`'s days opening from `from` to `to`, CNBC's, and when `to` is
    /// recent, the sessions since its last day made of 5-minute bars.
    async fn days(&self, in_: &Instrument, from: i64, to: i64) -> anyhow::Result<Vec<Bar>> {
        let mut days = self.bars(in_, "1D", from, to).await?;
        if !cnbc_recent(to) {
            return Ok(days);
        }
        let mut since = from.max(chrono::Utc::now().timestamp_millis() - 7 * DAY_MS);
        if let Some(last) = days.last() {
            since = since.max(riyadh_midnight(last.t, 1));
        }
        let mins = self.bars(in_, "5M", since, to).await?;
        days.extend(tadawul_group(&mins, Interval::new(1, 'd')));
        Ok(days)
    }

    /// `in_`'s bars of `iv` opening from `from` to `to`, of CNBC's 5-minute bars
    /// where they divide `iv`, of its minutes where not.
    async fn intraday(&self, in_: &Instrument, iv: Interval, from: i64, to: i64) -> anyhow::Result<Vec<Bar>> {
        let size = if iv.ms() % 300_000 != 0 { "1M" } else { "5M" };
        let got = self.bars(in_, size, from, to).await?;
        Ok(tadawul_group(&got, iv))
    }

    /// Up to `limit` and more of `in_`'s days, weeks or months of `iv` opening
    /// at or before `to`: CNBC's, its last week or month and the one before made
    /// again of days where `to` is recent.
    async fn calendar(&self, in_: &Instrument, iv: Interval, to: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let one = Interval::new(1, iv.unit);
        let periods = (limit as i64 + 1) * i64::from(iv.n);
        let mut bars = match iv.unit {
            'd' => self.days(in_, to - (periods * 8 / 5 + 20) * DAY_MS, to).await?,
            'w' | 'M' => {
                let (size, long) = if iv.unit == 'M' { ("1MO", 31 * DAY_MS) } else { ("1W", 7 * DAY_MS) };
                let mut bars = self.bars(in_, size, to - periods * long, to).await?;
                if cnbc_recent(to) {
                    let last = riyadh_midnight(tadawul_bucket(to, one), 0);
                    let days = self.days(in_, riyadh_midnight(tadawul_bucket(last - 1, one), 0), to).await?;
                    let made = tadawul_group(&days, one);
                    if let Some(first) = made.first() {
                        bars.truncate(up_to(&bars, first.t - 1));
                        bars.extend(made);
                    }
                }
                bars
            }
            _ => Vec::new(),
        };
        if let Some(g) = tadawul_grouping(iv) {
            bars = g.group(&bars);
        }
        Ok(bars)
    }

    /// How long to wait before the next ask: `every` while Tadawul trades, four
    /// times that otherwise.
    fn pace(&self, t: i64) -> Duration {
        let every = if self.every.is_zero() { Duration::from_secs(30) } else { self.every };
        if tadawul_trading(t) { every } else { every * 4 }
    }
}

/// Reads CNBC's bars of `in_`: prices as strings, a price CNBC lacks being
/// -9999401; `days` puts each day at its market's open.
fn cnbc_bars(in_: &Instrument, body: &[u8], days: bool) -> anyhow::Result<Vec<Bar>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Price {
        #[serde(default, deserialize_with = "null_default")]
        open: String,
        #[serde(default, deserialize_with = "null_default")]
        high: String,
        #[serde(default, deserialize_with = "null_default")]
        low: String,
        #[serde(default, deserialize_with = "null_default")]
        close: String,
        #[serde(default, deserialize_with = "null_default")]
        volume: f64,
        #[serde(default, deserialize_with = "null_default")]
        trade_timein_mills: i64,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        bar_data: Option<BarData>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct BarData {
        #[serde(default)]
        price_bars: Vec<Price>,
    }
    let r: Reply = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(_) => bail!("no bars: {}", String::from_utf8_lossy(body).chars().take(200).collect::<String>()),
    };
    let Some(bd) = r.bar_data else {
        bail!("no bars: {}", String::from_utf8_lossy(body).chars().take(200).collect::<String>());
    };
    let mut out = Vec::with_capacity(bd.price_bars.len());
    for p in bd.price_bars {
        let mut v = [0f64; 4];
        let mut ok = true;
        for (i, s) in [&p.open, &p.high, &p.low, &p.close].into_iter().enumerate() {
            match s.parse::<f64>() {
                Ok(x) => v[i] = x,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || v[3] <= 0.0 {
            continue;
        }
        // A price CNBC does not have is -9999401: a thin share's day of
        // negotiated deals only has its close, and its week and month no low.
        if v[0] <= 0.0 {
            v[0] = v[3];
        }
        v[1] = rb_lang::go::max(rb_lang::go::max(v[1], v[0]), v[3]);
        if v[2] <= 0.0 {
            v[2] = v[3];
        }
        v[2] = rb_lang::go::min(rb_lang::go::min(v[2], v[0]), v[3]);
        let mut at = p.trade_timein_mills - dur_ms(CNBC_LATE);
        if days {
            at = riyadh_midnight(p.trade_timein_mills, 0) + dur_ms(in_.opens);
        }
        out.push(Bar { t: at, o: v[0], h: v[1], l: v[2], c: v[3], v: p.volume, buy: 0.0 });
    }
    out.sort_by_key(|b| b.t);
    out.dedup_by_key(|b| b.t);
    Ok(out)
}

#[async_trait]
impl Feed for Tadawul {
    /// Up to `limit` bars opening at or before `end` (Unix ms, 0 for now),
    /// oldest first, in one window long enough for them: minutes and hours back
    /// 120 days at most, as far as CNBC keeps them.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let in_ = self.market(symbol)?;
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("tadawul: no bars of {}", rb_lang::go::quote(interval)))?;
        let to = if end <= 0 { chrono::Utc::now().timestamp_millis() } else { end };
        let mut bars = if iv.intraday() {
            let per_day = (19_200_000 / iv.ms()).max(1) as usize;
            let sessions = limit.div_ceil(per_day) + 1;
            let days = (sessions as i64 * 7 / 5 + 5).min(120);
            self.intraday(&in_, iv, to - days * DAY_MS, to).await?
        } else {
            self.calendar(&in_, iv, to, limit).await?
        };
        bars.truncate(up_to(&bars, to));
        let skip = bars.len().saturating_sub(limit);
        bars.drain(..skip);
        Ok(bars)
    }

    /// Asks for the bars of today, this week or this month every `every` while
    /// Tadawul trades, every two minutes otherwise, and passes on the two newest:
    /// today's day made of 5-minute bars, a week or a month of days. Days, weeks
    /// and months more than one are single ones grouped.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let in_ = self.market(symbol)?;
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("tadawul: no bars of {}", rb_lang::go::quote(interval)))?;
        if let Some(g) = tadawul_grouping(iv) {
            return g.stream(self, symbol, f).await;
        }
        loop {
            let now = chrono::Utc::now().timestamp_millis();
            let from = riyadh_midnight(tadawul_bucket(now, Interval::new(1, iv.unit)), 0);
            let bars = if iv.unit == 'w' || iv.unit == 'M' {
                tadawul_group(&self.days(&in_, from, now).await?, iv)
            } else {
                self.intraday(&in_, iv, from, now).await?
            };
            for b in &bars[bars.len().saturating_sub(2)..] {
                f(*b, false, now);
            }
            tokio::time::sleep(self.pace(now)).await;
        }
    }

    /// The markets of `names` as OpenBar lists them, asking nothing; a share's
    /// name comes from the list of shares ([`tadawul_list`]).
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        names
            .iter()
            .map(|n| {
                let in_ = self.market(n)?;
                Ok(Symbol { name: in_.id, base: in_.code, quote: String::new(), tick: in_.tick, desc: in_.name })
            })
            .collect()
    }

    /// Passes on the prices of `symbols` as often as [`Tadawul::stream`] asks.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        loop {
            for t in self.quotes(symbols).await? {
                f(t);
            }
            let now = chrono::Utc::now().timestamp_millis();
            tokio::time::sleep(self.pace(now)).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
}

#[async_trait]
impl Quoter for Tadawul {
    /// The last prices of `ids`, each moving from the close of the day before,
    /// from their last two days: two requests each.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut out = Vec::new();
        let mut failed: Option<anyhow::Error> = None;
        for id in ids {
            match self.klines(id, "1d", 0, 2).await {
                Err(e) => failed = Some(e),
                Ok(days) => {
                    if let Some(last) = days.last() {
                        let prev = days[days.len().saturating_sub(2)];
                        out.push(Ticker { symbol: id.clone(), open: prev.c, last: last.c, quote_volume: last.c * last.v });
                    }
                }
            }
        }
        if out.is_empty()
            && let Some(e) = failed
        {
            return Err(e);
        }
        Ok(out)
    }
}

/// stockanalysis.com's list of the Saudi Exchange's stocks, as its page's own
/// data: the Main Market's and Nomu's shares, REITs and funds, about 380.
const TADAWUL_LIST_URL: &str = "https://stockanalysis.com/list/saudi-stock-exchange/__data.json";

/// Downloads the list of the Saudi Exchange's stocks, for [`parse_tadawul_list`].
/// It is asked as OpenBar: Cloudflare, in front of it, challenges a bare
/// "Mozilla/5.0" (403, "Just a moment...").
pub async fn tadawul_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    let req = Request::get(TADAWUL_LIST_URL).header("User-Agent", "OpenBar");
    let body = send(http, req).await.context("tadawul list")?;
    parse_tadawul_list(&body).context("tadawul list")?;
    Ok(body)
}

/// Reads the list as OpenBar names its stocks (TADAWUL:2222), with their English
/// names. The page's data is SvelteKit's flattened JSON: one array of values,
/// each object's and array's members the indices of theirs; the node holding
/// stockData has the rows of symbol ("tadawul/2222") and name.
pub fn parse_tadawul_list(data: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        nodes: Vec<Node>,
    }
    #[derive(Deserialize)]
    struct Node {
        #[serde(default)]
        data: Vec<serde_json::Value>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Stocks {
        columns: i64,
        rows: i64,
    }
    let page: Page = serde_json::from_slice(data).context("not the list of Saudi stocks")?;
    for n in page.nodes {
        let vals = &n.data;
        let get = |i: i64| -> Option<serde_json::Value> { usize::try_from(i).ok().and_then(|i| vals.get(i)).cloned() };
        let Some(root) = get(0).and_then(|v| from_value::<HashMap<String, i64>>(v)) else { continue };
        let Some(stocks) = root.get("stockData").and_then(|&i| get(i)).and_then(|v| from_value::<Stocks>(v)) else { continue };
        let Some(cols) = get(stocks.columns).and_then(|v| from_value::<Vec<i64>>(v)) else { continue };
        let Some(rows) = get(stocks.rows).and_then(|v| from_value::<Vec<i64>>(v)) else { continue };
        let mut col: HashMap<String, usize> = HashMap::new();
        for (i, &c) in cols.iter().enumerate() {
            let name: String = get(c).and_then(|v| from_value(v)).unwrap_or_default();
            col.insert(name, i);
        }
        let (Some(&sym), Some(&name)) = (col.get("s"), col.get("n")) else { continue };
        let mut out = Vec::new();
        for r in rows {
            let Some(row) = get(r).and_then(|v| from_value::<Vec<i64>>(v)) else { continue };
            if row.len() <= sym.max(name) {
                continue;
            }
            let Some(s) = get(row[sym]).and_then(|v| from_value::<String>(v)) else { continue };
            let nm: String = get(row[name]).and_then(|v| from_value(v)).unwrap_or_default();
            let Some(code) = s.strip_prefix("tadawul/") else { continue };
            if !tadawul_code(code) {
                continue;
            }
            let mut in_ = tadawul_stock(code);
            in_.name = nm.trim().into();
            out.push(in_);
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("no stocks in the list of Saudi stocks")
}

fn from_value<T: DeserializeOwned>(v: serde_json::Value) -> Option<T> {
    serde_json::from_value(v).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};

    use super::*;

    /// Answers as CNBC's chart service did on 2026-12-21, after the session,
    /// whatever the window asked: Aramco's days of December to the 20th (a
    /// session late), its weeks to the one of the 20th, its 5-minute bars of the
    /// 21st; TASI's minutes of the 21st, the first three and the last; 9618's
    /// two days, one of negotiated deals only. With `fail`, its first answer is
    /// a 503.
    #[derive(Default)]
    struct Fake {
        fail: bool,
        asked: Vec<String>,
    }

    type Shared = Arc<Mutex<Fake>>;

    fn tadawul_file(name: &str) -> Option<&'static [u8]> {
        Some(match name {
            "tadawul_2222_1D.json" => include_bytes!("../testdata/tadawul_2222_1D.json"),
            "tadawul_2222_1W.json" => include_bytes!("../testdata/tadawul_2222_1W.json"),
            "tadawul_2222_5M.json" => include_bytes!("../testdata/tadawul_2222_5M.json"),
            "tadawul_TASI_1M.json" => include_bytes!("../testdata/tadawul_TASI_1M.json"),
            _ => return None,
        })
    }

    const DEALS_ONLY: &str = r#"{"barData":{"priceBars":[{"open":"5.7800","high":"5.8100","low":"5.7700","close":"5.8000","volume":14910,"tradeTimeinMills":1745298000000},{"open":"-9999401.0000","high":"-9999401.0000","low":"-9999401.0000","close":"5.8000","volume":0,"tradeTimeinMills":1745384400000}]}}"#;

    fn answer(st: &Shared, r: &Request) -> Response {
        let path = url::Url::parse(&r.url).map(|u| u.path().to_owned()).unwrap_or_default();
        {
            let mut f = st.lock();
            f.asked.push(path.clone());
            if std::mem::take(&mut f.fail) {
                return Response::status(503, "Backend fetch failed");
            }
        }
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        if parts.len() != 6 || parts[5] != "EST5EDT.json" {
            return Response::status(404, "");
        }
        if parts[0] == "9618-SA" {
            return Response::ok(DEALS_ONLY);
        }
        let code = parts[0].trim_end_matches("-SA").trim_start_matches('.');
        match tadawul_file(&format!("tadawul_{code}_{}.json", parts[1])) {
            Some(body) => Response::ok(body),
            None => Response::ok(r#"{"barData":{"priceBars":[]}}"#),
        }
    }

    fn fake_cnbc(base: &str) -> (Shared, Tadawul) {
        let st: Shared = Arc::new(Mutex::new(Fake::default()));
        let s = st.clone();
        let http = Stub::http(move |r| Ok(answer(&s, r)));
        (st, Tadawul { http, base: base.into(), every: Duration::ZERO })
    }

    fn riyadh_times(bars: &[Bar]) -> Vec<String> {
        bars.iter().map(|b| local(RIYADH, b.t).format("%m-%d %H:%M").to_string()).collect()
    }

    /// CNBC stamps each minute 15 minutes late: TASI's minutes open at 10:00, the
    /// closing auction's and the trade at last's end the day at 15:19, and the
    /// prints after it, the index's close, fall in that last minute.
    #[tokio::test]
    async fn tadawul_minutes_moved_back() {
        let (_, t) = fake_cnbc("http://tadawul-minutes.test");
        let bars = t.klines("TADAWUL:TASI", "1m", 0, 1000).await.unwrap();
        let times = riyadh_times(&bars);
        let (first, last) = (bars[0], bars[bars.len() - 1]);
        assert_eq!(times[0], "12-21 10:00");
        assert_eq!(first.o, 9963.45);
        assert_eq!(times[times.len() - 1], "12-21 15:19");
        assert_eq!(last.c, 9890.0);
    }

    /// Hours run from 10:00, the last from 15:00 to the end of the trade at last.
    #[tokio::test]
    async fn tadawul_hours() {
        let (_, t) = fake_cnbc("http://tadawul-hours.test");
        let bars = t.klines("TADAWUL:2222", "1h", 0, 300).await.unwrap();
        assert_eq!(riyadh_times(&bars).join(","), "12-21 10:00,12-21 11:00,12-21 12:00,12-21 13:00,12-21 14:00,12-21 15:00");
        assert_eq!(bars[bars.len() - 1].c, 26.24);
    }

    /// CNBC's days come a session late: the 21st is made of its 5-minute bars,
    /// and so is the week it ends, which opens on Sunday the 20th; the quote
    /// moves from the 20th's close.
    #[tokio::test]
    async fn tadawul_days_weeks_and_quote() {
        let (_, t) = fake_cnbc("http://tadawul-days.test");
        let days = t.klines("TADAWUL:2222", "1d", 0, 300).await.unwrap();
        let n = days.len();
        let last_two = &days[n - 2..];
        assert_eq!(riyadh_times(last_two), ["12-20 10:00", "12-21 10:00"]);
        assert_eq!((days[n - 2].c, days[n - 1].c, days[n - 1].h), (26.14, 26.24, 26.28));

        let weeks = t.klines("TADAWUL:2222", "1w", 0, 300).await.unwrap();
        let w = weeks[weeks.len() - 1];
        let at = local(RIYADH, w.t);
        assert_eq!(at.weekday(), Weekday::Sun);
        assert_eq!(at.format("%m-%d %H:%M").to_string(), "12-20 10:00");
        assert_eq!((w.o, w.c, w.h), (26.06, 26.24, 26.28));
        for pair in weeks.windows(2) {
            assert!(pair[1].t > pair[0].t, "weeks {:?}", riyadh_times(&weeks));
        }

        let q = t.quotes(&["TADAWUL:2222".into()]).await.unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!((q[0].open, q[0].last), (26.14, 26.24));
    }

    /// A day of negotiated deals only has its close: CNBC writes -9999401 for the
    /// prices it lacks, and the day is drawn at its close.
    #[tokio::test]
    async fn tadawul_missing_prices() {
        let (_, t) = fake_cnbc("http://tadawul-missing.test");
        let bars = t.klines("TADAWUL:9618", "1d", 1_745_400_000_000, 10).await.unwrap();
        assert_eq!(bars.len(), 2);
        let b = bars[1];
        assert_eq!((b.o, b.h, b.l, b.c), (5.8, 5.8, 5.8, 5.8));
    }

    /// A 503 is asked again at another address: CNBC's cache fails the same one
    /// for a while.
    #[tokio::test]
    async fn tadawul_retries_another_address() {
        let (st, t) = fake_cnbc("http://tadawul-retry.test");
        st.lock().fail = true;
        t.klines("TADAWUL:9618", "1d", 1_745_400_000_000, 10).await.unwrap();
        let f = st.lock();
        assert_eq!(f.asked.len(), 2);
        assert_ne!(f.asked[0], f.asked[1]);
    }

    /// The list has the Main Market's and Nomu's stocks and REITs as OpenBar
    /// names them, in riyals; TASI is CNBC's .TASI.
    #[test]
    fn parse_tadawul_list_names_stocks() {
        let list = parse_tadawul_list(include_bytes!("../testdata/tadawul_list.json")).unwrap();
        let got: Vec<String> = list.iter().map(|i| format!("{} {} {}", i.id, i.name, i.currency)).collect();
        let want = [
            "TADAWUL:2222 Saudi Arabian Oil Company SAR",
            "TADAWUL:1120 Al Rajhi Banking and Investment Corporation SAR",
            "TADAWUL:9618 Al-Fakhera Men's Tailoring Company SAR",
            "TADAWUL:4330 Riyad REIT Fund SAR",
        ];
        assert_eq!(got, want);
        let tasi = instrument_of("TADAWUL:TASI").unwrap();
        assert!(tasi.index && tasi.ticker == ".TASI");
        let aramco = instrument_of("TADAWUL:2222").unwrap();
        assert_eq!(aramco.ticker, "2222-SA");
        assert_eq!(aramco.minutes(), 320);
    }

    #[test]
    fn a_bar_with_no_volume_is_read() {
        let body = br#"{"barData":{"priceBars":[{"open":"1","high":"2","low":"1","close":"2","volume":null,"tradeTimeinMills":900000}]}}"#;
        let got = cnbc_bars(&tadawul_stock("2222"), body, false).unwrap();
        assert_eq!((got.len(), got[0].v, got[0].t), (1, 0.0, 0));
    }
}
