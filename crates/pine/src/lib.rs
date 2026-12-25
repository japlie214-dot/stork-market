//! Indicators written in a subset of TradingView's Pine Script (versions 4 to
//! 6): the declarations, inputs, operators, if, for, while and switch,
//! functions, types and methods of the script's own (udt.rs), history
//! references and most of the ta, math and color functions, and their plots,
//! levels, fills, backgrounds, shapes and drawing objects.
//!
//! A script runs once on every bar, from the oldest on, as on TradingView:
//! each variable, and each call of a ta function, keeps its values by bar,
//! so that running the newest bar again, as it changes, gives what running
//! every bar would.
//!
//! The front end compiles a script to closures over numbered slots of a
//! [`Machine`]; runtime problems unwind with a [`RunError`] that
//! [`Script::run`] catches.
//!
//! ```ignore
//! let script = rb_pine::compile(src)?;                 // Arc<Script>
//! let m = script.run(None, &bars, &inputs, 0, env);    // every bar
//! let m = script.run(Some(m), &bars, &inputs, bars.len() - 1, env); // the newest again
//! ```

pub use rb_market::Bar;

mod array;
mod builtins;
mod candle;
mod collections;
mod compile;
mod decl;
#[path = "enum.rs"]
mod enums;
mod external;
mod lex;
mod numformat;
mod obj;
mod parse;
mod prefix;
mod run;
mod runtime;
mod security;
mod strategy;
mod table;
mod timeformat;
mod udt;

pub use compile::{compile, compile_lazy};
pub use decl::{COLORS, DISPLAY_PANE, DISPLAY_PRICE_SCALE, DISPLAY_STATUS_LINE, names};
pub use lex::{Error, Text, line};
pub use obj::*;
pub use run::*;
pub use runtime::{LogEntry, MAX_LOGS};
pub use security::{SecurityError, interval_key};
pub use strategy::*;
pub use table::*;
pub use timeformat::Zone;

#[cfg(test)]
mod tests;
