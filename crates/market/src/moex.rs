//! The Moscow Exchange, from ISS (moex.go).
//!
//! MOEX reads the Moscow Exchange's own free API, ISS (iss.moex.com, #158): no
//! key, the TQBR board's shares 15 minutes late and the indices as they move,
//! bars of 1 and 10 minutes, hours, days, weeks and months, 500 to a request. It
//! is asked over HTTP: its HTTPS certificate is signed by the Russian Trusted
//! Root CA, which the systems outside Russia do not trust.
//!
//! OpenBar names its markets MOEX:SBER, MOEX:IMOEX, as TradingView does. They
//! trade on Moscow's clock from 6:50 (the morning session) to 23:50 (the
//! evening's) on weekdays, from 9:50 to 19:00 at the weekend. Holidays are not
//! known: on one, the last bars stand.

use std::{any::Any, collections::HashMap, time::Duration};

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use chrono::{NaiveDateTime, NaiveTime, Weekday};
use chrono_tz::Tz;
use rb_net::Http;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    binance::{Symbol, Ticker},
    eastfeed::number,
    feed::*,
    instrument::{Instrument, instrument_of},
    interval::{calendar_grouping, grouping_of, local, local_ms, parse_interval},
    listed::{TradingSession, hm, is_alnum_upper, session},
    market::{Bar, get, path_escape, query},
};

pub const MOSCOW: Tz = chrono_tz::Europe::Moscow;

const MOEX_BASE: &str = "http://iss.moex.com/iss";

/// Reads MOEX.
#[derive(Debug, Clone, Default)]
pub struct MOEX {
    pub http: Http,
    /// ISS, "" for the exchange's; for the tests.
    pub base: String,
    /// How often Stream and Watch ask while MOEX trades; 0, 20 seconds.
    pub every: Duration,
}

pub(crate) fn moex_stock(code: &str) -> Instrument {
    Instrument {
        id: format!("MOEX:{code}"),
        code: code.into(),
        ticker: code.into(),
        tick: 0.01,
        loc: Some(MOSCOW),
        opens: hm(6, 50),
        closes: hm(23, 50),
        delay: Duration::from_secs(15 * 60),
        currency: "RUB".into(),
        venue: "莫斯科交易所".into(),
        ..Default::default()
    }
}

pub(crate) fn moex_index(code: &str, name: &str, alias: &str) -> Instrument {
    Instrument { name: name.into(), alias: alias.into(), pinyin: "e luo si".into(), index: true, delay: Duration::ZERO, ..moex_stock(code) }
}

pub(crate) fn moex_code(code: &str) -> bool {
    let b = code.as_bytes();
    !b.is_empty() && b.len() <= 12 && is_alnum_upper(b[0]) && b.iter().all(|&c| is_alnum_upper(c) || c == b'-')
}

/// Whether OpenBar's name for a market is the Moscow Exchange's.
pub fn is_moex(id: &str) -> bool {
    id.starts_with("MOEX:")
}

/// When MOEX trades on `wd`, on Moscow's clock.
pub(crate) fn moex_sessions(wd: Weekday) -> Vec<TradingSession> {
    if matches!(wd, Weekday::Sat | Weekday::Sun) { vec![session(hm(9, 50), hm(19, 0))] } else { vec![session(hm(6, 50), hm(23, 50))] }
}

/// Whether MOEX trades at `t` (Unix ms), or has within its delay.
fn moex_trading(t: i64) -> bool {
    let n = local(MOSCOW, t - 15 * 60_000);
    let day_start = local_ms(MOSCOW, n.date_naive().and_time(NaiveTime::MIN));
    let tod = Duration::from_millis((t - 15 * 60_000 - day_start) as u64);
    moex_sessions(chrono::Datelike::weekday(&n)).iter().any(|s| tod >= s.open && tod < s.close + Duration::from_secs(5 * 60))
}

/// ISS's bar sizes in minutes, by OpenBar's keys.
fn moex_interval(key: &str) -> Option<i64> {
    Some(match key {
        "1m" => 1,
        "10m" => 10,
        "1h" => 60,
        "1d" => 24,
        "1w" => 7,
        "1M" => 31,
        _ => return None,
    })
}

/// ISS's sizes of bars shorter than a day, for `grouping_of`.
const MOEX_NATIVES: [&str; 3] = ["1m", "10m", "1h"];

/// A table ISS answers with: its columns' names and its rows.
#[derive(Deserialize, Default)]
#[serde(default)]
struct IssTable {
    columns: Vec<String>,
    data: Vec<Vec<Value>>,
}

impl IssTable {
    /// Its rows as maps by column.
    fn rows(&self) -> Vec<HashMap<&str, &Value>> {
        self.data.iter().map(|d| self.columns.iter().zip(d).map(|(c, v)| (c.as_str(), v)).collect()).collect()
    }
}

/// A row's string, "" for none or not a string.
fn iss_string(row: &HashMap<&str, &Value>, key: &str) -> String {
    row.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned()
}

/// A row's number, 0 for none.
fn iss_number(row: &HashMap<&str, &Value>, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| number(v))
}

/// Go's `cmp.Or` for a price: the first that is not zero.
fn or_zero(a: f64, b: f64) -> f64 {
    if a != 0.0 { a } else { b }
}

impl MOEX {
    fn base(&self) -> String {
        if self.base.is_empty() { MOEX_BASE.into() } else { self.base.clone() }
    }

    fn market(&self, symbol: &str) -> anyhow::Result<Instrument> {
        match instrument_of(symbol) {
            Some(i) if is_moex(symbol) => Ok(i),
            _ => bail!("moex: no market {}", rb_lang::go::quote(symbol)),
        }
    }

    /// The tables `path` answers with, for `pairs` (iss.meta off).
    async fn tables(&self, path: &str, pairs: &[(&str, &str)]) -> anyhow::Result<HashMap<String, IssTable>> {
        let mut all: Vec<(&str, &str)> = pairs.to_vec();
        all.push(("iss.meta", "off"));
        let url = format!("{}{path}?{}", self.base(), query(&all));
        let body = get(&self.http, &url).await.context("moex")?;
        serde_json::from_slice(&body).map_err(|e| anyhow!("moex: {e}: {}", String::from_utf8_lossy(&body).chars().take(200).collect::<String>()))
    }

    /// Up to 500 of `in_`'s bars of `interval`, one of ISS's sizes, newest first
    /// from `end` (Unix ms, 0 for now), returned oldest first. A day's, a
    /// week's and a month's open at `in_`'s open.
    async fn candles(&self, in_: &Instrument, interval: &str, end: i64) -> anyhow::Result<Vec<Bar>> {
        let iv = parse_interval(interval).unwrap_or_default();
        let size = moex_interval(interval).unwrap_or(0).to_string();
        let mut till = None;
        if end > 0 {
            // ISS's days begin at midnight, OpenBar's at the open.
            let end = if iv.intraday() { end } else { end - dur_ms(in_.opens) };
            till = Some(local(MOSCOW, end).format("%Y-%m-%d %H:%M:%S").to_string());
        }
        let mut pairs = vec![("interval", size.as_str()), ("iss.reverse", "true")];
        if let Some(t) = till.as_deref() {
            pairs.push(("till", t));
        }
        let path = format!("{}/{}/candles.json", in_.moex_path(), path_escape(&in_.ticker));
        let mut tables = self.tables(&path, &pairs).await?;
        let candles = tables.remove("candles").unwrap_or_default();
        in_.moex_bars(&candles, !iv.intraday())
    }


    /// How bars of `interval` are made of ISS's: none for its own sizes; minutes
    /// and hours of its shorter ones (5 of 1 minute, 3 of 10, 4 hours of hours),
    /// days, weeks and months more than one of single ones. The flag is whether
    /// the bars need grouping.
    fn grouping(interval: &str) -> anyhow::Result<(Option<crate::interval::Grouping>, bool)> {
        if moex_interval(interval).is_some() {
            return Ok((None, false));
        }
        if let Some(g) = calendar_grouping(interval, MOSCOW) {
            return Ok((Some(g), true));
        }
        let (g, grouped) = grouping_of(interval, &MOEX_NATIVES, MOSCOW)?;
        Ok((Some(g), grouped))
    }

    fn pace(&self, t: i64) -> Duration {
        let every = if self.every.is_zero() { Duration::from_secs(20) } else { self.every };
        if moex_trading(t) { every } else { every * 6 }
    }
}

fn dur_ms(d: Duration) -> i64 {
    d.as_millis() as i64
}

impl Instrument {
    /// The path ISS keeps it under: the indices', the TQBR board's shares'.
    fn moex_path(&self) -> &'static str {
        if self.index { "/engines/stock/markets/index/securities" } else { "/engines/stock/markets/shares/boards/TQBR/securities" }
    }

    fn moex_bars(&self, t: &IssTable, days: bool) -> anyhow::Result<Vec<Bar>> {
        let mut out = Vec::new();
        for r in t.rows() {
            let begin = iss_string(&r, "begin");
            let naive = NaiveDateTime::parse_from_str(&begin, "%Y-%m-%d %H:%M:%S")
                .map_err(|_| anyhow!("moex {}: a bar from {}", self.code, rb_lang::go::quote(&begin)))?;
            let mut at = local_ms(MOSCOW, naive);
            if days {
                at = local_ms(MOSCOW, naive.date().and_time(NaiveTime::MIN)) + dur_ms(self.opens);
            }
            let b = Bar {
                t: at,
                o: iss_number(&r, "open"),
                h: iss_number(&r, "high"),
                l: iss_number(&r, "low"),
                c: iss_number(&r, "close"),
                v: iss_number(&r, "volume"),
                buy: 0.0,
            };
            if b.o > 0.0 {
                out.push(b);
            }
        }
        out.sort_by_key(|b| b.t);
        Ok(out)
    }
}

#[async_trait]
impl Feed for MOEX {
    /// Up to `limit` bars opening at or before `end` (Unix ms, 0 for now),
    /// oldest first, 500 to a request.
    async fn klines(&self, symbol: &str, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let in_ = self.market(symbol)?;
        let (g, grouped) = Self::grouping(interval)?;
        if let (Some(g), true) = (g.as_ref(), grouped) {
            return g.klines(self, symbol, end, limit, 5000).await;
        }
        let mut out: Vec<Bar> = Vec::new();
        let mut end = end;
        while out.len() < limit {
            let got = self.candles(&in_, interval, end).await?;
            let n = got.len();
            let first = got.first().map(|b| b.t);
            out = [got, out].concat();
            if n < 500 {
                break;
            }
            end = first.unwrap_or(0) - 1000; // ISS's till is to the second
        }
        let skip = out.len().saturating_sub(limit);
        Ok(out.split_off(skip))
    }

    /// Asks for the two newest bars every `every` while MOEX trades, every two
    /// minutes otherwise, as ISS has no stream without a subscription.
    async fn stream(&self, symbol: &str, interval: &str, f: OnBar<'_>) -> anyhow::Result<()> {
        let in_ = self.market(symbol)?;
        let (g, grouped) = Self::grouping(interval)?;
        if let (Some(g), true) = (g.as_ref(), grouped) {
            return g.stream(self, symbol, f).await;
        }
        loop {
            let got = self.candles(&in_, interval, 0).await?;
            let now = chrono::Utc::now().timestamp_millis();
            for b in &got[got.len().saturating_sub(2)..] {
                f(*b, false, now);
            }
            tokio::time::sleep(self.pace(now)).await;
        }
    }

    /// The markets of `names` with their English names and price steps as ISS
    /// has them, the shares' in one request; an index keeps its own name. One
    /// ISS does not know fails them all.
    async fn symbols(&self, names: &[String]) -> anyhow::Result<Vec<Symbol>> {
        let mut out = Vec::new();
        let mut shares: Vec<String> = Vec::new();
        for n in names {
            let in_ = self.market(n)?;
            if in_.index {
                out.push(Symbol { name: in_.id, base: in_.code, quote: String::new(), tick: in_.tick, desc: in_.name });
            } else {
                shares.push(in_.ticker);
            }
        }
        if shares.is_empty() {
            return Ok(out);
        }
        let joined = shares.join(",");
        let path = format!("{}.json", moex_stock("").moex_path());
        let t = self
            .tables(&path, &[("securities", joined.as_str()), ("iss.only", "securities"), ("securities.columns", "SECID,LATNAME,MINSTEP")])
            .await?;
        for r in t.get("securities").map(IssTable::rows).unwrap_or_default() {
            let in_ = moex_stock(&iss_string(&r, "SECID"));
            out.push(Symbol {
                name: in_.id.clone(),
                base: in_.code.clone(),
                quote: String::new(),
                tick: or_zero(iss_number(&r, "MINSTEP"), in_.tick),
                desc: iss_string(&r, "LATNAME"),
            });
        }
        if out.len() < names.len() {
            bail!("moex: no share among [{}]", shares.join(" "));
        }
        Ok(out)
    }

    /// Asks the prices of `symbols` as often as [`MOEX::stream`] asks, until the
    /// future is dropped or no price comes.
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
impl Quoter for MOEX {
    /// The last prices of `ids`, each moving from the day before's official
    /// close, and what each traded today in roubles: the shares in one request,
    /// the indices in another.
    async fn quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut shares: Vec<String> = Vec::new();
        let mut indices: Vec<String> = Vec::new();
        for id in ids {
            if let Ok(in_) = self.market(id) {
                if in_.index { indices.push(in_.ticker) } else { shares.push(in_.ticker) }
            }
        }
        let mut out = Vec::new();
        let mut failed: Option<anyhow::Error> = None;
        if !shares.is_empty() {
            let joined = shares.join(",");
            let path = format!("{}.json", moex_stock("").moex_path());
            let t = match self
                .tables(
                    &path,
                    &[
                        ("securities", joined.as_str()),
                        ("iss.only", "securities,marketdata"),
                        ("securities.columns", "SECID,PREVLEGALCLOSEPRICE,PREVPRICE"),
                        ("marketdata.columns", "SECID,LAST,VALTODAY"),
                    ],
                )
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    failed = Some(e);
                    HashMap::new()
                }
            };
            let mut prev: HashMap<String, f64> = HashMap::new();
            for r in t.get("securities").map(IssTable::rows).unwrap_or_default() {
                prev.insert(iss_string(&r, "SECID"), or_zero(iss_number(&r, "PREVLEGALCLOSEPRICE"), iss_number(&r, "PREVPRICE")));
            }
            for r in t.get("marketdata").map(IssTable::rows).unwrap_or_default() {
                let code = iss_string(&r, "SECID");
                let p = prev.get(&code).copied().unwrap_or(0.0);
                let last = or_zero(iss_number(&r, "LAST"), p);
                if last > 0.0 {
                    out.push(Ticker { symbol: format!("MOEX:{code}"), open: p, last, quote_volume: iss_number(&r, "VALTODAY") });
                }
            }
        }
        if !indices.is_empty() {
            let joined = indices.join(",");
            let path = format!("{}.json", moex_index("", "", "").moex_path());
            let t = match self
                .tables(
                    &path,
                    &[
                        ("securities", joined.as_str()),
                        ("iss.only", "marketdata"),
                        ("marketdata.columns", "SECID,CURRENTVALUE,PREV_DAY_CLOSE,VALTODAY"),
                    ],
                )
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    failed = Some(e);
                    HashMap::new()
                }
            };
            let mut seen: HashMap<String, bool> = HashMap::new();
            for r in t.get("marketdata").map(IssTable::rows).unwrap_or_default() {
                let code = iss_string(&r, "SECID");
                let last = iss_number(&r, "CURRENTVALUE");
                if last > 0.0 && !seen.contains_key(&code) {
                    seen.insert(code.clone(), true);
                    out.push(Ticker {
                        symbol: format!("MOEX:{code}"),
                        open: iss_number(&r, "PREV_DAY_CLOSE"),
                        last,
                        quote_volume: iss_number(&r, "VALTODAY"),
                    });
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

/// ISS's list of the TQBR board's shares, about 500, as ParseMOEXList reads it.
const MOEX_LIST_PATH: &str = "/engines/stock/markets/shares/boards/TQBR/securities.json?iss.meta=off&iss.only=securities&securities.columns=SECID,LATNAME,MINSTEP,STATUS";

/// Downloads ISS's list of the TQBR board's shares, for [`parse_moex_list`].
pub async fn moex_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    let body = get(http, &format!("{MOEX_BASE}{MOEX_LIST_PATH}")).await.context("moex list")?;
    parse_moex_list(&body).context("moex list")?;
    Ok(body)
}

/// Reads ISS's list into the shares trading (STATUS A) as OpenBar names them
/// (MOEX:SBER), with their English names and price steps.
pub fn parse_moex_list(data: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    let r: HashMap<String, IssTable> = serde_json::from_slice(data).context("not ISS's list of shares")?;
    let mut out = Vec::new();
    for row in r.get("securities").map(IssTable::rows).unwrap_or_default() {
        let code = iss_string(&row, "SECID");
        if !moex_code(&code) || iss_string(&row, "STATUS") != "A" {
            continue;
        }
        let mut in_ = moex_stock(&code);
        in_.name = iss_string(&row, "LATNAME");
        in_.tick = or_zero(iss_number(&row, "MINSTEP"), in_.tick);
        out.push(in_);
    }
    if out.is_empty() {
        bail!("no shares in ISS's list");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use rb_net::{Request, Response, Stub};

    use super::*;

    /// Answers as ISS did on 2026-12-21, whatever the bars asked end at, and
    /// notes each URL asked.
    #[derive(Default)]
    struct Fake {
        asked: Vec<String>,
    }

    type Shared = Arc<Mutex<Fake>>;

    fn answer(st: &Shared, r: &Request) -> Response {
        st.lock().asked.push(r.url.clone());
        let Ok(url) = url::Url::parse(&r.url) else { return Response::status(404, "") };
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let path = url.path();
        let shares = "/engines/stock/markets/shares/boards/TQBR/securities.json";
        let file: Option<&'static [u8]> = if path.ends_with("/candles.json") {
            match q.get("interval").map(String::as_str) {
                Some("60") => Some(include_bytes!("../testdata/moex_SBER_1h.json")),
                Some("24") => Some(include_bytes!("../testdata/moex_SBER_1d.json")),
                _ => None,
            }
        } else if path == "/engines/stock/markets/index/securities.json" {
            Some(include_bytes!("../testdata/moex_index_quotes.json"))
        } else if path == shares && q.get("iss.only").map(String::as_str) == Some("securities") {
            Some(include_bytes!("../testdata/moex_symbols.json"))
        } else if path == shares {
            Some(include_bytes!("../testdata/moex_quotes.json"))
        } else {
            None
        };
        match file {
            Some(body) if q.get("iss.meta").map(String::as_str) == Some("off") => Response::ok(body),
            _ => Response::status(404, ""),
        }
    }

    fn fake_iss(base: &str) -> (Shared, MOEX) {
        let st: Shared = Arc::new(Mutex::new(Fake::default()));
        let s = st.clone();
        let http = Stub::http(move |r| Ok(answer(&s, r)));
        (st, MOEX { http, base: base.into(), every: Duration::ZERO })
    }

    fn moscow_times(bars: &[Bar]) -> Vec<String> {
        bars.iter().map(|b| local(MOSCOW, b.t).format("%m-%d %H:%M").to_string()).collect()
    }

    fn at(s: &str) -> i64 {
        local_ms(MOSCOW, NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"))
    }

    fn last_query(st: &Shared) -> HashMap<String, String> {
        let f = st.lock();
        let url = url::Url::parse(f.asked.last().expect("a request")).expect("url");
        url.query_pairs().into_owned().collect()
    }

    fn last_path(st: &Shared) -> String {
        let f = st.lock();
        url::Url::parse(f.asked.last().expect("a request")).expect("url").path().to_owned()
    }

    /// Bars come newest first from ISS, on Moscow's clock: hours as ISS has them,
    /// a day opening at 6:50; the page before a bar asks for those up to the
    /// second before it, a day's up to the midnight before; 4 hours are hours by
    /// Moscow's, the first group left out where its hours are missing; an
    /// index's are under the indices (#158).
    #[tokio::test]
    async fn moex_klines() {
        let (st, m) = fake_iss("http://moex-klines.test");
        let hours = m.klines("MOEX:SBER", "1h", 0, 5).await.unwrap();
        assert_eq!(moscow_times(&hours), ["12-20 14:00", "12-20 15:00", "12-20 16:00", "12-20 17:00", "12-20 18:00"]);
        assert_eq!(hours[4], Bar { t: at("2026-12-20 18:00"), o: 270.7, h: 270.76, l: 270.54, c: 270.76, v: 151959.0, buy: 0.0 });
        assert_eq!(last_path(&st), "/engines/stock/markets/shares/boards/TQBR/securities/SBER/candles.json");
        let q = last_query(&st);
        assert_eq!((q.get("interval").map(String::as_str), q.get("iss.reverse").map(String::as_str)), (Some("60"), Some("true")));
        assert!(!q.contains_key("till"));

        m.klines("MOEX:SBER", "1h", hours[2].t - 1, 5).await.unwrap();
        assert_eq!(last_query(&st).get("till").map(String::as_str), Some("2026-12-20 15:59:59"));

        let days = m.klines("MOEX:SBER", "1d", 0, 3).await.unwrap();
        assert_eq!(moscow_times(&days), ["12-18 06:50", "12-19 06:50", "12-20 06:50"]);
        assert_eq!(days[2].c, 270.76);
        m.klines("MOEX:SBER", "1d", days[0].t - 1, 3).await.unwrap();
        let q = last_query(&st);
        assert_eq!(q.get("interval").map(String::as_str), Some("24"));
        assert_eq!(q.get("till").map(String::as_str), Some("2026-12-17 23:59:59"));

        let four = m.klines("MOEX:SBER", "4h", 0, 10).await.unwrap();
        assert_eq!(moscow_times(&four), ["12-20 08:00", "12-20 12:00", "12-20 16:00"]);
        assert_eq!(four[0], Bar { t: at("2026-12-20 08:00"), o: 270.27, h: 270.52, l: 270.27, c: 270.48, v: (1414 + 203892 + 64427) as f64, buy: 0.0 });

        m.klines("MOEX:IMOEX", "1d", 0, 3).await.unwrap();
        assert_eq!(last_path(&st), "/engines/stock/markets/index/securities/IMOEX/candles.json");
        assert!(m.klines("US:AAPL", "1d", 0, 3).await.is_err(), "a US stock from MOEX");
    }

    /// A share's price moves from the day before's official close, an index's
    /// from its close; each with what it traded today in roubles.
    #[tokio::test]
    async fn moex_quotes() {
        let (_, m) = fake_iss("http://moex-quotes.test");
        let ids = ["MOEX:SBER", "MOEX:GAZP", "MOEX:IMOEX"].map(String::from);
        let q = m.quotes(&ids).await.unwrap();
        let want = [
            ("MOEX:SBER", 270.02, 270.76, 1014387279.0),
            ("MOEX:GAZP", 90.11, 90.0, 748822527.0),
            ("MOEX:IMOEX", 2176.56, 2175.28, 484185849.0),
        ];
        for (symbol, open, last, quote_volume) in want {
            assert!(
                q.iter().any(|t| t.symbol == symbol && t.open == open && t.last == last && t.quote_volume == quote_volume),
                "no {symbol} in {q:?}"
            );
        }
    }

    /// A share's step and English name are ISS's; an index keeps its own name.
    #[tokio::test]
    async fn moex_symbols() {
        let (_, m) = fake_iss("http://moex-symbols.test");
        let names = ["MOEX:SBER", "MOEX:YDEX", "MOEX:IMOEX"].map(String::from);
        let got = m.symbols(&names).await.unwrap();
        let want = [
            ("MOEX:SBER", "SBER", 0.01, "Sberbank"),
            ("MOEX:YDEX", "YDEX", 0.5, "YANDEX"),
            ("MOEX:IMOEX", "IMOEX", 0.01, "俄罗斯 MOEX 指数"),
        ];
        for (name, base, tick, desc) in want {
            assert!(
                got.iter().any(|s| s.name == name && s.base == base && s.tick == tick && s.desc == desc),
                "no {name} in {got:?}"
            );
        }
    }

    /// ISS's list gives the TQBR board's shares trading, by code, English name
    /// and step; those it lists as not trading are left out.
    #[test]
    fn parse_moex_list_keeps_trading_shares() {
        let list = parse_moex_list(include_bytes!("../testdata/moex_tqbr.json")).unwrap();
        let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["MOEX:GAZP", "MOEX:SBER", "MOEX:VEON-RX", "MOEX:YDEX"]);
        let y = &list[3];
        assert_eq!((y.name.as_str(), y.tick, y.loc), ("YANDEX", 0.5, Some(MOSCOW)));
        assert!(y.delay > Duration::ZERO);
        assert!(parse_moex_list(br#"{"securities":{"columns":["SECID"],"data":[]}}"#).is_err(), "an empty list taken");
    }
}
