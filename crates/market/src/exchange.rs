//! The crypto exchanges, the names of their markets and of their bar lengths
//! (exchange.go).

use std::sync::LazyLock;

use rb_net::Http;

use crate::{
    binance::Binance,
    bitget::{BITGET_PREFIX, Bitget},
    bitstamp::{BITSTAMP_PREFIX, Bitstamp},
    bybit::{BYBIT_PREFIX, Bybit},
    feed::Crypto,
    gate::{GATE_PREFIX, Gate, gate_trading_view_name},
    hyperliquid::{HYPERLIQUID_PREFIX, Hyperliquid},
    listed::is_listed,
    market::Bar,
    mexc::{MEXC_PREFIX, Mexc},
    mexcperp::MexcPerp,
    oanda::oanda_name,
    perp::{Perp, is_perp},
};

/// How to make one of an exchange's feeds.
pub type NewCrypto = fn(Http) -> Box<dyn Crypto>;

/// A crypto exchange whose spot pairs and USDT perpetuals OpenBar shows.
/// OpenBar names its markets as TradingView does: the prefix, the exchange's
/// own symbol, and ".P" for a perpetual: "BYBIT:BTCUSDT", "BYBIT:BTCUSDT.P".
/// Binance's have no prefix, as they had before the others came, so the
/// settings, watchlists and drawings keyed by them stay. `spot` is `None` for
/// an exchange OpenBar follows the perpetuals of only.
#[derive(Clone, Copy)]
pub struct Exchange {
    pub prefix: &'static str,
    /// As the legend shows it: "Bybit".
    pub name: &'static str,
    pub spot: Option<NewCrypto>,
    pub perp: NewCrypto,
}

/// The crypto exchanges, Binance first: for a pair all of them have, the
/// search shows Binance's first.
pub static EXCHANGES: [Exchange; 7] = [
    Exchange { prefix: "", name: "Binance", spot: Some(|h| Box::new(Binance::new(h))), perp: |h| Box::new(Perp::new(h)) },
    Exchange {
        prefix: BYBIT_PREFIX,
        name: "Bybit",
        spot: Some(|http| Box::new(Bybit { http, category: "spot".into() })),
        perp: |http| Box::new(Bybit { http, category: "linear".into() }),
    },
    Exchange { prefix: MEXC_PREFIX, name: "MEXC", spot: Some(|http| Box::new(Mexc { http })), perp: |http| Box::new(MexcPerp { http }) },
    Exchange {
        prefix: BITGET_PREFIX,
        name: "Bitget",
        spot: Some(|http| Box::new(Bitget { http, market: "spot".into() })),
        perp: |http| Box::new(Bitget { http, market: "USDT-FUTURES".into() }),
    },
    Exchange { prefix: HYPERLIQUID_PREFIX, name: "Hyperliquid", spot: None, perp: |http| Box::new(Hyperliquid { http, ..Default::default() }) },
    Exchange {
        prefix: BITSTAMP_PREFIX,
        name: "Bitstamp",
        spot: Some(|http| Box::new(Bitstamp { http, perp: false })),
        perp: |http| Box::new(Bitstamp { http, perp: true }),
    },
    Exchange {
        prefix: GATE_PREFIX,
        name: "Gate",
        spot: Some(|http| Box::new(Gate { http, perp: false, ..Default::default() })),
        perp: |http| Box::new(Gate { http, perp: true, ..Default::default() }),
    },
];

/// The exchange a crypto market is on; `None` for a future's, a stock's or an
/// index's.
pub fn exchange_of(id: &str) -> Option<&'static Exchange> {
    if is_listed(id) {
        return None;
    }
    Some(EXCHANGES[1..].iter().find(|ex| id.starts_with(ex.prefix)).unwrap_or(&EXCHANGES[0]))
}

/// OpenBar's name for a market as TradingView writes it, for a script's
/// request.security: "BINANCE:ETHUSDT" is "ETHUSDT", "NASDAQ:AAPL" "US:AAPL",
/// "OANDA:XAUUSD" "Oanda:XAUUSD", "bybit:ETHUSDT" "BYBIT:ETHUSDT". A name
/// OpenBar uses already, as "TVC:DXY", is itself.
pub fn from_trading_view(sym: &str) -> String {
    let sym = sym.trim();
    let Some((pre, code)) = sym.split_once(':').filter(|x| !x.1.is_empty()) else {
        return sym.to_owned();
    };
    let up = pre.to_uppercase();
    match up.as_str() {
        "BINANCE" => code.to_owned(),
        "NASDAQ" | "NYSE" | "AMEX" | "NYSEARCA" | "ARCA" | "BATS" => format!("US:{code}"),
        "OANDA" => oanda_name(code),
        "GATEIO" | "GATE" => gate_trading_view_name(code),
        _ => EXCHANGES[1..]
            .iter()
            .find(|ex| ex.prefix.strip_suffix(':') == Some(up.as_str()))
            .map_or_else(|| sym.to_owned(), |ex| format!("{}{code}", ex.prefix)),
    }
}

impl Exchange {
    /// The feed of a crypto market: its exchange's spot pairs' or
    /// perpetuals'.
    pub fn feed(&self, http: Http, id: &str) -> Box<dyn Crypto> {
        match self.spot {
            Some(spot) if !is_perp(id) => spot(http),
            _ => (self.perp)(http),
        }
    }
}

/// One of the bar lengths an exchange whose names for them are not Binance's
/// has, as it writes it: Bybit's in `bybit`, MEXC's in `mexc` and
/// `mexc_full`, empty where it has none. The others are made of these
/// ([`grouping_of`](crate::interval::grouping_of)).
#[derive(Debug, Clone, Copy)]
pub struct BarLength {
    pub ms: i64,
    pub bybit: &'static str,     // "60"
    pub mexc: &'static str,      // MEXC's spot REST API: "60m"
    pub mexc_full: &'static str, // its spot streams and its perpetuals: "Min60"
}

const fn length(ms: i64, bybit: &'static str, mexc: &'static str, mexc_full: &'static str) -> BarLength {
    BarLength { ms, bybit, mexc, mexc_full }
}

pub const BAR_LENGTHS: [(&str, BarLength); 13] = [
    ("1m", length(60_000, "1", "1m", "Min1")),
    ("3m", length(180_000, "3", "", "")),
    ("5m", length(300_000, "5", "5m", "Min5")),
    ("15m", length(900_000, "15", "15m", "Min15")),
    ("30m", length(1_800_000, "30", "30m", "Min30")),
    ("1h", length(3_600_000, "60", "60m", "Min60")),
    ("2h", length(7_200_000, "120", "", "")),
    ("4h", length(14_400_000, "240", "4h", "Hour4")),
    ("6h", length(21_600_000, "360", "", "")),
    ("12h", length(43_200_000, "720", "", "")),
    ("1d", length(86_400_000, "D", "1d", "Day1")),
    ("1w", length(604_800_000, "W", "1W", "Week1")),
    // The shortest month: MEXC reads a page's window from its start, so one
    // holding more than a page of bars would leave the newest out.
    ("1M", length(28 * 86_400_000, "M", "1M", "Month1")),
];

/// The bar lengths each exchange has, the rest made of them; Binance's spot
/// pairs and perpetuals have 3 days too, which nothing is made of, and its
/// spot pairs seconds, which its perpetuals have not.
pub const BINANCE_LENGTHS: [&str; 14] = ["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "1w", "1M"];
pub const BINANCE_SPOT_LENGTHS: [&str; 15] = ["1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "1w", "1M"];
pub static BYBIT_LENGTHS: LazyLock<Vec<&'static str>> = LazyLock::new(|| lengths_of(|b| b.bybit));
pub static MEXC_LENGTHS: LazyLock<Vec<&'static str>> = LazyLock::new(|| lengths_of(|b| b.mexc));

fn lengths_of(name: fn(&BarLength) -> &'static str) -> Vec<&'static str> {
    let mut out: Vec<_> = BAR_LENGTHS.iter().filter(|(_, b)| !name(b).is_empty()).map(|x| x.0).collect();
    out.sort_unstable();
    out
}

pub fn bar_length_of(interval: &str) -> anyhow::Result<BarLength> {
    BAR_LENGTHS
        .iter()
        .find(|x| x.0 == interval)
        .map(|x| x.1)
        .ok_or_else(|| anyhow::anyhow!("no bars of {}", rb_lang::go::quote(interval)))
}

/// `b` added to the bar `o` that began before it.
pub fn join_bar(mut o: Bar, b: Bar) -> Bar {
    o.h = rb_lang::go::max(o.h, b.h);
    o.l = rb_lang::go::min(o.l, b.l);
    o.c = b.c;
    o.v += b.v;
    o.buy += b.buy;
    o
}

/// A crypto market's symbol on its exchange, without the exchange and the
/// perpetual's ".P": "BTCUSDT" for "BYBIT:BTCUSDT.P".
pub fn code(id: &str) -> &str {
    let prefix = exchange_of(id).map_or("", |ex| ex.prefix);
    let s = id.strip_prefix(prefix).unwrap_or(id);
    s.strip_suffix(".P").unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mexcperp::MexcPerp;

    // Each market's ID names its exchange's feed, spot or perpetual, and its
    // symbol there; Binance's have no prefix, the others' TradingView's.
    #[test]
    fn exchange_and_feed_of_an_id() {
        for (id, ex, feed, symbol) in [
            ("BTCUSDT", "Binance", "Binance", "BTCUSDT"),
            ("BTCUSDT.P", "Binance", "Perp", "BTCUSDT"),
            ("BYBIT:BTCUSDT", "Bybit", "Bybit/spot", "BTCUSDT"),
            ("BYBIT:BTCUSDT.P", "Bybit", "Bybit/linear", "BTCUSDT"),
            ("MEXC:PEPEUSDT", "MEXC", "Mexc", "PEPEUSDT"),
            ("MEXC:1000PEPEUSDT.P", "MEXC", "MexcPerp", "1000PEPEUSDT"),
        ] {
            let e = exchange_of(id).unwrap();
            let f = e.feed(Http::default(), id);
            let any = (*f).as_any();
            let name = if any.is::<Binance>() {
                "Binance".to_owned()
            } else if any.is::<Perp>() {
                "Perp".to_owned()
            } else if let Some(b) = any.downcast_ref::<Bybit>() {
                format!("Bybit/{}", b.category)
            } else if any.is::<Mexc>() {
                "Mexc".to_owned()
            } else if any.is::<MexcPerp>() {
                "MexcPerp".to_owned()
            } else {
                String::new()
            };
            assert_eq!((e.name, name.as_str(), code(id)), (ex, feed, symbol), "{id}");
        }
        for id in ["US:AAPL", "CME:NQ", "SSE:600000", "HKEX:00700"] {
            assert!(exchange_of(id).is_none(), "{id} on a crypto exchange");
        }
    }

    #[test]
    fn trading_view_names() {
        for (from, want) in [
            (" BINANCE:ETHUSDT ", "ETHUSDT"),
            ("NASDAQ:AAPL", "US:AAPL"),
            ("OANDA:XAUUSD", "Oanda:XAUUSD"),
            ("bybit:ETHUSDT", "BYBIT:ETHUSDT"),
            ("GATEIO:BTCUSDT.P", "GATE:BTC_USDT.P"),
            ("GATE:BTC_USDT", "GATE:BTC_USDT"),
            ("GATE:BTCRLUSD", "GATE:BTC_RLUSD"),
            ("TVC:DXY", "TVC:DXY"),
            ("BINANCE:", "BINANCE:"),
            ("BTCUSDT", "BTCUSDT"),
        ] {
            assert_eq!(from_trading_view(from), want, "{from}");
        }
    }
}
