//! Strategy errors.

/// Errors from building a strategy.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StrategyError {
    /// params_json did not parse, or failed `validate()`.
    #[error("invalid params: {0}")]
    InvalidParams(String),
    /// The strategy kind is not available in this build.
    #[error("unsupported strategy kind: {0}")]
    Unsupported(&'static str),
    /// An indicator could not be constructed.
    #[error(transparent)]
    Indicator(#[from] makerbook_indicators::IndicatorError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        assert_eq!(
            StrategyError::Unsupported("ml").to_string(),
            "unsupported strategy kind: ml"
        );
        let e: StrategyError =
            makerbook_indicators::IndicatorError::InvalidPeriod { min: 2, got: 1 }.into();
        assert_eq!(e.to_string(), "period must be >= 2, got 1");
    }
}
