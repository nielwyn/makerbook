//! Backtest status and results.

use serde::{Deserialize, Serialize};

use crate::{Decimal, TsMs};

/// Lifecycle of a backtest run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacktestStatus {
    /// Waiting to run.
    Queued,
    /// Running.
    Running,
    /// Finished successfully.
    Done,
    /// Finished with an error.
    Failed,
    /// Canceled by the user.
    Canceled,
}

vocab_enum!(BacktestStatus, "backtest_status", {
    Queued => "queued",
    Running => "running",
    Done => "done",
    Failed => "failed",
    Canceled => "canceled",
});

/// One point of an equity curve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EquityPoint {
    /// Time of the point.
    pub ts_ms: TsMs,
    /// Equity in the quote asset.
    pub equity: Decimal,
}

/// Percentages are in percent ("12.5" = 12.5%). Exact formulas are defined in step 05.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacktestMetrics {
    /// Starting equity.
    pub initial_equity: Decimal,
    /// Ending equity.
    pub final_equity: Decimal,
    /// Total return in percent.
    pub total_return_pct: Decimal,
    /// Buy-and-hold return over the same period, in percent.
    pub buy_hold_return_pct: Decimal,
    /// Maximum drawdown in percent.
    pub max_drawdown_pct: Decimal,
    /// Sharpe ratio.
    pub sharpe_ratio: Decimal,
    /// Number of trades.
    pub num_trades: u32,
    /// Share of winning trades, in percent.
    pub win_rate_pct: Decimal,
    /// Total fees paid in the quote asset.
    pub fees_paid: Decimal,
    /// Share of time with a non-zero position, in percent.
    pub exposure_pct: Decimal,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn vocabulary() {
        crate::test_util::check_vocab(
            BacktestStatus::TEST_ALL,
            BacktestStatus::as_str,
            "backtest_status",
        );
    }

    #[test]
    fn serde_round_trips() {
        let m = BacktestMetrics {
            initial_equity: dec!(1000),
            final_equity: dec!(1125),
            total_return_pct: dec!(12.5),
            buy_hold_return_pct: dec!(-3.2),
            max_drawdown_pct: dec!(7.1),
            sharpe_ratio: dec!(1.23),
            num_trades: 4,
            win_rate_pct: dec!(75),
            fees_paid: dec!(0.8),
            exposure_pct: dec!(40),
        };
        let j = serde_json::to_value(&m).unwrap();
        assert_eq!(j["total_return_pct"], "12.5");
        assert_eq!(j["num_trades"], 4);
        assert_eq!(serde_json::from_value::<BacktestMetrics>(j).unwrap(), m);

        let p = EquityPoint {
            ts_ms: 1,
            equity: dec!(1000.5),
        };
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(s, r#"{"ts_ms":1,"equity":"1000.5"}"#);
        assert_eq!(serde_json::from_str::<EquityPoint>(&s).unwrap(), p);
    }
}
