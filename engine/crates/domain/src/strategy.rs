//! Strategy identifiers, vocabulary, signals and parameter structs.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{Decimal, DomainError, Price, Qty, Side, Symbol, TsMs};

/// Serializes as the hyphenated UUID string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StrategyId(pub uuid::Uuid);

impl fmt::Display for StrategyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.hyphenated(), f)
    }
}

impl FromStr for StrategyId {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::parse_str(s)
            .map(StrategyId)
            .map_err(|_| DomainError::InvalidValue(format!("invalid strategy id: {s}")))
    }
}

/// Strategy implementation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    /// Dollar-cost averaging.
    Dca,
    /// EMA cross filtered by RSI.
    EmaCrossRsi,
    /// Machine-learning model (step 11).
    Ml,
    /// Trend filter (close > SMA) × volatility target, fractional exposure
    /// (approved 2026-12-20).
    TrendVol,
}

vocab_enum!(StrategyKind, "strategy_kind", {
    Dca => "dca",
    EmaCrossRsi => "ema_cross_rsi",
    Ml => "ml",
    TrendVol => "trend_vol",
});

/// Strategy runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyState {
    /// Not running.
    Stopped,
    /// Warming up.
    Starting,
    /// Running.
    Running,
    /// Shutting down.
    Stopping,
    /// Failed.
    Error,
}

vocab_enum!(StrategyState, "strategy_state", {
    Stopped => "stopped",
    Starting => "starting",
    Running => "running",
    Stopping => "stopping",
    Error => "error",
});

impl StrategyState {
    /// The §C1 strategy-state transition table.
    pub fn can_transition_to(self, next: StrategyState) -> bool {
        use StrategyState::*;
        match (self, next) {
            (Error, Error) => false,
            (_, Error) => true,
            (Stopped, Starting)
            | (Starting, Running)
            | (Starting, Stopped)
            | (Running, Stopping)
            | (Stopping, Stopped)
            | (Error, Starting)
            | (Error, Stopped) => true,
            _ => false,
        }
    }
}

/// How urgently an order must be executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    /// Maker only (`limit_maker`).
    Passive,
    /// Taker allowed.
    Urgent,
}

vocab_enum!(Urgency, "urgency", { Passive => "passive", Urgent => "urgent" });

/// JSON: {"base_qty":"0.01"} | {"quote_amount":"100"} | "close_position"
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalSize {
    /// A quantity of the base asset.
    BaseQty(Qty),
    /// An amount of the quote asset to spend or receive.
    QuoteAmount(Decimal),
    /// Close the whole position.
    ClosePosition,
}

/// A trading intent emitted by a strategy, checked by risk before execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signal {
    /// Emitting strategy.
    pub strategy_id: StrategyId,
    /// Symbol.
    pub symbol: Symbol,
    /// Buy or sell.
    pub side: Side,
    /// How much.
    pub size: SignalSize,
    /// None = risk/exec picks from the book.
    pub limit_price: Option<Price>,
    /// Passive or urgent.
    pub urgency: Urgency,
    /// Short, human-readable, e.g. "ema 9/21 cross up, rsi 54".
    pub reason: String,
    /// Close time of the candle that caused it.
    pub ts_ms: TsMs,
}

fn invalid(msg: &str) -> Result<(), DomainError> {
    Err(DomainError::InvalidValue(msg.to_string()))
}

/// Per-strategy limits. JSON example:
/// {"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50",
///  "max_drawdown_pct":"20","max_open_orders":3}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RiskLimits {
    /// Max notional of one order, in the quote asset.
    pub max_order_quote: Decimal,
    /// Max notional of the position after a fill, in the quote asset.
    pub max_position_quote: Decimal,
    /// Max loss for the UTC day, in the quote asset (positive).
    pub max_daily_loss_quote: Decimal,
    /// Max drawdown from peak equity, in percent.
    pub max_drawdown_pct: Decimal,
    /// Max simultaneously open orders.
    pub max_open_orders: u32,
}

impl RiskLimits {
    /// All amounts > 0; 0 < max_drawdown_pct <= 100; max_open_orders >= 1;
    /// max_order_quote <= max_position_quote.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.max_order_quote <= Decimal::ZERO {
            return invalid("max_order_quote must be > 0");
        }
        if self.max_position_quote <= Decimal::ZERO {
            return invalid("max_position_quote must be > 0");
        }
        if self.max_daily_loss_quote <= Decimal::ZERO {
            return invalid("max_daily_loss_quote must be > 0");
        }
        if self.max_drawdown_pct <= Decimal::ZERO || self.max_drawdown_pct > Decimal::ONE_HUNDRED {
            return invalid("max_drawdown_pct must be in (0, 100]");
        }
        if self.max_open_orders < 1 {
            return invalid("max_open_orders must be >= 1");
        }
        if self.max_order_quote > self.max_position_quote {
            return invalid("max_order_quote must be <= max_position_quote");
        }
        Ok(())
    }
}

/// DCA: every `every_n_candles` closed candles, buy `quote_amount` with a passive limit at
/// close * (1 - limit_offset_bps / 10_000). Stops buying after `max_buys` (None = no cap).
/// JSON example: {"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DcaParams {
    /// Quote amount per buy.
    pub quote_amount: Decimal,
    /// Buy every this many closed candles.
    pub every_n_candles: u32,
    /// Max number of buys (None = no cap).
    pub max_buys: Option<u32>,
    /// Limit offset below the close, in bps.
    pub limit_offset_bps: Decimal,
}

impl DcaParams {
    /// quote_amount > 0; every_n_candles >= 1; max_buys != Some(0); 0 <= limit_offset_bps < 10_000.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.quote_amount <= Decimal::ZERO {
            return invalid("quote_amount must be > 0");
        }
        if self.every_n_candles < 1 {
            return invalid("every_n_candles must be >= 1");
        }
        if self.max_buys == Some(0) {
            return invalid("max_buys must not be 0");
        }
        if self.limit_offset_bps < Decimal::ZERO || self.limit_offset_bps >= Decimal::from(10_000) {
            return invalid("limit_offset_bps must be in [0, 10000)");
        }
        Ok(())
    }
}

/// Buy `quote_amount` when EMA(fast) crosses above EMA(slow) and RSI <= rsi_buy_max.
/// Close the position when EMA(fast) crosses below EMA(slow) or RSI >= rsi_sell_min.
/// JSON example: {"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70",
///                "rsi_sell_min":"80","quote_amount":"100"}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmaCrossRsiParams {
    /// Fast EMA period.
    pub fast_period: u32,
    /// Slow EMA period.
    pub slow_period: u32,
    /// RSI period.
    pub rsi_period: u32,
    /// Buy only when RSI is at or below this.
    pub rsi_buy_max: Decimal,
    /// Close when RSI is at or above this.
    pub rsi_sell_min: Decimal,
    /// Quote amount per buy.
    pub quote_amount: Decimal,
}

impl EmaCrossRsiParams {
    /// 1 <= fast_period < slow_period; rsi_period >= 2; 0 < rsi_buy_max < rsi_sell_min <= 100;
    /// quote_amount > 0.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.fast_period < 1 || self.fast_period >= self.slow_period {
            return invalid("need 1 <= fast_period < slow_period");
        }
        if self.rsi_period < 2 {
            return invalid("rsi_period must be >= 2");
        }
        if self.rsi_buy_max <= Decimal::ZERO
            || self.rsi_buy_max >= self.rsi_sell_min
            || self.rsi_sell_min > Decimal::ONE_HUNDRED
        {
            return invalid("need 0 < rsi_buy_max < rsi_sell_min <= 100");
        }
        if self.quote_amount <= Decimal::ZERO {
            return invalid("quote_amount must be > 0");
        }
        Ok(())
    }
}

/// Trend × vol target (approved 2026-12-20): target exposure (fraction of strategy equity
/// in base) = (close > SMA(sma_period) ? 1 : 0) × min(1, target_vol / realized_vol), where
/// realized_vol = annualized stdev of the last `vol_lookback` log close-to-close returns.
/// The held target changes only when |target − held| >= band or the target hits 0 / 1.
/// JSON example: {"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendVolParams {
    /// SMA length in candles (trend filter). Required unless `sma_periods` is set (then it
    /// must be absent; 0 means "not set").
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub sma_period: u32,
    /// Target annualized volatility, decimal (0.4 = 40%).
    pub target_vol: Decimal,
    /// Realized-volatility lookback in candles.
    pub vol_lookback: u32,
    /// Rebalance band on the target exposure (0.1 = 10 percentage points).
    pub band: Decimal,
    /// Hysteresis on the trend gate (approved 2026-12-22, optional, default 0 keeps the prior
    /// behaviour): the gate turns on only above SMA x (1 + m), off only below SMA x (1 - m).
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub trend_margin: Decimal,
    /// Ensemble of 1..=5 SMA lengths (approved 2026-12-22, optional): replaces `sma_period`;
    /// the trend weight is the fraction of SMAs the close is above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sma_periods: Option<Vec<u32>>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl TrendVolParams {
    /// The SMA lengths in use: `sma_periods` when set, else `[sma_period]`.
    pub fn periods(&self) -> Vec<u32> {
        match &self.sma_periods {
            Some(v) => v.clone(),
            None => vec![self.sma_period],
        }
    }

    /// 20 <= sma_period <= 400 (or 1..=5 distinct sma_periods, each in [20, 400], and no
    /// sma_period); 0.05 <= target_vol <= 2; 5 <= vol_lookback <= 365; 0 < band <= 0.5;
    /// 0 <= trend_margin <= 0.2.
    pub fn validate(&self) -> Result<(), DomainError> {
        match &self.sma_periods {
            None => {
                if !(20..=400).contains(&self.sma_period) {
                    return invalid("sma_period must be in [20, 400]");
                }
            }
            Some(v) => {
                if self.sma_period != 0 {
                    return invalid("sma_period and sma_periods are mutually exclusive");
                }
                if v.is_empty() || v.len() > 5 {
                    return invalid("sma_periods must have 1 to 5 entries");
                }
                if v.iter().any(|p| !(20..=400).contains(p)) {
                    return invalid("sma_periods entries must be in [20, 400]");
                }
                let mut sorted = v.clone();
                sorted.sort_unstable();
                sorted.dedup();
                if sorted.len() != v.len() {
                    return invalid("sma_periods entries must be distinct");
                }
            }
        }
        if self.trend_margin < Decimal::ZERO || self.trend_margin > Decimal::new(2, 1) {
            return invalid("trend_margin must be in [0, 0.2]");
        }
        if self.target_vol < Decimal::new(5, 2) || self.target_vol > Decimal::TWO {
            return invalid("target_vol must be in [0.05, 2]");
        }
        if !(5..=365).contains(&self.vol_lookback) {
            return invalid("vol_lookback must be in [5, 365]");
        }
        if self.band <= Decimal::ZERO || self.band > Decimal::new(5, 1) {
            return invalid("band must be in (0, 0.5]");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::check_vocab;
    use rust_decimal_macros::dec;

    #[test]
    fn vocabularies() {
        check_vocab(
            StrategyKind::TEST_ALL,
            StrategyKind::as_str,
            "strategy_kind",
        );
        check_vocab(
            StrategyState::TEST_ALL,
            StrategyState::as_str,
            "strategy_state",
        );
        check_vocab(Urgency::TEST_ALL, Urgency::as_str, "urgency");
    }

    #[test]
    fn strategy_id_text() {
        let s = "0123abcd-0000-4000-8000-000000000001";
        let id: StrategyId = s.parse().unwrap();
        assert_eq!(id.to_string(), s);
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{s}\""));
        assert_eq!(
            serde_json::from_str::<StrategyId>(&format!("\"{s}\"")).unwrap(),
            id
        );
        assert!(matches!(
            "nope".parse::<StrategyId>(),
            Err(DomainError::InvalidValue(_))
        ));
    }

    #[test]
    fn strategy_state_transitions() {
        use StrategyState::*;
        let allowed = [
            (Stopped, Starting),
            (Starting, Running),
            (Starting, Stopped),
            (Running, Stopping),
            (Stopping, Stopped),
            (Error, Starting),
            (Error, Stopped),
            (Stopped, Error),
            (Starting, Error),
            (Running, Error),
            (Stopping, Error),
        ];
        for &from in StrategyState::TEST_ALL {
            for &to in StrategyState::TEST_ALL {
                assert_eq!(
                    from.can_transition_to(to),
                    allowed.contains(&(from, to)),
                    "{from} -> {to}"
                );
            }
        }
    }

    fn signal(size: SignalSize) -> Signal {
        Signal {
            strategy_id: StrategyId(uuid::Uuid::nil()),
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side: Side::Buy,
            size,
            limit_price: Some(dec!(100.5)),
            urgency: Urgency::Passive,
            reason: "test".into(),
            ts_ms: 1,
        }
    }

    #[test]
    fn signal_serde() {
        let cases = [
            (SignalSize::BaseQty(dec!(0.01)), r#"{"base_qty":"0.01"}"#),
            (
                SignalSize::QuoteAmount(dec!(100)),
                r#"{"quote_amount":"100"}"#,
            ),
            (SignalSize::ClosePosition, r#""close_position""#),
        ];
        for (size, json) in cases {
            assert_eq!(serde_json::to_string(&size).unwrap(), json);
            let s = signal(size);
            let j = serde_json::to_value(&s).unwrap();
            assert_eq!(j["limit_price"], "100.5");
            assert_eq!(serde_json::from_value::<Signal>(j).unwrap(), s);
        }
    }

    fn limits() -> RiskLimits {
        serde_json::from_str(
            r#"{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50",
                "max_drawdown_pct":"20","max_open_orders":3}"#,
        )
        .unwrap()
    }

    #[test]
    fn risk_limits_validate() {
        assert!(limits().validate().is_ok());
        let edge = RiskLimits {
            max_drawdown_pct: dec!(100),
            max_order_quote: dec!(1000),
            ..limits()
        };
        assert!(edge.validate().is_ok());
        let bad = [
            RiskLimits {
                max_order_quote: dec!(0),
                ..limits()
            },
            RiskLimits {
                max_position_quote: dec!(-1),
                ..limits()
            },
            RiskLimits {
                max_daily_loss_quote: dec!(0),
                ..limits()
            },
            RiskLimits {
                max_drawdown_pct: dec!(0),
                ..limits()
            },
            RiskLimits {
                max_drawdown_pct: dec!(100.1),
                ..limits()
            },
            RiskLimits {
                max_open_orders: 0,
                ..limits()
            },
            RiskLimits {
                max_order_quote: dec!(1001),
                ..limits()
            },
        ];
        for b in bad {
            assert!(
                matches!(b.validate(), Err(DomainError::InvalidValue(_))),
                "{b:?}"
            );
        }
        assert!(serde_json::from_str::<RiskLimits>(
            r#"{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50",
                "max_drawdown_pct":"20","max_open_orders":3,"extra":1}"#
        )
        .is_err());
        let j = serde_json::to_value(limits()).unwrap();
        assert_eq!(j["max_order_quote"], "100");
    }

    #[test]
    fn trend_vol_optional_params() {
        // Defaults: old JSON parses, margin 0, no ensemble, and serializes unchanged.
        let p = tv();
        assert_eq!(p.trend_margin, Decimal::ZERO);
        assert_eq!(p.sma_periods, None);
        assert_eq!(p.periods(), vec![50]);
        let j = serde_json::to_value(&p).unwrap();
        assert!(j.get("trend_margin").is_none() && j.get("sma_periods").is_none());
        for ok in [
            TrendVolParams {
                trend_margin: dec!(0.02),
                ..tv()
            },
            TrendVolParams {
                trend_margin: dec!(0.2),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![50, 100, 200]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![20, 50, 100, 200, 400]),
                ..tv()
            },
        ] {
            assert!(ok.validate().is_ok(), "{ok:?}");
        }
        for bad in [
            TrendVolParams {
                trend_margin: dec!(0.21),
                ..tv()
            },
            TrendVolParams {
                trend_margin: dec!(-0.01),
                ..tv()
            },
            // sma_period set together with sma_periods.
            TrendVolParams {
                sma_periods: Some(vec![50, 100]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![20, 30, 40, 50, 60, 70]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![19, 50]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![50, 401]),
                ..tv()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![50, 50]),
                ..tv()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        let e: TrendVolParams = serde_json::from_str(
            r#"{"sma_periods":[50,100,200],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}"#,
        )
        .unwrap();
        assert!(e.validate().is_ok());
        assert_eq!(e.periods(), vec![50, 100, 200]);
    }

    fn dca() -> DcaParams {
        serde_json::from_str(
            r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}"#,
        )
        .unwrap()
    }

    #[test]
    fn dca_params_validate() {
        assert!(dca().validate().is_ok());
        assert!(DcaParams {
            max_buys: Some(3),
            limit_offset_bps: dec!(0),
            ..dca()
        }
        .validate()
        .is_ok());
        let bad = [
            DcaParams {
                quote_amount: dec!(0),
                ..dca()
            },
            DcaParams {
                every_n_candles: 0,
                ..dca()
            },
            DcaParams {
                max_buys: Some(0),
                ..dca()
            },
            DcaParams {
                limit_offset_bps: dec!(-1),
                ..dca()
            },
            DcaParams {
                limit_offset_bps: dec!(10000),
                ..dca()
            },
        ];
        for b in bad {
            assert!(b.validate().is_err(), "{b:?}");
        }
        assert!(serde_json::from_str::<DcaParams>(
            r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5","x":0}"#
        )
        .is_err());
    }

    fn tv() -> TrendVolParams {
        serde_json::from_str(
            r#"{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}"#,
        )
        .unwrap()
    }

    #[test]
    fn trend_vol_params_validate() {
        assert!(tv().validate().is_ok());
        for ok in [
            TrendVolParams {
                sma_period: 20,
                ..tv()
            },
            TrendVolParams {
                sma_period: 400,
                ..tv()
            },
            TrendVolParams {
                target_vol: dec!(0.05),
                ..tv()
            },
            TrendVolParams {
                target_vol: dec!(2),
                ..tv()
            },
            TrendVolParams {
                band: dec!(0.5),
                ..tv()
            },
        ] {
            assert!(ok.validate().is_ok(), "{ok:?}");
        }
        let bad = [
            TrendVolParams {
                sma_period: 19,
                ..tv()
            },
            TrendVolParams {
                sma_period: 401,
                ..tv()
            },
            TrendVolParams {
                target_vol: dec!(0.04),
                ..tv()
            },
            TrendVolParams {
                target_vol: dec!(2.01),
                ..tv()
            },
            TrendVolParams {
                vol_lookback: 4,
                ..tv()
            },
            TrendVolParams {
                vol_lookback: 366,
                ..tv()
            },
            TrendVolParams {
                band: dec!(0),
                ..tv()
            },
            TrendVolParams {
                band: dec!(0.51),
                ..tv()
            },
        ];
        for b in bad {
            assert!(b.validate().is_err(), "{b:?}");
        }
        assert!(serde_json::from_str::<TrendVolParams>(
            r#"{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","x":1}"#
        )
        .is_err());
        assert_eq!(StrategyKind::TrendVol.as_str(), "trend_vol");
        assert_eq!(
            "trend_vol".parse::<StrategyKind>(),
            Ok(StrategyKind::TrendVol)
        );
    }

    fn ema() -> EmaCrossRsiParams {
        serde_json::from_str(
            r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70",
                "rsi_sell_min":"80","quote_amount":"100"}"#,
        )
        .unwrap()
    }

    #[test]
    fn ema_params_validate() {
        assert!(ema().validate().is_ok());
        let bad = [
            EmaCrossRsiParams {
                fast_period: 0,
                ..ema()
            },
            EmaCrossRsiParams {
                fast_period: 21,
                ..ema()
            },
            EmaCrossRsiParams {
                rsi_period: 1,
                ..ema()
            },
            EmaCrossRsiParams {
                rsi_buy_max: dec!(0),
                ..ema()
            },
            EmaCrossRsiParams {
                rsi_buy_max: dec!(80),
                ..ema()
            },
            EmaCrossRsiParams {
                rsi_sell_min: dec!(100.5),
                ..ema()
            },
            EmaCrossRsiParams {
                quote_amount: dec!(0),
                ..ema()
            },
        ];
        for b in bad {
            assert!(b.validate().is_err(), "{b:?}");
        }
        assert!(serde_json::from_str::<EmaCrossRsiParams>(
            r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70",
                "rsi_sell_min":"80","quote_amount":"100","extra":true}"#
        )
        .is_err());
    }
}
