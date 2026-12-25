//! China's futures, named as TradingView names them: SHFE:au, DCE:i, CZCE:SA, CFFEX:IF, INE:sc, GFEX:si. A product's id follows its main contract as the market rolls over (TqSdk's KQ.m@SHFE.au); a month's is the product's code and the month: SHFE:au2606, CZCE:SR605 (cnfutures.go).

use std::{sync::LazyLock, time::Duration};

use chrono::{Datelike, NaiveTime, TimeDelta, Weekday};

use crate::{
    instrument::Instrument,
    interval::{local, local_ms},
    listed::{SHANGHAI, TradingSession, hm, session},
};

const NIGHT2300: Duration = hm(23, 0);
const NIGHT0100: Duration = hm(25, 0);
const NIGHT0230: Duration = hm(26, 30);

fn cn_venue(ex: &str) -> Option<&'static str> {
    Some(match ex {
        "SHFE" => "上期所",
        "INE" => "上期能源",
        "DCE" => "大商所",
        "CZCE" => "郑商所",
        "CFFEX" => "中金所",
        "GFEX" => "广期所",
        _ => return None,
    })
}

pub static CN_FUTURES: LazyLock<Vec<Instrument>> = LazyLock::new(|| {
    vec![
        cn_future("SHFE", "au", "黄金", "huang jin", 0.02, NIGHT0230),
        cn_future("SHFE", "ag", "白银", "bai yin", 1.0, NIGHT0230),
        cn_future("SHFE", "cu", "铜", "tong", 10.0, NIGHT0100),
        cn_future("SHFE", "al", "铝", "lv", 5.0, NIGHT0100),
        cn_future("SHFE", "zn", "锌", "xin", 5.0, NIGHT0100),
        cn_future("SHFE", "pb", "铅", "qian", 5.0, NIGHT0100),
        cn_future("SHFE", "ni", "镍", "nie", 10.0, NIGHT0100),
        cn_future("SHFE", "sn", "锡", "xi", 10.0, NIGHT0100),
        cn_future("SHFE", "ss", "不锈钢", "bu xiu gang", 5.0, NIGHT0100),
        cn_future("SHFE", "ao", "氧化铝", "yang hua lv", 1.0, NIGHT0100),
        cn_future("SHFE", "ad", "铸造铝合金", "zhu zao lv he jin", 5.0, NIGHT0100),
        cn_future("SHFE", "rb", "螺纹钢", "luo wen gang", 1.0, NIGHT2300),
        cn_future("SHFE", "hc", "热轧卷板", "re zha juan ban", 1.0, NIGHT2300),
        cn_future("SHFE", "bu", "沥青", "li qing", 1.0, NIGHT2300),
        cn_future("SHFE", "ru", "天然橡胶", "tian ran xiang jiao", 5.0, NIGHT2300),
        cn_future("SHFE", "br", "丁二烯橡胶", "ding er xi xiang jiao", 5.0, NIGHT2300),
        cn_future("SHFE", "fu", "燃料油", "ran liao you", 1.0, NIGHT2300),
        cn_future("SHFE", "sp", "纸浆", "zhi jiang", 2.0, NIGHT2300),
        cn_future("SHFE", "op", "胶版印刷纸", "jiao ban yin shua zhi", 2.0, NIGHT2300),
        cn_future("INE", "sc", "原油", "yuan you", 0.1, NIGHT0230),
        cn_future("INE", "bc", "国际铜", "guo ji tong", 10.0, NIGHT0100),
        cn_future("INE", "nr", "20号胶", "hao jiao", 5.0, NIGHT2300),
        cn_future("INE", "lu", "低硫燃料油", "di liu ran liao you", 1.0, NIGHT2300),
        cn_future("INE", "ec", "集运指数欧线", "ji yun zhi shu ou xian", 0.1, Duration::ZERO),
        cn_future("DCE", "i", "铁矿石", "tie kuang shi", 0.5, NIGHT2300),
        cn_future("DCE", "j", "焦炭", "jiao tan", 0.5, NIGHT2300),
        cn_future("DCE", "jm", "焦煤", "jiao mei", 0.5, NIGHT2300),
        cn_future("DCE", "a", "豆一", "dou yi", 1.0, NIGHT2300),
        cn_future("DCE", "b", "豆二", "dou er", 1.0, NIGHT2300),
        cn_future("DCE", "m", "豆粕", "dou po", 1.0, NIGHT2300),
        cn_future("DCE", "y", "豆油", "dou you", 2.0, NIGHT2300),
        cn_future("DCE", "p", "棕榈油", "zong lv you", 2.0, NIGHT2300),
        cn_future("DCE", "c", "玉米", "yu mi", 1.0, NIGHT2300),
        cn_future("DCE", "cs", "玉米淀粉", "yu mi dian fen", 1.0, NIGHT2300),
        cn_future("DCE", "rr", "粳米", "jing mi", 1.0, NIGHT2300),
        cn_future("DCE", "l", "聚乙烯", "ju yi xi", 1.0, NIGHT2300),
        cn_future("DCE", "v", "聚氯乙烯", "ju lv yi xi", 1.0, NIGHT2300),
        cn_future("DCE", "pp", "聚丙烯", "ju bing xi", 1.0, NIGHT2300),
        cn_future("DCE", "eg", "乙二醇", "yi er chun", 1.0, NIGHT2300),
        cn_future("DCE", "eb", "苯乙烯", "ben yi xi", 1.0, NIGHT2300),
        cn_future("DCE", "pg", "液化石油气", "ye hua shi you qi", 1.0, NIGHT2300),
        cn_future("DCE", "bz", "纯苯", "chun ben", 1.0, NIGHT2300),
        cn_future("DCE", "jd", "鸡蛋", "ji dan", 1.0, Duration::ZERO),
        cn_future("DCE", "lh", "生猪", "sheng zhu", 5.0, Duration::ZERO),
        cn_future("DCE", "lg", "原木", "yuan mu", 0.5, Duration::ZERO),
        cn_future("CZCE", "SR", "白糖", "bai tang", 1.0, NIGHT2300),
        cn_future("CZCE", "CF", "棉花", "mian hua", 5.0, NIGHT2300),
        cn_future("CZCE", "TA", "精对苯二甲酸", "jing dui ben er jia suan", 2.0, NIGHT2300),
        cn_future("CZCE", "MA", "甲醇", "jia chun", 1.0, NIGHT2300),
        cn_future("CZCE", "RM", "菜粕", "cai po", 1.0, NIGHT2300),
        cn_future("CZCE", "OI", "菜油", "cai you", 1.0, NIGHT2300),
        cn_future("CZCE", "FG", "玻璃", "bo li", 1.0, NIGHT2300),
        cn_future("CZCE", "SA", "纯碱", "chun jian", 1.0, NIGHT2300),
        cn_future("CZCE", "SH", "烧碱", "shao jian", 1.0, NIGHT2300),
        cn_future("CZCE", "PX", "对二甲苯", "dui er jia ben", 2.0, NIGHT2300),
        cn_future("CZCE", "PF", "短纤", "duan xian", 2.0, NIGHT2300),
        cn_future("CZCE", "PR", "瓶片", "ping pian", 2.0, NIGHT2300),
        cn_future("CZCE", "PL", "丙烯", "bing xi", 1.0, NIGHT2300),
        cn_future("CZCE", "UR", "尿素", "niao su", 1.0, Duration::ZERO),
        cn_future("CZCE", "SF", "硅铁", "gui tie", 2.0, Duration::ZERO),
        cn_future("CZCE", "SM", "锰硅", "meng gui", 2.0, Duration::ZERO),
        cn_future("CZCE", "AP", "苹果", "ping guo", 1.0, Duration::ZERO),
        cn_future("CZCE", "CJ", "红枣", "hong zao", 5.0, Duration::ZERO),
        cn_future("CZCE", "PK", "花生", "hua sheng", 2.0, Duration::ZERO),
        cn_future("CFFEX", "IF", "沪深300股指", "hu shen gu zhi", 0.2, Duration::ZERO),
        cn_future("CFFEX", "IH", "上证50股指", "shang zheng gu zhi", 0.2, Duration::ZERO),
        cn_future("CFFEX", "IC", "中证500股指", "zhong zheng gu zhi", 0.2, Duration::ZERO),
        cn_future("CFFEX", "IM", "中证1000股指", "zhong zheng gu zhi", 0.2, Duration::ZERO),
        cn_future("CFFEX", "TS", "2年期国债", "nian qi guo zhai", 0.002, Duration::ZERO),
        cn_future("CFFEX", "TF", "5年期国债", "nian qi guo zhai", 0.005, Duration::ZERO),
        cn_future("CFFEX", "T", "10年期国债", "nian qi guo zhai", 0.005, Duration::ZERO),
        cn_future("CFFEX", "TL", "30年期国债", "nian qi guo zhai", 0.01, Duration::ZERO),
        cn_future("GFEX", "si", "工业硅", "gong ye gui", 5.0, Duration::ZERO),
        cn_future("GFEX", "ps", "多晶硅", "duo jing gui", 5.0, Duration::ZERO),
        cn_future("GFEX", "lc", "碳酸锂", "tan suan li", 50.0, Duration::ZERO),
        cn_future("GFEX", "pt", "铂", "bo", 0.05, Duration::ZERO),
        cn_future("GFEX", "pd", "钯", "ba", 0.05, Duration::ZERO),
    ]
});

fn cn_future(ex: &str, code: &str, name: &str, pinyin: &str, tick: f64, night: Duration) -> Instrument {
    Instrument {
        id: format!("{ex}:{code}"),
        code: code.into(),
        name: name.into(),
        pinyin: pinyin.into(),
        ticker: format!("KQ.m@{ex}.{code}"),
        tick,
        future: true,
        loc: Some(SHANGHAI),
        opens: if ex == "CFFEX" { hm(9, 30) } else { hm(9, 0) },
        night,
        venue: cn_venue(ex).unwrap_or_default().into(),
        ..Default::default()
    }
}

/// Whether `id` is one of China's futures.
pub fn is_cn_future(id: &str) -> bool {
    cn_venue(id.split_once(':').map_or(id, |x| x.0)).is_some()
}

fn digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// The instrument of a product (SHFE:au) or of one of its months (SHFE:au2606,
/// CZCE:SR605). Zhengzhou writes a month with the year's last digit only;
/// CZCE:SR2605 is taken for CZCE:SR605.
pub(crate) fn cn_future_of(id: &str) -> Option<Instrument> {
    let (ex, code) = id.split_once(':').unwrap_or((id, ""));
    let (product, month) = code.split_at(code.find(digit).unwrap_or(code.len()));
    let mut found = CN_FUTURES.iter().find(|f| f.id.split_once(':') == Some((ex, product)))?.clone();
    if !month.chars().all(digit) {
        return None;
    }
    let month = match month.len() {
        0 => return Some(found),
        4 if ex == "CZCE" => &month[1..],
        3 if ex == "CZCE" => month,
        4 => month,
        _ => return None,
    };
    found.id = id.into();
    found.code = code.into();
    found.ticker = format!("{ex}.{product}{month}");
    Some(found)
}

/// The month a search names, in any case, with or without its exchange:
/// au2606, SHFE:au2606, SR605 or SR2605 (CZCE:SR605).
pub fn cn_contract(q: &str) -> Option<Instrument> {
    let (ex, code) = q.split_once(':').unwrap_or(("", q));
    let i = code.find(digit).filter(|&i| i > 0)?;
    let (product, month) = code.split_at(i);
    for f in CN_FUTURES.iter() {
        let fex = f.id.split_once(':').map_or(f.id.as_str(), |x| x.0);
        if !f.code.eq_ignore_ascii_case(product) || !ex.is_empty() && !ex.eq_ignore_ascii_case(fex) {
            continue;
        }
        let month = if fex == "CZCE" && month.len() == 4 { month.get(1..)? } else { month };
        let mut found = cn_future_of(&format!("{}{month}", f.id))?;
        found.alias = q.into(); // what the search finds it by, written as it was
        return Some(found);
    }
    None
}

/// The id TqSdk knows `id` by: KQ.m@SHFE.au, SHFE.au2606.
pub fn tq_symbol(id: &str) -> Option<String> {
    cn_future_of(id).map(|i| i.ticker)
}

impl Instrument {
    /// The parts of a future's trading day in China: its night, from the
    /// evening before, then the day's three. The financial futures trade from
    /// 9:30, the bonds' to 15:15.
    pub(crate) fn cn_sessions(&self) -> Vec<TradingSession> {
        if self.id.starts_with("CFFEX:") {
            let closes = if self.code.starts_with('T') { hm(15, 15) } else { hm(15, 0) };
            return vec![session(hm(9, 30), hm(11, 30)), session(hm(13, 0), closes)];
        }
        let day = [session(hm(9, 0), hm(10, 15)), session(hm(10, 30), hm(11, 30)), session(hm(13, 30), hm(15, 0))];
        let midnight = hm(24, 0);
        let mut out = if self.night.is_zero() {
            Vec::new()
        } else if self.night <= midnight {
            vec![session(hm(21, 0), self.night)]
        } else {
            vec![session(hm(21, 0), midnight), session(Duration::ZERO, self.night - midnight)]
        };
        out.extend(day);
        out
    }

    /// When the trading day holding `t` (Unix ms, a bar's own time, as a day
    /// bar's open) begins: at 21:00 the weekday evening before for a product
    /// trading at night (Monday's on Friday's evening), else at its open. A
    /// night's minutes are the day after the evening's own, so every minute of
    /// a day begins at the same 21:00, and 21:00 begins the day it opens.
    ///
    /// The evening before a holiday is no night (the exchange cancels it), but
    /// that is not known here, and does not need to be: the day's minutes begin
    /// at 21:00 for a day line's sake whether that evening traded or not, and
    /// how many minutes the day has is read off its first bar, the bars being
    /// the only place the answer is.
    pub(crate) fn cn_session_start(&self, t: i64) -> i64 {
        let date = local(SHANGHAI, t).date_naive();
        if self.night.is_zero() {
            return local_ms(SHANGHAI, date.and_time(NaiveTime::MIN)) + self.opens.as_millis() as i64;
        }
        let evening = |d: chrono::NaiveDate| local_ms(SHANGHAI, d.and_time(NaiveTime::MIN) + TimeDelta::hours(21));
        let mut eve = date;
        if t < evening(eve) {
            eve -= TimeDelta::days(1); // before the evening's open: the day began one evening earlier
        }
        while matches!(eve.weekday(), Weekday::Sat | Weekday::Sun) {
            eve -= TimeDelta::days(1);
        }
        evening(eve)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{NaiveDate, TimeZone};

    use super::*;
    use crate::instrument::instrument_of;

    /// A time of China's, as the Unix ms a bar carries.
    fn cn_date(y: i32, mo: u32, d: u32, h: u32, m: u32) -> i64 {
        local_ms(SHANGHAI, NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, m, 0).unwrap())
    }

    fn cn_clock(ms: i64) -> String {
        SHANGHAI.timestamp_millis_opt(ms).unwrap().format("%Y-%m-%d %H:%M").to_string()
    }

    #[test]
    fn ids() {
        for (id, want) in [
            ("SHFE:au", "KQ.m@SHFE.au"),
            ("SHFE:au2606", "SHFE.au2606"),
            ("DCE:i2609", "DCE.i2609"),
            ("CZCE:SR605", "CZCE.SR605"),
            ("CZCE:SR2605", "CZCE.SR605"), // Zhengzhou's months have the year's last digit
            ("CFFEX:IF2606", "CFFEX.IF2606"),
            ("CFFEX:T2609", "CFFEX.T2609"),
            ("INE:sc", "KQ.m@INE.sc"),
        ] {
            assert_eq!(tq_symbol(id).as_deref(), Some(want), "{id}");
        }
        for id in ["SHFE:xx", "SHFE:au26", "SHFE:au2606x", "SHFE:AU", "CME:NQ", "SSE:600000", "BTCUSDT"] {
            assert_eq!(tq_symbol(id), None, "{id} taken");
        }
        let i = instrument_of("SHFE:au2606").unwrap();
        assert_eq!((i.name.as_str(), i.code.as_str(), i.tick), ("黄金", "au2606", 0.02));
    }

    #[test]
    fn searched_contracts() {
        for (q, id) in [("au2606", "SHFE:au2606"), ("shfe:AU2606", "SHFE:au2606"), ("SR605", "CZCE:SR605"), ("sr2605", "CZCE:SR605")] {
            let i = cn_contract(q).unwrap_or_else(|| panic!("{q}"));
            assert_eq!((i.id.as_str(), i.alias.as_str()), (id, q));
        }
        for q in ["au", "2606", "au26", "DCE:au2606", "xx2606"] {
            assert!(cn_contract(q).is_none(), "{q}");
        }
    }

    // A day's minutes, its night's from the evening before: gold's to 2:30,
    // rebar's to 23:00, apples' none, the index futures' from 9:30, the bonds'
    // to 15:15.
    #[test]
    fn sessions() {
        let monday = cn_date(2026, 6, 1, 0, 0);
        for (id, minutes, start) in [
            ("SHFE:au", 225 + 330, cn_date(2026, 5, 29, 21, 0)),
            ("SHFE:cu2607", 225 + 240, cn_date(2026, 5, 29, 21, 0)),
            ("SHFE:rb", 225 + 120, cn_date(2026, 5, 29, 21, 0)),
            ("CZCE:AP", 225, cn_date(2026, 6, 1, 9, 0)),
            ("CFFEX:IF", 240, cn_date(2026, 6, 1, 9, 30)),
            ("CFFEX:T", 255, cn_date(2026, 6, 1, 9, 30)),
        ] {
            let i = instrument_of(id).unwrap();
            assert_eq!(i.minutes(), minutes, "{id} trades");
            let got = i.session_start(monday);
            assert_eq!(got, start, "{id}'s Monday starts {}", cn_clock(got));
        }
    }

    // A night's minutes are the day after its own: the evening that begins at
    // 21:00 on a trading day belongs to the trading day that follows it, so
    // Friday's evening, Saturday's small hours and Monday's three sessions all
    // begin at the same 21:00, and 21:00 itself begins the day it opens.
    #[test]
    fn night_is_the_trading_days_eve() {
        let au = instrument_of("SHFE:au").unwrap();
        let friday = cn_date(2026, 6, 5, 21, 0);
        for (at, want) in [
            (friday, friday),
            (cn_date(2026, 6, 5, 21, 1), friday),
            (cn_date(2026, 6, 5, 23, 59), friday),
            (cn_date(2026, 6, 6, 0, 0), friday), // Saturday's small hours: Friday's night
            (cn_date(2026, 6, 6, 2, 30), friday),
            (cn_date(2026, 6, 8, 0, 0), friday), // Monday's midnight...
            (cn_date(2026, 6, 8, 9, 5), friday),
            (cn_date(2026, 6, 8, 14, 59), friday),
            (cn_date(2026, 6, 8, 15, 0), friday),
            (cn_date(2026, 6, 8, 21, 0), cn_date(2026, 6, 8, 21, 0)), // Monday's evening: Tuesday's day
        ] {
            assert_eq!(au.session_start(at), want, "the minute at {}", cn_clock(at));
        }
    }

    // The days either side of a holiday are days of their own, each held as
    // one, and no minute of one day is filed under another.
    #[test]
    fn each_day_around_a_holiday_is_one_day() {
        let au = instrument_of("SHFE:au").unwrap();
        let before = cn_date(2026, 9, 30, 15, 0); // the last day before National Day...
        let back = cn_date(2026, 10, 8, 9, 0); // ...and the day the exchange reopened
        let after = cn_date(2026, 10, 9, 9, 0);
        let night = cn_date(2026, 10, 8, 21, 0); // the first evening back, which trades
        for (at, want) in [
            (before, au.session_start(cn_date(2026, 9, 29, 21, 0))),
            (back, au.session_start(back)),
            (cn_date(2026, 10, 8, 14, 59), au.session_start(back)),
            (after, night),
            (cn_date(2026, 10, 9, 14, 59), night),
        ] {
            assert_eq!(au.session_start(at), want, "the minute at {}", cn_clock(at));
        }
        // One day each, and no two the same: 09-30's, 10-08's, 10-09's.
        let keys = [au.session_start(before), au.session_start(back), au.session_start(after)];
        assert!(keys[0] != keys[1] && keys[0] != keys[2] && keys[1] != keys[2], "{keys:?}");
    }

    // A product trading no night begins its day at its own open, and a midnight
    // is its date's day: the day bar TqSdk stamps at a midnight is the trading
    // day's own, not the evening's before.
    #[test]
    fn no_night_opens_at_its_day() {
        for (id, opens) in [("CZCE:AP", hm(9, 0)), ("CFFEX:IF", hm(9, 30))] {
            let i = instrument_of(id).unwrap();
            let monday = cn_date(2026, 6, 1, 0, 0);
            let want = monday + opens.as_millis() as i64;
            for at in [monday, want, want + 3 * 3_600_000, want + 5 * 3_600_000] {
                assert_eq!(i.session_start(at), want, "{id}: the minute at {}", cn_clock(at));
            }
        }
    }
}
