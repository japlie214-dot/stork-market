//! A market's whole order book, kept from a snapshot and the diffs after it
//! (book.go).

use std::{collections::BTreeMap, future::Future, pin::Pin};

use anyhow::Context;
use async_trait::async_trait;
use rb_net::Http;
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::{
    binance::{Binance, unexpected},
    depth::DepthLevel,
    feed::{BookStreamer, OnBook},
    market::{get, null_default, query},
    perp::{Perp, perp_symbol},
    ws::stream_from,
};

/// How many levels a side the snapshot a book starts from has: Binance weighs
/// 1000 at 10 for a spot pair, 20 for a perpetual.
pub const BOOK_SNAPSHOT_LIMIT: u32 = 1000;

/// A price as a key of a book's side.
#[derive(Debug, Clone, Copy)]
pub struct Price(pub f64);

impl PartialEq for Price {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Price {}
impl PartialOrd for Price {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Price {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// One side: quantities by price, ascending.
pub type Levels = BTreeMap<Price, f64>;

/// A message of Binance's diff depth stream: the levels that changed, to the
/// quantity they have now (0: gone), by the updates `first` to `last`; `prev`
/// is the last of the message before it, perpetuals' only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DepthDiff {
    pub first: i64,
    pub last: i64,
    pub prev: i64,
    pub bids: Vec<[f64; 2]>, // price, quantity
    pub asks: Vec<[f64; 2]>,
}

/// A market's whole order book, as a snapshot and the diffs after it make it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    pub bids: Levels,
    pub asks: Levels,
    /// The last update in it: the snapshot's, then each diff's last.
    pub id: i64,
    perp: bool,    // a perpetual's: its diffs chain by prev
    applied: bool, // a diff has been since the snapshot
}

/// A diff that does not follow on from the book: an update went missing, and
/// the book needs a snapshot again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("order book: an update went missing")]
pub struct BookGap;

impl Book {
    pub fn new(bids: Levels, asks: Levels, id: i64) -> Self {
        Self { bids, asks, id, perp: false, applied: false }
    }

    /// Brings the book up to date with `d`, as Binance's "how to manage a local
    /// order book" has it. A diff from before the book's updates changes
    /// nothing. The first after the snapshot must span the update after it (a
    /// spot pair's) or it (a perpetual's); a spot pair's next ones each begin
    /// at the update after the last, a perpetual's each name the last as
    /// `prev`.
    pub fn apply(&mut self, d: &DepthDiff) -> Result<(), BookGap> {
        if d.last < self.id || !self.perp && d.last == self.id {
            return Ok(());
        }
        let follows = match (self.applied, self.perp) {
            (false, true) => d.first <= self.id,
            (false, false) => d.first <= self.id + 1,
            (true, true) => d.prev == self.id,
            (true, false) => d.first == self.id + 1,
        };
        if !follows {
            return Err(BookGap);
        }
        set_levels(&mut self.bids, &d.bids);
        set_levels(&mut self.asks, &d.asks);
        (self.id, self.applied) = (d.last, true);
        Ok(())
    }

    /// The `n` levels a side nearest the middle, best first, their totals
    /// summed outward.
    pub fn top(&self, n: usize) -> (Vec<DepthLevel>, Vec<DepthLevel>) {
        (nearest(self.bids.iter().rev(), n), nearest(self.asks.iter(), n))
    }
}

pub fn set_levels(side: &mut Levels, levels: &[[f64; 2]]) {
    for &[p, q] in levels {
        if q > 0.0 {
            side.insert(Price(p), q);
        } else {
            side.remove(&Price(p));
        }
    }
}

fn nearest<'a>(side: impl Iterator<Item = (&'a Price, &'a f64)>, n: usize) -> Vec<DepthLevel> {
    let mut cum = 0.0;
    side.take(n)
        .map(|(p, &qty)| {
            cum += qty;
            DepthLevel { price: p.0, qty, total: cum }
        })
        .collect()
}

fn parse_levels(rows: &[Vec<String>]) -> anyhow::Result<Vec<[f64; 2]>> {
    rows.iter()
        .map(|r| {
            let num = |i: usize, what: &str| {
                let s = r.get(i).map_or("", String::as_str);
                s.parse::<f64>().map_err(|_| anyhow::anyhow!("depth {what} {}", rb_lang::go::quote(s)))
            };
            Ok([num(0, "price")?, num(1, "qty")?])
        })
        .collect()
}

pub(crate) fn parse_depth_diff(data: &[u8]) -> anyhow::Result<DepthDiff> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Event {
        #[serde(rename = "e")]
        kind: String,
        #[serde(rename = "U")]
        first: i64,
        #[serde(rename = "u")]
        last: i64,
        #[serde(rename = "pu")]
        prev: i64,
        #[serde(deserialize_with = "null_default")]
        b: Vec<Vec<String>>,
        #[serde(deserialize_with = "null_default")]
        a: Vec<Vec<String>>,
    }
    let e: Event = serde_json::from_slice(data)?;
    if e.kind != "depthUpdate" {
        return Err(unexpected(data));
    }
    Ok(DepthDiff { first: e.first, last: e.last, prev: e.prev, bids: parse_levels(&e.b)?, asks: parse_levels(&e.a)? })
}

pub(crate) fn parse_book_snapshot(body: &[u8], perp: bool) -> anyhow::Result<Book> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Snapshot {
        #[serde(rename = "lastUpdateId")]
        id: i64,
        #[serde(deserialize_with = "null_default")]
        bids: Vec<Vec<String>>,
        #[serde(deserialize_with = "null_default")]
        asks: Vec<Vec<String>>,
    }
    let r: Snapshot = serde_json::from_slice(body)?;
    let mut b = Book { id: r.id, perp, ..Default::default() };
    set_levels(&mut b.bids, &parse_levels(&r.bids)?);
    set_levels(&mut b.asks, &parse_levels(&r.asks)?);
    Ok(b)
}

pub(crate) type Snapshot = Pin<Box<dyn Future<Output = anyhow::Result<Book>> + Send>>;

// Ends the task when the stream that asked for it does.
struct Asked(oneshot::Receiver<anyhow::Result<Book>>, tokio::task::AbortHandle);

impl Drop for Asked {
    fn drop(&mut self) {
        self.1.abort();
    }
}

/// Keeps a book from the diffs the stream at `ws_url` sends and the snapshot
/// asked for once the first comes, calling `f` with it after each diff, until
/// the connection drops. The diffs that come while the snapshot is being asked
/// for wait for it; one that does not follow on drops the book till a new
/// snapshot.
async fn stream_book(http: &Http, ws_url: &str, snapshot: impl Fn() -> Snapshot + Send, f: OnBook<'_>) -> anyhow::Result<()> {
    let mut book: Option<Book> = None;
    let mut waiting: Vec<DepthDiff> = Vec::new();
    let mut asked: Option<Asked> = None;
    stream_from(http, ws_url, move |data| {
        let d = parse_depth_diff(data)?;
        if let Some(b) = &mut book {
            match b.apply(&d) {
                Ok(()) => f(b),
                Err(BookGap) => book = None,
            }
            return Ok(());
        }
        waiting.push(d);
        let pending = asked.get_or_insert_with(|| {
            let (tx, rx) = oneshot::channel();
            let wanted = snapshot();
            let task = tokio::spawn(async move {
                let _ = tx.send(wanted.await);
            });
            Asked(rx, task.abort_handle())
        });
        let Ok(got) = pending.0.try_recv() else { return Ok(()) };
        asked = None;
        let mut b = got?;
        for d in waiting.drain(..) {
            if b.apply(&d).is_err() {
                return Ok(()); // the snapshot is older than the diffs: another
            }
        }
        f(&b);
        book = Some(b);
        Ok(())
    })
    .await
}

fn book_snapshot(http: &Http, url: String, perp: bool) -> impl Fn() -> Snapshot + Send {
    let http = http.clone();
    move || {
        let (http, url) = (http.clone(), url.clone());
        Box::pin(async move { parse_book_snapshot(&get(&http, &url).await?, perp) })
    }
}

fn book_query(symbol: &str) -> String {
    query(&[("symbol", symbol), ("limit", &BOOK_SNAPSHOT_LIMIT.to_string())])
}

#[async_trait]
impl BookStreamer for Binance {
    /// Calls `f` with the pair's whole order book as it changes, ten times a
    /// second, until the connection drops.
    async fn stream_book(&self, symbol: &str, f: OnBook<'_>) -> anyhow::Result<()> {
        let ws = format!("{}/ws/{}@depth@100ms", self.ws_url(), symbol.to_lowercase());
        let rest = format!("{}/api/v3/depth?{}", self.rest_url(), book_query(symbol));
        stream_book(&self.http, &ws, book_snapshot(&self.http, rest, false), f).await.context("binance book stream")
    }
}

#[async_trait]
impl BookStreamer for Perp {
    /// The perpetual's diff stream is on the /public route.
    async fn stream_book(&self, symbol: &str, f: OnBook<'_>) -> anyhow::Result<()> {
        let s = perp_symbol(symbol);
        let ws = format!("{}/public/ws/{}@depth@100ms", self.ws_url(), s.to_lowercase());
        let rest = format!("{}/fapi/v1/depth?{}", self.rest_url(), book_query(s));
        stream_book(&self.http, &ws, book_snapshot(&self.http, rest, true), f).await.context("binance perp book stream")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rb_net::{Response, Stub, WsMsg, ws_pair};
    use std::{sync::Arc, time::Duration};

    fn side(levels: &[[f64; 2]]) -> Levels {
        levels.iter().map(|&[p, q]| (Price(p), q)).collect()
    }

    // A diff before the book's updates changes nothing; the first after the
    // snapshot spans it, the next follow on; one that does not is a gap.
    #[test]
    fn apply() {
        let diff = |first, last: i64, prev| DepthDiff { first, last, prev, bids: vec![[last as f64, 1.0]], asks: vec![] };
        let cases: [(&str, bool, Vec<DepthDiff>, i64, bool); 4] = [
            ("spot", false, vec![diff(5, 10, 0), diff(9, 12, 0), diff(13, 15, 0), diff(17, 18, 0)], 15, true),
            ("spot snapshot too old", false, vec![diff(12, 14, 0)], 10, true),
            ("perp", true, vec![diff(3, 9, 1), diff(8, 12, 7), diff(20, 25, 12), diff(30, 31, 26)], 25, true),
            ("perp snapshot too old", true, vec![diff(11, 14, 9)], 10, true),
        ];
        for (name, perp, diffs, id, gap) in cases {
            let mut b = Book { id: 10, perp, ..Default::default() };
            for (i, d) in diffs.iter().enumerate() {
                let want = if gap && i + 1 == diffs.len() { Err(BookGap) } else { Ok(()) };
                assert_eq!(b.apply(d), want, "{name}: diff {i}");
            }
            assert_eq!(b.id, id, "{name}");
        }
        let mut b = Book::new(side(&[[100.0, 1.0], [99.0, 2.0]]), side(&[[101.0, 3.0]]), 1);
        b.apply(&DepthDiff { first: 2, last: 2, prev: 0, bids: vec![[100.0, 0.0], [98.0, 4.0]], asks: vec![[102.0, 1.0]] }).unwrap();
        let (bids, asks) = b.top(2);
        let level = |price, qty, total| DepthLevel { price, qty, total };
        assert_eq!(bids, [level(99.0, 2.0, 2.0), level(98.0, 4.0, 6.0)]);
        assert_eq!(asks, [level(101.0, 3.0, 3.0), level(102.0, 1.0, 4.0)]);
    }

    // The stream's diffs wait for the snapshot asked for once the first comes;
    // a gap drops the book till a second snapshot.
    async fn check(feed: impl Fn(Http) -> Box<dyn BookStreamer>, rest: &'static str, ws: &'static str, symbol: &str, diffs: [&'static str; 5], first: Book) {
        let asked: Arc<parking_lot::Mutex<usize>> = Arc::default();
        let count = asked.clone();
        let stub = Stub::new(move |r| {
            let u = url::Url::parse(&r.url).unwrap();
            assert_eq!((u.path(), u.query()), (rest, Some("limit=1000&symbol=BTCUSDT")));
            let mut n = count.lock();
            *n += 1;
            Ok(Response::ok(if *n == 1 {
                r#"{"lastUpdateId":11,"bids":[["100","1"]],"asks":[["101","1"]]}"#
            } else {
                r#"{"lastUpdateId":22,"bids":[["97","1"]],"asks":[["103","1"]]}"#
            }))
        })
        .with_ws(move |r| {
            assert_eq!(url::Url::parse(&r.url).unwrap().path(), ws);
            let (conn, peer) = ws_pair();
            tokio::spawn(async move {
                for d in diffs {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let _ = peer.tx.send(WsMsg::Text(format!(r#"{{"e":"depthUpdate","E":1,"s":"BTCUSDT",{d}}}"#)));
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            });
            Ok(conn)
        });
        let mut seen: Vec<(i64, Levels, Levels)> = Vec::new();
        let f = feed(Http::new(stub));
        assert!(f.stream_book(symbol, &mut |b| seen.push((b.id, b.bids.clone(), b.asks.clone()))).await.is_err());
        let second = (24, side(&[[97.0, 1.0], [98.0, 1.0]]), side(&[[103.0, 1.0], [104.0, 1.0]]));
        assert_eq!(seen, [(first.id, first.bids, first.asks), second]);
        assert_eq!(*asked.lock(), 2, "snapshots");
    }

    #[tokio::test]
    async fn spot_stream() {
        check(
            |h| Box::new(Binance::new(h)),
            "/api/v3/depth",
            "/ws/btcusdt@depth@100ms",
            "BTCUSDT",
            [
                r#""U":10,"u":11,"b":[["100","5"]],"a":[]"#,
                r#""U":12,"u":13,"b":[],"a":[["101","0"],["102","2"]]"#,
                r#""U":20,"u":21,"b":[["50","1"]],"a":[]"#,
                r#""U":22,"u":23,"b":[["98","1"]],"a":[]"#,
                r#""U":24,"u":24,"b":[],"a":[["104","1"]]"#,
            ],
            Book::new(side(&[[100.0, 1.0]]), side(&[[102.0, 2.0]]), 13),
        )
        .await;
    }

    // A perpetual's first book takes the diff its snapshot ends in.
    #[tokio::test]
    async fn perp_stream() {
        check(
            |h| Box::new(Perp::new(h)),
            "/fapi/v1/depth",
            "/public/ws/btcusdt@depth@100ms",
            "BTCUSDT.P",
            [
                r#""U":10,"u":11,"pu":9,"b":[["100","5"]],"a":[]"#,
                r#""U":12,"u":13,"pu":11,"b":[],"a":[["101","0"],["102","2"]]"#,
                r#""U":20,"u":21,"pu":19,"b":[["50","1"]],"a":[]"#,
                r#""U":22,"u":23,"pu":21,"b":[["98","1"]],"a":[]"#,
                r#""U":24,"u":24,"pu":23,"b":[],"a":[["104","1"]]"#,
            ],
            Book::new(side(&[[100.0, 5.0]]), side(&[[102.0, 2.0]]), 13),
        )
        .await;
    }
}
