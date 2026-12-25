//! A-share prices from TDX (tdx_quotes.go).

use std::collections::{HashMap, HashSet};

use anyhow::{Context as _, bail, ensure};

use crate::{
    ashare::is_a_share,
    binance::Ticker,
    eastmoney::Eastmoney,
    instrument::{Instrument, instrument_of},
    listed::digits,
    tdx::{TdxConn, dial_tdx, tdx_add_price, tdx_price},
};

pub(crate) const TDX_QUOTE_BATCH: usize = 80;

pub(crate) fn tdx_market(in_: &Instrument) -> anyhow::Result<u8> {
    ensure!(digits(&in_.code, 6), "tdx invalid code {}", rb_lang::go::quote(&in_.code));
    match in_.ticker.split_once('.') {
        Some(("1", c)) if c == in_.code => Ok(1),
        Some(("0", c)) if c == in_.code => Ok(0),
        _ => bail!("tdx unsupported instrument {}", rb_lang::go::quote(&in_.id)),
    }
}

/// The quote channel's units, not bars' units or Tick.
/// Reference: One-sixth/tdxpy at 79fb014250be4b31fa45a07ec155a16db7779239,
/// tdxpy/helper.py get_security_type and constants.py SECURITY_COEFFICIENT.
/// <https://github.com/One-sixth/tdxpy/tree/79fb014250be4b31fa45a07ec155a16db7779239/tdxpy>
pub(crate) fn tdx_quote_divisor(market: u8, code: &str) -> anyhow::Result<f64> {
    ensure!(digits(code, 6), "tdx invalid quote code {}", rb_lang::go::quote(code));
    let divisor = match (market, &code[..3], &code[..2]) {
        (1, "110" | "111" | "113" | "118", _) => Some(10000.0), // Shanghai convertible bonds.
        (1, "000", _) => Some(100.0),                           // Shanghai indices, built-in or not.
        (1, _, "50" | "51" | "52" | "53" | "55" | "56" | "58" | "90") => Some(1000.0), // Funds and B shares.
        (1, _, "60" | "68") => Some(100.0),                     // Main board and STAR A shares.
        (0, "123" | "127" | "128", _) => Some(10000.0),         // Shenzhen convertible bonds.
        (0, "399", _) => Some(100.0),                           // Shenzhen indices.
        (0, _, "15" | "16" | "18") => Some(1000.0),             // ETFs, LOFs and REITs.
        (0, _, "00" | "20" | "30") => Some(100.0),              // Main board, B shares and ChiNext.
        _ => None,
    };
    divisor.with_context(|| format!("tdx unsupported quote units for {market}.{code}"))
}

impl TdxConn {
    pub(crate) async fn quotes(&mut self, ins: &[Instrument]) -> anyhow::Result<Vec<Ticker>> {
        ensure!(!ins.is_empty() && ins.len() <= TDX_QUOTE_BATCH, "tdx invalid quote count {}", ins.len());
        let mut packet = vec![0u8; 22];
        let mut put = |at: usize, b: &[u8]| packet[at..at + b.len()].copy_from_slice(b);
        let size = (12 + 7 * ins.len()) as u16;
        put(0, &0x010cu16.to_le_bytes());
        put(2, &0x0200_6320u32.to_le_bytes());
        put(6, &size.to_le_bytes());
        put(8, &size.to_le_bytes());
        put(10, &0x0005_053eu32.to_le_bytes());
        put(20, &(ins.len() as u16).to_le_bytes());
        let mut by_secid = HashMap::new();
        for in_ in ins {
            let market = tdx_market(in_)?;
            tdx_quote_divisor(market, &in_.code)?;
            packet.push(market);
            packet.extend_from_slice(in_.code.as_bytes());
            by_secid.insert(in_.ticker.clone(), in_);
        }
        let body = self.request(&packet).await?;
        tdx_quote_body(&body, &by_secid)
    }
}

/// Quote units depend on the security type. The previous close is a signed
/// difference from the current price, not the session's open. A code TDX does
/// not list, as a bond since redeemed, comes back as another market's record:
/// one not asked for, or asked for again, is read past, and the code asked for
/// goes unpriced.
pub(crate) fn tdx_quote_body(body: &[u8], by_secid: &HashMap<String, &Instrument>) -> anyhow::Result<Vec<Ticker>> {
    const EOF: &str = "unexpected EOF";
    ensure!(body.len() >= 4, EOF);
    let count = usize::from(u16::from_le_bytes([body[2], body[3]]));
    ensure!(count <= by_secid.len(), "tdx quote count {count} exceeds request {}", by_secid.len());
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 4;
    for _ in 0..count {
        ensure!(body.len() - pos >= 9, EOF);
        let code = String::from_utf8_lossy(&body[pos + 1..pos + 7]).into_owned();
        let secid = format!("{}.{code}", body[pos]);
        let mut asked = None;
        if let Some(&in_) = by_secid.get(&secid)
            && !seen.contains(&secid)
        {
            asked = Some((in_, tdx_quote_divisor(body[pos], &code)?));
            seen.insert(secid.clone());
        }
        pos += 9;
        let next = |pos: &mut usize| -> anyhow::Result<i64> {
            let (v, n) = tdx_price(body, *pos).with_context(|| format!("tdx quote {secid}"))?;
            *pos = n;
            Ok(v)
        };
        let mut prices = [0i64; 9];
        for p in &mut prices {
            *p = next(&mut pos)?;
        }
        ensure!(body.len() - pos >= 4, EOF);
        pos += 4; // Turnover, encoded as a float.
        for _ in 0..24 {
            next(&mut pos)?; // Volumes, reserved fields and five bid/ask levels.
        }
        ensure!(body.len() - pos >= 2, EOF);
        pos += 2;
        for _ in 0..4 {
            next(&mut pos)?;
        }
        ensure!(body.len() - pos >= 4, EOF);
        pos += 4; // Change speed and activity counter.
        let Some((in_, divisor)) = asked else { continue };
        let previous = tdx_add_price(prices[0], prices[1]).ok().filter(|&p| p >= 0 && prices[0] >= 0);
        let previous = previous.with_context(|| format!("tdx quote {secid}: invalid price"))?;
        if prices[0] > 0 {
            let last = prices[0] as f64 / divisor;
            let open = if previous == 0 { last } else { previous as f64 / divisor };
            out.push(Ticker { symbol: in_.id.clone(), open, last, quote_volume: 0.0 });
        }
    }
    ensure!(pos == body.len(), "tdx quotes trailing bytes: {}", body.len() - pos);
    Ok(out)
}

impl Eastmoney {
    /// Leaves out the markets whose quote units it does not know, with no price
    /// for them rather than a guessed one, so one of them in a watchlist does
    /// not cost the others theirs.
    pub(crate) async fn tdx_quotes(&self, ids: &[String]) -> anyhow::Result<Vec<Ticker>> {
        let mut ins: Vec<Instrument> = Vec::new();
        for id in ids {
            if !is_a_share(id) || ins.iter().any(|i| &i.id == id) {
                continue;
            }
            let Some(in_) = instrument_of(id) else { continue };
            if tdx_market(&in_).and_then(|m| tdx_quote_divisor(m, &in_.code)).is_ok() {
                ins.push(in_);
            }
        }
        if ins.is_empty() {
            return Ok(Vec::new());
        }
        let mut last = None;
        'servers: for address in self.tdx_servers() {
            let mut c = match dial_tdx(address).await {
                Ok(c) => c,
                Err(e) => {
                    last = Some(e);
                    continue;
                }
            };
            let mut out = Vec::new();
            for chunk in ins.chunks(TDX_QUOTE_BATCH) {
                match c.quotes(chunk).await {
                    Ok(got) => out.extend(got),
                    Err(e) => {
                        last = Some(e);
                        continue 'servers;
                    }
                }
            }
            return Ok(out);
        }
        last.map_or(Ok(Vec::new()), Err)
    }
}
