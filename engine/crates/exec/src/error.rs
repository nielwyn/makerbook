//! Exec crate errors.

use makerbook_domain::{DomainError, ExchangeError, OrderStatus, Qty};

/// Errors from order state tracking and executors.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ExecError {
    /// No order with this client order id.
    #[error("unknown order {0}")]
    UnknownOrder(String),
    /// The order is already terminal.
    #[error("order {0} is not open")]
    NotOpen(String),
    /// Forbidden status change (C1 table).
    #[error("invalid transition {from} -> {to}")]
    InvalidTransition {
        /// Current status.
        from: OrderStatus,
        /// Requested status.
        to: OrderStatus,
    },
    /// A fill larger than the remaining quantity.
    #[error("fill qty {qty} exceeds remaining {remaining}")]
    Overfill {
        /// Fill quantity.
        qty: Qty,
        /// Remaining order quantity.
        remaining: Qty,
    },
    /// The kill switch is engaged.
    #[error("trading halted")]
    Halted,
    /// Exchange failure.
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
    /// Domain validation failure.
    #[error(transparent)]
    Domain(#[from] DomainError),
}
