//! The crate's error type.

use crate::Qty;

/// Errors produced by domain parsing, validation and position accounting.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DomainError {
    /// The string is not a valid spot symbol.
    #[error("invalid symbol: {0}")]
    InvalidSymbol(String),
    /// The string is not a member of the named §C1 vocabulary.
    #[error("invalid {kind}: {value}")]
    InvalidEnum {
        /// Vocabulary name, e.g. "interval".
        kind: &'static str,
        /// The rejected input.
        value: String,
    },
    /// The string does not match `^[A-Za-z0-9_-]{1,36}$`.
    #[error("invalid client order id: {0}")]
    InvalidClientOrderId(String),
    /// A sell (or base-asset fee) would take the position below zero.
    #[error("sell qty {sell} exceeds position qty {held}")]
    Oversell {
        /// Quantity held before the offending reduction.
        held: Qty,
        /// Quantity that was to be removed.
        sell: Qty,
    },
    /// A fill was applied to a position of another symbol.
    #[error("fill symbol {fill} does not match position symbol {position}")]
    SymbolMismatch {
        /// The position's symbol.
        position: String,
        /// The fill's symbol.
        fill: String,
    },
    /// An order breaks the exchange's trading rules.
    #[error("order violates exchange rules: {0}")]
    RuleViolation(String),
    /// A value is out of range or otherwise invalid.
    #[error("invalid value: {0}")]
    InvalidValue(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn messages() {
        assert_eq!(
            DomainError::InvalidEnum {
                kind: "interval",
                value: "2m".into()
            }
            .to_string(),
            "invalid interval: 2m"
        );
        assert_eq!(
            DomainError::Oversell {
                held: dec!(1),
                sell: dec!(2)
            }
            .to_string(),
            "sell qty 2 exceeds position qty 1"
        );
    }
}
