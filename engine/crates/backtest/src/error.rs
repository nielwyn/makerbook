//! Backtest errors.

use makerbook_domain::DomainError;

/// Errors from loading data or running a backtest.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BacktestError {
    /// A required monthly dump is not on disk.
    #[error("missing data file {0}")]
    MissingData(std::path::PathBuf),
    /// A dump could not be decoded.
    #[error("bad data in {file}: {msg}")]
    BadData {
        /// File name.
        file: String,
        /// What was wrong.
        msg: String,
    },
    /// Filesystem failure.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// The strategy could not be built.
    #[error(transparent)]
    Strategy(#[from] makerbook_strategy::StrategyError),
    /// The risk manager could not be built.
    #[error(transparent)]
    Risk(#[from] makerbook_risk::RiskError),
    /// Order state failure.
    #[error(transparent)]
    Exec(#[from] makerbook_exec::ExecError),
    /// Domain validation failure.
    #[error(transparent)]
    Domain(#[from] DomainError),
    /// The caller canceled the run.
    #[error("canceled")]
    Canceled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        assert_eq!(BacktestError::Canceled.to_string(), "canceled");
        let e = BacktestError::BadData {
            file: "x.zip".into(),
            msg: "nope".into(),
        };
        assert_eq!(e.to_string(), "bad data in x.zip: nope");
        let e: BacktestError = DomainError::InvalidValue("v".into()).into();
        assert_eq!(e.to_string(), "invalid value: v");
    }
}
