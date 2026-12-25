//! Deribit's options, for the gamma exposure (deribit.go).

use anyhow::Context;
use chrono::{DateTime, NaiveDate, Utc};
use rb_net::Http;
use serde::Deserialize;

use crate::market::{get, null_default, query};

const DERIBIT_REST: &str = "https://www.deribit.com";

/// One Deribit option's open interest and mark volatility (Go's
/// `market.Option`, renamed so it does not shadow Rust's). `oi` is in coins
/// (one contract is one BTC or ETH), `iv` a fraction (0.5 for 50%),
/// `underlying` the price of the future it settles on, and `index` the coin's
/// spot index price at the time of the snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeribitOption {
    pub strike: f64,
    pub expiry: DateTime<Utc>,
    pub call: bool,
    pub oi: f64,
    pub iv: f64,
    pub underlying: f64,
    pub index: f64,
}

/// Every listed option on `currency` ("BTC", "ETH") as Deribit's book summary
/// has it, in one request. Instruments whose name or numbers do not parse are
/// left out.
pub async fn deribit_options(http: &Http, currency: &str) -> anyhow::Result<Vec<DeribitOption>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Item {
        #[serde(rename = "instrument_name", deserialize_with = "null_default")]
        name: String,
        #[serde(rename = "open_interest")]
        oi: Option<f64>,
        #[serde(rename = "mark_iv")]
        iv: Option<f64>,
        #[serde(rename = "underlying_price")]
        underlying: Option<f64>,
        #[serde(rename = "estimated_delivery_price")]
        index: Option<f64>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Failure {
        #[serde(deserialize_with = "null_default")]
        message: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Reply {
        #[serde(deserialize_with = "null_default")]
        result: Vec<Item>,
        error: Option<Failure>,
    }
    let what = || format!("deribit {currency} options");
    let q = query(&[("currency", currency), ("kind", "option")]);
    let url = format!("{DERIBIT_REST}/api/v2/public/get_book_summary_by_currency?{q}");
    let body = get(http, &url).await.with_context(what)?;
    let r: Reply = serde_json::from_slice(&body).with_context(what)?;
    if let Some(e) = r.error {
        anyhow::bail!("{}: {}", what(), e.message);
    }
    Ok(r.result
        .into_iter()
        .filter_map(|it| {
            let o = parse_deribit_name(&it.name)?;
            let (oi, iv, underlying) = (it.oi?, it.iv?, it.underlying?);
            if iv <= 0.0 || underlying <= 0.0 || oi < 0.0 {
                return None;
            }
            Some(DeribitOption { oi, iv: iv / 100.0, underlying, index: it.index.unwrap_or(0.0), ..o })
        })
        .collect())
}

/// Reads "BTC-10DEC26-90000-C": the expiry, at 08:00 UTC, the strike and the
/// side.
fn parse_deribit_name(name: &str) -> Option<DeribitOption> {
    let parts: Vec<&str> = name.split('-').collect();
    let [_, day, strike, side] = parts[..] else {
        return None;
    };
    let expiry = parse_day(day)?.and_hms_opt(8, 0, 0)?.and_utc();
    let strike: f64 = strike.replace('d', ".").parse().ok()?;
    if strike <= 0.0 {
        return None;
    }
    let call = match side {
        "C" => true,
        "P" => false,
        _ => return None,
    };
    Some(DeribitOption { strike, expiry, call, ..Default::default() })
}

/// Go's layout "2Jan06": a day of one or two digits, the month's three letters
/// in any case, and two digits of the year (69 and over are the 1900s).
fn parse_day(s: &str) -> Option<NaiveDate> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let digits = s.bytes().take(2).take_while(u8::is_ascii_digit).count();
    let (day, rest) = s.split_at_checked(digits)?;
    let (month, year) = rest.split_at_checked(3)?;
    if year.len() != 2 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month = MONTHS.iter().position(|m| month.eq_ignore_ascii_case(m))? as u32 + 1;
    let year: i32 = year.parse().ok()?;
    let year = year + if year >= 69 { 1900 } else { 2000 };
    NaiveDate::from_ymd_opt(year, month, day.parse().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::answers;
    use chrono::TimeZone;

    #[tokio::test]
    async fn options() {
        let (http, asked) = answers(&[(
            "get_book_summary_by_currency",
            r#"{"result":[
                {"instrument_name":"BTC-10DEC26-90000-C","open_interest":12.5,"mark_iv":48.2,"underlying_price":90100.5,"estimated_delivery_price":90050},
                {"instrument_name":"BTC-27MAR27-60000-P","open_interest":300,"mark_iv":61,"underlying_price":91000,"estimated_delivery_price":90050},
                {"instrument_name":"BTC-PERPETUAL","open_interest":1,"mark_iv":50,"underlying_price":90000},
                {"instrument_name":"BTC-10DEC26-abc-C","open_interest":1,"mark_iv":50,"underlying_price":90000},
                {"instrument_name":"BTC-31FOO26-90000-C","open_interest":1,"mark_iv":50,"underlying_price":90000},
                {"instrument_name":"BTC-10DEC26-90000-X","open_interest":1,"mark_iv":50,"underlying_price":90000},
                {"instrument_name":"BTC-10DEC26-95000-C","open_interest":1,"mark_iv":null,"underlying_price":90000},
                {"instrument_name":"BTC-10DEC26-96000-C","open_interest":1,"mark_iv":50,"underlying_price":0}
            ]}"#,
        )]);
        let got = deribit_options(&http, "BTC").await.unwrap();
        assert_eq!(asked.lock()[0], "https://www.deribit.com/api/v2/public/get_book_summary_by_currency?currency=BTC&kind=option");
        let at = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 8, 0, 0).unwrap();
        let want = [
            DeribitOption { strike: 90000.0, expiry: at(2026, 12, 10), call: true, oi: 12.5, iv: 0.482, underlying: 90100.5, index: 90050.0 },
            DeribitOption { strike: 60000.0, expiry: at(2027, 3, 27), call: false, oi: 300.0, iv: 0.61, underlying: 91000.0, index: 90050.0 },
        ];
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(&want) {
            assert!((g.iv - w.iv).abs() <= 1e-12, "{g:?}");
            assert_eq!(DeribitOption { iv: w.iv, ..g.clone() }, *w);
        }
    }

    #[tokio::test]
    async fn options_error() {
        let (http, _) = answers(&[("get_book_summary", r#"{"error":{"message":"Invalid params","code":-32602}}"#)]);
        let err = deribit_options(&http, "DOGE").await.unwrap_err();
        assert_eq!(err.to_string(), "deribit DOGE options: Invalid params");
    }

    #[test]
    fn names() {
        let o = parse_deribit_name("XRP_USDC-5jan27-0d55-P").unwrap();
        assert!(o.strike == 0.55 && !o.call && o.expiry.to_rfc3339() == "2027-01-05T08:00:00+00:00", "{o:?}");
        for bad in ["BTC-10DEC2026-1-C", "BTC-DEC26-1-C", "BTC-10DEC26-0-C", "BTC-30FEB26-1-C"] {
            assert!(parse_deribit_name(bad).is_none(), "{bad}");
        }
    }

    #[tokio::test]
    #[ignore = "asks Deribit itself"]
    async fn live_deribit() {
        let got = deribit_options(&Http::default(), "BTC").await.unwrap();
        println!("{} options, first {:?}", got.len(), got.first());
        assert!(got.len() > 100 && got.iter().all(|o| o.index > 0.0));
    }
}
