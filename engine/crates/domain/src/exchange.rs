//! Exchange traits and their supporting types.

use serde::{Deserialize, Serialize};

use crate::{
    BookSnapshot, Candle, ClientOrderId, Decimal, Fill, Interval, MarketEvent, Order, OrderRequest,
    Symbol, SymbolRules, TsMs,
};

/// Which market-data streams to subscribe to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamKind {
    /// Public trades.
    Trades,
    /// Order-book diffs.
    Depth,
    /// Candles of the given interval.
    Candles(Interval),
}

/// A live market-data stream.
pub type MarketStream =
    std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<MarketEvent, ExchangeError>> + Send>>;

/// Balance of one asset in the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Balance {
    /// Asset, e.g. "USDT".
    pub asset: String,
    /// Available amount.
    pub free: Decimal,
    /// Amount locked in open orders.
    pub locked: Decimal,
}

/// Errors from exchange adapters.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExchangeError {
    /// Transport-level failure.
    #[error("network: {0}")]
    Network(String),
    /// The request timed out.
    #[error("timeout")]
    Timeout,
    /// The exchange rate-limited us.
    #[error("rate limited")]
    RateLimited {
        /// Suggested wait before retrying, if the exchange gave one.
        retry_after_ms: Option<u64>,
    },
    /// The exchange rejected the request.
    #[error("rejected ({code}): {message}")]
    Rejected {
        /// Exchange error code.
        code: i64,
        /// Exchange error message.
        message: String,
    },
    /// Authentication failed.
    #[error("auth: {0}")]
    Auth(String),
    /// The requested object does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// A response could not be decoded.
    #[error("decode: {0}")]
    Decode(String),
    /// The operation is not supported by this adapter.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// The stream disconnected (a gap in the data).
    #[error("disconnected")]
    Disconnected,
}

impl ExchangeError {
    /// Network | Timeout | RateLimited | Disconnected.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            ExchangeError::Network(_)
                | ExchangeError::Timeout
                | ExchangeError::RateLimited { .. }
                | ExchangeError::Disconnected
        )
    }
}

/// Public market data. May use mainnet public endpoints.
#[async_trait::async_trait]
pub trait MarketData: Send + Sync {
    /// Lowercase exchange name from §C1, e.g. "binance".
    fn exchange(&self) -> &'static str;
    /// Live stream for one symbol. The implementation reconnects with backoff internally and
    /// yields Err(ExchangeError::Disconnected) once per gap so consumers can resync the book.
    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError>;
    /// REST order-book snapshot with up to `limit` levels per side.
    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError>;
    /// Closed candles with open_time in [start_ms, end_ms), oldest first, at most `limit`.
    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError>;
    /// Trading rules for one symbol.
    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError>;
}

/// Trading. Implementations must only talk to testnet hosts (01 §9).
/// There is deliberately no method that moves funds out of the account. Never add one.
#[async_trait::async_trait]
pub trait Exchange: MarketData {
    /// Places an order.
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError>;
    /// Cancels an order by client order id.
    async fn cancel_order(
        &self,
        symbol: &Symbol,
        id: &ClientOrderId,
    ) -> Result<Order, ExchangeError>;
    /// Fetches an order by client order id.
    async fn get_order(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError>;
    /// All open orders for a symbol.
    async fn open_orders(&self, symbol: &Symbol) -> Result<Vec<Order>, ExchangeError>;
    /// Own fills with ts_ms >= since_ms, oldest first.
    async fn my_fills(&self, symbol: &Symbol, since_ms: TsMs) -> Result<Vec<Fill>, ExchangeError>;
    /// Account balances.
    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    // Compile-time object-safety checks.
    #[allow(dead_code)]
    fn assert_object_safe(_: &dyn MarketData, _: &dyn Exchange) {}

    /// Polls a future that is ready immediately (the stub never awaits anything).
    fn ready<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("stub future was not ready"),
        }
    }

    struct Stub;

    #[async_trait::async_trait]
    impl MarketData for Stub {
        fn exchange(&self) -> &'static str {
            "binance"
        }
        async fn subscribe(
            &self,
            _: &Symbol,
            _: &[StreamKind],
        ) -> Result<MarketStream, ExchangeError> {
            Err(ExchangeError::Unsupported("subscribe"))
        }
        async fn depth_snapshot(&self, s: &Symbol, _: u16) -> Result<BookSnapshot, ExchangeError> {
            Ok(BookSnapshot {
                symbol: s.clone(),
                last_update_id: 1,
                bids: vec![],
                asks: vec![],
            })
        }
        async fn klines(
            &self,
            _: &Symbol,
            _: Interval,
            _: TsMs,
            _: TsMs,
            _: u16,
        ) -> Result<Vec<Candle>, ExchangeError> {
            Ok(vec![])
        }
        async fn symbol_rules(&self, s: &Symbol) -> Result<SymbolRules, ExchangeError> {
            SymbolRules::new(s.clone(), dec!(0.01), dec!(0.0001), dec!(0), dec!(5))
                .map_err(|e| ExchangeError::Decode(e.to_string()))
        }
    }

    #[async_trait::async_trait]
    impl Exchange for Stub {
        async fn place_order(&self, _: &OrderRequest) -> Result<Order, ExchangeError> {
            Err(ExchangeError::Rejected {
                code: -2010,
                message: "stub".into(),
            })
        }
        async fn cancel_order(
            &self,
            _: &Symbol,
            id: &ClientOrderId,
        ) -> Result<Order, ExchangeError> {
            Err(ExchangeError::NotFound(id.to_string()))
        }
        async fn get_order(&self, _: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
            Err(ExchangeError::NotFound(id.to_string()))
        }
        async fn open_orders(&self, _: &Symbol) -> Result<Vec<Order>, ExchangeError> {
            Ok(vec![])
        }
        async fn my_fills(&self, _: &Symbol, _: TsMs) -> Result<Vec<Fill>, ExchangeError> {
            Ok(vec![])
        }
        async fn balances(&self) -> Result<Vec<Balance>, ExchangeError> {
            Ok(vec![Balance {
                asset: "USDT".into(),
                free: dec!(100),
                locked: dec!(0),
            }])
        }
    }

    #[test]
    fn traits_are_object_safe_and_callable() {
        let ex: Box<dyn Exchange> = Box::new(Stub);
        let sym = Symbol::parse("BTCUSDT").unwrap();
        let id = ClientOrderId::parse("mb1").unwrap();
        assert_eq!(ex.exchange(), "binance");
        assert!(ready(ex.subscribe(&sym, &[StreamKind::Trades, StreamKind::Depth])).is_err());
        assert_eq!(ready(ex.depth_snapshot(&sym, 5)).unwrap().last_update_id, 1);
        assert!(ready(ex.klines(&sym, Interval::H1, 0, 1, 10))
            .unwrap()
            .is_empty());
        assert_eq!(ready(ex.symbol_rules(&sym)).unwrap().tick_size, dec!(0.01));
        assert!(ready(ex.cancel_order(&sym, &id)).is_err());
        let req = OrderRequest {
            client_order_id: id.clone(),
            strategy_id: None,
            symbol: sym.clone(),
            side: crate::Side::Buy,
            order_type: crate::OrderType::LimitMaker,
            time_in_force: crate::TimeInForce::Gtc,
            qty: dec!(0.001),
            price: Some(dec!(100)),
            mode: crate::Mode::Live,
            ts_ms: 0,
        };
        assert!(!ready(ex.place_order(&req)).unwrap_err().is_retryable());
        assert!(ready(ex.get_order(&sym, &id)).is_err());
        assert!(ready(ex.open_orders(&sym)).unwrap().is_empty());
        assert!(ready(ex.my_fills(&sym, 0)).unwrap().is_empty());
        assert_eq!(ready(ex.balances()).unwrap()[0].free, dec!(100));
        let md: &dyn MarketData = &Stub;
        assert_eq!(md.exchange(), "binance");
    }

    #[test]
    fn retryable() {
        let yes = [
            ExchangeError::Network("x".into()),
            ExchangeError::Timeout,
            ExchangeError::RateLimited {
                retry_after_ms: Some(1),
            },
            ExchangeError::Disconnected,
        ];
        let no = [
            ExchangeError::Rejected {
                code: 1,
                message: "x".into(),
            },
            ExchangeError::Auth("x".into()),
            ExchangeError::NotFound("x".into()),
            ExchangeError::Decode("x".into()),
            ExchangeError::Unsupported("x"),
        ];
        assert!(yes.iter().all(ExchangeError::is_retryable));
        assert!(!no.iter().any(ExchangeError::is_retryable));
    }

    #[test]
    fn stream_kind_and_balance() {
        assert_ne!(
            StreamKind::Candles(Interval::M1),
            StreamKind::Candles(Interval::H1)
        );
        let b = Balance {
            asset: "BTC".into(),
            free: dec!(0.5),
            locked: dec!(0.1),
        };
        let s = serde_json::to_string(&b).unwrap();
        assert_eq!(s, r#"{"asset":"BTC","free":"0.5","locked":"0.1"}"#);
        assert_eq!(serde_json::from_str::<Balance>(&s).unwrap(), b);
    }
}
