//! Order execution for makerbook: injected [`Clock`]s, the [`OrderState`] state machine,
//! the [`Executor`] trait (C3) and the [`PaperExecutor`], which simulates fills against the
//! live top of book and trade prints.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod clock;
pub mod error;
pub mod executor;
pub mod order_state;
pub mod paper;

pub use clock::{Clock, ManualClock, SystemClock};
pub use error::ExecError;
pub use executor::{ExecEvent, Executor};
pub use order_state::OrderState;
pub use paper::PaperExecutor;
