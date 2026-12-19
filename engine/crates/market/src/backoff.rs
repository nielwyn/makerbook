//! Deterministic exponential backoff (no jitter).

/// Exponential backoff: `initial_ms`, doubling each call, capped at `max_ms`.
#[derive(Debug, Clone)]
pub struct Backoff {
    initial_ms: u64,
    max_ms: u64,
    current_ms: u64,
}

impl Backoff {
    /// New backoff. `initial_ms` is clamped to at least 1 and at most `max_ms`.
    pub fn new(initial_ms: u64, max_ms: u64) -> Self {
        let max_ms = max_ms.max(1);
        let initial_ms = initial_ms.clamp(1, max_ms);
        Self {
            initial_ms,
            max_ms,
            current_ms: initial_ms,
        }
    }

    /// The next delay: 250, 500, 1000, … up to the cap (for `new(250, _)`).
    pub fn next_delay_ms(&mut self) -> u64 {
        let d = self.current_ms;
        self.current_ms = self.current_ms.saturating_mul(2).min(self.max_ms);
        d
    }

    /// Start again from `initial_ms`.
    pub fn reset(&mut self) {
        self.current_ms = self.initial_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_and_caps() {
        let mut b = Backoff::new(250, 30_000);
        let got: Vec<u64> = (0..10).map(|_| b.next_delay_ms()).collect();
        assert_eq!(
            got,
            vec![250, 500, 1000, 2000, 4000, 8000, 16_000, 30_000, 30_000, 30_000]
        );
    }

    #[test]
    fn reset_restarts() {
        let mut b = Backoff::new(250, 30_000);
        b.next_delay_ms();
        b.next_delay_ms();
        b.reset();
        assert_eq!(b.next_delay_ms(), 250);
    }

    #[test]
    fn degenerate_inputs() {
        let mut b = Backoff::new(0, 0);
        assert_eq!(b.next_delay_ms(), 1);
        let mut b = Backoff::new(100, 50);
        assert_eq!(b.next_delay_ms(), 50);
        let mut b = Backoff::new(u64::MAX / 2 + 1, u64::MAX);
        b.next_delay_ms();
        assert_eq!(b.next_delay_ms(), u64::MAX);
    }
}
