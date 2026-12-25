//! The sessions of the markets OANDA and biquote quote as CFDs and pairs
//! (spot.go).

use std::{sync::Arc, time::Duration};

use chrono_tz::Tz;

use crate::{
    biquote::{biquote_code, is_biquote},
    instrument::Instrument,
    interval::{Grouping, Interval},
    listed::{LONDON, hm},
    oanda::{OANDA_INDICES, is_oanda, oanda_code},
};

/// The precious metals the CFD feeds quote against currencies.
pub(crate) const METALS: [&str; 4] = ["XAU", "XAG", "XPT", "XPD"];

/// The currencies the pairs of OANDA's and biquote's feeds are quoted in: a
/// six-letter code of two of them is a currency pair, while XAUUSD is gold and
/// BCOUSD, XCUUSD and XNGUSD are commodities.
pub(crate) const CURRENCIES: [&str; 69] = [
    "AED", "AMD", "AOA", "ARS", "AUD", "BDT", "BGN", "BHD", "BND", "BRL", "CAD", "CHF", "CLP", "CNH", "CNY", "COP", "CZK", "DKK", "DZD",
    "EGP", "EUR", "GBP", "GEL", "GHS", "GTQ", "HKD", "HNL", "HRK", "HUF", "IDR", "ILS", "INR", "IQD", "ISK", "JPY", "KES", "KRW", "KWD",
    "KZT", "LBP", "LKR", "MAD", "MXN", "MYR", "NGN", "NOK", "NPR", "NZD", "PHP", "PKR", "PLN", "RON", "RUB", "SAR", "SEK", "SGD", "SYP",
    "THB", "TMT", "TND", "TRY", "TWD", "UAH", "USD", "UZS", "VND", "VUV", "XOF", "ZAR",
];

fn currency(code: &str) -> bool {
    CURRENCIES.contains(&code)
}

// The index CFDs biquote's Broker 1 feed quotes: they keep the CME's hours,
// from 18:00 to 17:00 in New York, as the metals do. The feed's US30_X10,
// US500_X100 and USTEC_X100 are the same indices in other contract sizes.
const BIQUOTE_INDICES: [&str; 10] = ["AUS200", "DE30", "FR40", "HK50", "JP225", "STOXX50", "UK100", "US30", "US500", "USTEC"];

// The energy and metal CFDs OANDA quotes on the CME's hours, from 18:00 to
// 17:00 in New York: WTI, natural gas and copper, which OANDA takes from
// COMEX. OANDA has no LME metals.
const OANDA_CME: [&str; 3] = ["WTICOUSD", "NATGASUSD", "XCUUSD"];

// biquote's energy CFDs on the CME's hours: WTI and natural gas.
const BIQUOTE_CME: [&str; 2] = ["USOIL", "XNGUSD"];

// biquote's industrial metals: the LME trades them from 01:00 to 19:00 in
// London, 18 hours a day.
const LME_METALS: [&str; 5] = ["XCUUSD", "XALUSD", "XZNUSD", "XPBUSD", "XNIUSD"];

/// The session of a market OANDA or biquote quotes as a CFD or a pair:
///   - the precious metals, the index CFDs and WTI and natural gas, which keep
///     the CME's hours — from 18:00 in New York to 17:00 the next day, Sunday
///     evening to Friday, where their hourly bars break for an hour; gold's
///     day begins at 18:00 there, 7 in the morning in Shanghai in winter;
///   - Brent (biquote's UKOIL, OANDA's BCO_USD), which trades from 01:00 to
///     22:00 in London, 20:00 to 17:00 in New York, 21 hours a day;
///   - the LME's metals biquote quotes (copper, aluminium, zinc, lead,
///     nickel), from 01:00 to 19:00 in London, 18 hours a day;
///   - the currency pairs, which trade round the clock, their day at the
///     midnight their feed's daily bars open at: London for OANDA's, UTC for
///     biquote's, and biquote's DXY with them.
///
/// `None` for any other market.
pub fn spot_session(id: &str) -> Option<Instrument> {
    let (code, oanda) = if is_oanda(id) {
        (oanda_code(id).ok()?.replace('_', ""), true)
    } else if is_biquote(id) {
        (biquote_code(id).ok()?, false)
    } else {
        return None;
    };
    let code = code.as_str();
    let pair = |at: usize| code.get(..at).zip(code.get(at..)).is_some_and(|(a, b)| currency(a) && currency(b));
    let six = code.len() == 6;
    if six && code.get(..3).is_some_and(|m| METALS.contains(&m)) && code.get(3..).is_some_and(currency) {
        return Some(cme_spot(id, code));
    }
    let fx = |loc: Tz| Some(Instrument { id: id.into(), code: code.into(), loc: Some(loc), fx: true, ..Default::default() });
    if oanda {
        if OANDA_INDICES.iter().any(|base| code.strip_prefix(*base).is_some_and(currency)) {
            return Some(cme_spot(id, code));
        }
        if six && pair(3) {
            return fx(LONDON);
        }
        if OANDA_CME.contains(&code) {
            return Some(cme_spot(id, code));
        }
        return (code == "BCOUSD").then(|| brent_spot(id, code));
    }
    if biquote_index(code) || BIQUOTE_CME.contains(&code) {
        return Some(cme_spot(id, code));
    }
    if code == "UKOIL" {
        return Some(brent_spot(id, code));
    }
    if LME_METALS.contains(&code) {
        return Some(lme_spot(id, code));
    }
    if code == "DXY" || six && pair(3) {
        return fx(Tz::UTC);
    }
    None
}

/// Whether `code` is one of biquote's index CFDs.
fn biquote_index(code: &str) -> bool {
    BIQUOTE_INDICES.iter().any(|name| code.strip_prefix(*name).is_some_and(|rest| rest.is_empty() || rest.starts_with('_')))
}

fn spot(id: &str, code: &str, loc: Option<Tz>, opens: Duration, hours: u64) -> Instrument {
    Instrument { id: id.into(), code: code.into(), loc, opens, spot: Duration::from_secs(hours * 3600), ..Default::default() }
}

// A market on the CME's hours: its day opens at 18:00 in New York and trades
// 23 hours.
fn cme_spot(id: &str, code: &str) -> Instrument {
    spot(id, code, None, hm(18, 0), 23)
}

// Brent: its day opens at 01:00 in London, 20:00 in New York, and trades 21
// hours, to 22:00 in London.
fn brent_spot(id: &str, code: &str) -> Instrument {
    spot(id, code, Some(LONDON), hm(1, 0), 21)
}

// An LME metal: its day opens at 01:00 in London and trades 18 hours, to 19:00
// there.
fn lme_spot(id: &str, code: &str) -> Instrument {
    spot(id, code, Some(LONDON), hm(1, 0), 18)
}

/// How a spot CFD's day is made from its hours: one hourly bar per hour its day
/// trades, from its open.
pub fn spot_day(id: &str) -> Option<Grouping> {
    let inst = spot_session(id).filter(|i| !i.spot.is_zero())?;
    let mut g = Grouping::new(Interval::new(1, 'd'), "1h", (inst.spot.as_secs() / 3600) as usize, inst.clock());
    g.session = Some(Arc::new(move |t| inst.session_start(t)));
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instrument::NEW_YORK, market::Bar};
    use chrono::TimeZone;

    fn utc(m: u32, d: u32, h: u32, min: u32) -> i64 {
        chrono::Utc.with_ymd_and_hms(2026, m, d, h, min, 0).unwrap().timestamp_millis()
    }

    #[test]
    fn spot_sessions() {
        let cme = |id, code| (id, code, 23, false, None);
        let brent = |id, code| (id, code, 21, false, Some(LONDON));
        let lme = |id, code| (id, code, 18, false, Some(LONDON));
        let cases = [
            cme("Oanda:XAUUSD", "XAUUSD"),
            cme("OANDA:XAGUSD", "XAGUSD"),
            cme("Oanda:XPTUSD", "XPTUSD"),
            cme("Biquote:XAUUSD", "XAUUSD"),
            cme("BQ:XPDUSD", "XPDUSD"),
            cme("Biquote:XAUEUR", "XAUEUR"),
            cme("Biquote:XAGJPY", "XAGJPY"),
            cme("Biquote:US30", "US30"),
            cme("Biquote:DE30", "DE30"),
            cme("Biquote:USTEC", "USTEC"),
            cme("Biquote:HK50", "HK50"),
            cme("Biquote:USTEC_X100", "USTEC_X100"),
            cme("Biquote:US30_X10", "US30_X10"),
            cme("Oanda:SPX500USD", "SPX500USD"),
            cme("Oanda:US30USD", "US30USD"),
            cme("Oanda:DE30EUR", "DE30EUR"),
            cme("Oanda:NAS100USD", "NAS100USD"),
            cme("Biquote:USOIL", "USOIL"),
            cme("Biquote:XNGUSD", "XNGUSD"),
            cme("Oanda:WTICOUSD", "WTICOUSD"),
            cme("Oanda:NATGASUSD", "NATGASUSD"),
            cme("Oanda:XCUUSD", "XCUUSD"),
            brent("Biquote:UKOIL", "UKOIL"),
            brent("Oanda:BCOUSD", "BCOUSD"),
            lme("Biquote:XCUUSD", "XCUUSD"),
            lme("Biquote:XALUSD", "XALUSD"),
            lme("Biquote:XZNUSD", "XZNUSD"),
            lme("Biquote:XPBUSD", "XPBUSD"),
            lme("Biquote:XNIUSD", "XNIUSD"),
            ("Oanda:EURUSD", "EURUSD", 0, true, Some(LONDON)),
            ("Oanda:USDJPY", "USDJPY", 0, true, Some(LONDON)),
            ("Biquote:EURUSD", "EURUSD", 0, true, Some(Tz::UTC)),
            ("Biquote:USDCNH", "USDCNH", 0, true, Some(Tz::UTC)),
            ("Biquote:DXY", "DXY", 0, true, Some(Tz::UTC)),
        ];
        for (id, code, hours, fx, loc) in cases {
            let i = spot_session(id).unwrap_or_else(|| panic!("{id}: no session"));
            assert_eq!((i.code.as_str(), i.spot.as_secs() / 3600, i.fx, i.loc), (code, hours, fx, loc), "{id}");
        }
        // Not CFD feeds' markets OpenBar knows.
        for id in [
            "Biquote:XAUUSDT", "Biquote:CLUSDT", "Biquote:NATGASUSDT", "Oanda:XALUSD", "Oanda:XZNUSD", "Oanda:XPBUSD", "Oanda:XNIUSD",
            "FX:XAUUSD", "CME:GC",
        ] {
            assert!(spot_session(id).is_none(), "{id}");
        }
        let gold = spot_session("Biquote:XAUUSD").unwrap();
        // 17:00 in New York is 22:00 UTC in winter, 21:00 in summer.
        for (at, want) in [
            (utc(12, 17, 22, 0), utc(12, 16, 23, 0)),
            (utc(12, 17, 23, 0), utc(12, 17, 23, 0)),
            (utc(12, 18, 4, 0), utc(12, 17, 23, 0)),
            (utc(7, 2, 21, 0), utc(7, 1, 22, 0)),
            (utc(7, 2, 22, 0), utc(7, 2, 22, 0)),
        ] {
            assert_eq!(gold.session_start(at), want, "XAUUSD at {at}");
        }
        assert_eq!(gold.minutes(), 23 * 60);
        for sym in ["Biquote:US30", "Biquote:USOIL", "Biquote:XNGUSD", "Oanda:WTICOUSD", "Oanda:NATGASUSD", "Oanda:XCUUSD"] {
            let s = spot_session(sym).unwrap();
            assert_eq!((s.session_start(utc(12, 17, 22, 0)), s.minutes()), (utc(12, 16, 23, 0), 23 * 60), "{sym}");
        }
        for (sym, hours) in [
            ("Biquote:UKOIL", 21),
            ("Oanda:BCOUSD", 21),
            ("Biquote:XCUUSD", 18),
            ("Biquote:XALUSD", 18),
            ("Biquote:XZNUSD", 18),
            ("Biquote:XPBUSD", 18),
            ("Biquote:XNIUSD", 18),
        ] {
            let s = spot_session(sym).unwrap();
            assert_eq!(s.minutes(), hours * 60, "{sym}");
            assert_eq!(s.session_start(utc(12, 17, 0, 30)), utc(12, 16, 1, 0), "{sym}");
            assert_eq!(s.session_start(utc(12, 17, 1, 0)), utc(12, 17, 1, 0), "{sym}");
            assert_eq!(s.session_start(utc(7, 2, 0, 30)), utc(7, 2, 0, 0), "{sym}");
        }
        // A pair's day is the whole day, from midnight in London for OANDA's
        // and from midnight UTC for biquote's.
        let oanda = spot_session("Oanda:EURUSD").unwrap();
        assert_eq!((oanda.session_start(utc(12, 17, 23, 30)), oanda.minutes()), (utc(12, 17, 0, 0), 1440));
        assert_eq!(oanda.session_start(utc(7, 2, 22, 30)), utc(7, 1, 23, 0));
        let bq = spot_session("Biquote:EURUSD").unwrap();
        assert_eq!((bq.session_start(utc(7, 2, 22, 30)), bq.minutes()), (utc(7, 2, 0, 0), 1440));
    }

    // A spot CFD's day is cut from its hours at its open.
    #[test]
    fn spot_day_grouping() {
        let g = spot_day("Biquote:XAUUSD").unwrap();
        assert_eq!((g.base.as_str(), g.n), ("1h", 23));
        assert!(spot_day("Biquote:EURUSD").is_none(), "a currency pair was cut from hours");
        let ny = |d, h| NEW_YORK.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap().timestamp_millis();
        let bar = |t| Bar { t, o: 1.0, h: 2.0, l: 0.0, c: 1.0, v: 1.0, buy: 0.0 };
        // 17:00 is the market's daily break.
        let bars: Vec<Bar> = (ny(14, 18)..ny(16, 17))
            .step_by(3_600_000)
            .filter(|&t| crate::instrument::since_midnight(t) != 17 * 3_600_000)
            .map(bar)
            .collect();
        let got = g.group(&bars);
        assert_eq!(got.len(), 2, "{got:?}");
        for (i, b) in got.iter().enumerate() {
            assert_eq!((b.t, b.v, b.h, b.l), (ny(14 + i as u32, 18), 23.0, 2.0, 0.0), "day {i}");
        }
        for (sym, n) in [("Biquote:UKOIL", 21), ("Oanda:BCOUSD", 21), ("Biquote:XCUUSD", 18), ("Biquote:XALUSD", 18)] {
            let g = spot_day(sym).unwrap();
            assert_eq!(g.n, n, "{sym}");
            let bars: Vec<Bar> = (14..=16).flat_map(|d| (0..n as i64).map(move |k| bar(utc(12, d, 1, 0) + k * 3_600_000))).collect();
            let got = g.group(&bars);
            assert_eq!(got.len(), 3, "{sym}: {got:?}");
            for (i, b) in got.iter().enumerate() {
                assert_eq!((b.t, b.v, b.h, b.l), (utc(12, 14 + i as u32, 1, 0), n as f64, 2.0, 0.0), "{sym} day {i}");
            }
        }
    }
}
