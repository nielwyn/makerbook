//! Deterministic backtester for makerbook: loads Binance 1m kline dumps, replays them through
//! the same strategy, risk manager, order state machine and candle aggregator used live, and
//! fills orders with a candle-based model (fees + slippage). Same input → byte-identical report.
//!
//! No clock, no randomness, no I/O outside [`data`].
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod data;
pub mod error;
pub mod metrics;
pub mod runner;
pub mod sim;

pub use data::{load_1m, month_path, months_covering, read_month_zip};
pub use error::BacktestError;
pub use metrics::compute_metrics;
pub use runner::{
    default_rules, run_backtest, run_backtest_with_strategy, BacktestReport, BacktestRequest,
    BacktestUpdate,
};
pub use sim::{sim_order, would_match_on_placement, SimOutcome};
