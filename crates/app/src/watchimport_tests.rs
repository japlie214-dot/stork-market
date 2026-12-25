//! watchimport_test.go: a list of markets from a file, and one written.

use rb_core::{Model, host::FileKind, watchlist::WatchGroup};
use rb_lang::t;

use crate::testing::Harness;

const FILE: &str = "\u{feff}###Crypto,BINANCE:BTCUSDT,BINANCE:PEPEUSDT,BTC\n###Stocks\r\nNASDAQ:TSLA, AAPL ; NYSE:AAPL\tzzzz\n600519 SZSE:000001 HKEX:700\n";

fn mixed() -> Model {
    let mut m = Model::test();
    m.set.watch = ["BTCUSDT", "CME:NQ", "US:NVDA", "ETHUSDT", "CME:MNQ", "US:AAPL", "SOLUSDT"].map(String::from).to_vec();
    m
}

fn pick(h: &mut Harness) {
    h.host.log.lock().files.push_back(FILE.into());
    h.click(&t("切换自选列表"));
    h.click(&t("从文件导入品种…"));
}

const WANT: [&str; 5] = ["PEPEUSDT", "US:TSLA", "SSE:600519", "SZSE:000001", "HKEX:00700"];

/// TestImportWatchFile
#[test]
fn a_file_of_codes_adds_its_markets() {
    let mut h = Harness::with(mixed());
    let mut want = h.app().m.set.watch.clone();
    pick(&mut h);
    want.extend(WANT.map(String::from));
    assert_eq!(h.app().m.set.watch, want);
    for said in ["已导入 5 个品种", "3 个已在列表里", "2 个没认出：BTC ZZZZ"] {
        assert!(h.has_text(said), "no {said}");
    }

    let mut m = mixed();
    m.add_deck("Mine", vec![WatchGroup { name: "Crypto".into(), symbols: vec!["BTCUSDT".into()] }], Vec::new());
    let mut h = Harness::with(m);
    pick(&mut h);
    let d = h.app().m.deck().unwrap();
    assert_eq!(d.groups.len(), 2);
    assert_eq!(d.groups[1].name, "Stocks");
    assert_eq!(d.groups[0].symbols, ["BTCUSDT", "PEPEUSDT"]);
    assert_eq!(d.groups[1].symbols, ["US:TSLA", "US:AAPL", "SSE:600519", "SZSE:000001", "HKEX:00700"]);
}

/// The list written reads back as the same markets in the same sections.
#[test]
fn a_list_written_reads_back() {
    let mut h = Harness::with(mixed());
    h.click(&t("切换自选列表"));
    h.click(&t("导出品种到文件…"));
    let (kind, name, data) = h.host.log.lock().saved.pop().expect("a file");
    assert_eq!((kind, name.as_str()), (FileKind::Tickers, "watchlist.txt"));
    let mut m = mixed();
    for sym in ["ETHUSDT", "SOLUSDT"] {
        m.lists.all.push(rb_market::Ticker { symbol: sym.into(), ..Default::default() });
    }
    m.set.watch.clear();
    m.import_watch(&String::from_utf8(data).unwrap());
    let mut got = m.set.watch.clone();
    got.sort();
    let mut want = mixed().set.watch.clone();
    want.sort();
    assert_eq!(got, want);
}
