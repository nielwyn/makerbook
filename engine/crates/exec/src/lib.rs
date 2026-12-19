//! Order execution for makerbook: injected [`Clock`]s, the [`OrderState`] state machine,
//! the [`Executor`] trait (C3), the [`PaperExecutor`], which simulates fills against the
//! live top of book and trade prints, and the [`LiveExecutor`] for the Binance spot testnet.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod clock;
pub mod error;
pub mod executor;
pub mod live;
pub mod order_state;
pub mod paper;

pub use clock::{Clock, ManualClock, SystemClock};
pub use error::ExecError;
pub use executor::{ExecEvent, Executor};
pub use live::LiveExecutor;
pub use order_state::OrderState;
pub use paper::PaperExecutor;
