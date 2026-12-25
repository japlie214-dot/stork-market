//! A listed market and its trading day (the `Instrument` of yahoo.go, which
//! every provider and the app share).

use std::{sync::LazyLock, time::Duration};

use chrono::{DateTime, Datelike, NaiveTime, Timelike, Utc, Weekday};
use chrono_tz::Tz;

use crate::{
    cnfutures::{cn_future_of, is_cn_future},
    europe::is_europe,
    interval::{Grouping, calendar_grouping, local, local_ms, parse_interval},
    listed::{FOREX, hm, listed_of},
};

/// New York tells the sessions apart: a stock's begins at 9:30 there, a CME
/// contract's at 18:00 the day before.
pub const NEW_YORK: Tz = chrono_tz::America::New_York;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Instrument {
    pub id: String,     // "CME:NQ", "US:AAPL"
    pub code: String,   // what it reads as: "NQ", "AAPL"
    pub name: String,   // "纳指 E-mini", or a company's name
    pub ticker: String, // Yahoo's: "NQ=F", "AAPL"
    pub alias: String,  // other names it is found by: "英伟达"
    pub pinyin: String, // the pinyin of its Chinese names, a syllable a word: "ying wei da"
    /// Where it trades, for the legend: "上交所", "Cboe"; "", the CME's or New
    /// York's.
    pub venue: String,
    /// Its exchange's clock, for the day lines and the 4-hour bars; `None`,
    /// New York's.
    pub loc: Option<Tz>,
    /// When its day opens there; unused where `loc` is `None` (9:30).
    pub opens: Duration,
    /// When its day closes there, for a market trading straight through
    /// (Europe's); 0, its sessions told by its clock.
    pub closes: Duration,
    /// What its prices are in, where the name does not say: "EUR", "GBX"
    /// (London's pence); "", not shown.
    pub currency: String,
    /// When a future in China closes at night, from 21:00 the evening before
    /// its day, past midnight counted on (25:00 for 1:00); 0, a day session
    /// only.
    pub night: Duration,
    pub tick: f64,       // the smallest price step; 0 unknown
    pub delay: Duration, // how late Yahoo shows it
    pub rank: usize,     // its place among the most looked up (POPULAR), 1 first, 0 none
    pub future: bool,
    /// A market OANDA or biquote quotes as a CFD or a pair: how long its
    /// trading day lasts, from `opens` on its clock — 23 hours from 18:00 in
    /// New York for the CME's metals, index CFDs and energy, 21 from 01:00 in
    /// London for Brent, 18 for the LME's metals; 0, not one.
    pub spot: Duration,
    pub index: bool, // an index (上证指数, VIX), found by its names as a future is
    pub fx: bool,    // a currency pair, which Yahoo has with no volume
    /// A market Yahoo has no days, weeks or months of but the newest: they are
    /// made of its hours, 730 days back.
    pub hours_only: bool,
}

/// The CME contracts OpenBar offers. Yahoo has the micro contracts' own trades
/// too: MNQ is not NQ's prices under another name.
pub static FUTURES: LazyLock<Vec<Instrument>> = LazyLock::new(|| {
    vec![
        future("NQ", "纳指 E-mini", "na zhi", 0.25),
        future("MNQ", "微型纳指", "wei xing na zhi", 0.25),
        future("ES", "标普 E-mini", "biao pu", 0.25),
        future("MES", "微型标普", "wei xing biao pu", 0.25),
        future("YM", "道指 E-mini", "dao zhi", 1.0),
        future("MYM", "微型道指", "wei xing dao zhi", 1.0),
        future("RTY", "罗素 2000 E-mini", "luo su", 0.1),
        future("M2K", "微型罗素 2000", "wei xing luo su", 0.1),
        future("GC", "黄金", "huang jin", 0.1),
        future("MGC", "微型黄金", "wei xing huang jin", 0.1),
        future("SI", "白银", "bai yin", 0.005),
        future("CL", "原油 WTI", "yuan you", 0.01),
        future("MCL", "微型原油", "wei xing yuan you", 0.01),
    ]
});

fn future(code: &str, name: &str, pinyin: &str, tick: f64) -> Instrument {
    Instrument {
        id: format!("CME:{code}"),
        code: code.into(),
        name: name.into(),
        pinyin: pinyin.into(),
        ticker: format!("{code}=F"),
        tick,
        future: true,
        delay: Duration::from_secs(600),
        ..Default::default()
    }
}

/// Whether OpenBar's name for a market is one of Yahoo's: a CME future, a US
/// stock, a Korean, a Japanese, an Indian or a European one, the VIX, the
/// Nikkei 225 or a currency pair.
pub fn is_yahoo(id: &str) -> bool {
    ["CME:", "US:", "KRX:", "TSE:", "NSE:", "BSE:", "CBOE:", "TVC:", "FX:", "BMFBOVESPA:"].iter().any(|p| id.starts_with(p)) || is_europe(id)
}

/// The market OpenBar names `id`.
pub fn instrument_of(id: &str) -> Option<Instrument> {
    if let Some(code) = id.strip_prefix("US:").filter(|c| !c.is_empty()) {
        // A cent, until Symbols reads the stock's own (a hundredth of one under a dollar).
        return Some(Instrument { id: id.into(), code: code.into(), ticker: code.into(), tick: 0.01, ..Default::default() });
    }
    if let Some(f) = FUTURES.iter().find(|f| f.id == id) {
        return Some(f.clone());
    }
    if let Some(f) = cn_future_of(id) {
        return Some(f);
    }
    if let Some(f) = FOREX.iter().find(|f| f.id == id) {
        return Some(f.clone());
    }
    listed_of(id)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Session {
    #[default]
    Regular,
    Pre,  // 4:00 to 9:30 New York time
    Post, // 16:00 to 20:00
}

/// A US stock's move outside the regular hours.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ExtQuote {
    pub session: Session,
    pub price: f64,
    pub base: f64,
    pub at: i64, // the minute it traded in, Unix ms
}

impl ExtQuote {
    pub fn change(&self) -> f64 {
        self.price / self.base - 1.0
    }
}

/// How far `t` (Unix ms) is into its day on New York's clock, in ms.
pub(crate) fn since_midnight(t: i64) -> i64 {
    let d = local(NEW_YORK, t);
    i64::from(d.num_seconds_from_midnight()) * 1000 + t.rem_euclid(1000)
}

/// The session of a US stock's bar opening at `t`, Unix ms, by New York's
/// clock. (On a half day the after-hours begin at 13:00, which this counts as
/// regular.)
pub fn us_session(t: i64) -> Session {
    let d = since_midnight(t);
    if d < (9 * 60 + 30) * 60_000 {
        Session::Pre
    } else if d >= 16 * 3_600_000 {
        Session::Post
    } else {
        Session::Regular
    }
}

/// The extended session whose move a US stock shows at `now`: the pre-market's
/// from its start at 4:00 New York time on a weekday till the close, else the
/// last after-hours'.
pub fn ext_session(now: DateTime<Utc>) -> Session {
    let n = now.with_timezone(&NEW_YORK);
    if !matches!(n.weekday(), Weekday::Sat | Weekday::Sun) && (4..16).contains(&n.hour()) { Session::Pre } else { Session::Post }
}

/// Whether `id` is a stock or an ETF listed in New York.
pub fn is_us_stock(id: &str) -> bool {
    id.starts_with("US:")
}

impl Instrument {
    /// How its bars of `interval` are made of its days, weeks or months, `None`
    /// for those Yahoo has or its plan makes.
    pub fn grouping(&self, interval: &str) -> Option<Grouping> {
        let days = match interval {
            "1w" => 5,
            "1M" => 23,
            _ => 0,
        };
        if self.hours_only && days > 0 {
            let mut g = Grouping::new(parse_interval(interval)?, "1d", days, self.clock());
            g.shift = 12 * 3_600_000;
            return Some(g);
        }
        calendar_grouping(interval, self.clock())
    }

    /// Where its days are told: New York for the US stocks and the CME's
    /// futures, which leave `loc` out.
    pub fn clock(&self) -> Tz {
        self.loc.unwrap_or(NEW_YORK)
    }

    /// When the session holding `t` (Unix ms) began: a stock's at 9:30 New York
    /// time that day, a future's at 18:00 the evening before (one in China's,
    /// `t` its trading day, at its night or its open), and another market's
    /// when it opens on its own clock that day (Shanghai's at 9:30, Seoul's at
    /// 9:00, the VIX's at 3:00 in New York, a currency pair's at midnight in
    /// London).
    pub fn session_start(&self, t: i64) -> i64 {
        if is_cn_future(&self.id) {
            return self.cn_session_start(t);
        }
        // Today's `opens` on `loc`'s clock, and the day before's.
        let open = |loc: Tz, opens: Duration, back: i64| {
            let date = local(loc, t).date_naive() - chrono::TimeDelta::days(back);
            let secs = opens.as_secs() / 60 * 60;
            local_ms(loc, date.and_time(NaiveTime::MIN) + chrono::TimeDelta::seconds(secs as i64))
        };
        let evening = |loc: Tz, opens: Duration| {
            let s = open(loc, opens, 0);
            if t < s { open(loc, opens, 1) } else { s }
        };
        if !self.spot.is_zero() {
            return evening(self.clock(), self.opens);
        }
        if !self.future {
            let (loc, opens) = match self.loc {
                Some(l) => (l, self.opens),
                None => (NEW_YORK, hm(9, 30)),
            };
            return open(loc, opens, 0);
        }
        evening(NEW_YORK, hm(18, 0))
    }
}
