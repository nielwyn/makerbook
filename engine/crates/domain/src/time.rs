//! Timestamps and candle intervals.

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch, UTC.
pub type TsMs = i64;

/// Candle interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Interval {
    /// One minute.
    #[serde(rename = "1m")]
    M1,
    /// Five minutes.
    #[serde(rename = "5m")]
    M5,
    /// Fifteen minutes.
    #[serde(rename = "15m")]
    M15,
    /// One hour.
    #[serde(rename = "1h")]
    H1,
    /// Four hours.
    #[serde(rename = "4h")]
    H4,
    /// One day (aligned to 00:00 UTC).
    #[serde(rename = "1d")]
    D1,
}

vocab_enum!(Interval, "interval", {
    M1 => "1m",
    M5 => "5m",
    M15 => "15m",
    H1 => "1h",
    H4 => "4h",
    D1 => "1d",
});

const MINUTE_MS: i64 = 60_000;

impl Interval {
    /// Every interval, shortest first.
    pub const ALL: [Interval; 6] = [
        Interval::M1,
        Interval::M5,
        Interval::M15,
        Interval::H1,
        Interval::H4,
        Interval::D1,
    ];

    /// Length of the interval in milliseconds.
    pub fn duration_ms(self) -> i64 {
        match self {
            Interval::M1 => MINUTE_MS,
            Interval::M5 => 5 * MINUTE_MS,
            Interval::M15 => 15 * MINUTE_MS,
            Interval::H1 => 60 * MINUTE_MS,
            Interval::H4 => 240 * MINUTE_MS,
            Interval::D1 => 1_440 * MINUTE_MS,
        }
    }

    /// Start of the interval containing ts_ms (floor, using rem_euclid).
    pub fn align(self, ts_ms: TsMs) -> TsMs {
        ts_ms - ts_ms.rem_euclid(self.duration_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DomainError;

    #[test]
    fn vocabulary() {
        crate::test_util::check_vocab(Interval::TEST_ALL, Interval::as_str, "interval");
        assert_eq!(Interval::ALL.as_slice(), Interval::TEST_ALL);
        assert_eq!(
            "2m".parse::<Interval>(),
            Err(DomainError::InvalidEnum {
                kind: "interval",
                value: "2m".into()
            })
        );
    }

    #[test]
    fn durations() {
        assert_eq!(Interval::M1.duration_ms(), 60_000);
        assert_eq!(Interval::M5.duration_ms(), 300_000);
        assert_eq!(Interval::M15.duration_ms(), 900_000);
        assert_eq!(Interval::H1.duration_ms(), 3_600_000);
        assert_eq!(Interval::H4.duration_ms(), 14_400_000);
        assert_eq!(Interval::D1.duration_ms(), 86_400_000);
    }

    #[test]
    fn align_floors() {
        assert_eq!(Interval::M1.align(61_234), 60_000);
        assert_eq!(Interval::M1.align(60_000), 60_000);
        assert_eq!(Interval::M1.align(0), 0);
        assert_eq!(Interval::M1.align(-1), -60_000);
        assert_eq!(Interval::M5.align(-300_000), -300_000);
        assert_eq!(Interval::H1.align(3_599_999), 0);
        // 2024-01-02T13:45:00Z -> 2024-01-02T00:00:00Z
        assert_eq!(Interval::D1.align(1_704_203_100_000), 1_704_153_600_000);
        assert_eq!(Interval::H4.align(1_704_203_100_000), 1_704_196_800_000);
    }
}
