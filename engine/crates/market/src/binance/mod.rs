//! Binance adapters: public market data ([`BinanceMarketData`], mainnet public endpoints are
//! fine; no signed calls) and the spot **testnet** trading client ([`trade::BinanceTestnet`]).

pub mod parse;
pub mod sign;
pub mod trade;
pub mod user_stream;
pub mod venue;
mod ws;

pub use ws::{NoopWsObserver, WsObserver};

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use makerbook_domain::{
    BookSnapshot, Candle, ExchangeError, Interval, MarketData, MarketStream, StreamKind, Symbol,
    SymbolRules, TsMs,
};

use crate::MarketError;

const ENV_WS_URL: &str = "MAKERBOOK_BINANCE_WS_URL";
const ENV_REST_URL: &str = "MAKERBOOK_BINANCE_REST_URL";
const DEFAULT_WS_URL: &str = "wss://stream.binance.com:9443";
const DEFAULT_REST_URL: &str = "https://api.binance.com";
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_KLINES: u16 = 1000;

/// Endpoints and timeouts for [`BinanceMarketData`].
#[derive(Debug, Clone)]
pub struct BinanceConfig {
    /// WebSocket base, e.g. `wss://stream.binance.com:9443`.
    pub ws_url: String,
    /// REST base, e.g. `https://api.binance.com`.
    pub rest_url: String,
    /// Per-request (and WS connect) timeout.
    pub request_timeout_ms: u64,
}

impl BinanceConfig {
    /// Reads MAKERBOOK_BINANCE_WS_URL / MAKERBOOK_BINANCE_REST_URL (C8 defaults), timeout 10 s.
    pub fn from_env() -> Result<Self, MarketError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, MarketError> {
        let cfg = Self {
            ws_url: get(ENV_WS_URL).unwrap_or_else(|| DEFAULT_WS_URL.to_string()),
            rest_url: get(ENV_REST_URL).unwrap_or_else(|| DEFAULT_REST_URL.to_string()),
            request_timeout_ms: DEFAULT_TIMEOUT_MS,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), MarketError> {
        if !(self.ws_url.starts_with("wss://") || self.ws_url.starts_with("ws://")) {
            return Err(MarketError::Config(format!(
                "{ENV_WS_URL} must start with ws:// or wss://"
            )));
        }
        if !(self.rest_url.starts_with("https://") || self.rest_url.starts_with("http://")) {
            return Err(MarketError::Config(format!(
                "{ENV_REST_URL} must start with http:// or https://"
            )));
        }
        if self.request_timeout_ms == 0 {
            return Err(MarketError::Config("request_timeout_ms must be > 0".into()));
        }
        Ok(())
    }
}

/// Binance [`MarketData`] over public WebSocket streams and REST endpoints.
#[derive(Clone)]
pub struct BinanceMarketData {
    cfg: BinanceConfig,
    http: reqwest::Client,
    observer: Arc<dyn WsObserver>,
}

impl std::fmt::Debug for BinanceMarketData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinanceMarketData")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

fn now_ms() -> TsMs {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

impl BinanceMarketData {
    /// Validates `cfg` and builds the HTTP client.
    pub fn new(cfg: BinanceConfig) -> Result<Self, MarketError> {
        cfg.validate()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.request_timeout_ms))
            .build()
            .map_err(|e| MarketError::Config(format!("http client: {e}")))?;
        Ok(Self {
            cfg,
            http,
            observer: Arc::new(NoopWsObserver),
        })
    }

    /// Reports WebSocket lag and reconnects of every later `subscribe` to `observer`
    /// (default: [`NoopWsObserver`]).
    pub fn with_ws_observer(mut self, observer: Arc<dyn WsObserver>) -> Self {
        self.observer = observer;
        self
    }

    async fn get(&self, url: &str) -> Result<String, ExchangeError> {
        let net = |e: reqwest::Error| {
            if e.is_timeout() {
                ExchangeError::Timeout
            } else {
                ExchangeError::Network(e.without_url().to_string())
            }
        };
        let resp = self.http.get(url).send().await.map_err(net)?;
        let status = resp.status();
        let retry_after_s = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = resp.text().await.map_err(net)?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(parse::map_http_error(status.as_u16(), retry_after_s, &body))
        }
    }
}

#[async_trait::async_trait]
impl MarketData for BinanceMarketData {
    fn exchange(&self) -> &'static str {
        "binance"
    }

    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        let url = ws::stream_url(&self.cfg.ws_url, symbol, streams)?;
        ws::subscribe(
            url,
            Duration::from_millis(self.cfg.request_timeout_ms),
            Arc::clone(&self.observer),
        )
        .await
    }

    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        let body = self
            .get(&ws::depth_url(&self.cfg.rest_url, symbol, limit))
            .await?;
        parse::parse_depth_snapshot(symbol, &body)
    }

    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        if end_ms <= start_ms || limit == 0 {
            return Ok(Vec::new());
        }
        let url = ws::klines_url(
            &self.cfg.rest_url,
            symbol,
            interval,
            start_ms,
            end_ms - 1,
            limit.min(MAX_KLINES),
        );
        let body = self.get(&url).await?;
        let mut candles = parse::parse_klines(symbol, interval, &body, now_ms())?;
        candles.retain(|c| c.open_time_ms >= start_ms && c.open_time_ms < end_ms);
        candles.truncate(usize::from(limit));
        Ok(candles)
    }

    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        let body = self
            .get(&ws::exchange_info_url(&self.cfg.rest_url, symbol))
            .await?;
        parse::parse_symbol_rules(symbol, &body)
    }
}

impl BinanceMarketData {
    /// Symbol status and the exchangeInfo filters beyond [`SymbolRules`].
    pub async fn symbol_filters(
        &self,
        symbol: &Symbol,
    ) -> Result<makerbook_domain::SymbolFilters, ExchangeError> {
        let body = self
            .get(&ws::exchange_info_url(&self.cfg.rest_url, symbol))
            .await?;
        parse::parse_symbol_filters(symbol, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_overrides() {
        let c = BinanceConfig::from_lookup(|_| None).unwrap();
        assert_eq!(c.ws_url, DEFAULT_WS_URL);
        assert_eq!(c.rest_url, DEFAULT_REST_URL);
        assert_eq!(c.request_timeout_ms, 10_000);

        let c = BinanceConfig::from_lookup(|k| match k {
            ENV_WS_URL => Some("ws://127.0.0.1:1".into()),
            ENV_REST_URL => Some("http://127.0.0.1:2".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(c.ws_url, "ws://127.0.0.1:1");
        assert_eq!(c.rest_url, "http://127.0.0.1:2");

        let bad = BinanceConfig::from_lookup(|k| (k == ENV_WS_URL).then(|| "https://x".into()));
        assert!(matches!(bad, Err(MarketError::Config(_))));
        let bad = BinanceConfig::from_lookup(|k| (k == ENV_REST_URL).then(|| "ftp://x".into()));
        assert!(matches!(bad, Err(MarketError::Config(_))));
    }

    #[test]
    fn from_env_reads_process_env() {
        // Only checks that it runs; the process env may legitimately override defaults.
        let _ = BinanceConfig::from_env();
    }

    #[test]
    fn new_validates_and_names_exchange() {
        let cfg = BinanceConfig::from_lookup(|_| None).unwrap();
        let md = BinanceMarketData::new(cfg.clone()).unwrap();
        assert_eq!(md.exchange(), "binance");
        let mut bad = cfg;
        bad.request_timeout_ms = 0;
        assert!(matches!(
            BinanceMarketData::new(bad),
            Err(MarketError::Config(_))
        ));
    }

    #[tokio::test]
    async fn empty_kline_range_is_offline() {
        let md = BinanceMarketData::new(BinanceConfig::from_lookup(|_| None).unwrap()).unwrap();
        let s = Symbol::parse("BTCUSDT").unwrap();
        assert!(md
            .klines(&s, Interval::M1, 10, 10, 5)
            .await
            .unwrap()
            .is_empty());
        assert!(md
            .klines(&s, Interval::M1, 0, 10, 0)
            .await
            .unwrap()
            .is_empty());
        assert!(matches!(
            md.subscribe(&s, &[]).await,
            Err(ExchangeError::Unsupported(_))
        ));
    }
}
