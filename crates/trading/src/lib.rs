//! Signed private exchange requests for spot and USDT perpetual accounts.
//!
//! A write whose outcome is unknown comes back as [`UnknownOutcome`]: it may
//! have reached the venue, so it is never replayed and the caller reconciles
//! by client ID. Dropping a write's future mid-flight loses that answer, so
//! run writes to completion (spawn them), never under a timeout or `select!`.

pub mod client;
pub mod entry;
pub mod leverage;
pub mod position_mode;
pub mod profiles;
pub mod quote;
pub mod spec;
mod spec_crypto;
mod spec_rwa;
pub mod store;
pub mod types;

pub mod binance;
pub mod bitget;
pub mod bitget_uta;
pub mod bybit;
pub mod coinbase;
pub mod coinbase_key;
pub mod coinbaseint;
pub mod exness;
pub mod gate;
pub mod hyperliquid;
pub mod hyperliquid_sign;
pub mod kraken;
pub mod krakenfutures;
pub mod okx;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod testutil;

pub use client::{Client, OrderFate, display_price, order_time_compact, order_time_text, order_time_value, parse_order_time};
pub use entry::EntryResult;
pub use exness::exness_credentials;
pub use leverage::LeverageSetting;
pub use profiles::{default_config, new_profile_id, profile_id};
pub use spec::{
    LotSpec, SpecError, base_amount, base_symbol, contract_face, floor_to_step, format_qty, order_spec,
    percent_amount, perpetual_uses_contracts, quote_to_base_amount, wire_amount,
};
pub use store::{load_configs, save_configs};
pub use types::{
    APIError, Balance, Config, Exchange, Market, Order, OrderRequest, PartialError, Position, UnknownOutcome,
    api_error, default_market, find_error, supported_markets, unknown_outcome,
};
