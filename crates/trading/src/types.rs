use std::fmt;

use anyhow::{Result, bail};
use base64::Engine;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, Zero};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! string_enum {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            /// Go's empty string; also what an unrecognised name reads as.
            #[default]
            None,
            $($variant,)*
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    Self::None => "",
                    $(Self::$variant => $text,)*
                }
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s {
                    $($text => Self::$variant,)*
                    _ => Self::None,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.pad(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                Ok(Self::from(String::deserialize(d)?.as_str()))
            }
        }
    };
}

string_enum!(Exchange {
    Binance = "binance",
    OKX = "okx",
    Bitget = "bitget",
    Bybit = "bybit",
    Gate = "gate",
    Hyperliquid = "hyperliquid",
    Coinbase = "coinbase",
    Kraken = "kraken",
    // Coinbase International Exchange (Deribit gateway), perpetuals only
    CoinbaseInt = "coinbaseint",
    // Kraken Derivatives (Futures), contracts only
    KrakenFutures = "krakenfutures",
    // Exness Trader API 1.0.2: CFDs in lots, hedged positions
    Exness = "exness",
});

string_enum!(Market {
    Spot = "spot",
    Perpetual = "perpetual",
});

/// One exchange account. Credentials are excluded from ordinary JSON
/// snapshots; `save_configs` is the disk boundary.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Default")]
    pub default: bool,
    #[serde(rename = "Exchange")]
    pub exchange: Exchange,
    #[serde(rename = "Market")]
    pub market: Market,
    #[serde(rename = "AccountMode")]
    pub account_mode: String,
    #[serde(skip)]
    pub api_key: String,
    #[serde(skip)]
    pub secret: String,
    #[serde(skip)]
    pub passphrase: String,
    #[serde(rename = "Demo")]
    pub demo: bool,
    /// An Exness account's Gateway host, as Key Management shows it.
    #[serde(rename = "Gateway", skip_serializing_if = "String::is_empty")]
    pub gateway: String,
    /// An Exness trading account's number.
    #[serde(rename = "AccountID", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
}

// A derived Debug would put the keys into logs.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("default", &self.default)
            .field("exchange", &self.exchange)
            .field("market", &self.market)
            .field("account_mode", &self.account_mode)
            .field("demo", &self.demo)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Balance {
    pub asset: String,
    pub free: String,
    pub locked: String,
    pub total: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Order {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "ClientID")]
    pub client_id: String,
    pub symbol: String,
    pub side: String,
    #[serde(rename = "Type")]
    pub kind: String,
    pub amount: String,
    pub price: String,
    pub filled: String,
    pub status: String,
    pub trigger_price: String,
    pub position_side: String,
    pub stop_loss: String,
    pub take_profit: String,
    /// Exchange timestamp (raw ms, or RFC3339), used for the trade history.
    pub time: String,
    /// Actual average fill price (avgPrice / avgPx / priceAvg), used for
    /// realized PnL.
    pub avg_price: String,
    pub reduce_only: bool,
    pub algo: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Position {
    /// The venue's own, where positions have one (Exness).
    #[serde(rename = "ID")]
    pub id: String,
    pub symbol: String,
    pub side: String,
    pub amount: String,
    pub entry_price: String,
    pub mark_price: String,
    #[serde(rename = "UnrealizedPnL")]
    pub unrealized_pnl: String,
    pub margin_mode: String,
    pub position_side: String,
    pub leverage: String,
    pub liquidation_price: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderRequest {
    pub symbol: String,
    pub side: String,
    pub kind: String,
    pub amount: String,
    pub price: String,
    pub position_side: String,
    pub margin_mode: String,
    pub client_id: String,
    pub quantity_unit: String,
    pub reduce_only: bool,
    /// Exits to attach to the entry; only this crate sets them.
    pub attached: Attached,
}

/// Its fields are private to the crate, so that only `place_entry` attaches
/// exits to an entry order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attached {
    pub(crate) stop_loss: String,
    pub(crate) take_profit: String,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{exchange} [{code}]: {message}")]
pub struct APIError {
    pub exchange: Exchange,
    pub code: String,
    pub message: String,
}

/// A write may have reached the venue. Reconcile by client ID before retrying.
#[derive(Debug, Clone, thiserror::Error)]
#[error("Exchange write outcome unknown; refresh orders before retrying. Client ID: {client_id}")]
pub struct UnknownOutcome {
    pub client_id: String,
}

// No `source()`: the cause is already part of the text. `find_error` looks
// inside it.
#[derive(Debug)]
pub struct PartialError {
    pub succeeded: Vec<Order>,
    pub cause: anyhow::Error,
}

impl fmt::Display for PartialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} protection order(s) accepted; another failed: {:#}. Refresh orders before retrying",
            self.succeeded.len(),
            self.cause
        )
    }
}

impl std::error::Error for PartialError {}

/// Go's `errors.As`: looks through a [`PartialError`] to what caused it.
pub fn find_error<E>(e: &anyhow::Error) -> Option<&E>
where
    E: fmt::Display + fmt::Debug + Send + Sync + 'static,
{
    e.downcast_ref::<E>().or_else(|| e.downcast_ref::<PartialError>().and_then(|p| find_error(&p.cause)))
}

/// Set when a write may have reached the venue: never send it again as new.
pub fn unknown_outcome(e: &anyhow::Error) -> Option<&UnknownOutcome> {
    find_error(e)
}

pub fn api_error(e: &anyhow::Error) -> Option<&APIError> {
    find_error(e)
}

/// `^(0|[1-9][0-9]*)(\.[0-9]+)?$`
fn is_decimal(s: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (s, None),
    };
    digits(whole) && (whole == "0" || !whole.starts_with('0')) && frac.is_none_or(digits)
}

/// `^[A-Z0-9]+([-_][A-Z0-9]+){0,2}$`
pub(crate) fn is_symbol(s: &str) -> bool {
    let parts: Vec<&str> = s.split(['-', '_']).collect();
    parts.len() <= 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

/// `^[a-zA-Z0-9]{1,32}$`
pub(crate) fn is_client_id(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub(crate) fn number(s: &str) -> bool {
    s.len() <= 80 && is_decimal(s.strip_prefix('-').unwrap_or(s))
}

pub(crate) fn positive(s: &str) -> bool {
    s.len() <= 80 && is_decimal(s) && rat(s).is_some_and(|n| n.is_positive())
}

pub(crate) fn nonzero(s: &str) -> bool {
    rat(s).is_some_and(|n| !n.is_zero())
}

/// Go's `big.Rat.SetString` for what venues send: a fraction `a/b`, or a
/// decimal with an optional sign and exponent.
pub(crate) fn rat(s: &str) -> Option<BigRational> {
    let (neg, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let int = |d: &str| -> Option<BigInt> {
        if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        d.parse().ok()
    };
    let value = if let Some((a, b)) = body.split_once('/') {
        let den = int(b)?;
        if den.is_zero() {
            return None;
        }
        BigRational::new(int(a)?, den)
    } else {
        let (mantissa, exp) = match body.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i64>().ok()?),
            None => (body, 0),
        };
        let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = int(&format!("{whole}{frac}"))?;
        let shift = exp.checked_sub(frac.len() as i64)?;
        // A venue never needs more; a hostile exponent must not exhaust memory.
        if shift.unsigned_abs() > 10_000 {
            return None;
        }
        let ten = BigInt::from(10).pow(shift.unsigned_abs() as u32);
        if shift >= 0 { BigRational::from(digits * ten) } else { BigRational::new(digits, ten) }
    };
    Some(if neg { -value } else { value })
}

/// Go's `big.Rat.FloatString`: `scale` places, halves rounded away from zero.
pub(crate) fn float_string(x: &BigRational, scale: usize) -> String {
    let neg = x.is_negative();
    let num = x.numer().abs();
    let den = x.denom();
    let unit = BigInt::from(10).pow(scale as u32);
    let mut q = &num / den;
    let mut r = (&num % den) * &unit;
    let mut frac = &r / den;
    r %= den;
    if &r + &r >= *den {
        frac += 1;
        if frac >= unit {
            frac -= &unit;
            q += 1;
        }
    }
    let mut out = String::from(if neg { "-" } else { "" });
    out.push_str(&q.to_string());
    if scale > 0 {
        let digits = frac.to_string();
        out.push('.');
        out.extend(std::iter::repeat_n('0', scale.saturating_sub(digits.len())));
        out.push_str(&digits);
    }
    out
}

pub(crate) fn compare(a: &str, b: &str) -> i32 {
    match (rat(a), rat(b)) {
        (Some(x), Some(y)) => x.cmp(&y) as i32,
        _ => 0,
    }
}

/// The more fractional digits of the two operands, so a wire value never
/// rounds a small quantity away.
fn scale_of(a: &str, b: &str) -> usize {
    [a, b].iter().filter_map(|s| s.split_once('.').map(|(_, v)| v.len())).max().unwrap_or(0)
}

/// a × b as a plain decimal. Used to convert a base coin quantity into a quote
/// amount for venues whose spot market buy takes quote spend.
pub(crate) fn multiply_decimal(a: &str, b: &str) -> Option<String> {
    Some(float_string(&(rat(a)? * rat(b)?), scale_of(a, b)))
}

/// a ÷ b as a plain decimal with the requested scale, used to convert a spot
/// quote spend into base coins before lot rounding.
pub(crate) fn divide_decimal(a: &str, b: &str, scale: i64) -> Option<String> {
    let (x, y) = (rat(a)?, rat(b)?);
    if y.is_zero() {
        return None;
    }
    Some(float_string(&(x / y), scale.max(0) as usize))
}

pub(crate) fn abs(s: &str) -> &str {
    s.strip_prefix('-').unwrap_or(s)
}

pub(crate) fn add(a: &str, b: &str) -> String {
    let x = rat(a).unwrap_or_else(BigRational::zero);
    let y = rat(b).unwrap_or_else(BigRational::zero);
    float_string(&(x + y), scale_of(a, b))
}

/// a - b, or `None` if either input is not a number. Used only for
/// informational locked-balance derivation.
pub(crate) fn subtract_decimal(a: &str, b: &str) -> Option<String> {
    Some(float_string(&(rat(a)? - rat(b)?), scale_of(a, b)))
}

pub(crate) fn client_id() -> Result<String> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(format!("ob{}", hex::encode(b)))
}

/// The single source of truth for which account markets an exchange adapter
/// implements. The UI uses it to hide unsupported choices, and
/// `Config::validate` to reject combinations that would otherwise reach an
/// adapter that cannot serve them.
pub fn supported_markets(ex: Exchange) -> &'static [Market] {
    use Exchange::*;
    match ex {
        Coinbase | Kraken => &[Market::Spot],
        CoinbaseInt | KrakenFutures | Exness => &[Market::Perpetual],
        Hyperliquid | Binance | OKX | Bitget | Bybit | Gate => &[Market::Spot, Market::Perpetual],
        None => &[],
    }
}

/// The requested market when the exchange supports it, else the exchange's
/// first one, so an existing selection never survives into an incompatible
/// profile.
pub fn default_market(ex: Exchange, market: Market) -> Market {
    let markets = supported_markets(ex);
    if markets.contains(&market) {
        return market;
    }
    markets.first().copied().unwrap_or(market)
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        use Exchange as E;
        if self.exchange == E::Bitget {
            if !matches!(self.account_mode.as_str(), "" | "classic" | "unified") {
                bail!("Bitget account mode must be classic or unified");
            }
        } else if !self.account_mode.is_empty() {
            bail!("Account mode is only applicable to Bitget");
        }
        let markets = supported_markets(self.exchange);
        if markets.is_empty() {
            bail!("Unsupported exchange");
        }
        if !markets.contains(&self.market) {
            match self.exchange {
                E::Hyperliquid => bail!("Hyperliquid supports perpetual accounts only"),
                E::CoinbaseInt | E::KrakenFutures => bail!("This exchange supports perpetual accounts only"),
                E::Coinbase | E::Kraken => bail!("Coinbase and Kraken support spot accounts only"),
                _ => bail!("Unsupported market"),
            }
        }
        // Not Go's: these have one host and it is the real one, so a demo
        // account of theirs would trade with real money.
        if self.demo && matches!(self.exchange, E::Coinbase | E::Kraken | E::CoinbaseInt) {
            bail!("{:?} has no demo account here; its orders would be real", self.exchange);
        }
        if self.exchange == E::Exness {
            crate::exness::exness_credentials(self).validate()?;
            return Ok(());
        }
        if self.api_key.trim().is_empty() || self.secret.trim().is_empty() {
            bail!("API key and secret are required");
        }
        // OKX and Bitget need a passphrase too. Hyperliquid is a
        // wallet-signing DEX: api_key carries the wallet address and secret
        // the private key.
        if matches!(self.exchange, E::OKX | E::Bitget) && self.passphrase.trim().is_empty() {
            bail!("Passphrase is required");
        }
        if self.exchange == E::Hyperliquid {
            let address = self.api_key.trim();
            if !address.starts_with("0x") || address.len() != 42 {
                bail!("Hyperliquid wallet address must start with 0x and be 42 characters");
            }
            let key = self.secret.trim();
            let key = key.strip_prefix("0x").unwrap_or(key);
            if key.len() != 64 || hex::decode(key).is_err() {
                bail!("Hyperliquid private key must be 32-byte hex");
            }
        }
        if self.exchange == E::KrakenFutures {
            // Go's decoder skips line breaks and ignores stray padding bits.
            let key: String = self.secret.trim().chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
            let lenient = base64::engine::GeneralPurpose::new(
                &base64::alphabet::STANDARD,
                base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
            );
            if lenient.decode(key).is_err() {
                bail!("Kraken Futures secret must be base64 encoded");
            }
        }
        for s in [&self.api_key, &self.secret, &self.passphrase] {
            if matches!(self.exchange, E::Coinbase | E::CoinbaseInt) && s.contains("-----BEGIN") {
                continue; // Coinbase stores a multi-line PEM private key
            }
            if s.contains(['\r', '\n']) {
                bail!("Invalid credential characters");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_stay_exact() {
        assert_eq!(add("0.123456789123456789", "0.000000000000000001"), "0.123456789123456790");
        assert_eq!(multiply_decimal("0.001", "60000.5").unwrap(), "60.001"); // 60.0005 rounded half away from zero
        assert_eq!(divide_decimal("25", "3", 4).unwrap(), "8.3333");
        assert_eq!(subtract_decimal("1", "1.25").unwrap(), "-0.25");
        assert!(divide_decimal("1", "0", 4).is_none());
        assert_eq!(compare("1e-5", "0.00001"), 0);
        assert!(positive("0.1") && !positive("01") && !positive(".5") && !positive("1.") && !positive("0"));
        assert!(number("-2.5") && !number("+2") && nonzero("-1") && !nonzero("0.000"));
    }

    #[test]
    fn a_partial_failure_still_shows_an_unknown_write() {
        let e = anyhow::Error::new(PartialError {
            succeeded: vec![Order::default()],
            cause: UnknownOutcome { client_id: "x".into() }.into(),
        });
        assert_eq!(unknown_outcome(&e).unwrap().client_id, "x");
        assert!(e.to_string().contains("Client ID: x"));
    }

    #[test]
    fn debug_and_json_keep_the_keys_out() {
        let c = Config {
            api_key: "my-key".into(),
            secret: "my-secret".into(),
            passphrase: "my-pass".into(),
            ..Default::default()
        };
        let text = format!("{c:?}{}", serde_json::to_string(&c).unwrap());
        assert!(!text.contains("my-"), "{text}");
    }

    #[test]
    fn a_demo_account_never_reaches_a_live_only_exchange() {
        use Exchange as E;
        for exchange in [E::Coinbase, E::Kraken, E::CoinbaseInt] {
            let market = supported_markets(exchange)[0];
            let cfg = Config { exchange, market, demo: true, api_key: "k".into(), secret: "s".into(), ..Default::default() };
            assert!(cfg.validate().unwrap_err().to_string().contains("no demo account"), "{exchange:?}");
            let live = Config { demo: false, ..cfg };
            assert!(live.validate().map_or_else(|e| !e.to_string().contains("no demo account"), |()| true));
        }
    }
}
