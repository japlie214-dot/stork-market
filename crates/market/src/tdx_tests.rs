//! tdx_test.go, tdx_quotes_test.go, tdx_history_test.go, tdx_index_test.go,
//! tdx_period_test.go and tdx_fallback_test.go, against local TCP servers.
//! Cancelling is dropping a future here, so Go's context tests keep only their
//! deadline cases.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    time::Duration,
};

use chrono::{Datelike, NaiveDate, Timelike};
use parking_lot::Mutex;
use rb_net::{Response, Stub};

use super::*;
use crate::{
    adjustment::PriceAdjustment,
    ashare::AShareSource,
    binance::Ticker,
    eastmoney::Eastmoney,
    feed::{Feed, Quoter},
    instrument::instrument_of,
    interval::local,
    listed::cn_stock,
    tdx_history::{TEST_SERVERS, tdx_plan_of},
    tdx_quotes::{tdx_quote_body, tdx_quote_divisor},
};

pub(crate) fn frame(opcode: u16, body: &[u8], compressed: bool) -> Vec<u8> {
    let packed = if compressed {
        let mut w = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        w.write_all(body).unwrap();
        w.finish().unwrap()
    } else {
        body.to_vec()
    };
    let mut f = vec![0u8; 16];
    f[10..12].copy_from_slice(&opcode.to_le_bytes());
    f[12..14].copy_from_slice(&(packed.len() as u16).to_le_bytes());
    f[14..16].copy_from_slice(&(body.len() as u16).to_le_bytes());
    f.extend(packed);
    f
}

type Reply = dyn Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync;

fn answer(mut conn: TcpStream, reply: Arc<Reply>) {
    let mut setup = 1u8;
    loop {
        let mut packet = vec![0u8; 10];
        if conn.read_exact(&mut packet).is_err() {
            return;
        }
        packet.resize(10 + usize::from(u16::from_le_bytes([packet[8], packet[9]])), 0);
        if conn.read_exact(&mut packet[10..]).is_err() {
            return;
        }
        let out = if setup <= 2 {
            assert_eq!(packet, [0x0c, 0x02, 0x18, 0x92 + setup, 0, 1, 3, 0, 3, 0, 0x0d, 0, setup]);
            setup += 1;
            Some(frame(0x000d, &[], false))
        } else {
            reply(&packet)
        };
        let Some(out) = out else { return };
        if conn.write_all(&out).is_err() || out.len() < 16 || out.len() != 16 + usize::from(u16::from_le_bytes([out[12], out[13]])) {
            return;
        }
    }
}

// `reply` receives complete non-setup packets and returns a complete frame;
// `None` closes the connection.
pub(crate) fn server(reply: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let reply: Arc<Reply> = Arc::new(reply);
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let reply = reply.clone();
            std::thread::spawn(move || answer(conn, reply));
        }
    });
    address
}

fn price(body: &mut Vec<u8>, value: i64) {
    let mut n = value.unsigned_abs();
    let mut first = (n & 0x3f) as u8 | if value < 0 { 0x40 } else { 0 };
    n >>= 6;
    if n > 0 {
        first |= 0x80;
    }
    body.push(first);
    while n > 0 {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n > 0 {
            b |= 0x80;
        }
        body.push(b);
    }
}

pub(crate) fn bars_body(bars: &[Bar], index: bool, category: u16) -> Vec<u8> {
    let mut body = (bars.len() as u16).to_le_bytes().to_vec();
    let mut base = 0i64;
    let step = tdx_period(category).unwrap().step.as_millis() as i64;
    for b in bars {
        let at = local(SHANGHAI, b.t + step);
        let date = at.year() as u32 * 10000 + at.month() * 100 + at.day();
        if step > 0 {
            let day = (at.year() as u32 - 2004) << 11 | (at.month() * 100 + at.day());
            body.extend((day as u16).to_le_bytes());
            body.extend(((at.hour() * 60 + at.minute()) as u16).to_le_bytes());
        } else {
            body.extend(date.to_le_bytes());
        }
        let [o, c, h, l] = [b.o, b.c, b.h, b.l].map(|v| (v * 1000.0).round() as i64);
        for delta in [o - base, c - o, h - o, l - o] {
            price(&mut body, delta);
        }
        base = c;
        body.extend((b.v as f32).to_bits().to_le_bytes());
        body.extend(((b.v * b.c) as f32).to_bits().to_le_bytes());
        if index {
            body.extend([123, 0, 200, 1]);
        }
    }
    body
}

fn at(date: &str, h: u32, m: u32) -> i64 {
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
    local_ms(SHANGHAI, d.and_hms_opt(h, m, 0).unwrap())
}

fn rows(n: usize) -> Vec<Bar> {
    let mut out = Vec::with_capacity(n);
    let mut day = NaiveDate::from_ymd_opt(2026, 7, 21).unwrap();
    while out.len() < n {
        if day.weekday().number_from_monday() < 6 {
            let midnight = local_ms(SHANGHAI, day.and_time(NaiveTime::MIN));
            for i in 0..240usize.min(n - out.len()) {
                let minute = if i < 120 { 570 + i } else { 780 + i - 120 } as i64;
                out.push(Bar { t: midnight + minute * 60_000, o: 5.23, h: 5.24, l: 5.19, c: 5.21, v: 715200.0, buy: 0.0 });
            }
        }
        day = day.succ_opt().unwrap();
    }
    out
}

type Starts = Arc<Mutex<Vec<usize>>>;

pub(crate) fn history_server(in_: &Instrument, rows: &[Bar]) -> (String, Starts) {
    let (in_, rows, starts) = (in_.clone(), rows.to_vec(), Starts::default());
    let log = starts.clone();
    let address = server(move |p| {
        assert_eq!((p.len(), le16(p, 10), &p[14..20]), (38, 0x052d, in_.code.as_bytes()));
        assert_eq!((le16(p, 12), le16(p, 22)), (u16::from(!in_.ticker.starts_with("0.")), 1));
        let (start, count) = (usize::from(le16(p, 24)), usize::from(le16(p, 26)));
        log.lock().push(start);
        let last = rows.len().saturating_sub(start);
        let body = bars_body(&rows[last.saturating_sub(count)..last], in_.index, le16(p, 20));
        Some(frame(0x052d, &body, start % 1600 == 0))
    });
    (address, starts)
}

fn tdx_source(address: String) -> Eastmoney {
    Eastmoney { a_share_source: AShareSource::Tdx, tdx: address, ..Default::default() }
}

#[tokio::test]
async fn real_minute_samples() {
    let in_ = cn_stock("SSE", "600795");
    for (hex, t, [o, h, l, c, v]) in [
        ("0200b8b435039455000a0000469b48902ed449b8b4360300000a0000d6b5478039f848", at("2026-12-08", 13, 40), [5.46, 5.47, 5.46, 5.46, 318000.0]),
        ("02003cb33b02ae5154005e009c2e4924c8634a3cb33c02004a0054c0ab6d498e979a4a", at("2026-08-28", 9, 30), [5.23, 5.23, 5.20, 5.21, 715200.0]),
    ] {
        let body = hex::decode(hex).unwrap();
        let bars = tdx_bars(&body, &in_, 8).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0], Bar { t, o, h, l, c, v, buy: 0.0 });
        assert_eq!(bars[1].t, t + 60_000);
    }
}

#[tokio::test]
async fn stock_and_index_bars() {
    for index in [false, true] {
        for ex in ["SSE", "SZSE"] {
            let in_ = Instrument { index, ..cn_stock(ex, "000001") };
            let mut want = rows(3);
            want[1] = Bar { o: 4.975, h: 5.05, l: 4.91, c: 5.001, v: 3024000.0, ..want[1] };
            let (address, _) = history_server(&in_, &want);
            let mut c = dial_tdx(&address).await.unwrap();
            assert_eq!(c.bars(&in_, 8, 0, 800).await.unwrap(), want);
            let days = c.bars(&in_, 9, 0, 800).await.unwrap();
            assert_eq!(days.len(), 3);
            for (d, r) in days.iter().zip(&want) {
                assert_eq!((d.t, d.o, d.v), (want[0].t, r.o, r.v));
            }
        }
    }
}

#[tokio::test]
async fn minute_history_seeks() {
    let in_ = cn_stock("SSE", "600795");
    let all = rows(23520);
    for end in [0, at("2026-11-12", 10, 30), at("2026-08-28", 9, 30)] {
        let last = if end == 0 { all.len() - 1 } else { all.iter().position(|b| b.t == end).unwrap() };
        let (address, starts) = history_server(&in_, &all);
        let mut c = dial_tdx(&address).await.unwrap();
        assert_eq!(c.history(&in_, 8, end, 1000).await.unwrap(), all[last - 999..=last]);
        let asked = starts.lock().clone();
        let mut unique = asked.clone();
        unique.sort();
        unique.dedup();
        assert!(asked.len() <= 11 && unique.len() == asked.len(), "{asked:?}");
        if end == 0 {
            assert_eq!(asked, [0, 800]);
        }
        // A second request must not reuse offset data from an earlier call.
        c.history(&in_, 8, end, 1).await.unwrap();
        assert_eq!(starts.lock()[asked.len()], 0);
    }
}

#[tokio::test]
async fn minute_end_boundary_and_terminal_pages() {
    let in_ = cn_stock("SSE", "600795");
    let all = rows(1800);
    let (address, _) = history_server(&in_, &all);
    let mut c = dial_tdx(&address).await.unwrap();
    for last in [0usize, 199, 200, 999, 1000, 1799] {
        for offset in [-1i64, 0, 1] {
            let upto = if offset < 0 { last } else { last + 1 };
            let got = c.history(&in_, 8, all[last].t + offset, 1000).await.unwrap();
            assert_eq!(got, all[upto.saturating_sub(1000)..upto], "last {last} offset {offset}");
        }
    }
    for n in [0, 1, 320, 800, 1600, 23520, (TDX_LAST_PAGE + 1) * 800] {
        let all = rows(n);
        let (address, starts) = history_server(&in_, &all);
        let mut c = dial_tdx(&address).await.unwrap();
        assert_eq!(c.history(&in_, 8, 0, n + 1000).await.unwrap(), all, "{n}");
        let starts = starts.lock();
        assert_eq!(starts.len(), (n / 800 + 1).min(TDX_LAST_PAGE + 1), "{n}");
        assert!(*starts.last().unwrap() <= usize::from(u16::MAX));
    }
}

#[tokio::test]
async fn minute_dedup_and_exhaustion() {
    let in_ = cn_stock("SSE", "600795");
    let mut all = rows(1601);
    all[800] = all[801];
    let (address, _) = history_server(&in_, &all);
    let got = dial_tdx(&address).await.unwrap().history(&in_, 8, 0, 1600).await.unwrap();
    all.dedup();
    assert_eq!(got, all);

    let all = rows(320);
    let (address, starts) = history_server(&in_, &all);
    let got = dial_tdx(&address).await.unwrap().history(&in_, 8, all[0].t - 1, 1000).await.unwrap();
    assert!(got.is_empty());
    assert_eq!(*starts.lock(), [0]);

    let all = rows(800);
    for bad in ["seek", "append", "empty-body", "bad-body"] {
        let served = all.clone();
        let address = server(move |p| match bad {
            "empty-body" => Some(frame(0x052d, &[], false)),
            "bad-body" => Some(frame(0x052d, &[1, 0], false)),
            _ => (le16(p, 24) == 0).then(|| frame(0x052d, &bars_body(&served, false, 8), true)),
        });
        let end = if bad == "seek" { all[0].t - 1 } else { 0 };
        assert!(dial_tdx(&address).await.unwrap().history(&in_, 8, end, 1000).await.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn request_opcode_and_compression() {
    for opcode in [0x052du16, 0x000f] {
        for compressed in [false, true] {
            let body = b"stock-history".repeat(100);
            let sent = body.clone();
            let address = server(move |_| Some(frame(opcode, &sent, compressed)));
            let mut packet = [0u8; 12];
            packet[6] = 2;
            packet[8] = 2;
            packet[10..12].copy_from_slice(&opcode.to_le_bytes());
            assert_eq!(dial_tdx(&address).await.unwrap().request(&packet).await.unwrap(), body);
        }
    }
}

#[tokio::test]
async fn bad_frames() {
    let in_ = cn_stock("SSE", "600795");
    for bad in ["header", "body", "opcode", "zlib", "inflate-short", "inflate-long", "inflate-limit", "zlib-checksum", "zlib-trailing"] {
        let address = server(move |_| {
            let mut f = frame(0x052d, &[0, 0], false);
            match bad {
                "header" => f.truncate(15),
                "body" => f.truncate(17),
                "opcode" => f[10..12].copy_from_slice(&0x000fu16.to_le_bytes()),
                "zlib" => f[14] = 20,
                "inflate-limit" => {
                    f = frame(0x052d, &vec![0; 128 * 1024], true);
                    f[14..16].copy_from_slice(&u16::MAX.to_le_bytes());
                }
                _ => {
                    f = frame(0x052d, &[0; 100], true);
                    match bad {
                        "inflate-short" => f[14] = 101,
                        "inflate-long" => f[14] = 99,
                        "zlib-checksum" => *f.last_mut().unwrap() ^= 1,
                        _ => {
                            f.push(42);
                            let n = (f.len() - 16) as u16;
                            f[12..14].copy_from_slice(&n.to_le_bytes());
                        }
                    }
                }
            }
            Some(f)
        });
        assert!(dial_tdx(&address).await.unwrap().bars(&in_, 8, 0, 800).await.is_err(), "{bad}");
    }
}

#[test]
fn price_varints() {
    for v in [0, 1, -1, 63, -63, 64, -64, 8191, -8192, 1 << 40, -(1 << 40), i64::MAX, -i64::MAX] {
        let mut body = Vec::new();
        price(&mut body, v);
        assert_eq!(tdx_price(&body, 0).unwrap(), (v, body.len()));
        for n in 0..body.len() {
            assert!(tdx_price(&body[..n], 0).is_err());
        }
    }
    let mut min = Vec::new();
    price(&mut min, i64::MIN);
    for b in [vec![0x80; 20], vec![0xff; 10], min] {
        assert!(tdx_price(&b, 0).is_err(), "{b:?}");
    }
    assert!(tdx_add_price(i64::MAX, 1).is_err() && tdx_add_price(i64::MIN, -1).is_err());
}

#[test]
fn parser_boundaries() {
    let mut in_ = cn_stock("SSE", "600795");
    let two = rows(2);
    for index in [false, true] {
        in_.index = index;
        let mut body = bars_body(&two, index, 8);
        for n in 0..body.len() {
            assert!(tdx_bars(&body[..n], &in_, 8).is_err(), "{n} {index}");
        }
        body.push(0);
        assert!(tdx_bars(&body, &in_, 8).is_err());
    }
    in_.index = false;
    for bad in ["month", "day", "leap", "minute", "negative-volume", "nan-volume", "infinite-volume", "negative-price", "high", "low", "ordering", "varint"] {
        let mut changed = two.clone();
        match bad {
            "negative-volume" => changed[0].v = -1.0,
            "nan-volume" => changed[0].v = f64::NAN,
            "infinite-volume" => changed[0].v = f64::INFINITY,
            "negative-price" => changed[0].o = -1.0,
            "high" => changed[0].h = 5.20,
            "low" => changed[0].l = 5.23,
            "ordering" => changed.swap(0, 1),
            _ => {}
        }
        let mut body = bars_body(&changed, false, 8);
        let day = |md: u16| ((2026 - 2004) << 11 | md).to_le_bytes();
        match bad {
            "month" => body[2..4].copy_from_slice(&day(1301)),
            "day" => body[2..4].copy_from_slice(&day(431)),
            "leap" => body[2..4].copy_from_slice(&day(229)),
            "minute" => body[4..6].copy_from_slice(&1440u16.to_le_bytes()),
            "varint" => body[6..].fill(0x80),
            _ => {}
        }
        assert!(tdx_bars(&body, &in_, 8).is_err(), "{bad}");
    }
    // A one-unit rounding difference in OHLC is within wire precision.
    let mut near = two.clone();
    near[0].h = near[0].o - 0.001;
    tdx_bars(&bars_body(&near, false, 8), &in_, 8).unwrap();
    for day in [0u32, 20261301, 20260431, 20260229] {
        let mut body = bars_body(&near, false, 9);
        body[2..6].copy_from_slice(&day.to_le_bytes());
        assert!(tdx_bars(&body, &in_, 9).is_err(), "{day}");
    }
    // The auction's bar ends as the day opens, and is the first minute's.
    let mut body = bars_body(&two[..1], false, 8);
    body[4..6].copy_from_slice(&570u16.to_le_bytes());
    assert_eq!(tdx_bars(&body, &in_, 8).unwrap()[0].t, two[0].t);
}

#[tokio::test]
async fn invalid_arguments() {
    let in_ = cn_stock("SSE", "600795");
    let mut c = TdxConn(None);
    for (category, start, count) in [(7, 0, 800), (8, 65536, 800), (8, 0, 0), (8, 0, 801)] {
        assert!(c.bars(&in_, category, start, count).await.is_err());
    }
    for bad in [cn_stock("SSE", "60079"), cn_stock("SSE", "60079x"), instrument_of("HKEX:00700").unwrap()] {
        assert!(c.bars(&bad, 8, 0, 800).await.is_err());
        assert!(c.quotes(&[bad]).await.is_err());
    }
    assert!(c.history(&in_, 8, 0, 0).await.unwrap().is_empty());
    assert!(c.request(&[]).await.is_err());
    assert!(c.quotes(&[]).await.is_err());
    assert!(c.quotes(&vec![in_; 81]).await.is_err());
}

pub(crate) fn quote_body(samples: &[(u8, &str, i64, i64)]) -> Vec<u8> {
    let mut body = 0xcbb1u16.to_le_bytes().to_vec();
    body.extend((samples.len() as u16).to_le_bytes());
    for &(market, code, now, diff) in samples {
        body.push(market);
        body.extend(code.as_bytes());
        body.extend(2709u16.to_le_bytes());
        for v in [now, diff, -10, 20, -30, 103000000, now.wrapping_neg(), 10000, 1234] {
            price(&mut body, v);
        }
        body.extend(54321f32.to_bits().to_le_bytes());
        for k in 0..24 {
            price(&mut body, k * 100 - 200);
        }
        body.extend(234u16.to_le_bytes());
        for v in [1234567, -4, 8192, 63] {
            price(&mut body, v);
        }
        body.extend([55, 0, 219, 3]);
    }
    body
}

fn quote(body: &[u8], ins: &[&Instrument]) -> anyhow::Result<Vec<Ticker>> {
    tdx_quote_body(body, &ins.iter().map(|&i| (i.ticker.clone(), i)).collect())
}

fn ticker(id: &str, last: f64, open: f64) -> Ticker {
    Ticker { symbol: id.into(), last, open, quote_volume: 0.0 }
}

// Answers every market asked for with the same price.
fn echo_quotes(p: &[u8]) -> Vec<u8> {
    let samples: Vec<_> = p[22..].chunks(7).map(|r| (r[0], std::str::from_utf8(&r[1..]).unwrap(), 542, 4)).collect();
    frame(0x053e, &quote_body(&samples), true)
}

#[tokio::test]
async fn quote_protocol_and_batches() {
    let batches: Arc<Mutex<Vec<usize>>> = Arc::default();
    let log = batches.clone();
    let address = server(move |p| {
        let n = usize::from(le16(p, 20));
        assert_eq!((le16(p, 0), le32(p, 2), le32(p, 10), le32(p, 14), le16(p, 18)), (0x010c, 0x02006320, 0x0005053e, 0, 0));
        assert!((1..=80).contains(&n) && p.len() == 22 + 7 * n);
        assert_eq!((usize::from(le16(p, 6)), usize::from(le16(p, 8))), (12 + 7 * n, 12 + 7 * n));
        log.lock().push(n);
        Some(echo_quotes(p))
    });
    let ids: Vec<String> =
        (0..163).map(|i| if i % 2 == 0 { format!("SSE:{:06}", 600000 + i) } else { format!("SZSE:{i:06}") }).collect();
    let mut asked = ids.clone();
    asked.extend([ids[0].clone(), "HKEX:00700".into(), "bad".into()]);
    let got = tdx_source(address).tdx_quotes(&asked).await.unwrap();
    assert_eq!(got, ids.iter().map(|id| ticker(id, 5.42, 5.46)).collect::<Vec<_>>());
    assert_eq!(*batches.lock(), [80, 80, 3]);
}

#[test]
fn quote_prices_and_malformed_responses() {
    let in_ = instrument_of("SSE:600795").unwrap();
    for (now, diff, want) in [(2700, -175, Some((27.0, 25.25))), (542, 4, Some((5.42, 5.46))), (542, -542, Some((5.42, 5.42))), (0, 0, None)] {
        let got = quote(&quote_body(&[(1, "600795", now, diff)]), &[&in_]).unwrap();
        assert_eq!(got, want.map(|(l, o)| ticker(&in_.id, l, o)).into_iter().collect::<Vec<_>>());
    }
    let sz = instrument_of("SZSE:000001").unwrap();
    let body = quote_body(&[(0, "000001", 1000, 10)]);
    for n in 0..body.len() {
        assert!(quote(&body[..n], &[&sz]).is_err(), "{n}");
    }
    for bad in [
        [body.clone(), vec![0]].concat(),
        quote_body(&[(0, "000001", -1, 10)]),
        quote_body(&[(0, "000001", 1, -10)]),
        quote_body(&[(0, "000001", i64::MAX, 1)]),
        quote_body(&[(0, "000001", 1, 10), (0, "000001", 1, 10)]),
    ] {
        assert!(quote(&bad, &[&sz]).is_err(), "{bad:?}");
    }
    // TDX answers a code it does not list with another market's record: it is
    // read past, as a second one of a market asked for is.
    for body in [quote_body(&[(0, "000001", 1000, 10), (1, "600839", 500, 1)]), quote_body(&[(0, "000001", 1000, 10), (0, "000001", 1, 10)])] {
        let got = quote(&body, &[&sz, &in_]).unwrap();
        assert!(got.len() == 1 && got[0].symbol == sz.id && got[0].last == 10.0, "{got:?}");
    }
}

#[test]
fn quote_security_units() {
    for (id, now, diff, last, base) in [
        ("SSE:510300", 4077, -17, 4.077, 4.060),
        ("SZSE:159915", 2392, 8, 2.392, 2.400),
        ("SSE:588000", 1234, -34, 1.234, 1.200),
        ("SSE:501018", 1234, -34, 1.234, 1.200),
        ("SSE:520000", 1234, -34, 1.234, 1.200),
        ("SSE:530000", 1234, -34, 1.234, 1.200),
        ("SSE:550000", 1234, -34, 1.234, 1.200),
        ("SSE:560050", 1234, -34, 1.234, 1.200),
        ("SZSE:161725", 1234, -34, 1.234, 1.200),
        ("SZSE:180101", 1234, -34, 1.234, 1.200),
        ("SSE:900901", 1234, -34, 1.234, 1.200),
        ("SZSE:200002", 2700, -175, 27.0, 25.25),
        ("SSE:113052", 1106400, -6400, 110.64, 110.0),
        ("SSE:110059", 1234567, 433, 123.4567, 123.5),
        ("SSE:118001", 1098765, -8765, 109.8765, 109.0),
        ("SZSE:123001", 1234567, 433, 123.4567, 123.5),
        ("SZSE:127001", 1098765, -8765, 109.8765, 109.0),
        ("SZSE:128001", 1106400, -6400, 110.64, 110.0),
        ("SSE:600795", 542, 4, 5.42, 5.46),
        ("SSE:688001", 2700, -175, 27.0, 25.25),
        ("SZSE:000001", 1050, -50, 10.5, 10.0),
        ("SZSE:300001", 2700, -175, 27.0, 25.25),
        ("SSE:000001", 407712, -1712, 4077.12, 4060.0),
        ("SSE:000905", 570751, -751, 5707.51, 5700.0),
        ("SZSE:399001", 1234567, -4567, 12345.67, 12300.0),
        ("SZSE:399300", 407712, -1712, 4077.12, 4060.0),
    ] {
        let in_ = instrument_of(id).unwrap();
        let body = quote_body(&[(tdx_market(&in_).unwrap(), &in_.code, now, diff)]);
        let got = quote(&body, &[&in_]).unwrap();
        assert_eq!(got, [ticker(id, last, base)]);
        let other = Instrument { tick: 1.0, index: !in_.index, ..in_.clone() };
        assert_eq!(quote(&body, &[&other]).unwrap(), got);
    }
    for id in ["SSE:999999", "SZSE:999999", "SSE:204001", "SZSE:131810", "SSE:100001", "SZSE:100001", "SSE:159915", "SZSE:510300", "SZSE:113052", "SSE:123001"] {
        let (ex, code) = id.split_once(':').unwrap();
        let market = tdx_market(&cn_stock(ex, code)).unwrap();
        assert!(tdx_quote_divisor(market, code).is_err(), "{id}");
    }
}

#[tokio::test]
async fn quote_backup_and_failures() {
    let id = vec!["SSE:600795".to_owned()];
    let broken = server(|_| None).leak();
    let good = server(|_| Some(frame(0x053e, &quote_body(&[(1, "600795", 500, 1)]), false))).leak();
    TEST_SERVERS.set(vec![broken, good]);
    let e = Eastmoney { a_share_source: AShareSource::Tdx, ..Default::default() };
    assert_eq!(e.quotes(&id).await.unwrap(), [ticker(&id[0], 5.0, 5.01)]);

    // A failed second batch is not swallowed.
    let calls = Mutex::new(0);
    let address = server(move |p| {
        let mut n = calls.lock();
        *n += 1;
        (*n != 2).then(|| echo_quotes(p))
    });
    let ids: Vec<String> = (0..81).map(|i| format!("SSE:{}", 600000 + i)).collect();
    assert!(tdx_source(address).quotes(&ids).await.is_err());

    // A market of unknown units goes unpriced and the others still come.
    let address = server(|p| {
        assert!(!p.windows(6).any(|w| w == b"204001"));
        Some(frame(0x053e, &quote_body(&[(1, "510300", 4077, -17)]), true))
    });
    let got = tdx_source(address).quotes(&["SSE:510300".into(), "SSE:204001".into()]).await.unwrap();
    assert_eq!(got, [ticker("SSE:510300", 4.077, 4.060)]);
}

#[tokio::test]
async fn answers_past_a_short_history() {
    let in_ = instrument_of("SSE:600795").unwrap();
    let all = rows(1000);
    let (short, _) = history_server(&in_, &all[500..]);
    let (long, _) = history_server(&in_, &all);
    let (short, long, broken) = (&*short.leak(), &*long.leak(), &*server(|_| None).leak());
    let e = Eastmoney::default();
    TEST_SERVERS.set(vec![short, long]);
    assert_eq!(e.tdx_period_klines(&in_, "1m", 0, 1000).await.unwrap(), all);
    TEST_SERVERS.set(vec![broken, long]);
    assert_eq!(e.tdx_period_klines(&in_, "1m", 0, 1000).await.unwrap(), all);
    // A failure is not a history boundary.
    for servers in [vec![short, broken], vec![broken, short]] {
        TEST_SERVERS.set(servers);
        assert!(e.tdx_period_klines(&in_, "1m", 0, 1000).await.is_err());
    }
}

#[test]
fn public_history_is_off_for_offline_feeds() {
    let local = || "http://127.0.0.1".to_owned();
    for e in [
        Eastmoney::default(),
        Eastmoney { his: local(), minute_history: true, ..Default::default() },
        Eastmoney { push: local(), minute_history: true, ..Default::default() },
    ] {
        assert!(!e.has_tdx(), "{e:?}");
    }
    assert!(Eastmoney { minute_history: true, ..Default::default() }.has_tdx());
    assert!(Eastmoney { his: local(), tdx: "127.0.0.1:7709".into(), ..Default::default() }.has_tdx());
}

#[tokio::test]
async fn minute_prices_stay_unadjusted() {
    let in_ = instrument_of("SZSE:000001").unwrap();
    let all = rows(1000);
    let (address, _) = history_server(&in_, &all);
    for adjustment in [PriceAdjustment::Forward, PriceAdjustment::Backward, PriceAdjustment::None] {
        let e = Eastmoney { adjustment, tdx: address.clone(), ..Default::default() };
        assert_eq!(e.tdx_period_klines(&in_, "1m", 0, 1000).await.unwrap(), all);
    }
}

#[tokio::test]
async fn index_feed_klines() {
    for (id, index) in [("SSE:000905", true), ("SZSE:399300", true), ("SSE:000016", true), ("SSE:600795", false), ("SZSE:300750", false)] {
        let in_ = instrument_of(id).unwrap();
        assert_eq!(in_.index, index, "{id}");
        let mut want = rows(3);
        let (address, _) = history_server(&in_, &want);
        if index {
            want.iter_mut().for_each(|b| b.v = 0.0);
        }
        let got = tdx_source(address).klines(id, "1m", want[1].t, 3).await.unwrap();
        assert_eq!(got, want[..2], "{id}");
    }
}

#[tokio::test]
async fn native_periods_and_boundaries() {
    for (interval, category, minutes) in [("1m", 8, 1), ("5m", 0, 5), ("15m", 1, 15), ("30m", 2, 30), ("1h", 3, 60), ("1d", 9, 0), ("1w", 5, 0), ("1M", 6, 0)] {
        let all: Vec<Bar> = if minutes > 0 {
            rows(1800 * minutes).into_iter().step_by(minutes).map(|b| Bar { v: 100.0, ..b }).collect()
        } else {
            let mut day = NaiveDate::from_ymd_opt(2020, 1, if interval == "1M" { 1 } else { 6 }).unwrap();
            (0..1800)
                .map(|_| {
                    let t = local_ms(SHANGHAI, day.and_hms_opt(9, 30, 0).unwrap());
                    day = match interval {
                        "1d" => day + chrono::TimeDelta::days(1),
                        "1w" => day + chrono::TimeDelta::days(7),
                        _ => day.checked_add_months(chrono::Months::new(1)).unwrap(),
                    };
                    Bar { t, o: 10.0, c: 11.0, h: 12.0, l: 9.0, v: 100.0, buy: 0.0 }
                })
                .collect()
        };
        let in_ = instrument_of("SZSE:000001").unwrap();
        let served = all.clone();
        let address = server(move |p| {
            assert_eq!(le16(p, 20), category);
            let last = served.len().saturating_sub(usize::from(le16(p, 24)));
            let first = last.saturating_sub(usize::from(le16(p, 26)));
            Some(frame(0x052d, &bars_body(&served[first..last], false, category), true))
        });
        let e = tdx_source(address);
        for last in [0usize, 799, 800, 1799] {
            for offset in [-1i64, 0, 1] {
                let upto = if offset < 0 { last } else { last + 1 };
                let mut want = all[upto.saturating_sub(1000)..upto].to_vec();
                if minutes == 0 {
                    want.iter_mut().for_each(|b| b.v *= 100.0);
                }
                let got = e.klines(&in_.id, interval, all[last].t + offset, 1000).await.unwrap();
                assert_eq!(got, want, "{interval} last {last} offset {offset}");
            }
        }
    }
}

#[tokio::test]
async fn custom_session_periods() {
    let cases: [(&str, u16, usize, &[(u32, u32, f64)]); 9] = [
        ("3m", 8, 1, &[(9, 30, 300.0), (9, 33, 300.0)]),
        ("2h", 3, 60, &[(9, 30, 200.0), (13, 0, 200.0)]),
        ("4h", 3, 60, &[(9, 30, 400.0)]),
        ("12h", 3, 60, &[(9, 30, 400.0)]),
        ("7m", 8, 1, &[(9, 30, 700.0), (11, 29, 100.0), (13, 0, 700.0)]),
        ("45m", 1, 15, &[(9, 30, 300.0), (11, 0, 200.0), (13, 0, 300.0)]),
        ("90m", 2, 30, &[(9, 30, 300.0), (11, 0, 100.0), (13, 0, 300.0)]),
        ("6h", 3, 60, &[(9, 30, 200.0), (13, 0, 200.0)]),
        ("24h", 3, 60, &[(9, 30, 200.0), (13, 0, 200.0)]),
    ];
    let in_ = instrument_of("SSE:600795").unwrap();
    for (interval, category, base, starts) in cases {
        assert_eq!(tdx_plan_of(interval).unwrap().category, category, "{interval}");
        let all: Vec<Bar> = rows(3 * 240).into_iter().step_by(base).map(|b| Bar { v: 100.0, ..b }).collect();
        let (address, _) = history_server(&in_, &all);
        let e = tdx_source(address);
        let got = e.klines(&in_.id, interval, 0, 1000).await.unwrap();
        for &(h, m, volume) in starts {
            let end = at("2026-07-21", h, m);
            let b = *got.iter().find(|b| b.t == end).unwrap_or_else(|| panic!("{interval} {h}:{m}: {got:?}"));
            assert_eq!(b.v, volume, "{interval} {h}:{m}");
            assert_eq!(e.klines(&in_.id, interval, end, 1).await.unwrap(), [b]);
            assert!(e.klines(&in_.id, interval, end - 1, 1).await.unwrap().iter().all(|b| b.t < end));
        }
    }
    assert!(tdx_plan_of("1440m").is_none(), "noncanonical keys are rejected");
    let (address, _) = history_server(&in_, &rows(240)[1..]);
    let got = tdx_source(address).klines(&in_.id, "3m", 0, 1000).await.unwrap();
    assert_eq!((got.len(), got[0].t, got[0].v), (79, rows(3)[0].t + 180_000, 3.0 * 715200.0));
}

#[tokio::test]
async fn stock_calendar_volume_is_shares() {
    let in_ = instrument_of("SSE:600795").unwrap();
    let day = Bar { t: at("2026-12-18", 9, 30), o: 5.31, h: 5.36, l: 5.26, c: 5.34, v: 1206477.0, buy: 0.0 };
    let (address, _) = history_server(&in_, &[day]);
    for interval in ["1d", "1w", "1M", "2d", "2w", "3M"] {
        let got = tdx_source(address.clone()).klines(&in_.id, interval, 0, 10).await.unwrap();
        assert!(got.len() == 1 && got[0].v == 120647700.0 && got[0].o == 5.31 && got[0].c == 5.34, "{interval}: {got:?}");
    }
}

#[test]
fn index_extrema_wire_rounding() {
    let in_ = instrument_of("SSE:000001").unwrap();
    let mut row = Bar { t: at("2026-12-18", 9, 30), o: 3631.86, h: 3632.58, l: 3631.16, c: 3632.59, v: 100.0, buy: 0.0 };
    assert_eq!(tdx_bars(&bars_body(&[row], true, 0), &in_, 0).unwrap(), [row]);
    row.h -= 0.01;
    assert!(tdx_bars(&bars_body(&[row], true, 0), &in_, 0).is_err());
    row.h += 0.01;
    let stock = Instrument { index: false, ..in_ };
    assert!(tdx_bars(&bars_body(&[row], false, 0), &stock, 0).is_err());
}

// An Eastmoney with a minute bar from Eastmoney, from Tencent, from both, from
// neither or failing, and the TDX server `tdx`.
fn fallback(provider: &'static str, tdx: String) -> (Eastmoney, Vec<Bar>) {
    let all = rows(3);
    let stamp = |i: usize, f: &str| local(SHANGHAI, all[i].t + 60_000).format(f).to_string();
    let (east, qq) = (stamp(2, "%Y-%m-%d %H:%M"), stamp(1, "%Y%m%d%H%M"));
    let http = Stub::http(move |r| {
        if provider == "failed" {
            return Ok(Response::status(503, "offline"));
        }
        Ok(Response::ok(match (r.url.starts_with("http://east"), provider) {
            (true, "east" | "both") => format!(r#"{{"data":{{"klines":["{east},5.23,5.21,5.24,5.19,7152"]}}}}"#),
            (true, _) => r#"{"data":{"klines":[]}}"#.into(),
            (false, "tencent" | "both") => {
                format!(r#"{{"data":{{"sh600795":{{"m1":[["{qq}","5.23","5.21","5.24","5.19","7152"]]}}}}}}"#)
            }
            (false, _) => r#"{"data":{"sh600795":{"m1":[]}}}"#.into(),
        }))
    });
    // A host of its own: the rest after a failure is kept per server for all.
    static HOST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = HOST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut want = Vec::new();
    if matches!(provider, "tencent" | "both") {
        want.push(all[1]);
    }
    if matches!(provider, "east" | "both") {
        want.push(all[2]);
    }
    let e = Eastmoney {
        adjustment: PriceAdjustment::None,
        http,
        his: format!("http://east{n}.fallback.test"),
        tencent: format!("http://tencent{n}.fallback.test"),
        tdx,
        ..Default::default()
    };
    (e, want)
}

#[tokio::test]
async fn auto_keeps_http_bars_when_tdx_fails() {
    let refused = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let end = rows(3)[2].t;
    for provider in ["east", "tencent", "both", "empty", "failed"] {
        let (e, want) = fallback(provider, refused.clone());
        let got = e.klines("SSE:600795", "1m", end, 3).await;
        if want.is_empty() {
            let err = format!("{:#}", got.unwrap_err());
            assert!(err.contains("tdx dial"), "{err}");
            assert!(provider != "failed" || err.contains("eastmoney") && err.contains("tencent"), "{err}");
        } else {
            assert_eq!(got.unwrap(), want, "{provider}");
        }
    }
    let (mut e, _) = fallback("both", refused);
    e.a_share_source = AShareSource::Tdx;
    assert!(e.klines("SSE:600795", "1m", 0, 3).await.is_err());
    let (e, _) = fallback("empty", server(|_| Some(frame(0x052d, &[0, 0], false))));
    assert!(e.klines("SSE:600795", "1m", 0, 3).await.unwrap().is_empty());
}

// Takes TDX_TIMEOUT: a stalled node uses the whole budget, and no other is tried.
#[tokio::test]
async fn auto_uses_one_history_budget() {
    let stalled = server(|_| {
        std::thread::sleep(TDX_TIMEOUT + Duration::from_secs(2));
        None
    });
    let later: Arc<Mutex<usize>> = Arc::default();
    let log = later.clone();
    let other = server(move |_| {
        *log.lock() += 1;
        None
    });
    TEST_SERVERS.set(vec![stalled.leak(), other.leak()]);
    let (mut e, want) = fallback("tencent", String::new());
    (e.his, e.minute_history) = (String::new(), true);
    // Eastmoney's own host now, which the stub answers as Tencent's: it has no bars there.
    assert_eq!(e.klines("SSE:600795", "1m", 0, 3).await.unwrap(), want);
    assert_eq!(*later.lock(), 0);
}

/// `n` bars of `step` minutes of the stock's minutes, volume 100 each.
fn period_rows(n: usize, step: usize) -> Vec<Bar> {
    rows(n * step).into_iter().step_by(step).map(|b| Bar { v: 100.0, ..b }).collect()
}

fn step_minutes(interval: &str) -> usize {
    let p = tdx_plan_of(interval).unwrap();
    (tdx_period(p.category).unwrap().step.as_secs() / 60) as usize
}

#[tokio::test]
async fn answers_beyond_tencent_minute_boundary() {
    let in_ = instrument_of("SSE:600795").unwrap();
    let all = rows(23520);
    let (address, _) = history_server(&in_, &all);
    let boundary = at("2026-11-12", 9, 30);
    let m1: Vec<[&'static str; 6]> = all
        .iter()
        .filter(|b| b.t >= boundary)
        .map(|b| {
            let stamp: &'static str = local(SHANGHAI, b.t + 60_000).format("%Y%m%d%H%M").to_string().leak();
            [stamp, "5.23", "5.21", "5.24", "5.19", "7152"]
        })
        .collect();
    let f = crate::tencent::tests::FakeTencent { mkline: std::collections::HashMap::from([("sh600795/m1", m1)]), ..Default::default() };
    let http = Stub::http(move |r| {
        if r.url.starts_with("http://his.boundary.test") {
            return Err(rb_net::NetError::Io("EOF".into()));
        }
        Ok(f.answer(&r.url))
    });
    let mut e = Eastmoney {
        http,
        his: "http://his.boundary.test".into(),
        push: "http://his.boundary.test".into(),
        tencent: "http://qq.boundary.test".into(),
        adjustment: PriceAdjustment::None,
        ..Default::default()
    };
    assert!(e.klines(&in_.id, "1m", boundary - 1, 1000).await.unwrap().is_empty());
    e.tdx = address;
    let page = e.klines(&in_.id, "1m", boundary - 1, 1000).await.unwrap();
    assert_eq!(page.len(), 1000);
    assert!(page[999].t < boundary);
    let (mut end, mut total) = (0, 0);
    for _ in 0..30 {
        let got = e.klines(&in_.id, "1m", end, 1000).await.unwrap();
        for (i, b) in got.iter().enumerate() {
            assert!((i == 0 || b.t > got[i - 1].t) && (end == 0 || b.t <= end) && b.v == 715200.0, "bar {i}: {b:?}");
        }
        total += got.len();
        if let Some(first) = got.first() {
            end = first.t - 1;
        }
        if got.len() < 1000 {
            assert_eq!((end, total), (all[0].t - 1, all.len()), "lost minute history");
            return;
        }
    }
    panic!("never reached the start of the minute history");
}

#[tokio::test]
async fn index_auto_extends_http_history() {
    for (n, id) in ["SSE:000905", "SSE:000016", "SZSE:399300"].into_iter().enumerate() {
        let in_ = instrument_of(id).unwrap();
        let all = rows(5);
        let (address, _) = history_server(&in_, &all);
        let stamp = |f: &str, t: i64| local(SHANGHAI, t).format(f).to_string();
        let t = all[3].t + 60_000;
        let line = format!(r#"{{"data":{{"klines":["{},5.23,5.21,5.24,5.19,7152"]}}}}"#, stamp("%Y-%m-%d %H:%M", t));
        let key: &'static str = format!("{}/m1", crate::tencent::tencent_code(&in_)).leak();
        let before: &'static str = stamp("%Y%m%d%H%M", t - 60_000).leak();
        let f = crate::tencent::tests::FakeTencent {
            mkline: std::collections::HashMap::from([(key, vec![[before, "5.23", "5.21", "5.24", "5.19", "7152"]])]),
            ..Default::default()
        };
        let secid = format!("secid={}", in_.ticker);
        let http = Stub::http(move |r| {
            if r.url.starts_with("http://east") {
                assert!(r.url.contains(&secid), "wrong instrument: {}", r.url);
                return Ok(Response::ok(line.clone()));
            }
            Ok(f.answer(&r.url))
        });
        let e = Eastmoney {
            adjustment: PriceAdjustment::None,
            http,
            his: format!("http://east{n}.index.test"),
            tencent: format!("http://qq{n}.index.test"),
            tdx: address,
            ..Default::default()
        };
        let mut want = all[..4].to_vec();
        (want[0].v, want[1].v) = (0.0, 0.0);
        let got = e.klines(id, "1m", all[3].t, 4).await.unwrap();
        assert_eq!(got, want, "{id}");
        assert_eq!(e.klines(id, "1m", got[1].t, 2).await.unwrap(), want[..2], "{id}");
    }
}

#[tokio::test]
async fn tencent_index_feed_uses_raw_fields() {
    for adjustment in [PriceAdjustment::Forward, PriceAdjustment::Backward, PriceAdjustment::None] {
        for id in ["SSE:000905", "SSE:000016", "SZSE:399300"] {
            let code = crate::tencent::tencent_code(&instrument_of(id).unwrap());
            let http = Stub::http(move |r| {
                let u = url::Url::parse(&r.url).unwrap();
                let param = u.query_pairs().find(|p| p.0 == "param").unwrap().1;
                assert!(param.starts_with(&format!("{code},day,")) && param.ends_with(','), "index asked adjusted bars: {param}");
                Ok(Response::ok(format!(
                    r#"{{"data":{{"{code}":{{"day":[["2026-07-21","3000","3001","3002","2999","12"]],"qfqday":[["2026-07-21","1","1","1","1","1"]]}}}}}}"#
                )))
            });
            let e = Eastmoney { a_share_source: AShareSource::Tencent, adjustment, http, his: "http://raw.index.test".into(), ..Default::default() };
            let want = Bar { t: at("2026-07-21", 9, 30), o: 3000.0, c: 3001.0, h: 3002.0, l: 2999.0, v: 1200.0, buy: 0.0 };
            assert_eq!(e.klines(id, "1d", 0, 1).await.unwrap(), [want], "{id} {adjustment:?}");
        }
    }
}

#[test]
fn calendar_close_dates_normalize() {
    let in_ = instrument_of("SSE:000001").unwrap();
    for (category, date, want) in [(9, "2026-12-11", "2026-12-11"), (5, "2026-12-11", "2026-12-07"), (6, "2026-12-31", "2026-12-01")] {
        let row = Bar { t: at(date, 0, 0), o: 2.0, c: 3.0, h: 4.0, l: 1.0, v: 500.0, buy: 0.0 };
        let got = tdx_bars(&bars_body(&[row], true, category), &in_, category).unwrap();
        assert_eq!((got.len(), got[0].t), (1, at(want, 9, 30)), "category {category}");
    }
}

#[tokio::test]
async fn period_failure_is_not_exhaustion() {
    for interval in ["5m", "1h", "4h", "1d", "1w", "1M"] {
        let e = tdx_source(server(|_| None));
        let got = e.klines("SSE:600795", interval, 0, 1000).await;
        assert!(got.is_err(), "{interval}: failure became exhaustion: {got:?}");
    }
}

#[tokio::test]
async fn index_volume_and_calendar_grouping() {
    let in_ = instrument_of("SSE:000001").unwrap();
    for interval in ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "12h", "1d", "1w", "1M", "2d", "2w", "3M"] {
        let unit = interval.chars().last().unwrap();
        let all: Vec<Bar> = if unit == 'm' || unit == 'h' {
            let step = step_minutes(interval);
            period_rows(720 / step, step)
        } else {
            let mut day = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
            (0..9)
                .map(|_| {
                    let t = local_ms(SHANGHAI, day.and_hms_opt(9, 30, 0).unwrap());
                    day = match unit {
                        'd' => day + chrono::TimeDelta::days(1),
                        'w' => day + chrono::TimeDelta::days(7),
                        _ => day.checked_add_months(chrono::Months::new(1)).unwrap(),
                    };
                    Bar { t, o: 100.0, c: 101.0, h: 102.0, l: 99.0, v: 1000.0, buy: 0.0 }
                })
                .collect()
        };
        let (address, _) = history_server(&in_, &all);
        let got = tdx_source(address).klines(&in_.id, interval, 0, 100).await.unwrap();
        assert!(!got.is_empty() && got.iter().all(|b| b.v == 0.0), "{interval}: {got:?}");
        if interval == "3M" {
            let b = got[0];
            assert_eq!((got.len(), b.t, b.o, b.c, b.h, b.l), (3, all[0].t, 100.0, 101.0, 102.0, 99.0));
        }
    }
}

#[tokio::test]
async fn custom_pagination_across_old_history() {
    let in_ = instrument_of("SSE:600795").unwrap();
    for interval in ["3m", "7m", "45m", "2h", "4h", "12h"] {
        let step = step_minutes(interval);
        let (address, _) = history_server(&in_, &period_rows(24000 / step, step));
        let e = tdx_source(address);
        let all = e.klines(&in_.id, interval, 0, 30000).await.unwrap();
        let mut pages: Vec<Bar> = Vec::new();
        let mut end = 0;
        for _ in 0..120 {
            let got = e.klines(&in_.id, interval, end, 97).await.unwrap();
            let n = got.len();
            if let Some(first) = got.first() {
                end = first.t - 1;
            }
            pages.splice(0..0, got);
            if n < 97 {
                break;
            }
        }
        assert!(!all.is_empty() && pages == all, "{interval}: pages {} whole {}", pages.len(), all.len());
    }
}

#[tokio::test]
async fn strict_quote_empty_and_error() {
    for (n, source) in [AShareSource::Eastmoney, AShareSource::Tencent, AShareSource::Tdx].into_iter().enumerate() {
        for failure in [false, true] {
            let http = Stub::http(move |r| {
                let path = url::Url::parse(&r.url).unwrap().path().to_owned();
                assert!(
                    source == AShareSource::Eastmoney && path == "/api/qt/ulist.np/get" || source == AShareSource::Tencent && path == "/q=sh600795",
                    "cross-provider quote: {}",
                    r.url
                );
                Ok(match (failure, source) {
                    (true, _) => Response::status(503, "failed"),
                    (false, AShareSource::Eastmoney) => Response::ok(r#"{"data":{"diff":[]}}"#),
                    _ => Response::ok(""),
                })
            });
            let address = server(move |_| {
                assert_eq!(source, AShareSource::Tdx, "quote crossed to TDX");
                (!failure).then(|| frame(0x053e, &quote_body(&[]), false))
            });
            let host = format!("http://strict{n}{failure}.quote.test");
            let e = Eastmoney { a_share_source: source, http, his: host.clone(), push: host.clone(), tencent: host, tdx: address, ..Default::default() };
            let got = e.quotes(&["SSE:600795".to_owned()]).await;
            assert_eq!(got.is_err(), failure, "{source:?} {failure}: {got:?}");
            assert!(got.unwrap_or_default().is_empty());
        }
    }
}

#[test]
fn quote_security_suspension() {
    for id in ["SSE:600795", "SZSE:000001", "SSE:510300", "SZSE:159915", "SSE:113052", "SZSE:127045", "SSE:000001", "SZSE:399001"] {
        let in_ = instrument_of(id).unwrap();
        let market = tdx_market(&in_).unwrap();
        for (now, diff) in [(100000, -100000), (100000, 0), (0, 0)] {
            let got = quote(&quote_body(&[(market, &in_.code, now, diff)]), &[&in_]).unwrap();
            if now == 0 {
                assert!(got.is_empty(), "{id}: suspended quote: {got:?}");
            } else {
                assert!(got.len() == 1 && got[0].last == got[0].open && got[0].change() == 0.0, "{id}: {got:?}");
            }
        }
    }
}

#[tokio::test]
async fn quote_unsupported_batch_and_mixed_units() {
    let known = instrument_of("SSE:510300").unwrap();
    let unknown = cn_stock("SSE", "204001");
    for price in [0, 100000] {
        let body = quote_body(&[(1, "510300", 4077, -17), (1, "204001", price, 0)]);
        assert!(quote(&body, &[&known, &unknown]).is_err(), "partial or guessed quotes");
    }
    assert!(TdxConn(None).quotes(&[known, unknown]).await.is_err());

    let ids = ["SSE:600795", "SZSE:000001", "SSE:510300", "SZSE:159915", "SSE:113052", "SZSE:127045", "SSE:000001", "SZSE:399001", "SSE:111016"];
    let address = server(|_| {
        let samples = [
            (1, "600795", 542, 4), (0, "000001", 1050, -50),
            (1, "510300", 4077, -17), (0, "159915", 2392, 8),
            (1, "113052", 1106400, -6400), (0, "127045", 1234567, 433),
            (1, "000001", 407712, -1712), (0, "399001", 1234567, -4567),
            (1, "111016", 1232500, -2500),
        ];
        Some(frame(0x053e, &quote_body(&samples), true))
    });
    let want = [(5.42, 5.46), (10.50, 10.00), (4.077, 4.060), (2.392, 2.400), (110.64, 110.00), (123.4567, 123.5000), (4077.12, 4060.00), (12345.67, 12300.00), (123.25, 123.00)];
    let want: Vec<Ticker> = ids.iter().zip(want).map(|(id, (last, open))| ticker(id, last, open)).collect();
    let got = tdx_source(address).quotes(&ids.map(String::from)).await.unwrap();
    assert_eq!(got, want);
}
