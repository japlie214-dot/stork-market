//! RustBar's window: `App` is `rb_core::Model` with what only the screen
//! knows. One module per feature owner; `app` draws the window and calls them.

pub mod alerts;
pub mod app;
pub mod calendar;
pub mod marketmap;
pub mod news;
pub mod notes;
pub mod objtree;
pub mod outlook;
pub mod rupiah;
pub mod stables;
pub mod screener;
pub mod bars;
pub mod chart;
pub mod chartkinds;
pub mod company;
pub mod compare;
pub mod drawings;
mod drawings_paint;
pub mod flow;
pub mod host;
pub mod indicators;
pub mod intraday_period;
pub mod intraday_view;
pub mod run;
pub mod settings_view;
pub mod share;
pub mod strategy;
pub mod symicon;
pub mod templates;
pub mod sim;
mod replay_report;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod market_dialogs_tests;
#[cfg(test)]
mod watch_more_tests;
pub mod tools;
pub mod util;
pub mod watch;
pub mod window_place;

#[cfg(test)]
pub mod testing;

pub use app::App;
#[cfg(test)]
mod drawings_tests;
#[cfg(test)]
mod intervals_tests;
#[cfg(test)]
mod intraday_tests;
#[cfg(test)]
mod objtree_tests;
#[cfg(test)]
mod watchimport_tests;
#[cfg(test)]
mod tabs_tests;
#[cfg(test)]
mod window_tests;
#[cfg(test)]
mod watchdeck_tests;
#[cfg(test)]
mod templates_tests;
