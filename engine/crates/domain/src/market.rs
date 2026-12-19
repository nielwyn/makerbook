//! Market data: candles, trades and order-book data.

use serde::{Deserialize, Serialize};

use crate::{Decimal, Interval, Price, Qty, Symbol, TsMs};

/// One OHLCV candle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candle {
    /// Symbol.
    pub symbol: Symbol,
    /// Candle interval.
    pub interval: Interval,
    /// Interval start, aligned to the interval in UTC.
    pub open_time_ms: TsMs,
    /// open_time_ms + duration_ms - 1 (Binance convention).
    pub close_time_ms: TsMs,
    /// Open price.
    pub open: Price,
    /// High price.
    pub high: Price,
    /// Low price.
    pub low: Price,
    /// Close price.
    pub close: Price,
    /// Volume in the base asset.
    pub volume: Qty,
    /// Volume in the quote asset.
    pub quote_volume: Decimal,
    /// Number of trades.
    pub trades: u64,
    /// false = still forming; strategies only see closed candles.
    pub closed: bool,
}

/// One public trade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trade {
    /// Symbol.
    pub symbol: Symbol,
    /// Exchange trade id.
    pub trade_id: u64,
    /// Trade price.
    pub price: Price,
    /// Trade quantity.
    pub qty: Qty,
    /// Trade time.
    pub ts_ms: TsMs,
    /// True when the buyer was the resting (maker) side.
    pub buyer_is_maker: bool,
}

/// One price level of the order book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookLevel {
    /// Level price.
    pub price: Price,
    /// Total quantity at the level.
    pub qty: Qty,
}

/// REST depth snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookSnapshot {
    /// Symbol.
    pub symbol: Symbol,
    /// Exchange update id the snapshot corresponds to.
    pub last_update_id: u64,
    /// Bids, best first.
    pub bids: Vec<BookLevel>,
    /// Asks, best first.
    pub asks: Vec<BookLevel>,
}

/// WS depth diff. qty == 0 removes the level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepthUpdate {
    /// Symbol.
    pub symbol: Symbol,
    /// First update id in this diff.
    pub first_update_id: u64,
    /// Final update id in this diff.
    pub final_update_id: u64,
    /// Changed bid levels.
    pub bids: Vec<BookLevel>,
    /// Changed ask levels.
    pub asks: Vec<BookLevel>,
    /// Event time.
    pub ts_ms: TsMs,
}

/// Best bid and ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopOfBook {
    /// Symbol.
    pub symbol: Symbol,
    /// Best bid.
    pub bid: BookLevel,
    /// Best ask.
    pub ask: BookLevel,
    /// Time of the update.
    pub ts_ms: TsMs,
}

impl TopOfBook {
    /// (bid.price + ask.price) / 2
    pub fn mid(&self) -> Price {
        (self.bid.price + self.ask.price) / Decimal::TWO
    }
}

/// A market-data event from a stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum MarketEvent {
    /// A public trade.
    Trade(Trade),
    /// An order-book diff.
    Depth(DepthUpdate),
    /// A candle update (forming or closed).
    Candle(Candle),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    #[test]
    fn mid_is_exact() {
        let t = TopOfBook {
            symbol: btc(),
            bid: BookLevel {
                price: dec!(64250.01),
                qty: dec!(1),
            },
            ask: BookLevel {
                price: dec!(64250.02),
                qty: dec!(2),
            },
            ts_ms: 0,
        };
        assert_eq!(t.mid(), dec!(64250.015));
    }

    #[test]
    fn market_event_serde() {
        let c = Candle {
            symbol: btc(),
            interval: Interval::H1,
            open_time_ms: 3_600_000,
            close_time_ms: 7_199_999,
            open: dec!(1),
            high: dec!(2),
            low: dec!(0.5),
            close: dec!(1.5),
            volume: dec!(10),
            quote_volume: dec!(15),
            trades: 7,
            closed: true,
        };
        let ev = MarketEvent::Candle(c);
        let j = serde_json::to_value(&ev).unwrap();
        assert_eq!(j["type"], "candle");
        assert_eq!(j["data"]["interval"], "1h");
        assert_eq!(j["data"]["close"], "1.5");
        assert_eq!(serde_json::from_value::<MarketEvent>(j).unwrap(), ev);

        let ev = MarketEvent::Trade(Trade {
            symbol: btc(),
            trade_id: 1,
            price: dec!(1),
            qty: dec!(1),
            ts_ms: 0,
            buyer_is_maker: false,
        });
        let s = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<MarketEvent>(&s).unwrap(), ev);

        let ev = MarketEvent::Depth(DepthUpdate {
            symbol: btc(),
            first_update_id: 1,
            final_update_id: 2,
            bids: vec![BookLevel {
                price: dec!(1),
                qty: dec!(0),
            }],
            asks: vec![],
            ts_ms: 0,
        });
        let s = serde_json::to_string(&ev).unwrap();
        assert!(s.contains("\"type\":\"depth\""));
        assert_eq!(serde_json::from_str::<MarketEvent>(&s).unwrap(), ev);

        let snap = BookSnapshot {
            symbol: btc(),
            last_update_id: 9,
            bids: vec![],
            asks: vec![],
        };
        let s = serde_json::to_string(&snap).unwrap();
        assert_eq!(serde_json::from_str::<BookSnapshot>(&s).unwrap(), snap);
    }
}
