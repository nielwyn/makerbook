//! Crate error type.

use makerbook_domain::ExchangeError;

/// Errors from the market crate.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MarketError {
    /// Invalid configuration.
    #[error("config: {0}")]
    Config(String),
    /// An exchange call failed.
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_from() {
        assert_eq!(MarketError::Config("x".into()).to_string(), "config: x");
        let e: MarketError = ExchangeError::Timeout.into();
        assert_eq!(e.to_string(), "timeout");
        assert!(matches!(e, MarketError::Exchange(ExchangeError::Timeout)));
    }
}
