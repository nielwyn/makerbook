//! In-memory exchange credentials (testnet only). Secrets never appear in Debug or logs.

use std::sync::{PoisonError, RwLock};

use tonic::Status;

use crate::pb;

/// One set of trade-only testnet API credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiCredentials {
    /// Exchange name from C1 ("binance").
    pub exchange: String,
    /// Always true: only testnet credentials are accepted.
    pub testnet: bool,
    /// API key (secret).
    pub api_key: String,
    /// API secret (secret).
    pub api_secret: String,
}

impl std::fmt::Debug for ApiCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiCredentials")
            .field("exchange", &self.exchange)
            .field("testnet", &self.testnet)
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .finish()
    }
}

impl std::fmt::Debug for pb::SetExchangeCredentialsRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetExchangeCredentialsRequest")
            .field("exchange", &self.exchange)
            .field("testnet", &self.testnet)
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .finish()
    }
}

/// Holder for the current credentials (used by the live executor in step 10).
#[derive(Default)]
pub struct Credentials {
    inner: RwLock<Option<ApiCredentials>>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credentials(***)")
    }
}

impl Credentials {
    /// Empty holder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates and stores the request: exchange must be "binance" and testnet true.
    pub fn set_from_pb(&self, req: &pb::SetExchangeCredentialsRequest) -> Result<(), Status> {
        if req.exchange != "binance" {
            return Err(Status::invalid_argument("exchange must be \"binance\""));
        }
        if !req.testnet {
            return Err(Status::invalid_argument(
                "only testnet credentials are accepted (testnet must be true)",
            ));
        }
        if req.api_key.trim().is_empty() || req.api_secret.trim().is_empty() {
            return Err(Status::invalid_argument(
                "api_key and api_secret are required",
            ));
        }
        let creds = ApiCredentials {
            exchange: req.exchange.clone(),
            testnet: true,
            api_key: req.api_key.clone(),
            api_secret: req.api_secret.clone(),
        };
        *self.inner.write().unwrap_or_else(PoisonError::into_inner) = Some(creds);
        tracing::info!("credentials updated");
        Ok(())
    }

    /// Current credentials, if any.
    pub fn get(&self) -> Option<ApiCredentials> {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::Code;

    fn req(exchange: &str, testnet: bool) -> pb::SetExchangeCredentialsRequest {
        pb::SetExchangeCredentialsRequest {
            exchange: exchange.into(),
            testnet,
            api_key: "KEYKEYKEYKEY".into(),
            api_secret: "SECRETSECRET".into(),
        }
    }

    #[test]
    fn validates_and_stores() {
        let c = Credentials::new();
        assert!(c.get().is_none());
        assert_eq!(
            c.set_from_pb(&req("binance", false)).unwrap_err().code(),
            Code::InvalidArgument
        );
        assert_eq!(
            c.set_from_pb(&req("kraken", true)).unwrap_err().code(),
            Code::InvalidArgument
        );
        let mut empty = req("binance", true);
        empty.api_key.clear();
        assert!(c.set_from_pb(&empty).is_err());
        c.set_from_pb(&req("binance", true)).unwrap();
        assert_eq!(c.get().unwrap().api_key, "KEYKEYKEYKEY");
    }

    #[test]
    fn debug_redacts() {
        let r = req("binance", true);
        let s = format!("{r:?}");
        assert!(!s.contains("KEYKEY") && !s.contains("SECRET"), "{s}");
        assert!(s.contains("***"));
        let c = Credentials::new();
        c.set_from_pb(&r).unwrap();
        let s = format!("{c:?} {:?}", c.get().unwrap());
        assert!(!s.contains("KEYKEY") && !s.contains("SECRETSECRET"), "{s}");
    }
}
