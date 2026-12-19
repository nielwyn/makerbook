//! Market data for the makerbook engine: the Binance [`MarketData`](makerbook_domain::MarketData)
//! adapter (WebSocket + REST), a synced local order book, candle aggregation and
//! [`MarketFeed`], which turns a market-data stream into top-of-book and closed candles.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backoff;
pub mod binance;
pub mod book;
pub mod candles;
pub mod error;
pub mod feed;

pub use backoff::Backoff;
pub use binance::{BinanceConfig, BinanceMarketData};
pub use book::{ApplyOutcome, BookError, BookSync, OrderBook, SyncAction};
pub use candles::CandleAggregator;
pub use error::MarketError;
pub use feed::{MarketFeed, MarketFeedHandle};
