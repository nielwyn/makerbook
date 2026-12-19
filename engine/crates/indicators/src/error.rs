//! Indicator errors.

/// Errors from constructing an indicator.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IndicatorError {
    /// The period is below the indicator's minimum.
    #[error("period must be >= {min}, got {got}")]
    InvalidPeriod {
        /// Smallest allowed period.
        min: usize,
        /// Period that was given.
        got: usize,
    },
}

pub(crate) fn check_period(got: usize, min: usize) -> Result<(), IndicatorError> {
    if got < min {
        Err(IndicatorError::InvalidPeriod { min, got })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message() {
        let e = IndicatorError::InvalidPeriod { min: 2, got: 1 };
        assert_eq!(e.to_string(), "period must be >= 2, got 1");
        assert!(check_period(2, 2).is_ok());
        assert_eq!(check_period(1, 2), Err(e));
    }
}
