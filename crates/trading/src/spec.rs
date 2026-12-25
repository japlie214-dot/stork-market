//! Exchanges' order-size rules.

use std::{collections::HashMap, sync::LazyLock};

use anyhow::{Result, bail};

use crate::types::{Exchange, Market};

/// An exchange's order-size rules for one symbol. `step` and `min_qty` are in
/// the order unit: base coins on Binance and Bitget, contracts on OKX. `face`
/// is the base coins per contract (1 on base-unit exchanges). `min_notional`
/// is the minimum quote value; on OKX the effective minimum is
/// min_qty*face*price, computed at order time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LotSpec {
    pub step: f64,
    pub min_qty: f64,
    pub min_notional: f64,
    pub face: f64,
    pub contracts: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpecError {
    #[error("order-size rules unknown for this symbol")]
    NoSpec,
    #[error("quantity below exchange minimum")]
    BelowMinQty,
    #[error("notional below exchange minimum")]
    BelowNotional,
}

/// An exchange symbol's base coin: BTCUSDT -> BTC, BTC-USDT-SWAP -> BTC.
pub fn base_symbol(symbol: &str) -> String {
    let mut s = symbol.trim().to_uppercase();
    let cut = |s: &str, suffix: &str| s.strip_suffix(suffix).unwrap_or(s).to_owned();
    // Coinbase International instruments: BTC-PERPETUAL / BTC_USDC-PERPETUAL
    // and the legacy BTC-USD-PERP spelling all reduce to BTC.
    if let Some(rest) = s.strip_suffix("-PERPETUAL") {
        return cut(rest, "_USDC");
    }
    if let Some(i) = s.find("-USD-PERP").filter(|&i| i > 0) {
        return s[..i].to_owned();
    }
    // Coinbase Advanced Trade spot pairs: BTC-USDC / BTC-USD / BTC-USDT.
    if let Some(i) = s.rfind('-').filter(|&i| i > 0)
        && matches!(&s[i..], "-USDC" | "-USD" | "-USDT")
    {
        return s[..i].to_owned();
    }
    // Gate pairs use an underscore: BTC_USDT, ETH_BTC, ETH_GUSD, BTC_USD1.
    if let Some(i) = s.rfind('_').filter(|&i| i > 0)
        && matches!(
            &s[i..],
            "_USDC"
                | "_USD"
                | "_USDT"
                | "_USD1"
                | "_GUSD"
                | "_RLUSD"
                | "_BTC"
                | "_ETH"
                | "_BNB"
                | "_EUR"
                | "_TRY"
                | "_DAI"
        )
    {
        return s[..i].to_owned();
    }
    // Kraken Derivatives symbols: PF_XBTUSD / PI_XBTUSD -> XBT.
    if s.starts_with("PF_") || s.starts_with("PI_") {
        let rest = s.strip_prefix("PF_").unwrap_or(&s);
        return cut(rest.strip_prefix("PI_").unwrap_or(rest), "USD");
    }
    for suffix in ["-USDT-SWAP", "-USDT", "USDT", "-SWAP"] {
        s = cut(&s, suffix);
    }
    // Hyperliquid spot pairs are USDC-quoted: PURRUSDC -> PURR.
    if s.len() > "USDC".len() {
        s = cut(&s, "USDC");
    }
    s
}

pub(crate) type Book = HashMap<Exchange, HashMap<&'static str, LotSpec>>;

/// Rows already verified by hand are never overwritten.
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_crypto(
    book: &mut Book,
    ex: Exchange,
    step: f64,
    min_qty: f64,
    min_notional: f64,
    face: f64,
    contracts: bool,
    symbols: &[&'static str],
) {
    let rules = book.entry(ex).or_default();
    for sym in symbols {
        rules.entry(sym).or_insert(LotSpec { step, min_qty, min_notional, face, contracts });
    }
}

pub(crate) fn add_rwa(book: &mut Book, ex: Exchange, step: f64, min_qty: f64, symbols: &[&'static str]) {
    if let Some(rules) = book.get_mut(&ex) {
        for sym in symbols {
            rules.entry(sym).or_insert(LotSpec { step, min_qty, min_notional: 5.0, face: 0.0, contracts: false });
        }
    }
}

type Verified = (&'static str, f64, f64, f64, f64, bool);

/// The rule book: verified rows queried from each exchange's public contract
/// endpoint, then the generated lists. Single source of truth for sizing live
/// orders.
static LOT_SPECS: LazyLock<Book> = LazyLock::new(|| {
    fn put(book: &mut Book, ex: Exchange, rows: &[Verified]) {
        for &(sym, step, min_qty, min_notional, face, contracts) in rows {
            book.entry(ex).or_default().insert(sym, LotSpec { step, min_qty, min_notional, face, contracts });
        }
    }
    let mut book = Book::new();
    put(
        &mut book,
        Exchange::Binance,
        &[
            ("BTC", 0.001, 0.001, 50.0, 0.0, false),
            ("ETH", 0.001, 0.001, 20.0, 0.0, false),
            ("XRP", 0.1, 0.1, 5.0, 0.0, false),
            ("SOL", 0.01, 0.01, 5.0, 0.0, false),
            ("BNB", 0.01, 0.01, 5.0, 0.0, false),
            ("DOGE", 1.0, 1.0, 5.0, 0.0, false),
            ("ADA", 1.0, 1.0, 5.0, 0.0, false),
            ("TRX", 1.0, 1.0, 5.0, 0.0, false),
            ("LTC", 0.001, 0.001, 20.0, 0.0, false),
            ("LINK", 0.01, 0.01, 20.0, 0.0, false),
            ("AVAX", 1.0, 1.0, 5.0, 0.0, false),
        ],
    );
    put(
        &mut book,
        Exchange::OKX,
        &[
            ("BTC", 0.01, 0.01, 0.0, 0.01, true),
            ("ETH", 0.01, 0.01, 0.0, 0.1, true),
            ("XRP", 0.01, 0.01, 0.0, 100.0, true),
            ("SOL", 0.01, 0.01, 0.0, 1.0, true),
            ("BNB", 1.0, 1.0, 0.0, 0.01, true),
            ("DOGE", 0.01, 0.01, 0.0, 1000.0, true),
            ("ADA", 0.1, 0.1, 0.0, 100.0, true),
            ("TRX", 0.01, 0.01, 0.0, 1000.0, true),
            ("LTC", 0.1, 0.1, 0.0, 1.0, true),
            ("AVAX", 0.1, 0.1, 0.0, 1.0, true),
        ],
    );
    put(
        &mut book,
        Exchange::Bitget,
        &[
            ("BTC", 0.0001, 0.0001, 5.0, 0.0, false),
            ("ETH", 0.01, 0.01, 5.0, 0.0, false),
            ("XRP", 1.0, 1.0, 5.0, 0.0, false),
            ("SOL", 0.1, 0.1, 5.0, 0.0, false),
            ("BNB", 0.01, 0.01, 5.0, 0.0, false),
            ("DOGE", 1.0, 1.0, 5.0, 0.0, false),
            ("ADA", 1.0, 1.0, 5.0, 0.0, false),
            ("TRX", 1.0, 1.0, 5.0, 0.0, false),
        ],
    );
    // Bybit V5 linear: qty is base coins, verified from /v5/market/instruments-info.
    put(
        &mut book,
        Exchange::Bybit,
        &[
            ("BTC", 0.001, 0.001, 5.0, 0.0, false),
            ("ETH", 0.01, 0.01, 5.0, 0.0, false),
            ("SOL", 0.01, 0.01, 5.0, 0.0, false),
            ("XRP", 0.1, 0.1, 5.0, 0.0, false),
            ("DOGE", 1.0, 1.0, 5.0, 0.0, false),
        ],
    );
    // Gate USDT futures: qty is contract count (Face = quanto_multiplier).
    put(
        &mut book,
        Exchange::Gate,
        &[
            ("BTC", 1.0, 1.0, 0.0, 0.0001, true),
            ("ETH", 1.0, 1.0, 0.0, 0.01, true),
            ("SOL", 1.0, 1.0, 0.0, 1.0, true),
            ("XRP", 1.0, 1.0, 0.0, 10.0, true),
            ("DOGE", 1.0, 1.0, 0.0, 10.0, true),
        ],
    );
    // Hyperliquid: qty is base coins; szDecimals from /info meta.
    put(
        &mut book,
        Exchange::Hyperliquid,
        &[
            ("PURR", 1.0, 1.0, 1.0, 0.0, false),
            ("BTC", 0.00001, 0.00001, 10.0, 0.0, false),
            ("ETH", 0.0001, 0.0001, 10.0, 0.0, false),
            ("SOL", 0.01, 0.01, 10.0, 0.0, false),
        ],
    );
    // Coinbase International (Deribit gateway): inverse contracts quote in
    // USD while USDC linear contracts take base coins. The size rules below
    // are expressed in base coins and verified from the instrument meta.
    put(
        &mut book,
        Exchange::CoinbaseInt,
        &[
            ("BTC", 0.0001, 0.0001, 10.0, 0.0, false),
            ("ETH", 0.001, 0.001, 10.0, 0.0, false),
            ("SOL", 0.01, 0.01, 10.0, 0.0, false),
            ("XRP", 0.1, 0.1, 10.0, 0.0, false),
            ("DOGE", 1.0, 1.0, 10.0, 0.0, false),
        ],
    );
    // Kraken Derivatives PF_ perpetuals are base-coin sized. The public
    // instrument metadata reports contractSize=1 (one unit of base coin), and
    // a live 0.0001 XBT order was accepted with ~40 USD free margin while a
    // 1 XBT order was rejected for insufficient funds. These are base units,
    // not contract counts with a hidden face value.
    put(
        &mut book,
        Exchange::KrakenFutures,
        &[
            ("XBT", 0.0001, 0.0001, 0.0, 0.0, false),
            ("ETH", 0.01, 0.01, 0.0, 0.0, false),
            ("SOL", 0.1, 0.1, 0.0, 0.0, false),
            ("XRP", 1.0, 1.0, 0.0, 0.0, false),
            ("DOGE", 100.0, 100.0, 0.0, 0.0, false),
        ],
    );
    crate::spec_crypto::register(&mut book);
    crate::spec_rwa::register(&mut book);
    book
});

/// The verified lot rules for an exchange symbol.
pub fn order_spec(ex: Exchange, symbol: &str) -> Option<LotSpec> {
    let mut spec = *LOT_SPECS.get(&ex)?.get(base_symbol(symbol).as_str())?;
    if spec.face == 0.0 {
        spec.face = 1.0;
    }
    Some(spec)
}

/// The base amount one unit of an order's quantity stands for: 1 where
/// quantities are base coins, the contract's face on a perpetual sized in
/// contracts, `None` when that face is not known.
pub fn contract_face(ex: Exchange, market: Market, symbol: &str) -> Option<f64> {
    if market != Market::Perpetual || !perpetual_uses_contracts(ex) {
        return Some(1.0);
    }
    order_spec(ex, symbol).map(|s| s.face)
}

/// The smallest step in base coins. Contract markets multiply the contract
/// step by the face value.
fn base_lot_step(ex: Exchange, market: Market, symbol: &str) -> Option<f64> {
    let sp = order_spec(ex, symbol)?;
    if market == Market::Perpetual && sp.contracts {
        return Some(sp.step * sp.face);
    }
    // The book's Gate/OKX step is the perpetual's contract step, but their spot
    // markets accept fractional base coins. Reusing it would round a
    // quote-budget buy to a whole coin.
    if market == Market::Spot && sp.contracts {
        return Some(1e-8);
    }
    Some(sp.step)
}

fn trim_zeros(qty: String) -> String {
    if !qty.contains('.') {
        return qty;
    }
    let qty = qty.trim_end_matches('0');
    qty.strip_suffix('.').unwrap_or(qty).to_owned()
}

/// A wire size as base coins for the exchange-API panel. Gate and OKX
/// perpetuals report contract counts on the wire, which mislead a user who
/// thinks in coins. Other markets pass through unchanged.
pub fn base_amount(ex: Exchange, market: Market, symbol: &str, wire: &str) -> String {
    let s = wire.trim();
    if market == Market::Perpetual
        && let Some(sp) = order_spec(ex, symbol).filter(|s| s.contracts)
        && let Ok(v) = s.parse::<f64>()
        && !(v <= 0.0)
    {
        return trim_zeros(format_qty(v * sp.face, sp.step * sp.face));
    }
    s.to_owned()
}

/// Whether an exchange sizes its perpetual orders in contract counts. Sending
/// a base-coin amount to one without a known face value would multiply the
/// position by 1/face (10x on Gate's ADA_USDT, 1e7x on PEPE).
pub fn perpetual_uses_contracts(ex: Exchange) -> bool {
    LOT_SPECS.get(&ex).is_some_and(|m| m.values().any(|s| s.contracts))
}

fn positive_number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| !(*v <= 0.0))
}

/// Converts a base-coin size from the exchange-API panel into the quantity the
/// venue expects. Base-unit venues keep base coins; Gate and OKX perpetuals
/// are rounded down to a whole contract lot.
pub fn wire_amount(ex: Exchange, market: Market, symbol: &str, base: &str) -> Result<String> {
    let s = base.trim();
    let Some(v) = positive_number(s) else { bail!("Amount must be a positive decimal") };
    let Some(sp) = order_spec(ex, symbol) else {
        // A base-coin number cannot safely be wired as a contract count.
        if market == Market::Perpetual && perpetual_uses_contracts(ex) {
            return Err(SpecError::NoSpec.into());
        }
        return Ok(s.to_owned());
    };
    if market == Market::Perpetual && sp.contracts {
        let contracts = floor_to_step(v / sp.face, sp.step);
        // Also refuses the NaN and infinity a user can type.
        if !(contracts > 0.0 && contracts.is_finite()) {
            return Err(SpecError::BelowMinQty.into());
        }
        return Ok(trim_zeros(format_qty(contracts, sp.step)));
    }
    // Base-unit venues take the decimal as entered: rewriting it into the lot
    // precision would change an already-reviewed order.
    Ok(s.to_owned())
}

/// Converts a quote-currency budget into base coins at the supplied execution
/// price: a limit order's price, or the latest market price.
pub fn quote_to_base_amount(ex: Exchange, market: Market, symbol: &str, quote: &str, price: &str) -> Result<String> {
    let Some(q) = positive_number(quote) else { bail!("Quote amount must be a positive decimal") };
    let Some(px) = positive_number(price) else { bail!("A positive price is required to convert a quote amount") };
    let mut base = q / px;
    let step = base_lot_step(ex, market, symbol);
    if let Some(step) = step {
        base = floor_to_step(base, step);
    }
    if !(base > 0.0 && base.is_finite()) {
        return Err(SpecError::BelowMinQty.into());
    }
    Ok(match step {
        Some(step) => format_qty(base, step),
        None => format!("{base:.8}"),
    })
}

/// Rounds down to a multiple of `step`, keeping an order within its funded
/// budget.
pub fn floor_to_step(v: f64, step: f64) -> f64 {
    if step <= 0.0 {
        return v;
    }
    (v / step + 1e-9).floor() * step
}

/// A quantity at exactly the step's precision.
pub fn format_qty(q: f64, step: f64) -> String {
    let s = step.to_string();
    let decimals = s.find('.').map_or(0, |i| s.len() - i - 1).min(8);
    format!("{q:.decimals$}")
}

/// A percentage of the available quote, with leverage, as a perpetual order
/// quantity on the exchange's lot size, rounded down: `(amount, unit,
/// notional, error)`, the unit "base" or "contracts". Below the exchange
/// minimums the rounded amount still comes back, with the error, so the caller
/// can show it.
pub fn percent_amount(
    ex: Exchange,
    symbol: &str,
    px: f64,
    free: f64,
    pct: f64,
    leverage: f64,
) -> (String, &'static str, f64, Option<SpecError>) {
    let Some(sp) = order_spec(ex, symbol) else { return (String::new(), "", 0.0, Some(SpecError::NoSpec)) };
    let mut base = free * pct * leverage / px;
    let mut unit = "base";
    if sp.contracts {
        base /= sp.face;
        unit = "contracts";
    }
    let amount = format_qty(floor_to_step(base, sp.step), sp.step);
    let q: f64 = amount.parse().unwrap_or(0.0);
    if q <= 0.0 || q + 1e-9 < sp.min_qty {
        return (amount, unit, 0.0, Some(SpecError::BelowMinQty));
    }
    let mut notional = q;
    if sp.contracts {
        notional *= sp.face;
    }
    notional *= px;
    let error = (notional + 1e-9 < sp.min_value(px)).then_some(SpecError::BelowNotional);
    (amount, unit, notional, error)
}

impl LotSpec {
    /// The smallest quote value an order may have at `price`: the exchange's
    /// minimum notional, or one minimum lot of contracts on OKX.
    pub fn min_value(&self, price: f64) -> f64 {
        if self.contracts { self.min_qty * self.face * price } else { self.min_notional }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Exchange::*;
    use Market::{Perpetual, Spot};

    #[test]
    fn crypto_order_specs() {
        for (ex, symbol, step, min_qty, min_notional, face, contracts) in [
            (Binance, "SOLUSDT", 0.01, 0.01, 5.0, 1.0, false),
            (Binance, "BNBUSDT", 0.01, 0.01, 5.0, 1.0, false),
            (Bitget, "SOLUSDT", 0.1, 0.1, 5.0, 1.0, false),
            (Bitget, "BNBUSDT", 0.01, 0.01, 5.0, 1.0, false),
            (OKX, "SOL-USDT-SWAP", 0.01, 0.01, 0.0, 1.0, true),
            (OKX, "BNB-USDT-SWAP", 1.0, 1.0, 0.0, 0.01, true),
            (Binance, "SUIUSDT", 0.1, 0.1, 5.0, 1.0, false),
            (Binance, "ATOMUSDT", 0.01, 0.01, 5.0, 1.0, false),
            (Binance, "DOTUSDT", 0.1, 0.1, 5.0, 1.0, false),
            (Bitget, "SUIUSDT", 0.1, 0.1, 5.0, 1.0, false),
            (Bitget, "ATOMUSDT", 1.0, 1.0, 5.0, 1.0, false),
            (OKX, "SUI-USDT-SWAP", 1.0, 1.0, 0.0, 1.0, true),
            (OKX, "DOGE-USDT-SWAP", 0.01, 0.01, 0.0, 1000.0, true),
        ] {
            let want = LotSpec { step, min_qty, min_notional, face, contracts };
            assert_eq!(order_spec(ex, symbol), Some(want), "{ex} {symbol}");
        }
    }

    #[test]
    fn common_coins_are_covered() {
        for ex in [Binance, Bitget, OKX] {
            for coin in ["BTC", "ETH", "SOL", "BNB", "XRP", "DOGE", "ADA", "AVAX", "SUI", "LINK"] {
                let suffix = if ex == OKX { "-USDT-SWAP" } else { "USDT" };
                assert!(order_spec(ex, &format!("{coin}{suffix}")).is_some(), "{ex} {coin}");
            }
        }
    }

    #[test]
    fn panel_quantity_conversions() {
        assert_eq!(base_amount(Gate, Perpetual, "BTC_USDT", "1500"), "0.15");
        assert_eq!(base_amount(OKX, Perpetual, "BTC-USDT-SWAP", "15"), "0.15");
        assert_eq!(base_amount(Gate, Spot, "BTC_USDT", "0.15"), "0.15");
        assert_eq!(wire_amount(Gate, Perpetual, "BTC_USDT", "0.15").unwrap(), "1500");
        assert_eq!(wire_amount(OKX, Perpetual, "BTC-USDT-SWAP", "0.15").unwrap(), "15");
        assert_eq!(wire_amount(Binance, Spot, "BTCUSDT", "0.01").unwrap(), "0.01");
        let base = quote_to_base_amount(Gate, Perpetual, "BTC_USDT", "9000", "60000").unwrap();
        assert_eq!(base, "0.1500");
        assert_eq!(wire_amount(Gate, Perpetual, "BTC_USDT", &base).unwrap(), "1500");
    }

    #[test]
    fn percent_amount_for_common_coins() {
        for (ex, symbol, price, want, notional) in [
            (Binance, "SOLUSDT", 180.0, "2.77", 498.6),
            (Binance, "BNBUSDT", 600.0, "0.83", 498.0),
            (Bitget, "SOLUSDT", 180.0, "2.7", 486.0),
            (Bitget, "BNBUSDT", 600.0, "0.83", 498.0),
            (OKX, "SOL-USDT-SWAP", 180.0, "2.77", 498.6),
            (OKX, "BNB-USDT-SWAP", 600.0, "83", 498.0),
        ] {
            let (amount, _, got, error) = percent_amount(ex, symbol, price, 1000.0, 0.5, 1.0);
            assert_eq!((amount.as_str(), error), (want, Option::None), "{ex} {symbol}");
            assert!((got - notional).abs() <= 0.01, "{ex} {symbol} {got}");
        }
    }

    #[test]
    fn unknown_contract_face_is_refused() {
        for ex in [OKX, Gate] {
            let e = wire_amount(ex, Perpetual, "XYZ-USDT-SWAP", "100").unwrap_err();
            assert_eq!(e.downcast_ref(), Some(&SpecError::NoSpec), "{ex}");
        }
        assert!(wire_amount(Gate, Spot, "XYZ_USDT", "100").is_ok());
        assert_eq!(wire_amount(Binance, Perpetual, "XYZUSDT", "100").unwrap(), "100");
    }

    #[test]
    fn spot_quote_buy_is_not_rounded_to_a_contract_step() {
        assert_eq!(quote_to_base_amount(Gate, Spot, "BTC_USDT", "150000", "60000").unwrap(), "2.50000000");
        assert_eq!(quote_to_base_amount(OKX, Spot, "BTC-USDT", "5000", "60000").unwrap(), "0.08333333");
    }

    #[test]
    fn rwa_order_specs() {
        for (ex, symbol, step) in [
            (Binance, "QQQUSDT", 0.01),
            (Binance, "SPYUSDT", 0.01),
            (Binance, "TQQQUSDT", 0.01),
            (Binance, "SQQQUSDT", 0.01),
            (Binance, "NVDAUSDT", 0.01),
            (Binance, "XAUUSDT", 0.001),
            (Binance, "COPPERUSDT", 0.1),
            (Bitget, "QQQUSDT", 0.01),
            (Bitget, "SPYUSDT", 0.01),
            (Bitget, "TQQQUSDT", 0.01),
            (Bitget, "SQQQUSDT", 0.01),
            (Bitget, "NVDAUSDT", 0.01),
            (Bitget, "XPTUSDT", 0.001),
            (Bitget, "SP500USDT", 0.0001),
            // Bitget quotes SNXX at a 0.00001 step, unlike the other equity perps.
            (Bitget, "SNXXUSDT", 0.00001),
        ] {
            let sp = order_spec(ex, symbol).unwrap_or_else(|| panic!("no spec for {ex} {symbol}"));
            assert_eq!((sp.step, sp.min_qty, sp.min_notional), (step, step, 5.0), "{ex} {symbol}");
        }
        for (ex, symbol, step) in [
            (Binance, "BTCUSDT", 0.001),
            (Binance, "ETHUSDT", 0.001),
            (Bitget, "BTCUSDT", 0.0001),
            (Bitget, "ETHUSDT", 0.01),
        ] {
            assert_eq!(order_spec(ex, symbol).unwrap().step, step, "crypto rule overridden: {ex} {symbol}");
        }
    }

    #[test]
    fn rwa_percent_amount() {
        for ex in [Binance, Bitget] {
            let (amount, unit, notional, error) = percent_amount(ex, "QQQUSDT", 647.0, 1000.0, 0.5, 1.0);
            assert_eq!((amount.as_str(), unit, error), ("0.77", "base", Option::None), "{ex}");
            assert!((490.0..=510.0).contains(&notional));
            let (.., error) = percent_amount(ex, "SPYUSDT", 100.0, 100.0, 0.01, 1.0);
            assert_eq!(error, Some(SpecError::BelowNotional), "{ex}");
        }
    }
}
