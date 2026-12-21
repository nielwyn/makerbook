//! The [`Strategy`] trait and the built-in strategies ([`Dca`], [`EmaCrossRsi`], [`TrendVol`], and with
//! cargo feature `ml` the ONNX-model strategy `MlStrategy`).
//!
//! Strategies are synchronous and deterministic: no I/O, no clock, no randomness. Time
//! comes only from the candles they are fed.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod build;
pub mod dca;
pub mod ema_cross_rsi;
pub mod error;
pub mod ml;
pub mod trend_vol;

pub use build::build_strategy;
pub use dca::Dca;
pub use ema_cross_rsi::EmaCrossRsi;
pub use error::StrategyError;
#[cfg(feature = "ml")]
pub use ml::{MlParams, MlStrategy};
pub use trend_vol::{below_min_notional, TrendVol, TrendVolSignal};

use makerbook_domain::{
    Candle, Decimal, Fill, Interval, Position, Signal, StrategyId, StrategyKind, Symbol, TopOfBook,
    TsMs,
};

/// What a strategy may look at besides the candle.
#[derive(Debug, Clone, Copy)]
pub struct StrategyContext<'a> {
    /// This strategy's position in its symbol.
    pub position: &'a Position,
    /// Free quote available to this strategy.
    pub quote_balance: Decimal,
    /// Latest top of book, if known.
    pub top_of_book: Option<&'a TopOfBook>,
    /// Open orders of this strategy.
    pub open_orders: usize,
}

/// Synchronous and deterministic: no I/O, no clock, no randomness.
pub trait Strategy: Send {
    /// Strategy id.
    fn id(&self) -> StrategyId;
    /// Strategy kind.
    fn kind(&self) -> StrategyKind;
    /// Traded symbol.
    fn symbol(&self) -> &Symbol;
    /// Candle interval consumed.
    fn interval(&self) -> Interval;
    /// Closed candles needed before the first signal can be emitted.
    fn warmup_candles(&self) -> usize;
    /// Called once per closed candle of `interval()`, in time order.
    fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal>;
    /// Called for each fill of an order this strategy caused.
    fn on_fill(&mut self, fill: &Fill) {
        let _ = fill;
    }
}

/// Shared candle gate: right symbol and interval, closed, strictly after the last one seen.
/// Updates `last_open_ms` when the candle is accepted.
pub(crate) fn accept_candle(
    candle: &Candle,
    symbol: &Symbol,
    interval: Interval,
    last_open_ms: &mut Option<TsMs>,
) -> bool {
    if &candle.symbol != symbol || candle.interval != interval || !candle.closed {
        return false;
    }
    if last_open_ms.is_some_and(|last| candle.open_time_ms <= last) {
        return false;
    }
    *last_open_ms = Some(candle.open_time_ms);
    true
}

#[cfg(test)]
pub(crate) mod test_util {
    use makerbook_domain::{Candle, Decimal, Interval, Position, StrategyId, Symbol};

    pub fn sid() -> StrategyId {
        "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".parse().unwrap()
    }

    pub fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    pub fn candle(i: i64, close: Decimal) -> Candle {
        let d = Interval::H1.duration_ms();
        Candle {
            symbol: btc(),
            interval: Interval::H1,
            open_time_ms: i * d,
            close_time_ms: i * d + d - 1,
            open: close,
            high: close,
            low: close,
            close,
            volume: Decimal::ONE,
            quote_volume: close,
            trades: 1,
            closed: true,
        }
    }

    pub fn flat() -> Position {
        Position::flat(sid(), btc(), 0)
    }

    /// A buy fill of order `mb{n}`.
    pub fn buy_fill(n: u32) -> makerbook_domain::Fill {
        makerbook_domain::Fill {
            fill_id: format!("f{n}"),
            client_order_id: makerbook_domain::ClientOrderId::parse(&format!("mb{n}")).unwrap(),
            strategy_id: Some(sid()),
            symbol: btc(),
            side: makerbook_domain::Side::Buy,
            price: Decimal::ONE,
            qty: Decimal::ONE,
            fee: Decimal::ZERO,
            fee_asset: "USDT".into(),
            liquidity: makerbook_domain::Liquidity::Maker,
            mode: makerbook_domain::Mode::Paper,
            ts_ms: 0,
        }
    }
}
