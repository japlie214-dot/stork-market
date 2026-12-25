//! Pakistan's, from the PSX's Data Portal (psx.go).
//!
//! PSX reads the Pakistan Stock Exchange's own Data Portal, dps.psx.com.pk
//! (#159): no key, its shares' and indices' days back ten years in one page
//! (/historical) and the trades of the last session (/timeseries/int), so
//! minutes and hours reach back that one session only. The trades come in
//! batches every five or six minutes (measured 2026-12-21: 09:34:40, then
//! 09:40:28), so OpenBar has them 5 minutes late. Since 2026-09-24 its data
//! answers 403 unless asked with the X-Req-Id its pages carry
//! (window.__ps._k), which changes every few minutes.
//!
//! OpenBar names its markets PSX:HBL, PSX:KSE100, as TradingView does. They
//! trade Monday to Thursday from 9:30 to 15:30 in Karachi, on Friday from 9:15
//! to 12:00 and from 14:30 to 16:30, after the prayers; the trades of the
//! post-close session after it, at the close, count in the last bar. Holidays
//! are not known: on one, the last session's trades stand.

use std::{any::Any, collections::HashMap, sync::LazyLock, time::Duration};

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use chrono::{Datelike, NaiveTime, Weekday};
use chrono_tz::Tz;
use parking_lot::Mutex;
use regex::Regex;
use rb_net::{Http, Request};
use serde::Deserialize;

use crate::{
    binance::{Symbol, Ticker},
    feed::*,
    instrument::{Instrument, instrument_of},
    interval::{Grouping, Interval, local, local_ms, parse_interval},
    listed::{TradingSession, hm, is_alnum_upper, session},
    market::{Bar, get, path_escape, query, send, null_default},
    rest::status_error,
};

pub const KARACHI: Tz = chrono_tz::Asia::Karachi;

const PSX_BASE: &str = "https://dps.psx.com.pk";

const MS_PER_MIN: i64 = 60_000;

/// Reads the PSX.
#[derive(Debug, Clone, Default)]
pub struct PSX {
    pub http: Http,
    /// The portal, "" for PSX's; for the tests.
    pub base: String,
    /// How often Stream and Watch ask while PSX trades; 0, 30 seconds.
    pub every: Duration,
}

pub(crate) fn psx_stock(code: &str) -> Instrument {
    Instrument {
        id: format!("PSX:{code}"),
        code: code.into(),
        ticker: code.into(),
        tick: 0.01,
        loc: Some(KARACHI),
        opens: hm(9, 15),
        delay: hm(0, 5),
        currency: "PKR".into(),
        venue: "巴基斯坦证券交易所".into(),
        ..Default::default()
    }
}

pub(crate) fn psx_index(code: &str, name: &str, alias: &str) -> Instrument {
    Instrument { name: name.into(), alias: alias.into(), pinyin: "ba ji si tan".into(), index: true, ..psx_stock(code) }
}

/// Whether code can be a PSX symbol: capitals and digits (786, HBL,
/// JSKSE100ETF).
pub(crate) fn psx_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 12 && code.bytes().all(is_alnum_upper)
}

/// Whether OpenBar's name for a market is the PSX's.
pub fn is_psx(id: &str) -> bool {
    id.starts_with("PSX:")
}

/// The parts of the PSX's trading day on `wd`, on Karachi's clock; none at the
/// weekend.
pub(crate) fn psx_sessions(wd: Weekday) -> Vec<TradingSession> {
    match wd {
        Weekday::Sat | Weekday::Sun => Vec::new(),
        Weekday::Fri => vec![session(hm(9, 15), hm(12, 0)), session(hm(14, 30), hm(16, 30))],
        _ => vec![session(hm(9, 30), hm(15, 30))],
    }
}

fn dur_ms(d: Duration) -> i64 {
    d.as_millis() as i64
}

/// Karachi's midnight of the day holding `t` (Unix ms).
fn karachi_midnight(t: i64) -> i64 {
    local_ms(KARACHI, local(KARACHI, t).date_naive().and_time(NaiveTime::MIN))
}

/// Whether the PSX trades at `t` (Unix ms), or has just: from 5 minutes before
/// a part of the day to 20 after, the post-close session's.
fn psx_trading(t: i64) -> bool {
    let n = local(KARACHI, t);
    let tod = t - karachi_midnight(t);
    psx_sessions(n.weekday())
        .iter()
        .any(|s| tod >= dur_ms(s.open) - 5 * MS_PER_MIN && tod < dur_ms(s.close) + 20 * MS_PER_MIN)
}

/// The X-Req-Id the portal's pages last carried, by portal.
static PSX_KEYS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

static PSX_KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"window\.__ps\s*=\s*\{[^<]*?"_k"\s*:\s*"([^"]+)""#).expect("psx key pattern"));

static PSX_ROW_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<tr><td data-order="(\d+)">[^<]*</td>((?:<td[^>]*>[^<]*</td>){5})</tr>"#).expect("psx row pattern"));
static PSX_CELL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<td[^>]*>([^<]*)</td>").expect("psx cell pattern"));

impl PSX {
    fn base(&self) -> String {
        if self.base.is_empty() { PSX_BASE.into() } else { self.base.clone() }
    }

    /// The X-Req-Id to ask the portal's data with: the one its page last
    /// carried, or with `fresh`, the one it carries now.
    async fn key(&self, fresh: bool) -> anyhow::Result<String> {
        let base = self.base();
        let cached = PSX_KEYS.lock().get(&base).cloned().unwrap_or_default();
        if !cached.is_empty() && !fresh {
            return Ok(cached);
        }
        let page = get(&self.http, &format!("{base}/")).await.context("psx")?;
        let page = String::from_utf8_lossy(&page);
        let Some(m) = PSX_KEY_RE.captures(&page) else {
            bail!("psx: the data portal's page carries no key (window.__ps._k)");
        };
        let key = m[1].to_owned();
        PSX_KEYS.lock().insert(base, key.clone());
        Ok(key)
    }

    /// Asks the portal for `path`, as its own pages do, POSTing `form` when it
    /// is given; a 403 asks once more with the key the page carries now.
    async fn ask(&self, path: &str, form: Option<&[(&str, &str)]>) -> anyhow::Result<Vec<u8>> {
        let mut fresh = false;
        loop {
            let k = self.key(fresh).await?;
            let url = format!("{}{path}", self.base());
            let mut req = match form {
                Some(f) => Request::post(url, query(f)).header("Content-Type", "application/x-www-form-urlencoded"),
                None => Request::get(url),
            };
            req = req.header("X-Requested-With", "XMLHttpRequest").header("X-Req-Id", k);
            match send(&self.http, req).await {
                Err(e) if !fresh && status_error(&e).is_some_and(|s| s.code == 403) => fresh = true,
                Err(e) => return Err(e).with_context(|| format!("psx {path}")),
                Ok(body) => return Ok(body),
            }
        }
    }

    fn market(&self, symbol: &str) -> anyhow::Result<Instrument> {
        match instrument_of(symbol) {
            Some(i) if is_psx(symbol) => Ok(i),
            _ => bail!("psx: no market {}", rb_lang::go::quote(symbol)),
        }
    }

    /// The days of `in_` from the table /historical answers with.
    async fn days(&self, in_: &Instrument) -> anyhow::Result<Vec<Bar>> {
        let page = self.ask("/historical", Some(&[("symbol", in_.ticker.as_str())])).await?;
        psx_days(in_, &page)
    }

    /// The last session's trades of `in_`, oldest first.
    async fn trades(&self, in_: &Instrument) -> anyhow::Result<Vec<PsxTrade>> {
        let body = self.ask(&format!("/timeseries/int/{}", path_escape(&in_.ticker)), None).await?;
        parse_psx_trades(&body)
    }

    /// How long to wait before the next ask: `every` while the PSX trades, four
    /// times that otherwise.
    fn pace(&self, t: i64) -> Duration {
        let every = if self.every.is_zero() { Duration::from_secs(30) } else { self.every };
        if psx_trading(t) { every } else { every * 4 }
    }

    /// The quotes of `ids`, their closes taken from `closes` and asked again for
    /// a session of another day, then kept there.
    async fn quotes_with(&self, ids: &[String], closes: &mut HashMap<String, PsxCloses>) -> anyhow::Result<Vec<Ticker>> {
        let mut out = Vec::new();
        let mut failed: Option<anyhow::Error> = None;
        for id in ids {
            let Ok(in_) = self.market(id) else { continue };
            let trades = match self.trades(&in_).await {
                Ok(t) => t,
                Err(e) => {
                    failed = Some(e);
                    continue;
                }
            };
            let session = trades.last().map(|t| psx_day(t.t)).unwrap_or_default();
            if closes.get(id).is_none_or(|c| c.after != session) {
                let fetched = match self.ask(&format!("/timeseries/eod/{}", path_escape(&in_.ticker)), None).await {
                    Ok(body) => parse_psx_closes(&body),
                    Err(e) => Err(e),
                };
                match fetched {
                    Ok(mut c) => {
                        c.after = session;
                        closes.insert(id.clone(), c);
                    }
                    Err(e) => {
                        failed = Some(anyhow!("psx {}: {e:#}", in_.code));
                        continue;
                    }
                }
            }
            out.push(psx_quote(id, &trades, &closes[id]));
        }
        if out.is_empty()
            && let Some(e) = failed
        {
            return Err(e);
        }
        Ok(out)
    }
}

/// Reads the days of `in_` from the page /historical answers with, newest
/// first: date, open, high, low, close and volume. A day opens at `in_`'s
/// open, oldest first.
fn psx_days(in_: &Instrument, page: &[u8]) -> anyhow::Result<Vec<Bar>> {
    let text = String::from_utf8_lossy(page);
    if !text.contains("id=\"historicalTable\"") {
        let head: String = text.chars().take(200).collect();
        bail!("psx {}: not the table of days: {head}", in_.code);
    }
    let opens = dur_ms(in_.opens);
    let mut out = Vec::new();
    for row in PSX_ROW_RE.captures_iter(&text) {
        let Ok(at) = row[1].parse::<i64>() else { continue };
        let mut v = [0f64; 5];
        let mut ok = true;
        for (i, c) in PSX_CELL_RE.captures_iter(&row[2]).enumerate().take(5) {
            match c[1].trim().replace(',', "").parse::<f64>() {
                Ok(x) => v[i] = x,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let day = local(KARACHI, at * 1000).date_naive();
        let t = local_ms(KARACHI, day.and_time(NaiveTime::MIN)) + opens;
        out.push(Bar { t, o: v[0], h: v[1], l: v[2], c: v[3], v: v[4], buy: 0.0 });
    }
    out.sort_by_key(|b| b.t);
    out.dedup_by_key(|b| b.t);
    Ok(out)
}

/// One of the last session's trades: Unix seconds, price, shares.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PsxTrade {
    t: i64,
    p: f64,
    v: f64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TradesReply {
    #[serde(deserialize_with = "null_default")]
    status: i64,
    #[serde(deserialize_with = "null_default")]
    message: String,
    #[serde(deserialize_with = "null_default")]
    data: Vec<[f64; 3]>,
}

fn parse_psx_trades(body: &[u8]) -> anyhow::Result<Vec<PsxTrade>> {
    let r: TradesReply = serde_json::from_slice(body).context("psx trades")?;
    if r.status != 1 {
        let msg = if r.message.is_empty() { format!("status {}", r.status) } else { r.message };
        bail!("psx trades: {msg}");
    }
    let mut out: Vec<PsxTrade> = r.data.iter().filter(|d| d[1] > 0.0).map(|d| PsxTrade { t: d[0] as i64, p: d[1], v: d[2] }).collect();
    out.sort_by_key(|t| t.t);
    Ok(out)
}

/// Trades in bars of `iv`: minutes and hours from the open of each part of
/// their day (Friday's hour from 11:15 the three quarters to noon), a trade
/// before the day's first in its first and one after its last part in its
/// last; a day's from its open on the Karachi clock.
fn psx_bars(trades: &[PsxTrade], iv: Interval, opens: Duration) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    let mut key = 0;
    for tr in trades {
        let k = psx_bucket(tr.t * 1000, iv, opens);
        if let Some(b) = out.last_mut()
            && k == key
        {
            b.h = b.h.max(tr.p);
            b.l = b.l.min(tr.p);
            b.c = tr.p;
            b.v += tr.v;
            continue;
        }
        key = k;
        out.push(Bar { t: k, o: tr.p, h: tr.p, l: tr.p, c: tr.p, v: tr.v, buy: 0.0 });
    }
    out
}

/// When the bar holding `t` (Unix ms) opens, by [`psx_bars`]' rule.
fn psx_bucket(t: i64, iv: Interval, opens: Duration) -> i64 {
    let day = karachi_midnight(t);
    if !iv.intraday() {
        return day + dur_ms(opens);
    }
    let d = local(KARACHI, t);
    let step = iv.ms();
    let mut starts: Vec<i64> = Vec::new();
    for s in psx_sessions(d.weekday()) {
        let (open, close) = (dur_ms(s.open), dur_ms(s.close));
        let mut at = open;
        while at < close {
            starts.push(at);
            at += step;
        }
    }
    if starts.is_empty() {
        // A trade at the weekend: its own clock's bucket.
        return iv.bucket(t, KARACHI, false);
    }
    let off = t - day;
    // The last start at or before `off` begins the bar; before the first, the
    // first does.
    let i = starts.partition_point(|&s| s <= off);
    day + starts[i.saturating_sub(1)]
}

/// How days make the longer bars of `iv`: weeks and months, and days more than
/// one, counted on weekdays.
fn psx_grouping(iv: Interval) -> Option<Grouping> {
    if iv.intraday() || iv == Interval::new(1, 'd') {
        return None;
    }
    let per_day = match iv.unit {
        'd' => 1,
        'w' => 5,
        'M' => 23,
        _ => 0,
    };
    let mut g = Grouping::new(iv, "1d", iv.n as usize * per_day, KARACHI);
    g.shift = 12 * 3_600_000;
    g.weekdays = true;
    Some(g)
}

/// The last two closes of a market, /timeseries/eod's: the last day's, dated
/// on Karachi's clock, and the one before; asked for the session of the day
/// after.
#[derive(Debug, Clone, Default, PartialEq)]
struct PsxCloses {
    day: String,
    after: String,
    last: f64,
    prev: f64,
}

fn psx_day(sec: i64) -> String {
    local(KARACHI, sec * 1000).format("%Y-%m-%d").to_string()
}

/// Reads /timeseries/eod's rows of Unix seconds, close, volume and open,
/// newest first.
fn parse_psx_closes(eod: &[u8]) -> anyhow::Result<PsxCloses> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Eod {
        data: Vec<Vec<f64>>,
    }
    let mut r: Eod = serde_json::from_slice(eod).unwrap_or_default();
    if r.data.first().is_none_or(|row| row.len() < 2) {
        let head: String = String::from_utf8_lossy(eod).chars().take(200).collect();
        bail!("no days: {head}");
    }
    r.data.retain(|row| row.len() >= 2); // a cut row has no price
    r.data.sort_by(|a, b| b[0].total_cmp(&a[0]));
    let last = r.data[0][1];
    let prev = match r.data.get(1) {
        Some(row) if row.len() > 1 => row[1],
        _ => last,
    };
    Ok(PsxCloses { day: psx_day(r.data[0][0] as i64), after: String::new(), last, prev })
}

/// A market's last price and its move from the close before the session: the
/// day before's once the session is among the closes, the last close's while
/// it is not.
fn psx_quote(id: &str, trades: &[PsxTrade], c: &PsxCloses) -> Ticker {
    let mut t = Ticker { symbol: id.into(), open: c.prev, last: c.last, quote_volume: 0.0 };
    if let Some(last) = trades.last() {
        t.last = last.p;
        if psx_day(last.t) != c.day {
            t.open = c.last;
        }
    }
    for tr in trades {
        t.quote_volume += tr.p * tr.v;
    }
    t
}

/// Downloads the portal's list of what the PSX lists, for [`parse_psx_list`].
pub async fn psx_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    let psx = PSX { http: http.clone(), ..Default::default() };
    let body = psx.ask("/symbols", None).await.context("psx list")?;
    parse_psx_list(&body).context("psx list")?;
    Ok(body)
}

/// Reads the portal's list into the shares and funds as OpenBar names them
/// (PSX:HBL), with the companies' names; the bonds and bills (isDebt) are left
/// out.
pub fn parse_psx_list(data: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    #[derive(Deserialize)]
    struct Row {
        #[serde(default, deserialize_with = "null_default")]
        symbol: String,
        #[serde(default, deserialize_with = "null_default")]
        name: String,
        #[serde(default, rename = "isDebt", deserialize_with = "null_default")]
        is_debt: bool,
    }
    let rows: Vec<Row> = serde_json::from_slice(data).context("not the PSX's list")?;
    let mut out = Vec::new();
    for r in rows {
        let code = r.symbol.trim();
        if r.is_debt || !psx_code(code) {
            continue;
        }
        let mut in_ = psx_stock(code);
        in_.name = r.name.trim().into();
        out.push(in_);
    }
    if out.is_empty() {
        bail!("no shares in the PSX's list");
    }
    Ok(out)
}

#[async_trait]
impl Feed for PSX {
    /// Up to `limit` bars opening at or before `end` (Unix ms, 0 for now),
    /// oldest first: days, weeks and months from the whole history of days,
    /// minutes and hours of the last session from its trades.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let in_ = self.market(symbol)?;
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("psx: no bars of {}", rb_lang::go::quote(interval)))?;
        let mut bars = if iv.intraday() {
            let trades = self.trades(&in_).await?;
            psx_bars(&trades, iv, in_.opens)
        } else {
            let days = self.days(&in_).await?;
            match psx_grouping(iv) {
                Some(g) => g.group(&days),
                None => days,
            }
        };
        if end > 0 {
            let n = bars.partition_point(|b| b.t < end + 1);
            bars.truncate(n);
        }
        let skip = bars.len().saturating_sub(limit);
        bars.drain(..skip);
        Ok(bars)
    }

    /// Asks for the last session's trades every half minute while the PSX
    /// trades, every two minutes otherwise, and passes on the two newest bars
    /// of them. Weeks and months are its days grouped.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let in_ = self.market(symbol)?;
        let iv = parse_interval(interval).ok_or_else(|| anyhow!("psx: no bars of {}", rb_lang::go::quote(interval)))?;
        if let Some(g) = psx_grouping(iv) {
            return g.stream(self, symbol, f).await;
        }
        loop {
            let trades = self.trades(&in_).await?;
            let bars = psx_bars(&trades, iv, in_.opens);
            let now = chrono::Utc::now().timestamp_millis();
            for b in &bars[bars.len().saturating_sub(2)..] {
                f(*b, false, now);
            }
            tokio::time::sleep(self.pace(now)).await;
        }
    }

    /// The markets of `names` as OpenBar lists them, asking nothing; a share's
    /// name comes from the list of shares ([`psx_list`]).
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        names
            .iter()
            .map(|n| {
                let in_ = self.market(n)?;
                Ok(Symbol { name: in_.id, base: in_.code, quote: String::new(), tick: in_.tick, desc: in_.name })
            })
            .collect()
    }

    /// Asks the prices of `symbols` as often as [`PSX::stream`] asks, until the
    /// future is dropped or no price comes.
    async fn watch(&self, symbols: &[String], f: OnTicker<'_>) -> anyhow::Result<()> {
        let mut closes = HashMap::new();
        loop {
            let got = self.quotes_with(symbols, &mut closes).await?;
            for t in got {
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
impl Quoter for PSX {
    /// The last prices of `ids`, each moving from the close before, from its
    /// last session's trades and its closes, two requests each.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        self.quotes_with(ids, &mut HashMap::new()).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use chrono::NaiveDateTime;
    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};
    use tokio::sync::mpsc;

    use super::*;
    use crate::{feed::Feed, instrument::instrument_of};

    #[test]
    fn a_cut_row_of_the_days_is_passed_over() {
        let c = parse_psx_closes(br#"{"data":[[200,12.5],[],[300],[100,11.0]]}"#).unwrap();
        assert_eq!((c.last, c.prev), (12.5, 11.0));
    }

    /// The local time `s` ("2026-12-18 09:15") on `loc`'s clock, as Unix ms.
    fn local_at(loc: Tz, s: &str) -> i64 {
        local_ms(loc, NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"))
    }

    fn times(bars: &[Bar], loc: Tz) -> Vec<String> {
        bars.iter().map(|b| local(loc, b.t).format("%m-%d %H:%M").to_string()).collect()
    }

    fn psx_file(path: &str) -> Option<&'static [u8]> {
        Some(match path {
            "/timeseries/int/HBL" => include_bytes!("../testdata/psx_int_HBL.json"),
            "/timeseries/eod/HBL" => include_bytes!("../testdata/psx_eod_HBL.json"),
            "/historical" => include_bytes!("../testdata/psx_historical_HBL.html"),
            "/symbols" => include_bytes!("../testdata/psx_symbols.json"),
            _ => return None,
        })
    }

    /// Answers as the PSX's Data Portal did on 2026-12-21: its page carries a
    /// key, and its data answers only the requests carrying it in X-Req-Id,
    /// 403 and nothing else to the others. `trades`, when set, stands for the
    /// last session's trades.
    #[derive(Default)]
    struct Fake {
        key: String,
        pages: usize,
        asked: HashMap<String, usize>,
        trades: Option<Vec<u8>>,
    }

    type Shared = Arc<Mutex<Fake>>;

    fn answer(st: &Shared, r: &Request) -> Response {
        let path = url::Url::parse(&r.url).map(|u| u.path().to_owned()).unwrap_or_default();
        let mut f = st.lock();
        *f.asked.entry(path.clone()).or_default() += 1;
        if path == "/" {
            f.pages += 1;
            let page = String::from_utf8_lossy(include_bytes!("../testdata/psx_page.html")).into_owned();
            let re = Regex::new(r#""_k":"[^"]*""#).expect("key");
            return Response::ok(re.replace_all(&page, format!(r#""_k":"{}""#, f.key)).into_owned());
        }
        let Some(file) = psx_file(&path) else { return Response::status(404, "") };
        if r.get_header("X-Req-Id") != Some(f.key.as_str()) || r.get_header("X-Requested-With") != Some("XMLHttpRequest") {
            return Response::status(403, "");
        }
        if path == "/historical" && (r.method != "POST" || !String::from_utf8_lossy(&r.body).contains("symbol=HBL")) {
            return Response::status(400, "");
        }
        match (path.as_str(), &f.trades) {
            ("/timeseries/int/HBL", Some(t)) => Response::ok(t.clone()),
            _ => Response::ok(file),
        }
    }

    fn fake_psx(base: &str) -> (Shared, PSX) {
        let st: Shared = Arc::new(Mutex::new(Fake { key: "k1".into(), ..Default::default() }));
        let s = st.clone();
        let http = Stub::http(move |r| Ok(answer(&s, r)));
        (st, PSX { http, base: base.into(), every: Duration::ZERO })
    }

    /// The portal's answer of trades: Unix seconds, price, shares.
    fn psx_trades(trades: &[[f64; 3]]) -> Vec<u8> {
        serde_json::json!({ "status": 1, "message": "", "data": trades }).to_string().into_bytes()
    }

    /// Seconds of `s` on Karachi's clock, as the portal's trades count them.
    fn sec(s: &str) -> f64 {
        (local_at(KARACHI, s) / 1000) as f64
    }

    /// The portal answers its data only with the key its page carries, which
    /// changes every few minutes: OpenBar reads it once, and again when the
    /// data answers 403 (#159).
    #[tokio::test]
    async fn psx_asks_with_the_pages_key() {
        let (f, p) = fake_psx("http://psx-key.test");
        p.klines("PSX:HBL", "1d", 0, 5).await.unwrap();
        let bars = p.klines("PSX:HBL", "1h", 0, 5).await.unwrap();
        assert!(!bars.is_empty());
        assert_eq!(f.lock().pages, 1, "the page is read once");
        f.lock().key = "k2".into();
        let bars = p.klines("PSX:HBL", "1d", 0, 5).await.unwrap();
        assert_eq!(bars.len(), 5);
        assert_eq!(f.lock().pages, 2, "the page is read again after a 403");
    }

    /// Days come from the table of /historical, each opening at 9:15 in
    /// Karachi; the page before a day holds the days before it; a week is its
    /// days'.
    #[tokio::test]
    async fn psx_days() {
        let (_, p) = fake_psx("http://psx-days.test");
        let days = p.klines("PSX:HBL", "1d", 0, 100).await.unwrap();
        let got = times(&days, KARACHI);
        assert_eq!(got.len(), 10);
        assert_eq!((got[0].as_str(), got[9].as_str()), ("12-07 09:15", "12-18 09:15"));
        assert_eq!(
            days[9],
            Bar { t: local_at(KARACHI, "2026-12-18 09:15"), o: 288.44, h: 289.29, l: 286.50, c: 288.52, v: 336418.0, buy: 0.0 }
        );
        let older = p.klines("PSX:HBL", "1d", days[9].t - 1, 2).await.unwrap();
        assert_eq!(times(&older, KARACHI), ["12-16 09:15", "12-17 09:15"]);
        let weeks = p.klines("PSX:HBL", "1w", 0, 100).await.unwrap();
        // Dec 14 to 18: its Monday's open, the five days' high, low and volume, Friday's close.
        assert_eq!(weeks.len(), 2);
        assert_eq!(
            weeks[1],
            Bar { t: local_at(KARACHI, "2026-12-14 09:15"), o: 287.50, h: 291.0, l: 285.12, c: 288.52, v: 3353289.0, buy: 0.0 }
        );
    }

    /// Hours are made of the last session's trades from the open of each part
    /// of the day: a Friday's from 9:15 to noon and from 14:30, after the
    /// prayers; a Thursday's from 9:30, the trades before the open in the first
    /// and after the close (the post-close session's) in the last.
    #[tokio::test]
    async fn psx_hours() {
        let (f, p) = fake_psx("http://psx-hours.test");
        let hours = p.klines("PSX:HBL", "1h", 0, 100).await.unwrap();
        assert_eq!(times(&hours, KARACHI), ["12-18 09:15", "12-18 10:15", "12-18 11:15", "12-18 14:30", "12-18 15:30"]);
        let traded: f64 = serde_json::from_slice::<serde_json::Value>(include_bytes!("../testdata/psx_int_HBL.json"))
            .unwrap()["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d[2].as_f64().unwrap())
            .sum();
        let got: f64 = hours.iter().map(|b| b.v).sum();
        assert_eq!(got, traded);
        assert_eq!(hours[4].c, 288.52);

        f.lock().trades = Some(psx_trades(&[
            [sec("2026-12-17 15:40"), 101.0, 5.0],
            [sec("2026-12-17 10:30"), 103.0, 3.0],
            [sec("2026-12-17 10:29"), 102.0, 2.0],
            [sec("2026-12-17 09:29"), 100.0, 1.0],
        ]));
        let thu = p.klines("PSX:HBL", "1h", 0, 100).await.unwrap();
        assert_eq!(times(&thu, KARACHI), ["12-17 09:30", "12-17 10:30", "12-17 14:30"]);
        assert_eq!(thu[0], Bar { t: local_at(KARACHI, "2026-12-17 09:30"), o: 100.0, h: 102.0, l: 100.0, c: 102.0, v: 3.0, buy: 0.0 });
        assert_eq!(thu[2].v, 5.0);
    }

    /// A share's price is its last trade's, its move from the close before: the
    /// day before the session's once the session is among the days, the last
    /// day's while it is not.
    #[tokio::test]
    async fn psx_quotes() {
        let (f, p) = fake_psx("http://psx-quotes.test");
        let q = p.quotes(&["PSX:HBL".into()]).await.unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!((q[0].last, q[0].open), (288.52, 287.30));

        let monday = psx_trades(&[[sec("2026-12-21 09:45"), 290.10, 100.0]]);
        f.lock().trades = Some(monday.clone());
        let q = p.quotes(&["PSX:HBL".into()]).await.unwrap();
        assert_eq!((q[0].last, q[0].open), (290.10, 288.52), "Monday's session");

        // Watch asks for the closes once a session: again when the trades are of
        // another day.
        let mut p = p;
        p.every = Duration::from_millis(1);
        {
            let mut f = f.lock();
            f.trades = None;
            f.asked.clear();
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<Ticker>();
        let mut push = |t: Ticker| {
            let _ = tx.send(t);
        };
        let names = ["PSX:HBL".into()];
        let watch = p.watch(&names, &mut push);
        tokio::pin!(watch);
        let mut seen = Vec::new();
        while seen.len() < 5 {
            tokio::select! {
                r = &mut watch => panic!("watch ended: {r:?}"),
                Some(t) = rx.recv() => {
                    seen.push(t);
                    if seen.len() == 3 {
                        f.lock().trades = Some(monday.clone());
                    }
                }
            }
        }
        let f = f.lock();
        assert_eq!(f.asked["/timeseries/eod/HBL"], 2, "the closes are asked once a session");
        assert_eq!(f.asked["/timeseries/int/HBL"], 5);
        assert_eq!(seen[2].open, 287.30);
        assert_eq!(seen[4].open, 288.52);
    }

    /// The portal's list gives the shares and funds by code and name, the bonds
    /// and bills left out.
    #[test]
    fn parse_psx_list_keeps_shares() {
        let list = parse_psx_list(include_bytes!("../testdata/psx_symbols.json")).unwrap();
        let mut ids: Vec<String> = list.iter().map(|i| i.id.clone()).collect();
        ids.sort();
        assert_eq!(ids, ["PSX:786", "PSX:HBL", "PSX:JSKSE100ETF", "PSX:OGDC"]);
        let hbl = list.iter().find(|i| i.id == "PSX:HBL").unwrap();
        assert_eq!(hbl.name, "Habib Bank Limited");
        assert_eq!(hbl.loc, Some(KARACHI));
        assert!(parse_psx_list(b"<!DOCTYPE html><html>").is_err(), "a page taken for the list");
    }

    /// A day of the PSX is shorter on Friday, a day of MOEX at the weekend;
    /// their days open at 9:15 in Karachi and 6:50 in Moscow.
    #[test]
    fn psx_and_moex_days() {
        let psx = instrument_of("PSX:HBL").unwrap();
        let moex = instrument_of("MOEX:SBER").unwrap();
        let moscow = chrono_tz::Europe::Moscow;
        let cases = [
            (&psx, local_at(KARACHI, "2026-12-17 12:00"), 360), // Thursday, 9:30 to 15:30
            (&psx, local_at(KARACHI, "2026-12-18 12:00"), 285), // Friday, 9:15 to 12:00 and 14:30 to 16:30
            (&psx, local_at(KARACHI, "2026-12-20 12:00"), 0),
            (&moex, local_at(moscow, "2026-12-18 12:00"), 1020), // 6:50 to 23:50
            (&moex, local_at(moscow, "2026-12-20 12:00"), 550),  // Sunday, 9:50 to 19:00
        ];
        for (in_, at, want) in cases {
            assert_eq!(in_.day_minutes(at), want, "{}", in_.id);
        }
        assert_eq!(psx.session_start(local_at(KARACHI, "2026-12-18 14:40")), local_at(KARACHI, "2026-12-18 09:15"));
        assert_eq!(moex.session_start(local_at(moscow, "2026-12-18 21:00")), local_at(moscow, "2026-12-18 06:50"));
    }

    #[test]
    fn nulls_read_as_zero() {
        let got = parse_psx_list(br#"[{"symbol":"HBL","name":null,"isDebt":null}]"#).unwrap();
        assert_eq!(got[0].code, "HBL");
        assert!(parse_psx_trades(br#"{"status":1,"message":null,"data":null}"#).unwrap().is_empty());
    }
}
