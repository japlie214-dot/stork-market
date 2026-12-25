//! The TDX servers' protocol (tdx.go).

use std::{collections::HashMap, collections::HashSet, io::Read, time::Duration};

use anyhow::{Context as _, anyhow, bail, ensure};
use chrono::{Datelike, NaiveDate, NaiveTime};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use crate::{
    eastfeed::period_start,
    instrument::Instrument,
    interval::local_ms,
    listed::SHANGHAI,
    market::Bar,
    tdx_history::tdx_period,
    tdx_quotes::tdx_market,
};

pub(crate) const TDX_PAGE_SIZE: usize = 800;
const TDX_LAST_PAGE: usize = u16::MAX as usize / TDX_PAGE_SIZE;
pub(crate) const TDX_TIMEOUT: Duration = Duration::from_secs(5);

/// A connection has one caller at a time; each request owns its deadline. A
/// frame that failed, or whose future was dropped, closes it: what is left of
/// it cannot be read as the next response.
pub(crate) struct TdxConn(Option<TcpStream>);

pub(crate) async fn dial_tdx(address: &str) -> anyhow::Result<TdxConn> {
    let conn = tokio::time::timeout(TDX_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| anyhow!("tdx dial: i/o timeout"))?
        .context("tdx dial")?;
    let mut c = TdxConn(Some(conn));
    for setup in [1u8, 2] {
        let mut packet = [0x0c, 0x02, 0x18, 0x93, 0, 1, 3, 0, 3, 0, 0x0d, 0, setup];
        packet[3] += setup - 1;
        c.request(&packet).await.with_context(|| format!("tdx setup {setup}"))?;
    }
    Ok(c)
}

async fn exchange(conn: &mut TcpStream, packet: &[u8]) -> anyhow::Result<Vec<u8>> {
    conn.write_all(packet).await.context("tdx write")?;
    let mut header = [0u8; 16];
    conn.read_exact(&mut header).await.context("tdx header")?;
    let word = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let (opcode, got) = (word(packet, 10), word(&header, 10));
    ensure!(got == opcode, "tdx response opcode {got:#06x}, want {opcode:#06x}");
    let (packed, size) = (usize::from(word(&header, 12)), usize::from(word(&header, 14)));
    let mut body = vec![0; packed];
    conn.read_exact(&mut body).await.context("tdx body")?;
    if packed == size {
        return Ok(body);
    }
    let mut z = flate2::bufread::ZlibDecoder::new(&body[..]);
    let mut out = Vec::new();
    (&mut z).take(size as u64 + 1).read_to_end(&mut out).context("tdx inflate")?;
    let trailing = z.into_inner().len();
    ensure!(out.len() == size && trailing == 0, "tdx inflated length {}, want {size}; trailing bytes {trailing}", out.len());
    Ok(out)
}

impl TdxConn {
    pub(crate) async fn request(&mut self, packet: &[u8]) -> anyhow::Result<Vec<u8>> {
        ensure!(packet.len() >= 12, "tdx request: missing opcode");
        let mut conn = self.0.take().context("tdx write: connection closed")?;
        let body = tokio::time::timeout(TDX_TIMEOUT, exchange(&mut conn, packet))
            .await
            .map_err(|_| anyhow!("tdx: i/o timeout"))??;
        self.0 = Some(conn);
        Ok(body)
    }

    pub(crate) async fn bars(&mut self, in_: &Instrument, category: u16, start: usize, count: usize) -> anyhow::Result<Vec<Bar>> {
        ensure!(tdx_period(category).is_some(), "tdx unsupported category {category}");
        ensure!(
            start <= usize::from(u16::MAX) && (1..=TDX_PAGE_SIZE).contains(&count),
            "tdx invalid range {start}, {count}"
        );
        let market = tdx_market(in_)?;
        let mut packet = [0u8; 38];
        let mut put = |at: usize, b: &[u8]| packet[at..at + b.len()].copy_from_slice(b);
        put(0, &0x010cu16.to_le_bytes());
        put(2, &0x0101_6408u32.to_le_bytes());
        put(6, &0x001cu16.to_le_bytes());
        put(8, &0x001cu16.to_le_bytes());
        put(10, &0x052du16.to_le_bytes());
        put(12, &u16::from(market).to_le_bytes());
        put(14, in_.code.as_bytes());
        put(20, &category.to_le_bytes());
        put(22, &1u16.to_le_bytes());
        put(24, &(start as u16).to_le_bytes());
        put(26, &(count as u16).to_le_bytes());
        let body = self.request(&packet).await?;
        let bars = tdx_bars(&body, in_, category).with_context(|| format!("tdx {} offset {start}", in_.id))?;
        ensure!(bars.len() <= count, "tdx returned {} bars, requested {count}", bars.len());
        Ok(bars)
    }

    async fn page(
        &mut self,
        pages: &mut HashMap<usize, Vec<Bar>>,
        in_: &Instrument,
        category: u16,
        n: usize,
    ) -> anyhow::Result<Vec<Bar>> {
        if let Some(bars) = pages.get(&n) {
            return Ok(bars.clone());
        }
        let bars = self.bars(in_, category, n * TDX_PAGE_SIZE, TDX_PAGE_SIZE).await?;
        pages.insert(n, bars.clone());
        Ok(bars)
    }

    /// The newest `limit` bars opening by `end` (0, any).
    pub(crate) async fn history(&mut self, in_: &Instrument, category: u16, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut pages = HashMap::new();
        let first = self.page(&mut pages, in_, category, 0).await?;
        if first.is_empty() {
            return Ok(Vec::new());
        }
        let mut n = 0;
        if end > 0 && first[0].t > end {
            if first.len() < TDX_PAGE_SIZE {
                return Ok(Vec::new());
            }
            let (mut lo, mut hi) = (1, TDX_LAST_PAGE + 1);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let bars = self.page(&mut pages, in_, category, mid).await?;
                if bars.first().is_none_or(|b| b.t <= end) {
                    hi = mid;
                } else if bars.len() < TDX_PAGE_SIZE {
                    return Ok(Vec::new());
                } else {
                    lo = mid + 1;
                }
            }
            n = lo;
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        while n <= TDX_LAST_PAGE {
            let bars = self.page(&mut pages, in_, category, n).await?;
            out.extend(bars.iter().filter(|b| (end <= 0 || b.t <= end) && seen.insert(b.t)).copied());
            if out.len() >= limit || bars.len() < TDX_PAGE_SIZE {
                break;
            }
            n += 1;
        }
        out.sort_by_key(|b| b.t);
        out.drain(..out.len().saturating_sub(limit));
        Ok(out)
    }
}

const EOF: &str = "unexpected EOF";

fn le16(body: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([body[at], body[at + 1]])
}

fn le32(body: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]])
}

pub(crate) fn tdx_bars(body: &[u8], in_: &Instrument, category: u16) -> anyhow::Result<Vec<Bar>> {
    ensure!(body.len() >= 2, EOF);
    let count = usize::from(le16(body, 0));
    let minimum = if in_.index { 20 } else { 16 };
    ensure!(count <= (body.len() - 2) / minimum, EOF);
    let period = tdx_period(category).with_context(|| format!("unsupported category {category}"))?;
    let in_ = Instrument { loc: Some(SHANGHAI), ..in_.clone() };
    let mut out: Vec<Bar> = Vec::with_capacity(count);
    let (mut pos, mut base) = (2, 0i64);
    for i in 0..count {
        ensure!(body.len() - pos >= 4, EOF);
        let (year, month, day, minute) = if period.step.is_zero() {
            let d = le32(body, pos);
            (d / 10000, (d / 100) % 100, d % 100, 0)
        } else {
            let d = u32::from(le16(body, pos));
            ((d >> 11) + 2004, (d & 2047) / 100, (d & 2047) % 100, u32::from(le16(body, pos + 2)))
        };
        pos += 4;
        ensure!(
            (1..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && minute < 24 * 60,
            "bar {i} invalid date"
        );
        let date = NaiveDate::from_ymd_opt(year as i32, month, day).with_context(|| format!("bar {i} invalid calendar date"))?;
        let t = if period.step.is_zero() {
            let d = period_start(date, period.klt);
            debug_assert!(d.year() <= date.year());
            local_ms(SHANGHAI, d.and_time(NaiveTime::MIN)) + in_.opens.as_millis() as i64
        } else {
            let at = date.and_hms_opt(minute / 60, minute % 60, 0).context("invalid time")?;
            in_.opening(local_ms(SHANGHAI, at), period.step)
        };
        let mut delta = [0i64; 4];
        for (k, d) in delta.iter_mut().enumerate() {
            (*d, pos) = tdx_price(body, pos).with_context(|| format!("bar {i} price {k}"))?;
        }
        let open = tdx_add_price(base, delta[0])?;
        let mut price = [open; 4];
        for k in 1..4 {
            price[k] = tdx_add_price(open, delta[k])?;
        }
        base = price[1];
        ensure!(body.len() - pos >= minimum - 8, EOF);
        let volume = f64::from(f32::from_bits(le32(body, pos)));
        pos += 8;
        if in_.index {
            pos += 4; // Advancing and declining counts follow each index bar.
        }
        let b = Bar {
            t,
            o: price[0] as f64 / 1000.0,
            c: price[1] as f64 / 1000.0,
            h: price[2] as f64 / 1000.0,
            l: price[3] as f64 / 1000.0,
            v: volume,
            buy: 0.0,
        };
        let mut tolerance: f64 = 0.001000001;
        if in_.index {
            // Published index extrema can differ from the close by one tick.
            tolerance = tolerance.max(in_.tick + 1e-9);
        }
        if b.o < 0.0
            || b.c < 0.0
            || b.h < 0.0
            || b.l < 0.0
            || b.h + tolerance < b.o.max(b.c).max(b.l)
            || b.l - tolerance > b.o.min(b.c)
        {
            bail!("bar {i} invalid OHLC: O={} H={} L={} C={}", b.o, b.h, b.l, b.c);
        }
        ensure!(volume.is_finite() && volume >= 0.0, "bar {i} invalid volume");
        ensure!(out.last().is_none_or(|p| p.t <= b.t), "bar {i} out of chronological order");
        out.push(b);
    }
    ensure!(pos == body.len(), "unexpected trailing bytes: {}", body.len() - pos);
    Ok(out)
}

/// A signed varint at `pos`, and where the next one starts.
pub(crate) fn tdx_price(body: &[u8], mut pos: usize) -> anyhow::Result<(i64, usize)> {
    let mut b = *body.get(pos).context(EOF)?;
    pos += 1;
    let (mut n, negative, mut shift) = (u64::from(b & 0x3f), b & 0x40 != 0, 6u32);
    while b & 0x80 != 0 {
        b = *body.get(pos).context(EOF)?;
        pos += 1;
        let part = u64::from(b & 0x7f);
        ensure!(shift < 63 && part <= (i64::MAX as u64) >> shift, "price varint overflow");
        n |= part << shift;
        shift += 7;
    }
    let v = n as i64;
    Ok((if negative { -v } else { v }, pos))
}

pub(crate) fn tdx_add_price(a: i64, b: i64) -> anyhow::Result<i64> {
    a.checked_add(b).context("price delta overflow")
}

#[cfg(test)]
#[path = "tdx_tests.rs"]
pub(crate) mod tests;
