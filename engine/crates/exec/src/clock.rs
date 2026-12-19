//! Time sources. Only this module reads the wall clock.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use makerbook_domain::TsMs;

/// A source of the current time in ms since the Unix epoch (UTC).
pub trait Clock: Send + Sync + std::fmt::Debug {
    /// Current time.
    fn now_ms(&self) -> TsMs;
}

/// The wall clock.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> TsMs {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
        }
    }
}

/// A clock that only moves when told to (tests).
#[derive(Debug, Default)]
pub struct ManualClock {
    now: AtomicI64,
}

impl ManualClock {
    /// A clock reading `ts_ms`.
    pub fn new(ts_ms: TsMs) -> Self {
        Self {
            now: AtomicI64::new(ts_ms),
        }
    }

    /// Sets the time.
    pub fn set(&self, ts_ms: TsMs) {
        self.now.store(ts_ms, Ordering::SeqCst);
    }

    /// Moves the time forward by `ms` (backward if negative).
    pub fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> TsMs {
        self.now.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_is_after_2024() {
        assert!(SystemClock.now_ms() > 1_704_067_200_000);
    }

    #[test]
    fn manual_clock_set_and_advance() {
        let c = ManualClock::new(1_000);
        assert_eq!(c.now_ms(), 1_000);
        c.advance(250);
        assert_eq!(c.now_ms(), 1_250);
        c.set(5);
        assert_eq!(c.now_ms(), 5);
        assert_eq!(ManualClock::default().now_ms(), 0);
    }
}
