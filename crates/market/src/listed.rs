//! The markets beyond the coins, the CME's and New York's (listed.go):
//! Shanghai's and Shenzhen's A shares and indices, and Hong Kong's, from
//! Eastmoney, which has them as they trade (Yahoo has them 30 and 15 minutes
//! late); Korea's and Japan's, Cboe's VIX and the Nikkei 225, from Yahoo, 20,
//! 20, 15 and 30 minutes late (Eastmoney has no VIX, and its Korean minutes
//! carry no volume); India's NSE shares and indices from Yahoo as they trade,
//! and the BSE's Sensex 15 minutes late; the S&P 500, the Nasdaq Composite and
//! the Dow from Yahoo as they trade, the FTSE 100, Brazil's B3 shares and its
//! Ibovespa 15 minutes late, the US dollar index 30; Europe's exchanges' shares
//! and UCITS ETFs 15 (europe.rs); Pakistan's from the PSX's Data Portal 5
//! minutes late (psx.rs), Russia's from the Moscow Exchange's ISS, its shares
//! 15 minutes late and its indices as they move (moex.rs); the Saudi
//! Exchange's from CNBC 15 minutes late (tadawul.rs).
//!
//! OpenBar names them by exchange, as TradingView does: SSE:600795 (国电电力),
//! SSE:000001 (上证指数), SZSE:000001 (平安银行), HKEX:00700, HKEX:HSI,
//! KRX:000660, TSE:7203 (丰田汽车), NSE:RELIANCE, NSE:NIFTY, BSE:SENSEX,
//! CBOE:VIX, TVC:NI225, TVC:SPX, TVC:DXY, BMFBOVESPA:PETR4 (Petrobras),
//! BMFBOVESPA:IBOV, PSX:HBL, PSX:KSE100, MOEX:SBER, MOEX:IMOEX,
//! TADAWUL:2222, TADAWUL:TASI; and the currency pairs FX:EURUSD, from Yahoo
//! too, as they trade.

use std::{sync::LazyLock, time::Duration};

use chrono::{Datelike, Weekday};
use chrono_tz::Tz;

use crate::{
    cnfutures::is_cn_future,
    europe::eu_of,
    instrument::{Instrument, NEW_YORK, is_yahoo},
    interval::local,
    moex::{MOSCOW, is_moex, moex_code, moex_index, moex_sessions, moex_stock},
    psx::{KARACHI, is_psx, psx_code, psx_index, psx_sessions, psx_stock},
    tadawul::{is_tadawul, tadawul_code, tadawul_index, tadawul_stock},
};

// The exchanges' clocks.
pub const SHANGHAI: Tz = chrono_tz::Asia::Shanghai;
pub const HONG_KONG: Tz = chrono_tz::Asia::Hong_Kong;
pub const SEOUL: Tz = chrono_tz::Asia::Seoul;
pub const TOKYO: Tz = chrono_tz::Asia::Tokyo;
pub const KOLKATA: Tz = chrono_tz::Asia::Kolkata;
pub const LONDON: Tz = chrono_tz::Europe::London;
pub const BUCHAREST: Tz = chrono_tz::Europe::Bucharest;
pub const SAO_PAULO: Tz = chrono_tz::America::Sao_Paulo;
pub const CHICAGO: Tz = chrono_tz::America::Chicago;

/// `h` hours and `m` minutes: a time of day.
pub const fn hm(h: u64, m: u64) -> Duration {
    Duration::from_secs(h * 3600 + m * 60)
}

fn minutes(m: u64) -> Duration {
    hm(0, m)
}

#[allow(clippy::too_many_arguments)]
fn index(id: &str, name: &str, alias: &str, pinyin: &str, ticker: &str, tick: f64, loc: Tz, opens: Duration, delay: u64, venue: &str) -> Instrument {
    Instrument {
        id: id.into(),
        code: id.split_once(':').map_or(id, |x| x.1).into(),
        name: name.into(),
        alias: alias.into(),
        pinyin: pinyin.into(),
        ticker: ticker.into(),
        tick,
        index: true,
        loc: Some(loc),
        opens,
        delay: minutes(delay),
        venue: venue.into(),
        ..Default::default()
    }
}

/// The indices OpenBar offers by name: found by their Chinese names and pinyin,
/// as the futures are. `ticker` is the source's code for them.
pub static INDICES: LazyLock<Vec<Instrument>> = LazyLock::new(|| {
    vec![
        index("CBOE:VIX", "恐慌指数", "", "kong huang zhi shu", "^VIX", 0.01, NEW_YORK, hm(3, 0), 15, "Cboe"),
        index("TVC:NI225", "日经225", "", "ri jing", "^N225", 0.01, TOKYO, hm(9, 0), 30, "日经"),
        cn_index("SSE", "000001", "上证指数", "shang zheng zhi shu"),
        cn_index("SZSE", "399001", "深证成指", "shen zheng cheng zhi"),
        cn_index("SZSE", "399006", "创业板指", "chuang ye ban zhi"),
        cn_index("SSE", "000300", "沪深300", "hu shen"),
        cn_index("SSE", "000688", "科创50", "ke chuang"),
        hk_index("HSI", "100.HSI", "恒生指数", "heng sheng zhi shu"),
        hk_index("HSTECH", "124.HSTECH", "恒生科技指数", "heng sheng ke ji zhi shu"),
        hk_index("HSCEI", "100.HSCEI", "国企指数", "guo qi zhi shu"),
        in_index("NSE", "NIFTY", "^NSEI", "印度 Nifty 50"),
        in_index("NSE", "BANKNIFTY", "^NSEBANK", "印度 Bank Nifty"),
        in_index("BSE", "SENSEX", "^BSESN", "印度 Sensex"),
        index("TVC:SPX", "标普500", "S&P SP500 GSPC", "biao pu", "^GSPC", 0.01, NEW_YORK, hm(9, 30), 0, "标普道琼斯指数"),
        index("TVC:IXIC", "纳斯达克综合指数", "Nasdaq Composite", "na si da ke", "^IXIC", 0.01, NEW_YORK, hm(9, 30), 0, "纳斯达克"),
        index("TVC:DJI", "道琼斯工业平均指数", "Dow Jones Industrial Average", "dao qiong si", "^DJI", 0.01, NEW_YORK, hm(9, 30), 0, "标普道琼斯指数"),
        index("TVC:DXY", "美元指数", "US Dollar Index", "mei yuan zhi shu", "DX-Y.NYB", 0.001, NEW_YORK, Duration::ZERO, 30, "ICE"),
        index("TVC:UKX", "英国富时100", "FTSE 100", "fu shi", "^FTSE", 0.01, LONDON, hm(8, 0), 15, "富时罗素"),
        index("BMFBOVESPA:IBOV", "巴西 Ibovespa 指数", "Ibovespa BVSP", "ba xi", "^BVSP", 1.0, SAO_PAULO, hm(10, 0), 15, "B3"),
        psx_index("KSE100", "巴基斯坦 KSE-100 指数", "KSE-100"),
        psx_index("KSE30", "巴基斯坦 KSE-30 指数", "KSE-30"),
        psx_index("KMI30", "巴基斯坦 KMI-30 指数", "KMI-30"),
        psx_index("ALLSHR", "巴基斯坦全股指数", "PSX All Share"),
        moex_index("IMOEX", "俄罗斯 MOEX 指数", "MOEX Russia Index"),
        moex_index("RTSI", "俄罗斯 RTS 指数", "RTS Index"),
        tadawul_index("TASI", ".TASI", "沙特 TASI 指数", "Tadawul All Share Index"),
        Instrument {
            hours_only: true,
            closes: hm(18, 0),
            currency: "RON".into(),
            ..index("BVB:BET", "布加勒斯特 BET 指数", "Bucharest BET Index", "bu jia le si te", "^BET.RO", 0.01, BUCHAREST, hm(10, 0), 15, "布加勒斯特证券交易所")
        },
    ]
});

/// The currency pairs OpenBar offers, from Yahoo (EURUSD=X): the majors, the
/// common crosses, the yuan, Hong Kong dollar and the leu. Yahoo's days begin
/// at midnight in London, its weeks on Monday then, and its pairs carry no
/// volume.
pub static FOREX: LazyLock<Vec<Instrument>> = LazyLock::new(|| {
    [
        ("EUR", "USD", "欧元/美元", "ou yuan mei yuan"),
        ("GBP", "USD", "英镑/美元", "ying bang mei yuan"),
        ("USD", "JPY", "美元/日元", "mei yuan ri yuan"),
        ("AUD", "USD", "澳元/美元", "ao yuan mei yuan"),
        ("USD", "CAD", "美元/加元", "mei yuan jia yuan"),
        ("USD", "CHF", "美元/瑞郎", "mei yuan rui lang"),
        ("NZD", "USD", "纽元/美元", "niu yuan mei yuan"),
        ("EUR", "JPY", "欧元/日元", "ou yuan ri yuan"),
        ("GBP", "JPY", "英镑/日元", "ying bang ri yuan"),
        ("EUR", "GBP", "欧元/英镑", "ou yuan ying bang"),
        ("AUD", "JPY", "澳元/日元", "ao yuan ri yuan"),
        ("EUR", "CHF", "欧元/瑞郎", "ou yuan rui lang"),
        ("EUR", "AUD", "欧元/澳元", "ou yuan ao yuan"),
        ("CAD", "JPY", "加元/日元", "jia yuan ri yuan"),
        ("CHF", "JPY", "瑞郎/日元", "rui lang ri yuan"),
        ("USD", "CNH", "美元/离岸人民币", "mei yuan li an ren min bi"),
        ("USD", "CNY", "美元/人民币", "mei yuan ren min bi"),
        ("USD", "HKD", "美元/港元", "mei yuan gang yuan"),
        ("USD", "RON", "美元/罗马尼亚列伊", "mei yuan luo ma ni ya lie yi"),
        ("EUR", "RON", "欧元/罗马尼亚列伊", "ou yuan luo ma ni ya lie yi"),
        ("GBP", "RON", "英镑/罗马尼亚列伊", "ying bang luo ma ni ya lie yi"),
        ("CHF", "RON", "瑞郎/罗马尼亚列伊", "rui lang luo ma ni ya lie yi"),
        ("CAD", "RON", "加元/罗马尼亚列伊", "jia yuan luo ma ni ya lie yi"),
        ("JPY", "RON", "日元/罗马尼亚列伊", "ri yuan luo ma ni ya lie yi"),
    ]
    .iter()
    .map(|&(base, quote, name, pinyin)| fx(base, quote, name, pinyin))
    .collect()
});

// A currency pair, read as EUR/USD and found by its name with or without the
// slash (欧元美元). Its prices step by a tenth of a pip: five decimals, a yen
// pair's three, the onshore yuan's and the leu's four.
fn fx(base: &str, quote: &str, name: &str, pinyin: &str) -> Instrument {
    let tick = match quote {
        "JPY" => 0.001,
        "CNY" | "RON" => 0.0001,
        _ => 0.00001,
    };
    Instrument {
        // Yahoo has the leu's days against these three from its hours alone.
        hours_only: quote == "RON" && matches!(base, "CHF" | "CAD" | "JPY"),
        id: format!("FX:{base}{quote}"),
        code: format!("{base}/{quote}"),
        name: name.into(),
        alias: name.replace('/', ""),
        pinyin: pinyin.into(),
        ticker: format!("{base}{quote}=X"),
        tick,
        fx: true,
        loc: Some(LONDON),
        venue: "外汇".into(),
        ..Default::default()
    }
}

fn cn_index(ex: &str, code: &str, name: &str, pinyin: &str) -> Instrument {
    Instrument { name: name.into(), pinyin: pinyin.into(), index: true, ..cn_stock(ex, code) }
}

fn hk_index(code: &str, secid: &str, name: &str, pinyin: &str) -> Instrument {
    Instrument { ticker: secid.into(), name: name.into(), pinyin: pinyin.into(), index: true, tick: 0.01, ..hk_stock(code) }
}

fn share(ex: &str, code: &str, ticker: String, tick: f64, loc: Tz, opens: Duration, delay: u64, venue: &str) -> Instrument {
    Instrument {
        id: format!("{ex}:{code}"),
        code: code.into(),
        ticker,
        tick,
        loc: Some(loc),
        opens,
        delay: minutes(delay),
        venue: venue.into(),
        ..Default::default()
    }
}

/// An A share, or an index, of Shanghai (SSE) or Shenzhen (SZSE): Eastmoney's
/// 1.600795 or 0.000001.
pub fn cn_stock(ex: &str, code: &str) -> Instrument {
    let (market, venue) = if ex == "SZSE" { ("0", "深交所") } else { ("1", "上交所") };
    let mut i = share(ex, code, format!("{market}.{code}"), 0.01, SHANGHAI, hm(9, 30), 0, venue);
    i.index = ex == "SSE" && code.starts_with("000") || ex == "SZSE" && code.starts_with("399");
    i
}

/// A Hong Kong share, Eastmoney's 116.00700.
pub fn hk_stock(code: &str) -> Instrument {
    share("HKEX", code, format!("116.{code}"), 0.001, HONG_KONG, hm(9, 30), 0, "港交所")
}

/// A share of Korea's main board, Yahoo's 000660.KS. Its prices step by won.
pub fn kr_stock(code: &str) -> Instrument {
    share("KRX", code, format!("{code}.KS"), 1.0, SEOUL, hm(9, 0), 20, "韩国交易所")
}

/// A share (or a fund) of the Tokyo Stock Exchange, Yahoo's 7203.T; its code
/// four digits, or since 2024 letters among them (130A). Its prices step by 0.1
/// yen at the finest.
pub fn jp_stock(code: &str) -> Instrument {
    share("TSE", code, format!("{code}.T"), 0.1, TOKYO, hm(9, 0), 20, "东京证券交易所")
}

/// A share, a unit or a BDR of Brazil's B3, Yahoo's PETR4.SA, 15 minutes late.
pub fn b3_stock(code: &str) -> Instrument {
    share("BMFBOVESPA", code, format!("{code}.SA"), 0.01, SAO_PAULO, hm(10, 0), 15, "B3")
}

/// Whether `code` is a B3 ticker: four letters or digits, the first a letter
/// (PETR, B3SA), then the class: 3 an ordinary share, 4 to 8 the preferred, 11
/// a unit or a fund, 31 to 39 a BDR.
pub fn b3_code(code: &str) -> bool {
    let b = code.as_bytes();
    (5..=6).contains(&b.len())
        && b[0].is_ascii_uppercase()
        && b[..4].iter().all(|&c| is_alnum_upper(c))
        && matches!(&b[4..], b"3" | b"4" | b"5" | b"6" | b"7" | b"8" | b"11" | b"31" | b"32" | b"33" | b"34" | b"35" | b"39")
}

/// The B3 share a search for `q` (petr4, VALE3) names, if `q` is a B3 ticker.
pub fn b3_share(q: &str) -> Option<Instrument> {
    let code = q.trim().to_uppercase();
    b3_code(&code).then(|| b3_stock(&code))
}

/// A share (or a fund) of India's National Stock Exchange, Yahoo's RELIANCE.NS,
/// as it trades. Its prices step by a paisa at the finest.
pub fn in_stock(code: &str) -> Instrument {
    share("NSE", code, format!("{code}.NS"), 0.01, KOLKATA, hm(9, 15), 0, "印度国家证券交易所")
}

// An index of the NSE's, or the Bombay Stock Exchange's Sensex, which Yahoo has
// 15 minutes late.
fn in_index(ex: &str, code: &str, ticker: &str, name: &str) -> Instrument {
    let mut i = in_stock(code);
    (i.id, i.ticker, i.name, i.pinyin, i.index) = (format!("{ex}:{code}"), ticker.into(), name.into(), "yin du".into(), true);
    if ex == "BSE" {
        (i.delay, i.venue) = (minutes(15), "孟买证券交易所".into());
    }
    i
}

/// Whether `code` can be an Indian share's: capitals and digits, with & and -
/// inside (M&M, BAJAJ-AUTO).
pub fn in_code(code: &str) -> bool {
    let b = code.as_bytes();
    !b.is_empty() && b.len() <= 20 && is_alnum_upper(b[0]) && b.iter().all(|&c| is_alnum_upper(c) || c == b'&' || c == b'-')
}

pub(crate) fn is_alnum_upper(b: u8) -> bool {
    b.is_ascii_digit() || b.is_ascii_uppercase()
}

/// The market `id` names among these.
pub(crate) fn listed_of(id: &str) -> Option<Instrument> {
    if let Some(i) = INDICES.iter().find(|i| i.id == id) {
        return Some(i.clone());
    }
    let (ex, code) = id.split_once(':').unwrap_or((id, ""));
    let b = code.as_bytes();
    Some(match ex {
        "SSE" if digits(code, 6) => cn_stock(ex, code),
        "SZSE" if digits(code, 6) && b"0123".contains(&b[0]) => cn_stock(ex, code),
        "HKEX" if digits(code, 5) => hk_stock(code),
        "KRX" if digits(code, 6) => kr_stock(code),
        "TSE" if b.len() == 4 && (b'1'..=b'9').contains(&b[0]) && b.iter().all(|&c| is_alnum_upper(c)) => jp_stock(code),
        "NSE" if in_code(code) => in_stock(code),
        "BMFBOVESPA" if b3_code(code) => b3_stock(code),
        "PSX" if psx_code(code) => psx_stock(code),
        "MOEX" if moex_code(code) => moex_stock(code),
        "TADAWUL" if tadawul_code(code) => tadawul_stock(code),
        _ => return eu_of(id),
    })
}

pub(crate) fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether OpenBar's name for a market is one Eastmoney has the bars of: an A
/// share's, a Hong Kong share's, or one of their indices.
pub fn is_eastmoney(id: &str) -> bool {
    ["SSE:", "SZSE:", "HKEX:"].iter().any(|p| id.starts_with(p))
}

/// Whether a market is one of an exchange's, a future, a stock or an index,
/// rather than Binance's.
pub fn is_listed(id: &str) -> bool {
    is_yahoo(id) || is_eastmoney(id) || is_cn_future(id) || is_psx(id) || is_moex(id) || is_tadawul(id)
}

/// A part of a trading day: its open and close as times of day on the
/// exchange's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradingSession {
    pub open: Duration,
    pub close: Duration,
}

pub(crate) const fn session(open: Duration, close: Duration) -> TradingSession {
    TradingSession { open, close }
}

impl Instrument {
    /// The parts of its trading day: A shares break for lunch from 11:30 to
    /// 13:00, Hong Kong's from 12:00, Tokyo's from 11:30 to 12:30 and closes at
    /// 15:30; India's trades from 9:15 to 15:30 straight, Pakistan's from 9:30
    /// to 15:30 (a Friday's: `day_minutes`); a currency pair trades the whole
    /// day; Europe's exchanges straight from their open to their close.
    pub fn sessions(&self) -> Vec<TradingSession> {
        if is_cn_future(&self.id) {
            return self.cn_sessions();
        }
        if !self.spot.is_zero() {
            return vec![session(self.opens, self.opens + self.spot)];
        }
        if self.fx {
            return vec![session(Duration::ZERO, hm(24, 0))];
        }
        if !self.closes.is_zero() {
            return vec![session(self.opens, self.closes)];
        }
        match self.loc {
            Some(SHANGHAI) => vec![session(hm(9, 30), hm(11, 30)), session(hm(13, 0), hm(15, 0))],
            Some(HONG_KONG) => vec![session(hm(9, 30), hm(12, 0)), session(hm(13, 0), hm(16, 0))],
            Some(TOKYO) => vec![session(hm(9, 0), hm(11, 30)), session(hm(12, 30), hm(15, 30))],
            Some(KOLKATA) => vec![session(hm(9, 15), hm(15, 30))],
            Some(KARACHI) => psx_sessions(Weekday::Mon),
            _ => Vec::new(),
        }
    }

    /// How many minutes it trades on the day holding `t` (Unix ms): the PSX's
    /// Friday breaks for the prayers, MOEX trades shorter at the weekend; every
    /// other market its `minutes`.
    pub fn day_minutes(&self, t: i64) -> u32 {
        let parts = match self.loc {
            Some(KARACHI) => psx_sessions(local(KARACHI, t).weekday()),
            Some(MOSCOW) => moex_sessions(local(MOSCOW, t).weekday()),
            _ => return self.minutes(),
        };
        total_minutes(&parts)
    }

    /// How long its trading day is: A shares' 240 minutes, Hong Kong's 330, a
    /// US stock's regular 390, a currency pair's 1440; 0 where OpenBar does not
    /// know it.
    pub fn minutes(&self) -> u32 {
        if self.loc.is_none() && !self.future && !self.index && self.spot.is_zero() {
            return 390;
        }
        total_minutes(&self.sessions())
    }

    /// The times of day its bars of `step` begin: `step` from each part's open,
    /// the last of a part shorter (Hong Kong's hour from 11:30, which ends at
    /// noon); every `n`th of them begins a bar of `n` (4 hours of four hours).
    pub fn starts(&self, step: Duration, n: usize) -> Vec<Duration> {
        let mut out = Vec::new();
        if step.is_zero() {
            return out;
        }
        for s in self.sessions() {
            let mut t = s.open;
            while t < s.close {
                out.push(t);
                t += step;
            }
        }
        out.into_iter().step_by(n.max(1)).collect()
    }
}

fn total_minutes(parts: &[TradingSession]) -> u32 {
    let d: Duration = parts.iter().map(|s| s.close.saturating_sub(s.open)).sum();
    (d.as_secs() / 60) as u32
}
