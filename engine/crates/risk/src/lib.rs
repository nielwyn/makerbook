//! Pre-trade risk for makerbook: the global [`KillSwitch`] and the per-strategy
//! [`RiskManager`], which turns a [`makerbook_domain::Signal`] into a sized, rounded
//! [`makerbook_domain::OrderRequest`] or a [`RiskRejection`], and trips on daily-loss or
//! drawdown breaches.
//!
//! Synchronous and deterministic: no I/O, no clock, no randomness. Time comes from callers.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod error;
pub mod kill_switch;
pub mod manager;

pub use error::RiskError;
pub use kill_switch::KillSwitch;
pub use manager::{BreachKind, RejectCode, RiskBreach, RiskInput, RiskManager, RiskRejection};
