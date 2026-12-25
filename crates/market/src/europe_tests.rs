//! europe_test.go.

use std::{collections::HashMap, time::Duration};

use chrono::{Datelike, TimeZone, Weekday};
use chrono_tz::{Europe::Bucharest, Tz};
use rb_net::{Response, Stub};

use crate::{
    europe::{EUROPE, eu_share},
    feed::Feed,
    instrument::{instrument_of, is_yahoo},
    listed::{hm, is_listed},
    yahoo::{Yahoo, parse_search},
};

fn chart_body(gran: &str, ts: &[i64], close: &[f64], vol: &[f64]) -> String {
    serde_json::json!({"chart": {"result": [{
        "meta": {"exchangeTimezoneName": "America/New_York", "dataGranularity": gran},
        "timestamp": ts,
        "indicators": {"quote": [{"open": close, "high": close, "low": close, "close": close, "volume": vol}]},
    }], "error": null}})
    .to_string()
}

#[test]
fn europe_tickers() {
    for (id, ticker, currency) in [
        ("EURONEXT:MC", "MC.PA", "EUR"),
        ("EURONEXT:AIR", "AIR.PA", "EUR"),
        ("XAMS:ASML", "ASML.AS", "EUR"),
        ("XAMS:IWDA", "IWDA.AS", "EUR"),
        ("XBRU:ABI", "ABI.BR", "EUR"),
        ("XLIS:EDP", "EDP.LS", "EUR"),
        ("XETR:SAP", "SAP.DE", "EUR"),
        ("XETR:VWCE", "VWCE.DE", "EUR"),
        ("XETR:1N8", "1N8.DE", "EUR"),
        ("LSE:AZN", "AZN.L", "GBX"),
        ("LSE:CSPX", "CSPX.L", "USD"),
        ("LSE:VWRL", "VWRL.L", "GBP"),
        ("LSE:BT-A", "BT-A.L", "GBX"),
        ("SIX:NESN", "NESN.SW", "CHF"),
        ("MIL:RACE", "RACE.MI", "EUR"),
        ("MIL:VWCE", "VWCE.MI", "EUR"),
        ("BME:SAN", "SAN.MC", "EUR"),
        ("BVB:TLV", "TLV.RO", "RON"),
        ("BVB:H2O", "H2O.RO", "RON"),
        ("BVB:TVBETETF", "TVBETETF.RO", "RON"),
        ("BVB:BET", "^BET.RO", "RON"),
        ("BVB:TRP", "TRP.RO", "RON"),
        ("BVB:TEL", "TEL.RO", "RON"),
        ("BVB:M", "M.RO", "RON"),
        ("BVB:WINE", "WINE.RO", "RON"),
    ] {
        let i = instrument_of(id).unwrap_or_else(|| panic!("{id}"));
        assert!(
            i.ticker == ticker && i.delay == hm(0, 15) && i.currency == currency && is_yahoo(id) && is_listed(id),
            "{id}: {i:?}"
        );
        for q in [ticker.to_owned(), ticker.to_lowercase(), id.to_owned()] {
            assert_eq!(eu_share(&q).map(|i| i.id).as_deref(), Some(id), "{q}");
        }
    }
    for q in ["SAP.F", "SAP", "XETR:", "XETR:BT-", "FOO:SAP", "MC.PAR", "7203.T", ".DE", "BET", "BVB:"] {
        assert!(eu_share(q).is_none(), "{q}");
    }
    let sap = instrument_of("XETR:SAP").unwrap();
    assert!(sap.name == "思爱普" && sap.venue == "Xetra", "{sap:?}");
    let bet = eu_share("BET.RO").unwrap();
    assert!(bet.id == "BVB:BET" && bet.index && bet.name == "布加勒斯特 BET 指数", "{bet:?}");
}

#[test]
fn europe_sessions() {
    for (id, zone, opens, minutes, four) in [
        ("EURONEXT:MC", "Europe/Paris", 9, 510, 3),
        ("XAMS:ASML", "Europe/Amsterdam", 9, 510, 3),
        ("XETR:SAP", "Europe/Berlin", 9, 510, 3),
        ("LSE:AZN", "Europe/London", 8, 510, 3),
        ("XLIS:EDP", "Europe/Lisbon", 8, 510, 3),
        ("SIX:NESN", "Europe/Zurich", 9, 510, 3),
        ("MIL:ENI", "Europe/Rome", 9, 510, 3),
        ("BME:ITX", "Europe/Madrid", 9, 510, 3),
        ("BVB:TLV", "Europe/Bucharest", 10, 480, 2),
        ("BVB:BET", "Europe/Bucharest", 10, 480, 2),
    ] {
        let i = instrument_of(id).unwrap();
        assert_eq!(i.minutes(), minutes, "{id}");
        let loc: Tz = zone.parse().unwrap();
        for month in [1, 7] {
            let day = loc.with_ymd_and_hms(2026, month, 14, 15, 0, 0).unwrap();
            let want = loc.with_ymd_and_hms(2026, month, 14, opens, 0, 0).unwrap();
            assert_eq!(i.session_start(day.timestamp_millis()), want.timestamp_millis(), "{id} month {month}");
        }
        let starts = i.starts(Duration::from_secs(4 * 3600), 1);
        assert!(starts.len() == four && starts[0] == hm(u64::from(opens), 0), "{id}: {starts:?}");
    }
}

#[test]
fn parse_search_europe() {
    let got = parse_search(
        r#"{"quotes":[
        {"symbol":"NESN.SW","exchange":"EBS","quoteType":"EQUITY","shortname":"NESTLE N"},
        {"symbol":"NSRGY","exchange":"PNK","quoteType":"EQUITY","shortname":"Nestle S.A."},
        {"symbol":"ADYEN.AS","exchange":"AMS","quoteType":"EQUITY","shortname":"ADYEN"},
        {"symbol":"1N8.DE","exchange":"GER","quoteType":"EQUITY","longname":"Adyen N.V."},
        {"symbol":"0YP5.IL","exchange":"IOB","quoteType":"EQUITY","shortname":"ADYEN NV"},
        {"symbol":"CSPX.L","exchange":"LSE","quoteType":"ETF","longname":"iShares Core S&P 500 UCITS ETF USD (Acc)"},
        {"symbol":"SAP.DE","exchange":"GER","quoteType":"OPTION","shortname":"SAP"},
        {"symbol":"TRP.RO","exchange":"BVB","quoteType":"EQUITY","longname":"TeraPlast S.A."},
        {"symbol":"^BET.RO","exchange":"BVB","quoteType":"INDEX","shortname":"BET"},
        {"symbol":"AAPL","exchange":"NMS","quoteType":"EQUITY","shortname":"Apple Inc."}]}"#
            .as_bytes(),
    )
    .unwrap();
    let ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
    let names: Vec<&str> = got.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(ids, ["SIX:NESN", "XAMS:ADYEN", "XETR:1N8", "LSE:CSPX", "BVB:TRP", "US:AAPL"]);
    assert_eq!(names, ["雀巢", "Adyen", "Adyen N.V.", "iShares 核心标普500 UCITS ETF", "TeraPlast S.A.", "Apple Inc."]);
}

#[tokio::test]
async fn yahoo_europe_klines() {
    let stub = Stub::new(|_| Ok(Response::ok(chart_body("1d", &[1_768_377_600, 1_768_464_000], &[240.5, 242.0], &[1e6, 2e6]))));
    let seen = stub.seen();
    let y = Yahoo { http: rb_net::Http::new(stub), base: "http://yahoo.test".into(), ..Default::default() };
    let bars = y.klines("XETR:SAP", "1d", 0, 2).await.unwrap();
    assert!(bars.len() == 2 && bars[1].c == 242.0, "{bars:?}");
    assert!(seen.lock().iter().any(|r| r.url.contains("/v8/finance/chart/SAP.DE")));
}

#[test]
fn bucharest_catalog() {
    let mut seen = std::collections::HashSet::new();
    for i in EUROPE.iter().filter(|i| i.id.starts_with("BVB:")) {
        assert!(seen.insert(&i.id), "{} twice in the catalog", i.id);
        assert!(i.ticker == format!("{}.RO", i.code) && i.currency == "RON" && i.delay == hm(0, 15) && i.tick == 0.01, "{i:?}");
    }
    assert_eq!(seen.len(), 277); // the 276 shares Yahoo Finance lists, and the BET ETF
    for (q, id, name) in [
        ("TRP.RO", "BVB:TRP", "TeraPlast S.A."),
        ("TEL.RO", "BVB:TEL", "CNTEE Transelectrica SA"),
        ("M.RO", "BVB:M", "Med Life S.A."),
        ("WINE.RO", "BVB:WINE", "Purcari Wineries Public Company Limited"),
    ] {
        let i = eu_share(q).unwrap();
        assert!(i.id == id && i.name == name, "{q}: {i:?}");
    }
}

// Yahoo has no days of the BET index but the newest: they are made of its
// hours, from the open, and its weeks and months of those.
#[tokio::test]
async fn bucharest_index_days_from_hours() {
    let today = chrono::Utc::now().with_timezone(&Bucharest).date_naive();
    let end = Bucharest.from_local_datetime(&today.and_hms_opt(0, 0, 0).unwrap()).unwrap();
    let (mut times, mut closes) = (Vec::new(), Vec::new());
    let mut want: HashMap<&str, Vec<(i64, f64)>> = HashMap::new();
    let mut periods: HashMap<&str, String> = HashMap::new();
    for back in (1..=100).rev() {
        let d = end.date_naive() - chrono::Days::new(back);
        if matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        let open = Bucharest.from_local_datetime(&d.and_hms_opt(10, 0, 0).unwrap()).unwrap();
        for h in 0..8 {
            times.push(open.timestamp() + h * 3600);
            closes.push(times.len() as f64);
        }
        let week = d.iso_week();
        for (interval, period) in
            [("1d", d.format("%m-%d").to_string()), ("1w", format!("{} {}", week.year(), week.week())), ("1M", d.format("%Y-%m").to_string())]
        {
            let all = want.entry(interval).or_default();
            if periods.get(interval) != Some(&period) {
                periods.insert(interval, period);
                all.push((open.timestamp_millis(), 0.0));
            }
            all.last_mut().unwrap().1 = times.len() as f64;
        }
    }
    let vol = vec![0.0; times.len()];
    let body = chart_body("1h", &times, &closes, &vol);
    let http = Stub::http(move |r| {
        assert!(r.url.contains("interval=1h"), "{}", r.url);
        Ok(Response::ok(body.clone()))
    });
    let y = Yahoo { http, base: "http://yahoo.test".into(), ..Default::default() };
    for (interval, all) in want {
        let bars = y.klines("BVB:BET", interval, end.timestamp_millis() - 1, 2).await.unwrap();
        let got: Vec<(i64, f64)> = bars.iter().map(|b| (b.t, b.c)).collect();
        assert_eq!(got, all[all.len() - 2..], "{interval}");
    }
}
