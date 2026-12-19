//! Incremental technical indicators computed in exact `Decimal` arithmetic.
//!
//! Every indicator is synchronous and deterministic: no I/O, no clock, no randomness.
//! After each update the stored state is rounded to 18 decimal places (half away from
//! zero). Arithmetic is checked: on overflow an update keeps the previous state and
//! returns `None`.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod atr;
pub mod ema;
pub mod error;
pub mod rsi;
pub mod vwap;

pub use atr::Atr;
pub use ema::Ema;
pub use error::IndicatorError;
pub use rsi::Rsi;
pub use vwap::Vwap;

use rust_decimal::{Decimal, RoundingStrategy};

/// An incrementally updated indicator.
pub trait Indicator {
    /// One observation fed to the indicator.
    type Input;
    /// Feeds one input; returns the new value once the indicator is ready.
    fn update(&mut self, input: Self::Input) -> Option<Decimal>;
    /// The latest value, if ready.
    fn value(&self) -> Option<Decimal>;
    /// Whether a value is available.
    fn is_ready(&self) -> bool;
    /// Number of inputs needed before the first value.
    fn warmup(&self) -> usize;
    /// Clears all state, as if newly constructed.
    fn reset(&mut self);
}

/// Rounds stored state to 18 dp, half away from zero (= Postgres NUMERIC(38,18)).
pub(crate) fn round18(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(18, RoundingStrategy::MidpointAwayFromZero)
}

/// `Decimal` from a period length; `None` if it does not fit.
pub(crate) fn dec_usize(n: usize) -> Option<Decimal> {
    u64::try_from(n).ok().map(Decimal::from)
}
