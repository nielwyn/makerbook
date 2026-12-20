//! Shared domain types for the makerbook engine: vocabulary enums, market data, orders,
//! positions, exchange rules, strategy signals, engine events and the exchange traits.
//!
//! This crate does no I/O, reads no clock and uses no randomness (except
//! [`ClientOrderId::new_random`]).
#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// Implements `as_str`, `Display` and `FromStr` for a §C1 vocabulary enum.
macro_rules! vocab_enum {
    ($ty:ident, $kind:literal, { $($variant:ident => $s:literal),+ $(,)? }) => {
        impl $ty {
            /// The §C1 vocabulary string for this value.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($ty::$variant => $s,)+
                }
            }

            /// Every variant, for exhaustive tests.
            #[cfg(test)]
            pub(crate) const TEST_ALL: &'static [$ty] = &[$($ty::$variant,)+];
        }

        impl ::core::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::core::str::FromStr for $ty {
            type Err = crate::DomainError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($s => Ok($ty::$variant),)+
                    other => Err(crate::DomainError::InvalidEnum {
                        kind: $kind,
                        value: other.to_string(),
                    }),
                }
            }
        }
    };
}

pub mod backtest;
pub mod error;
pub mod event;
pub mod exchange;
pub mod filters;
pub mod market;
pub mod order;
pub mod position;
pub mod rules;
pub mod strategy;
pub mod symbol;
pub mod time;

/// Exact decimal type used for all money, prices and quantities.
pub use rust_decimal::Decimal;
/// A price in the quote asset.
pub type Price = Decimal;
/// A quantity in the base asset.
pub type Qty = Decimal;

pub use backtest::{BacktestMetrics, BacktestStatus, EquityPoint};
pub use error::DomainError;
pub use event::{EngineEvent, EventPayload};
pub use exchange::{Balance, Exchange, ExchangeError, MarketData, MarketStream, StreamKind};
pub use filters::{FilterOrder, SymbolFilters};
pub use market::{BookLevel, BookSnapshot, Candle, DepthUpdate, MarketEvent, TopOfBook, Trade};
pub use order::{
    ClientOrderId, Fill, Liquidity, Mode, Order, OrderRequest, OrderStatus, OrderType, Side,
    TimeInForce,
};
pub use position::Position;
pub use rules::{FeeSchedule, SymbolRules};
pub use strategy::{
    DcaParams, EmaCrossRsiParams, RiskLimits, Signal, SignalSize, StrategyId, StrategyKind,
    StrategyState, TrendVolParams, Urgency,
};
pub use symbol::{Symbol, KNOWN_QUOTES};
pub use time::{Interval, TsMs};

#[cfg(test)]
pub(crate) mod test_util {
    use std::fmt::Debug;
    use std::str::FromStr;

    use serde::{de::DeserializeOwned, Serialize};

    use crate::DomainError;

    /// For every variant: `as_str()` == serde JSON string == `FromStr` input == `Display`,
    /// and an unknown string is `InvalidEnum { kind, .. }`.
    pub fn check_vocab<T>(all: &[T], as_str: fn(T) -> &'static str, kind: &'static str)
    where
        T: Copy
            + PartialEq
            + Debug
            + Serialize
            + DeserializeOwned
            + FromStr<Err = DomainError>
            + std::fmt::Display,
    {
        assert!(!all.is_empty());
        for &v in all {
            let s = as_str(v);
            assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{s}\""));
            assert_eq!(serde_json::from_str::<T>(&format!("\"{s}\"")).unwrap(), v);
            assert_eq!(T::from_str(s).unwrap(), v);
            assert_eq!(v.to_string(), s);
        }
        assert_eq!(
            T::from_str("not_a_value"),
            Err(DomainError::InvalidEnum {
                kind,
                value: "not_a_value".to_string()
            })
        );
        assert!(serde_json::from_str::<T>("\"not_a_value\"").is_err());
    }
}
