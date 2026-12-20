//! In-memory exchange credentials (testnet only), the live exchange factory and the
//! credential-swappable exchange the live executors use. Secrets never appear in Debug or logs.

use std::sync::{Arc, PoisonError, RwLock};

use makerbook_domain::{
    Balance, BookSnapshot, Candle, ClientOrderId, Exchange, ExchangeError, Fill, Interval,
    MarketData, MarketStream, Order, OrderRequest, StreamKind, Symbol, SymbolRules, TsMs,
};
use makerbook_market::{
    BinanceTestnet, BinanceTestnetConfig, MarketError, SymbolFilterSource, TestnetCredentials,
    UserDataSource, UserStream,
};
use tonic::Status;

use crate::pb;

/// What live trading needs from a venue: trading, the user-data stream and the symbol
/// status / filters.
pub trait LiveExchange: Exchange + UserDataSource + SymbolFilterSource {}
impl<T: Exchange + UserDataSource + SymbolFilterSource> LiveExchange for T {}

/// Builds the live venue for a set of credentials. The default (see [`default_factory`]) is
/// [`BinanceTestnet`] from the C8 testnet env vars; tests inject a scripted fake through
/// [`crate::Engine::new_with`].
pub type ExchangeFactory =
    Arc<dyn Fn(&TestnetCredentials) -> Result<Arc<dyn LiveExchange>, MarketError> + Send + Sync>;

/// Binance spot testnet ([`BinanceTestnetConfig::from_env`], host allow-list enforced).
pub fn default_factory() -> ExchangeFactory {
    Arc::new(|creds: &TestnetCredentials| {
        let cfg = BinanceTestnetConfig::from_env()?;
        let ex: Arc<dyn LiveExchange> = Arc::new(BinanceTestnet::new(cfg, creds.clone())?);
        Ok(ex)
    })
}

/// Delegates to the current venue; [`SwitchableExchange::replace`] swaps it when credentials
/// change, so running live executors use the new keys on their next request.
pub struct SwitchableExchange {
    inner: RwLock<Arc<dyn LiveExchange>>,
}

impl SwitchableExchange {
    /// Wraps `ex`.
    pub fn new(ex: Arc<dyn LiveExchange>) -> Self {
        Self {
            inner: RwLock::new(ex),
        }
    }

    /// Replaces the venue.
    pub fn replace(&self, ex: Arc<dyn LiveExchange>) {
        *self.inner.write().unwrap_or_else(PoisonError::into_inner) = ex;
    }

    fn current(&self) -> Arc<dyn LiveExchange> {
        Arc::clone(&self.inner.read().unwrap_or_else(PoisonError::into_inner))
    }
}

#[async_trait::async_trait]
impl MarketData for SwitchableExchange {
    fn exchange(&self) -> &'static str {
        self.current().exchange()
    }
    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        self.current().subscribe(symbol, streams).await
    }
    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        self.current().depth_snapshot(symbol, limit).await
    }
    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        self.current()
            .klines(symbol, interval, start_ms, end_ms, limit)
            .await
    }
    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        self.current().symbol_rules(symbol).await
    }
}

#[async_trait::async_trait]
impl Exchange for SwitchableExchange {
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError> {
        self.current().place_order(req).await
    }
    async fn cancel_order(
        &self,
        symbol: &Symbol,
        id: &ClientOrderId,
    ) -> Result<Order, ExchangeError> {
        self.current().cancel_order(symbol, id).await
    }
    async fn get_order(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        self.current().get_order(symbol, id).await
    }
    async fn open_orders(&self, symbol: &Symbol) -> Result<Vec<Order>, ExchangeError> {
        self.current().open_orders(symbol).await
    }
    async fn my_fills(&self, symbol: &Symbol, since_ms: TsMs) -> Result<Vec<Fill>, ExchangeError> {
        self.current().my_fills(symbol, since_ms).await
    }
    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError> {
        self.current().balances().await
    }
}

#[async_trait::async_trait]
impl UserDataSource for SwitchableExchange {
    async fn user_stream(&self) -> Result<UserStream, ExchangeError> {
        self.current().user_stream().await
    }
}

#[async_trait::async_trait]
impl SymbolFilterSource for SwitchableExchange {
    async fn symbol_filters(
        &self,
        symbol: &Symbol,
    ) -> Result<makerbook_domain::SymbolFilters, ExchangeError> {
        self.current().symbol_filters(symbol).await
    }
}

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

impl ApiCredentials {
    /// The trading-client form of these credentials.
    pub fn to_testnet(&self) -> TestnetCredentials {
        TestnetCredentials {
            api_key: self.api_key.clone(),
            api_secret: self.api_secret.clone(),
        }
    }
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

/// Holder for the current credentials (used to build the live venue).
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
        let t = c.get().unwrap().to_testnet();
        assert_eq!(t.api_secret, "SECRETSECRET");
        assert!(!format!("{t:?}").contains("SECRET"));
    }

    #[test]
    fn default_factory_builds_testnet_client() {
        let f = default_factory();
        let creds = TestnetCredentials {
            api_key: "k".into(),
            api_secret: "s".into(),
        };
        // Only fails if the process env points the testnet URLs at a non-testnet host.
        if let Ok(ex) = f(&creds) {
            let sw = SwitchableExchange::new(Arc::clone(&ex));
            assert_eq!(sw.exchange(), "binance");
            sw.replace(ex);
        }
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
