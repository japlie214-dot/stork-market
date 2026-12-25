//! watchlist_test.go and yahoo_test.go's search, without a window.

use rb_core::{Model, symsearch::search_all};
use rb_market as market;

fn mixed() -> Model {
    let mut m = Model::test();
    m.set.watch = ["BTCUSDT", "CME:NQ", "US:NVDA", "ETHUSDT", "CME:MNQ", "US:AAPL", "SOLUSDT"].map(String::from).to_vec();
    (m.set.sections, m.set.folded) = (Vec::new(), Vec::new());
    m
}

fn syms(m: &Model) -> Vec<String> {
    m.watch_rows().into_iter().map(|r| if r.sym.is_empty() { format!("#{}", r.sec.key) } else { r.sym }).collect()
}

#[test]
fn watch_rows() {
    let mut m = mixed();
    assert_eq!(syms(&m), ["#crypto", "BTCUSDT", "ETHUSDT", "SOLUSDT", "#futures", "CME:NQ", "CME:MNQ", "#us", "US:NVDA", "US:AAPL"]);
    m.set.sections = vec!["us".into(), "nonsense".into(), "crypto".into()];
    m.set.folded = vec!["crypto".into()];
    assert_eq!(syms(&m), ["#us", "US:NVDA", "US:AAPL", "#crypto", "#futures", "CME:NQ", "CME:MNQ"]);
    assert_eq!(m.watch_rows()[3].n, 3);
    m.set.watch = vec!["CME:NQ".into()];
    assert_eq!(syms(&m), ["#futures", "CME:NQ"]);
}

#[test]
fn move_watch() {
    for (sym, to, want) in [
        ("ETHUSDT", 1, ["ETHUSDT", "CME:NQ", "US:NVDA", "BTCUSDT", "CME:MNQ", "US:AAPL", "SOLUSDT"]),
        ("BTCUSDT", 4, ["ETHUSDT", "CME:NQ", "US:NVDA", "SOLUSDT", "CME:MNQ", "US:AAPL", "BTCUSDT"]),
        ("BTCUSDT", 10, ["ETHUSDT", "CME:NQ", "US:NVDA", "SOLUSDT", "CME:MNQ", "US:AAPL", "BTCUSDT"]),
        ("CME:MNQ", 0, ["BTCUSDT", "CME:MNQ", "US:NVDA", "ETHUSDT", "CME:NQ", "US:AAPL", "SOLUSDT"]),
        ("US:AAPL", 8, ["BTCUSDT", "CME:NQ", "US:AAPL", "ETHUSDT", "CME:MNQ", "US:NVDA", "SOLUSDT"]),
    ] {
        let mut m = mixed();
        let rows = m.watch_rows();
        let from = rows.iter().position(|r| r.sym == sym).unwrap();
        m.move_watch(&rows, from, to);
        assert_eq!(m.set.watch, want, "{sym} before row {to}");
    }
}

#[test]
fn move_section_and_decks() {
    let mut m = mixed();
    m.move_section("us", "crypto");
    assert_eq!(m.set.sections[..4], ["us", "crypto", "perp", "futures"]);
    m.move_section("us", "futures");
    assert_eq!(m.set.sections[..4], ["crypto", "perp", "futures", "us"]);

    m.copy_deck();
    assert_eq!(m.deck().unwrap().groups.len(), 3);
    m.copy_deck();
    assert_eq!(m.set.watch_decks.len(), 2);
    assert!(m.set.active_deck.ends_with(" 2"));
    let first = m.deck().unwrap().groups[0].name.clone();
    m.delete_group(&first);
    assert_eq!(m.deck().unwrap().groups.len(), 2);
    assert!(m.watched("BTCUSDT"));
    m.unwatch("BTCUSDT");
    assert!(!m.watched("BTCUSDT"));
    m.watch("BTCUSDT");
    assert_eq!(m.deck().unwrap().groups[0].symbols.last().unwrap(), "BTCUSDT");
}

#[test]
fn search_ranks() {
    let p = |s: &str, v: f64| market::Ticker { symbol: s.into(), quote_volume: v, ..Default::default() };
    let pairs = [p("BTCUSDT", 9e9), p("WBTCUSDT", 1e8), p("ESUSDT", 1e6)];
    let x = |code: &str, name: &str| market::Instrument { id: format!("US:{code}"), code: code.into(), name: name.into(), ..Default::default() };
    let stocks = market::with_popular(vec![
        x("BTC", "Grayscale Bitcoin Mini Trust"),
        x("APLE", "Apple Hospitality REIT, Inc."),
        x("AAPL", "Apple Inc."),
        x("AAPY", "Kurv Yield Premium Strategy Apple (AAPL) ETF"),
        x("SNAP", "Snap Inc."),
    ]);
    let futures: Vec<&market::Instrument> = market::FUTURES.iter().collect();
    let ids = |q: &str| search_all(q, &pairs, &futures, &stocks, &[]).into_iter().take(10).map(|t| t.symbol).collect::<Vec<_>>();
    assert_eq!(ids("btc"), ["BTCUSDT", "US:BTC", "WBTCUSDT"]);
    assert_eq!(ids("nq"), ["CME:NQ", "CME:MNQ"]);
    assert_eq!(ids("苹果"), ["US:AAPL"]);
    assert_eq!(ids("apple"), ["US:AAPL", "US:APLE", "US:AAPY"]);
    assert_eq!(ids("aapl"), ["US:AAPL", "US:AAPY"]);
    assert_eq!(ids("yingweida"), ["US:NVDA"]);
}
