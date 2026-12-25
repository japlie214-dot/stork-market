//! Client of the Python EDGAR service (`python/rustbar_edgar`). The protocol
//! and the shape of the data are in `docs/edgar-contract.md`.
//!
//! ```ignore
//! let client = Client::new(Settings::default());
//! let answer = client.financials("AAPL", "income", "annual").on_progress(|p| {}).send().await?;
//! let table: &Dataset = answer.dataset()?;
//! ```
//! Dropping the future of `send` cancels the request.

mod client;
mod error;
pub mod fake;
pub mod format;
mod methods;
mod transport;
mod types;

pub use client::{Client, Params, Progress, Request, Settings};
pub use error::{Error, ErrorKind, Result};
pub use format::FormatOptions;
pub use transport::{Connect, Connection, Launch, Service, find_launch};
pub use types::*;
