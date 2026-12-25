//! The NSE's list of shares (nsedir.go). The search finds India's shares on the
//! computer as it finds the US ones: the NSE lists every share it trades, about
//! 2,600, in a file of 190 KB published every day. OpenBar keeps it a week, as
//! Nasdaq's.

use std::collections::HashSet;

use anyhow::Context;
use rb_net::Http;

use crate::{
    instrument::Instrument,
    listed::{in_code, in_stock},
    market::get,
};

const NSE_LIST_URL: &str = "https://nsearchives.nseindia.com/content/equities/EQUITY_L.csv";

/// Downloads the NSE's list, for [`parse_nse_list`].
pub async fn nse_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    let body = get(http, NSE_LIST_URL).await.context("nse list")?;
    parse_nse_list(&body).context("nse list")?;
    Ok(body)
}

/// Reads the NSE's list into markets as OpenBar names them (NSE:RELIANCE), with
/// the companies' names.
pub fn parse_nse_list(data: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    if !data.starts_with(b"SYMBOL,NAME OF COMPANY,") {
        anyhow::bail!("not the NSE's list of shares");
    }
    let mut r = csv::ReaderBuilder::new().flexible(true).from_reader(data);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in r.byte_records() {
        let Ok(f) = f else { continue };
        let (Some(code), Some(name)) = (f.get(0), f.get(1)) else { continue };
        let code = String::from_utf8_lossy(code);
        let code = code.trim();
        if !in_code(code) || !seen.insert(code.to_owned()) {
            continue;
        }
        let mut i = in_stock(code);
        i.name = String::from_utf8_lossy(name).trim().to_owned();
        out.push(i);
    }
    if out.len() < 1000 {
        anyhow::bail!("only {} shares", out.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listed::KOLKATA;

    // The NSE's list of n made-up shares and a few as the NSE writes them: a
    // name with a comma in quotes, codes with & and -, one twice.
    fn fake_nse_list(n: usize) -> Vec<u8> {
        let mut b = String::from("SYMBOL,NAME OF COMPANY, SERIES, DATE OF LISTING, PAID UP VALUE, MARKET LOT, ISIN NUMBER, FACE VALUE\n");
        let letter = |i: usize| (b'A' + (i % 26) as u8) as char;
        for i in 0..n {
            b += &format!("Z{}{}{},Made Up {i} Limited,EQ,06-OCT-2008,5,1,INE144J01027,5\n", letter(i / 676), letter(i / 26), letter(i));
        }
        b += "RELIANCE,Reliance Industries Limited,EQ,29-NOV-1995,10,1,INE002A01018,10\n";
        b += "M&M,Mahindra & Mahindra Limited,EQ,08-NOV-1995,5,1,INE101A01026,5\n";
        b += "BAJAJ-AUTO,\"Bajaj Auto Limited, Pune\",EQ,26-MAY-2008,10,1,INE917I01010,10\n";
        b += "RELIANCE,Reliance Industries Limited,BE,29-NOV-1995,10,1,INE002A01018,10\n";
        b += "bad code,Not A Share,EQ,01-JAN-2000,1,1,X,1\n";
        b.into_bytes()
    }

    #[test]
    fn nse_list_parses() {
        let list = parse_nse_list(&fake_nse_list(1200)).unwrap();
        assert_eq!(list.len(), 1203);
        for (id, ticker, name) in [
            ("NSE:RELIANCE", "RELIANCE.NS", "Reliance Industries Limited"),
            ("NSE:M&M", "M&M.NS", "Mahindra & Mahindra Limited"),
            ("NSE:BAJAJ-AUTO", "BAJAJ-AUTO.NS", "Bajaj Auto Limited, Pune"),
        ] {
            let i = list.iter().find(|i| i.id == id).unwrap();
            assert_eq!((i.ticker.as_str(), i.name.as_str(), i.loc, i.tick), (ticker, name, Some(KOLKATA), 0.01));
        }
        assert!(parse_nse_list(&fake_nse_list(10)).is_err(), "a list of 13 taken");
        assert!(parse_nse_list(b"<html>busy</html>").is_err(), "a page taken for the list");
    }

    #[tokio::test]
    #[ignore = "asks the NSE"]
    async fn live_nse_list() {
        let body = nse_list(&Http::default()).await.unwrap();
        let list = parse_nse_list(&body).unwrap();
        println!("{} bytes, {} shares", body.len(), list.len());
        assert!(list.iter().any(|i| i.id == "NSE:RELIANCE"));
    }
}
