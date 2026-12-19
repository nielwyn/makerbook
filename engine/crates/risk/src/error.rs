//! Risk crate errors.

/// Errors from building a [`crate::RiskManager`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RiskError {
    /// The limits failed validation.
    #[error("invalid risk limits: {0}")]
    InvalidLimits(String),
}
