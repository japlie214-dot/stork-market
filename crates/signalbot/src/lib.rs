//! signalbot trains the owner on trade signals over Telegram. A scanner
//! ([`Scanner`]) finds pullbacks on ETHUSDC.P 5m, draws them and has Claude
//! write why they are good or bad against the owner's own record; the bot
//! ([`Bot`]) sends each as a chart and a plan with three buttons, 下单, 不下,
//! 稍等. 下单 opens a paper trade at the price of the moment; every signal,
//! taken or not, is then followed on the real prices to its stop or target,
//! and each morning brings back yesterday's, chart by chart.
//!
//! The two meet in a folder: the scanner writes inbox/<id>.json and its chart,
//! the bot sends them and keeps each as sent/<id>.json (a [`Record`]). Only the
//! owner, the first to send /start, is answered.

use std::{path::Path, sync::Arc};

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use rb_market::Bar;

mod bot;
mod coach;
mod paper;
mod review;
mod scan;
mod scanner;
mod telegram;
#[cfg(test)]
mod tests;

pub use bot::{Bot, Decision, Signal, caption};
pub use coach::Coach;
pub use paper::{Exit, HOLD, Paper, RISK, Record, r_multiple};
pub use review::{REVIEW_AT, review};
pub use scan::{Setup, scan};
pub use scanner::{FALLBACK_FROM, SEND_FROM, Scanner};

/// Draws bars as OpenBar does, EMA20 and VWAP on them and the signal's plan; a
/// label is written over the plan, for a chart of how it went.
pub type Chart = Arc<dyn Fn(&[Bar], &Signal, &str, &Path) -> anyhow::Result<()> + Send + Sync>;

/// The time of the moment; tests set it.
pub type Clock = Arc<dyn Fn() -> Time + Send + Sync>;

pub type Time = DateTime<FixedOffset>;

/// The owner's clock: their days, red lines and hours are in it.
pub fn beijing() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("a valid offset")
}

fn system_clock() -> Clock {
    Arc::new(|| Utc::now().with_timezone(&beijing()))
}

/// Go's zero `time.Time`.
fn zero_time() -> Time {
    NaiveDate::from_ymd_opt(1, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|d| Utc.from_utc_datetime(&d).fixed_offset())
        .expect("year 1")
}

fn unix_ms(ms: i64) -> Time {
    DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&beijing())
}
