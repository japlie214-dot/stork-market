//! Sina, Naver and Cboe, which take over when Yahoo fails (backup.go).
//!
//! The no-key quote and bar source used when Yahoo cannot answer (it throttles
//! this machine with 429). The endpoints are the public ones SnowView uses
//! (github.com/kaitoX2024/snowview): Sina has US stocks, the main CME futures
//! and currency pairs, Naver has Korean and Japanese stocks and the indices,
//! Cboe has VIX's daily bars. None of them needs an OpenD or an account. They
//! are free, unofficial endpoints and can change or throttle without notice,
//! exactly as Yahoo's do.
//!
//! A Backup never replaces Yahoo in the app's feed list: Yahoo asks it only
//! when one of its own requests fails, so the prices keep the same OpenBar
//! symbols, ticks and chart conventions either way.

use std::{
    any::Any,
    collections::{BTreeMap, HashMap},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use chrono_tz::Tz;
use parking_lot::Mutex;
use rb_net::{Http, Request};
use regex::Regex;
use serde::{Deserialize, Deserializer};

use crate::{
    binance::{Symbol, Ticker},
    exchange::join_bar,
    feed::*,
    instrument::{Instrument, NEW_YORK, instrument_of},
    interval::{Interval, local, local_ms, parse_interval},
    listed::{CHICAGO, LONDON, SEOUL, SHANGHAI, TOKYO},
    market::{Bar, null_default, path_escape, query_escape, status_line},
    yahoo::{Yahoo, group_bars},
};

const SINA_REF: &str = "https://finance.sina.com.cn";
const NAVER_REF: &str = "https://m.stock.naver.com/";
const SINA_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0 Safari/537.36";

/// The free fallback sources.
#[derive(Debug, Clone, Default)]
pub struct Backup {
    pub http: Http,
    /// How often Stream and Watch ask again, 0 for 10 seconds.
    pub every: Duration,
    /// The asking Yahoo's: its bars' hours, and so their opens.
    pub rth: bool,
    pub eth: bool,
    /// Sina's 前复权 factors per US symbol, shared by clones (Yahoo hands one
    /// to every chart).
    qfq: Arc<Mutex<HashMap<String, QfqEntry>>>,
}

impl Backup {
    pub fn new(http: Http) -> Self {
        Self { http, ..Default::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Us,         // a New York stock or ETF, from Sina
    Future,     // a main CME contract, from Sina
    Fx,         // a currency pair, from Sina
    NaverStock, // a Korean or Japanese stock, from Naver
    NaverIndex, // the VIX or the Nikkei, from Naver
}

/// One OpenBar market's address in the backup sources.
struct Market {
    id: String,
    code: String,
    quote: String,
    kind: Kind,
    loc: Tz,
    tick: f64,
}

/// The CME contracts Sina quotes. It has the main contracts only: the micro
/// ones are different products and are not passed off as these.
const SINA_FUTURES: [(&str, &str); 6] =
    [("CME:NQ", "NQ"), ("CME:ES", "ES"), ("CME:YM", "YM"), ("CME:GC", "GC"), ("CME:SI", "SI"), ("CME:CL", "CL")];

/// Maps an OpenBar symbol to a backup source. A market with no mapping simply
/// has no backup; Yahoo stays its only source.
fn market_of(id: &str) -> Option<Market> {
    let market = |code: &str, quote: String, kind, loc, tick| Some(Market { id: id.into(), code: code.into(), quote, kind, loc, tick });
    let instrument = || instrument_of(id).unwrap_or_default();
    if let Some(code) = id.strip_prefix("US:").filter(|c| !c.is_empty() && !c.contains(['.', '=', '^'])) {
        return market(code, format!("gb_{}", code.to_lowercase()), Kind::Us, NEW_YORK, 0.01);
    }
    if let Some(&(_, code)) = SINA_FUTURES.iter().find(|f| f.0 == id) {
        return market(code, format!("hf_{code}"), Kind::Future, NEW_YORK, instrument().tick);
    }
    if let Some(i) = instrument_of(id).filter(|i| i.fx) {
        let code = id.strip_prefix("FX:").unwrap_or(id).to_lowercase();
        return market(&code, format!("fx_s{code}"), Kind::Fx, LONDON, i.tick);
    }
    if let Some(code) = id.strip_prefix("KRX:").filter(|c| c.len() == 6) {
        return market(code, code.into(), Kind::NaverStock, SEOUL, instrument().tick);
    }
    if let Some(code) = id.strip_prefix("TSE:").filter(|c| !c.is_empty()) {
        let code = format!("{code}.T");
        return market(&code, code.clone(), Kind::NaverStock, TOKYO, instrument().tick);
    }
    match id {
        // on Chicago's clock, by which Yahoo has its weeks open
        "CBOE:VIX" => market(".VIX", ".VIX".into(), Kind::NaverIndex, CHICAGO, instrument().tick),
        "TVC:NI225" => market(".N225", ".N225".into(), Kind::NaverIndex, TOKYO, instrument().tick),
        _ => None,
    }
}

/// jsonp.php's "var _x=(...);" (with a leading script comment) unwrapped into
/// the JSON inside the parentheses.
fn jsonp_body(body: &[u8]) -> anyhow::Result<String> {
    let text = String::from_utf8_lossy(body);
    let mut s = text.trim();
    if let Some((_, rest)) = s.split_once("*/") {
        s = rest.trim();
    }
    s = s.strip_suffix(';').unwrap_or(s).trim();
    if let Some(i) = s.find('(')
        && s.ends_with(')')
    {
        s = &s[i + 1..s.len() - 1];
    }
    if s.is_empty() || s == "null" {
        bail!("backup: empty answer {}", clip(body, 200));
    }
    Ok(s.to_owned())
}

/// The first `n` characters of an answer, for an error.
fn clip(body: &[u8], n: usize) -> String {
    String::from_utf8_lossy(body).chars().take(n).collect()
}

/// A number with or without thousands' commas, 0 for anything else.
fn num(s: &str) -> f64 {
    let s = s.trim().replace(',', "");
    match s.parse::<f64>() {
        // Too large a number is an error, not infinity.
        Ok(v) if !v.is_infinite() || s.to_ascii_lowercase().contains("inf") => v,
        _ => 0.0,
    }
}

// Sina's US 前复权 factors: price_qfq = price * f + c, starting on the row's
// date (an ex-dividend or split day). Rows come newest first; keep them by time
// so a bar only sees adjustments that were in force then.
#[derive(Debug, Clone, Copy, PartialEq)]
struct QfqFactor {
    t: i64,
    f: f64,
    c: f64,
}

#[derive(Debug, Clone)]
struct QfqEntry {
    at: Instant,
    factors: Result<Arc<Vec<QfqFactor>>, String>,
}

/// A day written as `layout` at midnight on `loc`'s clock.
fn day_at(s: &str, layout: &str, loc: Tz) -> Option<i64> {
    let d = NaiveDate::parse_from_str(s, layout).ok()?;
    Some(local_ms(loc, d.and_time(NaiveTime::MIN)))
}

fn time_at(s: &str, layout: &str, loc: Tz) -> Option<i64> {
    Some(local_ms(loc, NaiveDateTime::parse_from_str(s, layout).ok()?))
}

/// Unwraps Sina's `var AAPL_qfq= {...};` into its rows.
fn parse_sina_qfq(body: &[u8]) -> anyhow::Result<Vec<QfqFactor>> {
    let s = String::from_utf8_lossy(body);
    let (Some(i), Some(j)) = (s.find('{'), s.rfind('}')) else { bail!("bad qfq answer {}", clip(body, 200)) };
    if j <= i {
        bail!("bad qfq answer {}", clip(body, 200));
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Row {
        #[serde(deserialize_with = "null_default")]
        d: String,
        #[serde(deserialize_with = "null_default")]
        f: String,
        #[serde(deserialize_with = "null_default")]
        c: String,
    }
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default, deserialize_with = "null_default")]
        data: Vec<Row>,
    }
    let r: Answer = serde_json::from_str(&s[i..=j]).context("bad qfq answer")?;
    let mut factors: Vec<QfqFactor> = r
        .data
        .iter()
        .filter_map(|row| {
            let t = day_at(&row.d, "%Y-%m-%d", NEW_YORK)?;
            let (f, c) = (num(&row.f), num(&row.c));
            (f > 0.0 && f.is_finite() && c.is_finite()).then_some(QfqFactor { t, f, c })
        })
        .collect();
    if factors.is_empty() {
        bail!("no qfq factors in {}", clip(body, 200));
    }
    factors.sort_by_key(|x| x.t);
    Ok(factors)
}

/// The factor in force at `t`: the newest row on or before it, or the oldest
/// row for dates before Sina's factor history begins.
fn qfq_at(factors: &[QfqFactor], t: i64) -> (f64, f64) {
    if factors.is_empty() {
        return (1.0, 0.0);
    }
    let i = factors.partition_point(|x| x.t <= t).saturating_sub(1);
    (factors[i].f, factors[i].c)
}

fn apply_qfq(bars: &mut [Bar], factors: &[QfqFactor]) {
    for bar in bars {
        let (f, c) = qfq_at(factors, bar.t);
        if f <= 0.0 || !f.is_finite() || !c.is_finite() {
            continue;
        }
        (bar.o, bar.h, bar.l, bar.c) = (bar.o * f + c, bar.h * f + c, bar.l * f + c, bar.c * f + c);
    }
}

/// A number Naver writes either as 338.32 or as "1,245,000".
fn loose<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => num(&s),
        _ => 0.0,
    })
}

static SINA_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"var hq_str_([^=]+)="(.*)";?"#).expect("a fixed pattern"));

/// One hq.sinajs.cn field list. A US stock carries its regular session's close
/// at 26; a foreign future its previous settlement at 7; FX its previous close
/// at 3, its last at 8 (or 1 for the dollar index).
fn sina_ticker(id: &str, f: &[&str]) -> Option<Ticker> {
    let (price, prev) = match f.len() {
        27.. => (num(f[1]), num(f[26])), // gb_aapl: last, then the regular session's close
        17.. => (num(f[8]), num(f[3])),  // fx_seurusd: last at 8, previous close at 3
        12.. => (num(f[0]), num(f[7])),  // hf_NQ: last at 0, previous settlement at 7
        10.. => (num(f[1]), num(f[3])),  // DINIW: last at 1, previous close at 3
        _ => return None,
    };
    (price > 0.0).then(|| Ticker { symbol: id.into(), open: prev, last: price, quote_volume: 0.0 })
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct NaverQuote {
    #[serde(deserialize_with = "loose")]
    close_price: f64,
    #[serde(deserialize_with = "loose")]
    compare_to_previous_close_price: f64,
    #[serde(deserialize_with = "null_default")]
    reuters_code: String,
    #[serde(deserialize_with = "null_default")]
    item_code: String,
}

impl NaverQuote {
    fn ticker(&self, id: &str) -> Option<Ticker> {
        let price = self.close_price;
        (price > 0.0).then(|| Ticker { symbol: id.into(), open: price - self.compare_to_previous_close_price, last: price, quote_volume: 0.0 })
    }
}

/// Turns days into `iv`'s bars by calendar, several days counted on weekdays
/// only, as `calendar_grouping` does: weeks and months open at midnight on
/// `loc`'s clock, several days at their first one's open.
fn calendar(mut days: Vec<Bar>, iv: Interval, loc: Tz) -> Vec<Bar> {
    days.sort_by_key(|b| b.t);
    if iv.unit == 'd' && iv.n == 1 {
        return days;
    }
    let mut out: Vec<Bar> = Vec::new();
    let mut open = 0;
    for mut b in days {
        let k = iv.bucket(b.t + 12 * 3_600_000, loc, true);
        if k == open
            && let Some(last) = out.last_mut()
        {
            *last = join_bar(*last, b);
            continue;
        }
        open = k;
        if iv.unit != 'd' {
            b.t = k;
        }
        out.push(b);
    }
    out
}

/// The longest of a source's native minutes that divides `size`, so that a
/// 45-minute chart is not made of 1-minute bars.
fn base(size: i64, choices: &[i64]) -> anyhow::Result<i64> {
    choices.iter().copied().find(|ms| size % ms == 0).with_context(|| format!("no bars that make {} minutes", size / 60_000))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SinaRow {
    #[serde(deserialize_with = "null_default")]
    d: String,
    #[serde(deserialize_with = "null_default", alias = "open")]
    o: String,
    #[serde(deserialize_with = "null_default", alias = "high")]
    h: String,
    #[serde(deserialize_with = "null_default", alias = "low")]
    l: String,
    #[serde(deserialize_with = "null_default", alias = "close")]
    c: String,
    #[serde(deserialize_with = "null_default", alias = "volume")]
    v: String,
    /// The futures' days name theirs in full.
    #[serde(deserialize_with = "null_default")]
    date: String,
}

impl SinaRow {
    fn bar(&self, t: i64) -> Option<Bar> {
        let (o, h, l, c) = (num(&self.o), num(&self.h), num(&self.l), num(&self.c));
        (o > 0.0 && h > 0.0 && l > 0.0 && c > 0.0).then(|| Bar { t, o, h, l, c, v: num(&self.v), buy: 0.0 })
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct NaverBar {
    #[serde(deserialize_with = "null_default")]
    local_date: String,
    #[serde(deserialize_with = "null_default")]
    local_date_time: String,
    #[serde(deserialize_with = "loose")]
    open_price: f64,
    #[serde(deserialize_with = "loose")]
    high_price: f64,
    #[serde(deserialize_with = "loose")]
    low_price: f64,
    #[serde(deserialize_with = "loose")]
    close_price: f64,
    #[serde(deserialize_with = "loose")]
    current_price: f64, // a domestic minute bar's close
    #[serde(deserialize_with = "loose")]
    accumulated_trading_volume: f64,
}

impl NaverBar {
    fn bar(&self, loc: Tz, minute: bool) -> Option<Bar> {
        let t = if minute {
            time_at(&self.local_date_time, "%Y%m%d%H%M%S", loc)?
        } else {
            day_at(&self.local_date, "%Y%m%d", loc)?
        };
        let close = if self.close_price == 0.0 { self.current_price } else { self.close_price };
        let o = self.open_price;
        (o > 0.0 && close > 0.0).then(|| Bar {
            t,
            o,
            h: self.high_price,
            l: self.low_price,
            c: close,
            v: self.accumulated_trading_volume,
            buy: 0.0,
        })
    }
}

/// Calendar days before or after `d`'s day of the month `years` ago, a 29
/// February counted on into March as Go's `AddDate` does.
fn years_before(d: NaiveDate, years: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year() - years, d.month(), 1).map_or(d, |first| first + TimeDelta::days(i64::from(d.day0())))
}

impl Backup {
    fn every(&self) -> Duration {
        if self.every.is_zero() { Duration::from_secs(10) } else { self.every }
    }

    /// Asks a public endpoint with the headers its own site sends. Sina answers
    /// 403 without the Referer, and its K-lines are JSONP in GBK.
    async fn get(&self, url: &str, referer: &str) -> anyhow::Result<Vec<u8>> {
        let mut req = Request::get(url).header("User-Agent", SINA_UA).header("Accept", "*/*");
        if !referer.is_empty() {
            req = req.header("Referer", referer);
        }
        let host = req.host();
        let res = self.http.send(req).await?;
        if res.status != 200 {
            bail!("backup {host}: {} {}", status_line(res.status), clip(&res.body, 200));
        }
        Ok(res.body)
    }

    /// The factors of a US symbol, kept a day, a failure for 10 minutes.
    async fn qfq(&self, code: &str) -> Result<Arc<Vec<QfqFactor>>, String> {
        let kept = self.qfq.lock().get(code).cloned();
        if let Some(e) = kept {
            let ttl = if e.factors.is_err() { 600 } else { 86_400 };
            if e.at.elapsed() < Duration::from_secs(ttl) {
                return e.factors;
            }
        }
        let url = format!("{SINA_REF}/us_stock/company/reinstatement/{}_qfq.js", path_escape(code));
        let factors = match self.get(&url, SINA_REF).await {
            Ok(body) => parse_sina_qfq(&body),
            Err(e) => Err(e),
        };
        let factors = factors.map(Arc::new).map_err(|e| format!("{e:#}"));
        self.qfq.lock().insert(code.to_owned(), QfqEntry { at: Instant::now(), factors: factors.clone() });
        factors
    }

    async fn sina_rows(&self, url: &str) -> anyhow::Result<Vec<SinaRow>> {
        let body = self.get(url, SINA_REF).await?;
        serde_json::from_str(&jsonp_body(&body)?).context("bad rows")
    }

    /// Recent minutes, put on the same 前复权 basis as the daily chart. If
    /// Sina's factor list is unavailable, its raw bars are kept rather than
    /// leaving the chart empty.
    async fn sina_us_minutes(&self, m: &Market, size: i64) -> anyhow::Result<(i64, Vec<Bar>)> {
        let ms = base(size, &[3_600_000, 1_800_000, 900_000, 300_000, 60_000])?;
        let url = format!(
            "https://stock.finance.sina.com.cn/usstock/api/jsonp.php/var%20_x=/US_MinKService.getMinK?symbol={}&type={}",
            query_escape(&m.code),
            ms / 60_000
        );
        let rows = self.sina_rows(&url).await?;
        let factors = self.qfq(&m.code).await.unwrap_or_default();
        let mut bars: Vec<Bar> = rows
            .iter()
            .filter_map(|r| {
                // Sina stamps a bar at its end, and the day's last hour is half
                // of one: it opened at the last step from 9:30 before that.
                let last = time_at(&r.d, "%Y-%m-%d %H:%M:%S", NEW_YORK)? - 1;
                let date = local(NEW_YORK, last).date_naive();
                let open = local_ms(NEW_YORK, date.and_hms_opt(9, 30, 0)?);
                r.bar(open + (last - open) / ms * ms)
            })
            .collect();
        apply_qfq(&mut bars, &factors);
        Ok((ms, bars))
    }

    async fn sina_us_days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        let url = format!(
            "https://stock.finance.sina.com.cn/usstock/api/jsonp.php/var%20_x=/US_MinKService.getDailyK?symbol={}&_=1",
            query_escape(&m.code)
        );
        let rows = self.sina_rows(&url).await?;
        let mut bars: Vec<Bar> = rows.iter().filter_map(|r| r.bar(day_at(&r.d, "%Y-%m-%d", NEW_YORK)?)).collect();
        // 前复权, as Eastmoney's fqt=1 and Yahoo's adjclose
        let factors = self.qfq(&m.code).await.unwrap_or_default();
        apply_qfq(&mut bars, &factors);
        Ok(bars)
    }

    async fn sina_future_minutes(&self, m: &Market, size: i64) -> anyhow::Result<(i64, Vec<Bar>)> {
        let ms = base(size, &[3_600_000, 900_000, 300_000])?;
        let url = format!(
            "https://gu.sina.cn/ft/api/jsonp.php/var%20_x=/GlobalService.getMink?symbol={}&type={}",
            query_escape(&m.code),
            ms / 60_000
        );
        let rows = self.sina_rows(&url).await?;
        // Sina stamps global futures in Beijing time, at the bar's end.
        let bars = rows.iter().filter_map(|r| r.bar(time_at(&r.d, "%Y-%m-%d %H:%M:%S", SHANGHAI)? - ms)).collect();
        Ok((ms, bars))
    }

    async fn sina_future_days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        let url = format!(
            "https://stock2.finance.sina.com.cn/futures/api/jsonp.php/var%20_x=/GlobalFuturesService.getGlobalFuturesDailyKLine?symbol={}&_=1",
            query_escape(&m.code)
        );
        let body = self.get(&url, SINA_REF).await?;
        let rows: Vec<SinaRow> = serde_json::from_str(&jsonp_body(&body)?)?;
        Ok(rows.iter().filter_map(|r| r.bar(day_at(&r.date, "%Y-%m-%d", NEW_YORK)?)).collect())
    }

    async fn sina_fx_minutes(&self, m: &Market, size: i64) -> anyhow::Result<(i64, Vec<Bar>)> {
        let ms = base(size, &[3_600_000, 900_000, 300_000])?;
        let url = format!(
            "https://vip.stock.finance.sina.com.cn/forex/api/jsonp.php/var%20_x=/NewForexService.getMinKline?symbol={}&scale={}&datalen=1000",
            query_escape(&m.code),
            ms / 60_000
        );
        let rows = self.sina_rows(&url).await?;
        // The forex service stamps Beijing time, too. Its row has no volume.
        let bars = rows
            .iter()
            .filter_map(|r| {
                let t = time_at(&r.d, "%Y-%m-%d %H:%M:%S", SHANGHAI)? - ms;
                let bar = Bar { t, o: num(&r.o), h: num(&r.h), l: num(&r.l), c: num(&r.c), v: 0.0, buy: 0.0 };
                (bar.o > 0.0 && bar.c > 0.0).then_some(bar)
            })
            .collect();
        Ok((ms, bars))
    }

    async fn sina_fx_days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        let url = format!(
            "https://vip.stock.finance.sina.com.cn/forex/api/jsonp.php/var%20_x=/NewForexService.getDayKLine?symbol={}&_=1",
            query_escape(&m.code)
        );
        let body = self.get(&url, SINA_REF).await?;
        let text = String::from_utf8_lossy(&body);
        let (start, end) = (text.find("(\""), text.rfind("\")"));
        let (Some(start), Some(end)) = (start, end) else { bail!("bad day lines {}", clip(&body, 100)) };
        if end <= start {
            bail!("bad day lines {}", clip(&body, 100));
        }
        // "date,open,low,high,close," separated by |.
        Ok(text
            .get(start + 2..end)
            .unwrap_or_default()
            .split('|')
            .filter_map(|row| {
                let f: Vec<&str> = row.trim().trim_matches(',').split(',').collect();
                if f.len() < 5 {
                    return None;
                }
                let t = day_at(f[0], "%Y-%m-%d", LONDON)?; // Yahoo's FX days open at midnight London
                let bar = Bar { t, o: num(f[1]), l: num(f[2]), h: num(f[3]), c: num(f[4]), v: 0.0, buy: 0.0 };
                (bar.o > 0.0 && bar.c > 0.0).then_some(bar)
            })
            .collect())
    }

    /// Day bars from the foreign or the foreign-index chart. The Nikkei and the
    /// individual stocks OpenBar takes from Yahoo are all there.
    async fn naver_days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        let domestic = m.id.starts_with("KRX:");
        let path = if m.kind == Kind::NaverIndex {
            "foreign/index"
        } else if domestic {
            "domestic/item"
        } else {
            "foreign/item"
        };
        let today = chrono::Utc::now().with_timezone(&m.loc).date_naive();
        let day = |d: NaiveDate| d.format("%Y%m%d").to_string();
        let (mut from, mut to) = (day(years_before(today, 3)), day(today + TimeDelta::days(1)));
        if domestic && m.kind != Kind::NaverIndex {
            from += "0000";
            to += "2359";
        }
        let url = format!(
            "https://api.stock.naver.com/chart/{path}/{}/day?startDateTime={from}&endDateTime={to}",
            path_escape(&m.code)
        );
        let body = self.get(&url, NAVER_REF).await?;
        let rows: Vec<NaverBar> = serde_json::from_slice(&body)?;
        Ok(rows.iter().filter_map(|r| r.bar(m.loc, false)).collect())
    }

    /// A Korean stock's bars; Naver keeps about six days of minutes and years
    /// of days for its own market.
    async fn naver_korean(&self, m: &Market, size: i64) -> anyhow::Result<(i64, Vec<Bar>)> {
        let ms = base(size, &[3_600_000, 900_000, 300_000, 60_000])?;
        let tf = match ms {
            3_600_000 => "minute60",
            900_000 => "minute15",
            300_000 => "minute5",
            _ => "minute",
        };
        let now = chrono::Utc::now().with_timezone(&SEOUL);
        let at = |d: chrono::DateTime<Tz>| d.format("%Y%m%d%H%M").to_string();
        let url = format!(
            "https://api.stock.naver.com/chart/domestic/item/{}/{tf}?startDateTime={}&endDateTime={}",
            path_escape(&m.code),
            at(now - TimeDelta::days(12)),
            at(now + TimeDelta::days(1))
        );
        let body = self.get(&url, NAVER_REF).await?;
        let rows: Vec<NaverBar> = serde_json::from_slice(&body)?;
        Ok((ms, rows.iter().filter_map(|r| r.bar(SEOUL, true)).collect()))
    }

    /// The VIX's public daily CSV, the backup SnowView uses when its delayed
    /// quote endpoint is closed.
    async fn cboe_days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        let url = format!("https://cdn.cboe.com/api/global/us_indices/daily_prices/{}_History.csv", path_escape(&m.code));
        let body = self.get(&url, "https://www.cboe.com/").await?;
        let mut bars = Vec::new();
        // The reader takes the first line for the header.
        for row in csv::Reader::from_reader(body.as_slice()).records() {
            let r = row?;
            if r.len() < 5 {
                continue;
            }
            let Some(t) = day_at(&r[0], "%m/%d/%Y", NEW_YORK) else { continue };
            let (o, h, l, c) = (num(&r[1]), num(&r[2]), num(&r[3]), num(&r[4]));
            if o > 0.0 && c > 0.0 {
                bars.push(Bar { t, o, h, l, c, v: 0.0, buy: 0.0 });
            }
        }
        Ok(bars)
    }

    /// `i`'s bars of `interval` by Yahoo's own plan for them.
    async fn intraday(&self, m: &Market, i: &Instrument, interval: &str) -> anyhow::Result<Vec<Bar>> {
        let none = || anyhow!("no {interval} bars");
        let yahoo = Yahoo { rth: self.rth, eth: self.eth, ..Default::default() };
        let p = yahoo.plan(i, interval).filter(|p| p.size() != 0).ok_or_else(none)?;
        let (ms, mut bars) = match m.kind {
            Kind::Us => self.sina_us_minutes(m, p.src.ms).await?,
            Kind::Future => self.sina_future_minutes(m, p.src.ms).await?,
            Kind::Fx => self.sina_fx_minutes(m, p.src.ms).await?,
            _ if m.id.starts_with("KRX:") => self.naver_korean(m, p.src.ms).await?,
            _ => return Err(none()),
        };
        {
            bars.retain(|b| p.keeps(b.t));
        }
        bars.sort_by_key(|b| b.t);
        Ok(group_bars(&bars, (p.size() / ms) as usize, ms, &|t| p.start(i, t), 0))
    }

    async fn days(&self, m: &Market) -> anyhow::Result<Vec<Bar>> {
        match m.kind {
            Kind::Us => self.sina_us_days(m).await,
            Kind::Future => self.sina_future_days(m).await,
            Kind::Fx => self.sina_fx_days(m).await,
            _ => {
                let bars = self.naver_days(m).await;
                // Cboe's CSV if Naver is down
                if m.id == "CBOE:VIX" && bars.as_ref().map_or(true, Vec::is_empty) {
                    return self.cboe_days(m).await;
                }
                bars
            }
        }
    }
}

#[async_trait]
impl Feed for Backup {
    /// Up to `limit` bars opening at or before `end`, oldest first. Sina has
    /// minutes of US stocks, the main futures and FX, Naver has minutes of
    /// Korean stocks and days of the others; weeks and months are built from
    /// days. Each opens when Yahoo's own does: the cache keeps the two sources'
    /// bars together by their opens, and one opening elsewhere is there twice.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let m = market_of(symbol).with_context(|| format!("backup: no market {}", rb_lang::go::quote(symbol)))?;
        let iv = parse_interval(interval).with_context(|| format!("backup: no {interval} bars"))?;
        let i = instrument_of(symbol).unwrap_or_default();
        let bars = if iv.intraday() {
            self.intraday(&m, &i, interval).await
        } else {
            self.days(&m).await.map(|mut bars| {
                // A future's days Yahoo dates from midnight, as Sina does.
                if !i.future {
                    for b in &mut bars {
                        b.t = i.session_start(b.t);
                    }
                }
                calendar(bars, iv, m.loc)
            })
        };
        let mut bars = bars.with_context(|| format!("backup {}", m.id))?;
        if end > 0 {
            bars.retain(|b| b.t <= end);
        }
        let skip = bars.len().saturating_sub(limit);
        bars.drain(..skip);
        Ok(bars)
    }

    /// Asks for the newest bar and the one before again and again and sends
    /// both each time, as Yahoo's does: the newest is still trading.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        loop {
            for bar in self.klines(symbol, interval, 0, 2).await? {
                f(bar, false, chrono::Utc::now().timestamp_millis());
            }
            tokio::time::sleep(self.every()).await;
        }
    }

    /// The tick and name from OpenBar's own market table: unlike Yahoo it needs
    /// no request, and it is what keeps the chart's price rounding the same
    /// after a switch.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        names
            .iter()
            .map(|n| {
                let m = market_of(n).with_context(|| format!("backup: no market {}", rb_lang::go::quote(n)))?;
                let mut desc = instrument_of(n).unwrap_or_default().name;
                if desc.is_empty() {
                    desc = m.code.clone();
                }
                Ok(Symbol { name: n.clone(), base: m.code, quote: String::new(), tick: m.tick, desc })
            })
            .collect()
    }

    /// Polls the quotes when Yahoo's watch fails.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        loop {
            for t in self.quotes(symbols).await? {
                f(t);
            }
            tokio::time::sleep(self.every()).await;
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
    fn quoter(&self) -> Option<&dyn Quoter> {
        Some(self)
    }
    fn searcher(&self) -> Option<&dyn Searcher> {
        Some(self)
    }
}

/// The codes of a batch joined, and each one's OpenBar name.
fn codes(by: &BTreeMap<String, String>) -> String {
    by.keys().map(String::as_str).collect::<Vec<_>>().join(",")
}

#[async_trait]
impl Quoter for Backup {
    /// The prices of a batch of markets. One request covers all of a source's
    /// markets, as Yahoo's spark does.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut out = Vec::new();
        let (mut sina, mut foreign, mut domestic) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        let mut indexes = Vec::new();
        for id in ids {
            let Some(m) = market_of(id) else { continue };
            match m.kind {
                Kind::Us | Kind::Future | Kind::Fx => {
                    sina.insert(m.quote, id.clone());
                }
                Kind::NaverStock if m.id.starts_with("KRX:") => {
                    domestic.insert(m.code, id.clone());
                }
                Kind::NaverStock => {
                    foreign.insert(m.code, id.clone());
                }
                Kind::NaverIndex => indexes.push(m),
            }
        }
        if !sina.is_empty() {
            let url = format!("https://hq.sinajs.cn/list={}", codes(&sina));
            let body = self.get(&url, SINA_REF).await.context("sina quotes")?;
            let (text, ..) = encoding_rs::GBK.decode(&body);
            for line in text.split('\n') {
                let Some(found) = SINA_LINE.captures(line.trim()) else { continue };
                let Some(id) = sina.get(&found[1]) else { continue };
                out.extend(sina_ticker(id, &found[2].split(',').collect::<Vec<_>>()));
            }
        }
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default, deserialize_with = "null_default")]
            datas: Vec<NaverQuote>,
        }
        for (path, by, home) in [
            ("https://polling.finance.naver.com/api/realtime/worldstock/stock/", &foreign, false),
            ("https://polling.finance.naver.com/api/realtime/domestic/stock/", &domestic, true),
        ] {
            if by.is_empty() {
                continue;
            }
            let body = self.get(&format!("{path}{}", codes(by)), NAVER_REF).await.context("naver quotes")?;
            let r: Answer = serde_json::from_slice(&body).context("naver quotes")?;
            for q in r.datas {
                let key = if home { &q.item_code } else { &q.reuters_code };
                out.extend(by.get(key).and_then(|id| q.ticker(id)));
            }
        }
        for m in indexes {
            let url = format!("https://api.stock.naver.com/index/{}/basic", path_escape(&m.code));
            let context = || format!("naver {}", m.code);
            let body = self.get(&url, NAVER_REF).await.with_context(context)?;
            let q: NaverQuote = serde_json::from_slice(&body).with_context(context)?;
            out.extend(q.ticker(&m.id));
        }
        out.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        Ok(out)
    }
}

#[async_trait]
impl Searcher for Backup {
    /// US stocks by symbol or name in Naver's autocomplete. The Nasdaq list
    /// OpenBar also reads gives the English and Chinese names.
    async fn search(&self, query: &str) -> anyhow::Result<Vec<Instrument>> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Item {
            #[serde(deserialize_with = "null_default")]
            code: String,
            #[serde(deserialize_with = "null_default")]
            name: String,
            #[serde(deserialize_with = "null_default")]
            nation_code: String,
            #[serde(deserialize_with = "null_default")]
            category: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default, deserialize_with = "null_default")]
            items: Vec<Item>,
        }
        let url = format!("https://ac.stock.naver.com/ac?q={}&target=worldstock", query_escape(query));
        let body = self.get(&url, NAVER_REF).await.context("backup search")?;
        let r: Answer = serde_json::from_slice(&body).context("backup search")?;
        Ok(r.items
            .into_iter()
            .filter(|it| it.nation_code == "USA" && it.category == "stock" && !it.code.is_empty() && !it.code.contains(['.', '=', '^']))
            .map(|it| Instrument {
                id: format!("US:{}", it.code),
                ticker: it.code.clone(),
                code: it.code,
                tick: 0.01,
                name: it.name,
                ..Default::default()
            })
            .collect())
    }
}

#[async_trait]
impl YahooBackup for Backup {
    fn has(&self, id: &str) -> bool {
        market_of(id).is_some()
    }
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
