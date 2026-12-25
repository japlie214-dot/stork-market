//! The clock, so tests can set it. Times are Unix milliseconds; 0 stands for
//! Go's zero time (long ago).

use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

/// Cheap to clone and to hand to background work. It reads the real clock
/// until [`Clock::set`].
#[derive(Debug, Clone, Default)]
pub struct Clock(Arc<AtomicI64>);

impl Clock {
    pub fn now_ms(&self) -> i64 {
        match self.0.load(Ordering::Relaxed) {
            0 => chrono::Utc::now().timestamp_millis(),
            fixed => fixed,
        }
    }
    pub fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::Relaxed);
    }
    /// Moves a set clock on; a real one is set at now plus `ms`.
    pub fn advance(&self, ms: i64) {
        self.set(self.now_ms() + ms);
    }
    /// How long since `t`, zero for a time still to come.
    pub fn since(&self, t: i64) -> std::time::Duration {
        std::time::Duration::from_millis(self.now_ms().saturating_sub(t).max(0) as u64)
    }
}
