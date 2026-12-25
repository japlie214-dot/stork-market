//! Binance's daily trade archives (archive.go).

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, anyhow, bail};
use chrono::DateTime;
use futures_util::StreamExt;
use rb_net::{Http, Request};
use tokio::sync::mpsc;

use crate::{
    binance::Binance,
    feed::OnTrade,
    market::status_line,
    perp::{Perp, perp_symbol},
    rest::{StatusError, retry_after},
    trades::Trade,
};

/// A day Binance has not published the trades archive of: today, and yesterday
/// until some hours into today.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("binance: no trades archive for the day")]
pub struct NoArchive;

const BINANCE_ARCHIVE: &str = "https://data.binance.vision";
const DAY_MS: i64 = 86_400_000;
const MAX_ARCHIVE: u64 = 1 << 30;
// An API call's timeout is far shorter than a download's.
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(600);
// The longest CSV line read, Go's bufio.Scanner's.
const MAX_LINE: u64 = 64 << 10;

impl Binance {
    /// Calls `f` with each of the pair's trades on the UTC day opening at `day`
    /// (Unix ms), oldest first, from Binance's daily archive of them.
    pub async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        let dir = format!("{}/data/spot/daily/aggTrades/", archive_base(&self.archive));
        day_trades(&self.http, &dir, symbol, day, &std::env::temp_dir(), f).await
    }
}

impl Perp {
    /// Calls `f` with each of the perpetual's trades on the UTC day opening at
    /// `day`, as [`Binance::day_trades`].
    pub async fn day_trades(&self, symbol: &str, day: i64, f: OnTrade<'_>) -> anyhow::Result<()> {
        let dir = format!("{}/data/futures/um/daily/aggTrades/", archive_base(&self.archive));
        day_trades(&self.http, &dir, perp_symbol(symbol), day, &std::env::temp_dir(), f).await
    }
}

fn archive_base(host: &str) -> &str {
    if host.is_empty() { BINANCE_ARCHIVE } else { host }
}

/// Downloads the day's zip into a file of `tmp`, removed on return, and reads
/// it.
async fn day_trades(http: &Http, dir: &str, sym: &str, day: i64, tmp: &Path, f: OnTrade<'_>) -> anyhow::Result<()> {
    let date = DateTime::from_timestamp_millis(day).filter(|_| day % DAY_MS == 0);
    let Some(date) = date else { bail!("binance archive: {day} is not a UTC day's start") };
    let name = format!("{sym}-aggTrades-{}", date.format("%Y-%m-%d"));
    let context = || format!("binance archive {name}");

    let download = async {
        let req = Request::get(format!("{dir}{sym}/{name}.zip")).header("User-Agent", "Mozilla/5.0").timeout(ARCHIVE_TIMEOUT);
        let mut res = http.stream(req).await.with_context(context)?;
        match res.head.status {
            200 => {}
            404 => return Err(anyhow::Error::new(NoArchive).context(name.clone())),
            code => {
                return Err(StatusError {
                    code,
                    text: format!("binance archive {name}: {}", status_line(code)),
                    retry_after: retry_after(res.head.header("Retry-After")),
                }
                .into());
            }
        }
        let mut file = tempfile::Builder::new().prefix("openbar-aggTrades-").suffix(".zip").tempfile_in(tmp).with_context(context)?;
        let mut size = 0;
        while let Some(chunk) = res.body.next().await {
            let chunk = chunk.with_context(context)?;
            size += chunk.len() as u64;
            if size > MAX_ARCHIVE {
                bail!("binance archive {name}: over {MAX_ARCHIVE} bytes");
            }
            file.write_all(&chunk).with_context(context)?;
        }
        file.flush().with_context(context)?;
        Ok(file)
    };
    // The client's timeout ends with the headers of a streamed body.
    let file = tokio::time::timeout(ARCHIVE_TIMEOUT, download).await.map_err(|_| anyhow!("binance archive {name}: timed out"))??;

    // Unzipping and parsing a busy day takes seconds: off the runtime's
    // threads, the trades handed back in batches.
    let zipped = file.reopen().with_context(context)?;
    let (tx, mut rx) = mpsc::channel::<Vec<Trade>>(4);
    let reader = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut zr = zip::ZipArchive::new(zipped)?;
        if zr.is_empty() {
            bail!("empty");
        }
        let entry = zr.by_index(0)?;
        let mut batch = Vec::with_capacity(4096);
        let parsed = parse_archive(BufReader::new(entry), |t| {
            batch.push(t);
            // A send fails only once the caller gave up.
            batch.len() < 4096 || tx.blocking_send(std::mem::replace(&mut batch, Vec::with_capacity(4096))).is_ok()
        });
        let _ = tx.blocking_send(batch);
        parsed
    });
    while let Some(batch) = rx.recv().await {
        batch.into_iter().for_each(&mut *f);
    }
    reader.await.with_context(context)?.with_context(context)
}

/// Reads an aggTrades archive's CSV, a header line or none: agg_trade_id,
/// price, quantity, first_trade_id, last_trade_id, transact_time,
/// is_buyer_maker. The time is in ms, or µs in newer files. `f` answers false
/// to stop.
fn parse_archive(mut r: impl BufRead, mut f: impl FnMut(Trade) -> bool) -> anyhow::Result<()> {
    let mut buf = Vec::new();
    for n in 1.. {
        buf.clear();
        if (&mut r).take(MAX_LINE).read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if buf.len() as u64 == MAX_LINE && buf.last() != Some(&b'\n') {
            bail!("line {n}: too long");
        }
        let line = buf.trim_ascii();
        if line.is_empty() || n == 1 && !line[0].is_ascii_digit() {
            continue; // the header
        }
        let cols: Vec<&[u8]> = line.split(|&b| b == b',').take(7).collect();
        if cols.len() < 7 {
            bail!("line {n}: {} columns, want 7", cols.len());
        }
        let trade = parse_row(&cols).with_context(|| format!("line {n}"))?;
        if !f(trade) {
            break;
        }
    }
    Ok(())
}

fn parse_row(cols: &[&[u8]]) -> anyhow::Result<Trade> {
    let col = |i: usize| String::from_utf8_lossy(cols[i]);
    fn num<T: std::str::FromStr>(s: &str) -> anyhow::Result<T> {
        s.parse().map_err(|_| anyhow!("parsing {}: invalid syntax", rb_lang::go::quote(s)))
    }
    let maker = match col(6).as_ref() {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => true,
        "0" | "f" | "F" | "FALSE" | "false" | "False" => false,
        s => bail!("parsing {}: invalid syntax", rb_lang::go::quote(s)),
    };
    let mut at: i64 = num(&col(5))?;
    if at > 100_000_000_000_000 {
        at /= 1000;
    }
    Ok(Trade { id: num(&col(0))?, t: at, price: num(&col(1))?, qty: num(&col(2))?, buy: !maker })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rb_net::{Response, Stub};
    use std::sync::Arc;

    fn zipped(name: &str, csv: &str) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(csv.as_bytes()).unwrap();
        w.finish().unwrap().into_inner()
    }

    // The archives are read with their header line or without, their times in
    // ms or in µs.
    #[tokio::test]
    async fn reads_archives() {
        const DAY: i64 = 1_796_688_000_000; // 2026-12-08
        let want = [
            Trade { id: 3609125783, t: DAY, price: 47394.4, qty: 0.002, buy: false },
            Trade { id: 3609125784, t: DAY + 1500, price: 47394.5, qty: 1.25, buy: true },
        ];
        let files = [
            (
                "ms, no header",
                "3609125783,47394.4,0.002,8475872788,8475872788,1796688000000,true\n\
                 3609125784,47394.5,1.25,8475872789,8475872790,1796688001500,false\n",
            ),
            (
                "µs, header",
                "agg_trade_id,price,quantity,first_trade_id,last_trade_id,transact_time,is_buyer_maker\r\n\
                 3609125783,47394.4,0.002,8475872788,8475872788,1796688000000000,True\r\n\
                 3609125784,47394.5,1.25,8475872789,8475872790,1796688001500123,False\r\n",
            ),
        ];
        for (name, csv) in files {
            let asked: Arc<Mutex<Vec<String>>> = Arc::default();
            let log = asked.clone();
            let body = zipped("BTCUSDT-aggTrades-2026-12-08.csv", csv);
            let p = Perp::new(Stub::http(move |r| {
                log.lock().push(r.url.clone());
                Ok(Response::ok(body.clone()))
            }));
            let mut got = Vec::new();
            p.day_trades("BTCUSDT.P", DAY, &mut |t| got.push(t)).await.unwrap();
            assert_eq!(got, want, "{name}");
            let u = "https://data.binance.vision/data/futures/um/daily/aggTrades/BTCUSDT/BTCUSDT-aggTrades-2026-12-08.zip";
            assert_eq!(*asked.lock(), [u], "{name}");
        }
    }

    #[tokio::test]
    async fn removes_download() {
        let dir = tempfile::tempdir().unwrap();
        let files = || std::fs::read_dir(dir.path()).unwrap().count();
        for (name, body, ok) in [
            ("complete", zipped("trades.csv", "1,2,3,4,5,6,false\n"), true),
            ("invalid zip", b"incomplete".to_vec(), false),
            ("invalid row", zipped("trades.csv", "1,2,x,4,5,6,false\n"), false),
        ] {
            let http = Stub::http(move |_| Ok(Response::ok(body.clone())));
            let mut count = 0;
            let got = day_trades(&http, "http://a.test/", "BTCUSDT", 0, dir.path(), &mut |t| {
                count += 1;
                assert_eq!(files(), 1, "download during decode");
                assert_eq!(t, Trade { id: 1, t: 6, price: 2.0, qty: 3.0, buy: true });
            })
            .await;
            assert_eq!((got.is_ok(), count == 1), (ok, ok), "{name}: {count} rows, {got:?}");
            assert_eq!(files(), 0, "{name}: after return");
        }
    }

    // A day not yet published answers 404: NoArchive, for the chart to page its
    // trades from the API instead.
    #[tokio::test]
    async fn unpublished() {
        let b = Binance::new(Stub::http(|r| {
            assert!(r.url.ends_with("/data/spot/daily/aggTrades/ETHUSDT/ETHUSDT-aggTrades-2026-12-09.zip"), "asked {}", r.url);
            Ok(Response::status(404, ""))
        }));
        let err = b.day_trades("ETHUSDT", 1_796_688_000_000 + DAY_MS, &mut |_| panic!("a trade from a 404")).await.unwrap_err();
        assert!(err.downcast_ref::<NoArchive>().is_some(), "{err:#}");
        assert!(b.day_trades("ETHUSDT", 1, &mut |_| {}).await.is_err());
    }

    #[tokio::test]
    async fn refused() {
        let b = Binance::new(Stub::http(|_| Ok(Response::status(418, ""))));
        let err = b.day_trades("ETHUSDT", 0, &mut |_| {}).await.unwrap_err();
        assert!(crate::rest::is_throttled(&err), "{err:#}");
        assert_eq!(err.to_string(), "binance archive ETHUSDT-aggTrades-1970-01-01: 418 I'm a teapot");
    }
}
