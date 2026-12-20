//! Market data for the makerbook engine: the Binance [`MarketData`](makerbook_domain::MarketData)
//! adapter (WebSocket + REST), a synced local order book, candle aggregation and
//! [`MarketFeed`], which turns a market-data stream into top-of-book and closed candles, and
//! the Binance spot testnet trading client [`BinanceTestnet`] with its user-data stream.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backoff;
pub mod binance;
pub mod book;
pub mod candles;
pub mod error;
pub mod feed;

pub use backoff::Backoff;
pub use binance::parse::parse_execution_report;
pub use binance::sign::sign_query;
pub use binance::trade::{
    BinanceTestnet, BinanceTestnetConfig, SymbolFilterSource, TestnetCredentials,
};
pub use binance::user_stream::{UserDataSource, UserStream, UserStreamEvent};
pub use binance::venue::{ApiRestrictions, KeyPermissionSource, MainnetOptIn, Venue};
pub use binance::{BinanceConfig, BinanceMarketData, NoopWsObserver, WsObserver};
pub use book::{ApplyOutcome, BookError, BookSync, OrderBook, SyncAction};
pub use candles::CandleAggregator;
pub use error::MarketError;
pub use feed::{MarketFeed, MarketFeedHandle};
