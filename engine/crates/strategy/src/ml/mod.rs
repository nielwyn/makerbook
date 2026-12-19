//! Optional ML strategy (`kind = "ml"`, cargo feature `ml`, off by default).
//!
//! [`features`] is always compiled (pure, no `ort`). With the feature, [`MlStrategy`] runs an
//! ONNX model (input "features" `[1, n]` f32, output "p_up" `[1, 1]` f32) on every closed
//! candle: `p_up >= buy_threshold` while flat → passive buy of `quote_amount`;
//! `p_up <= sell_threshold` while holding → urgent close.
//!
//! Determinism: the same model and inputs give the same output on the same machine (the
//! session runs single-threaded with deterministic compute). Float results may differ across
//! CPUs / ONNX Runtime builds, so backtests with `ml` are deterministic per machine only.
//! Train models offline with `ml/train.py` (same features, walk-forward validation).

pub mod features;

pub use features::{feature_count, features, MIN_WINDOW};

#[cfg(feature = "ml")]
mod model;
#[cfg(feature = "ml")]
pub use model::{INPUT, OUTPUT};
#[cfg(feature = "ml")]
pub use with_model::{MlParams, MlStrategy, MAX_WINDOW};

#[cfg(feature = "ml")]
mod with_model {
    use std::collections::VecDeque;

    use makerbook_domain::{
        Candle, Decimal, Interval, Side, Signal, SignalSize, StrategyId, StrategyKind, Symbol,
        TsMs, Urgency,
    };
    use rust_decimal::prelude::FromPrimitive;
    use serde::{Deserialize, Serialize};

    use super::model::OnnxModel;
    use super::{feature_count, features, MIN_WINDOW};
    use crate::{accept_candle, Strategy, StrategyContext, StrategyError};

    /// Largest window (warmup is fetched with one klines request, max 1000 candles).
    pub const MAX_WINDOW: u32 = 999;
    /// Inference errors are logged on the 1st and then every this many.
    const WARN_EVERY: u64 = 100;

    /// Params of the `ml` strategy (params_json).
    /// JSON example: {"model_path":"/models/btc_1h.onnx","window":32,"buy_threshold":"0.6",
    ///                "sell_threshold":"0.4","quote_amount":"100"}
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct MlParams {
        /// Path of the ONNX model file (loaded once at start).
        pub model_path: String,
        /// Candles per feature window (>= 20).
        pub window: u32,
        /// Buy when p_up >= this (and flat).
        pub buy_threshold: Decimal,
        /// Close the position when p_up <= this (and holding).
        pub sell_threshold: Decimal,
        /// Quote amount per buy.
        pub quote_amount: Decimal,
    }

    impl MlParams {
        /// model_path non-empty; 20 <= window <= MAX_WINDOW; 0 < sell < buy < 1;
        /// quote_amount > 0.
        pub fn validate(&self) -> Result<(), StrategyError> {
            let bad = |m: String| Err(StrategyError::InvalidParams(m));
            if self.model_path.trim().is_empty() {
                return bad("model_path must not be empty".into());
            }
            let min = u32::try_from(MIN_WINDOW).unwrap_or(u32::MAX);
            if self.window < min || self.window > MAX_WINDOW {
                return bad(format!(
                    "window must be in {min}..={MAX_WINDOW}, got {}",
                    self.window
                ));
            }
            if !(Decimal::ZERO < self.sell_threshold
                && self.sell_threshold < self.buy_threshold
                && self.buy_threshold < Decimal::ONE)
            {
                return bad(format!(
                    "need 0 < sell_threshold < buy_threshold < 1, got sell {} buy {}",
                    self.sell_threshold, self.buy_threshold
                ));
            }
            if self.quote_amount <= Decimal::ZERO {
                return bad(format!(
                    "quote_amount must be > 0, got {}",
                    self.quote_amount
                ));
            }
            Ok(())
        }
    }

    /// ONNX-model strategy; see the module docs.
    #[derive(Debug)]
    pub struct MlStrategy {
        id: StrategyId,
        symbol: Symbol,
        interval: Interval,
        params: MlParams,
        model: OnnxModel,
        candles: VecDeque<Candle>,
        last_open_ms: Option<TsMs>,
        errors: u64,
    }

    impl MlStrategy {
        /// Validates `params` and loads the model once.
        pub fn new(
            id: StrategyId,
            symbol: Symbol,
            interval: Interval,
            params: MlParams,
        ) -> Result<Self, StrategyError> {
            params.validate()?;
            let window = usize::try_from(params.window).unwrap_or(usize::MAX);
            let model =
                OnnxModel::load(&params.model_path, feature_count(window)).map_err(|e| {
                    StrategyError::InvalidParams(format!("model {:?}: {e}", params.model_path))
                })?;
            Ok(Self {
                id,
                symbol,
                interval,
                model,
                candles: VecDeque::with_capacity(window + 1),
                last_open_ms: None,
                errors: 0,
                params,
            })
        }

        fn window(&self) -> usize {
            usize::try_from(self.params.window).unwrap_or(usize::MAX)
        }

        fn signal(
            &self,
            candle: &Candle,
            side: Side,
            size: SignalSize,
            urgency: Urgency,
            p: f32,
        ) -> Signal {
            Signal {
                strategy_id: self.id,
                symbol: self.symbol.clone(),
                side,
                size,
                limit_price: None,
                urgency,
                reason: format!("ml p_up {p:.4}"),
                ts_ms: candle.close_time_ms,
            }
        }
    }

    impl Strategy for MlStrategy {
        fn id(&self) -> StrategyId {
            self.id
        }
        fn kind(&self) -> StrategyKind {
            StrategyKind::Ml
        }
        fn symbol(&self) -> &Symbol {
            &self.symbol
        }
        fn interval(&self) -> Interval {
            self.interval
        }
        fn warmup_candles(&self) -> usize {
            self.window()
        }

        fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
            if !accept_candle(candle, &self.symbol, self.interval, &mut self.last_open_ms) {
                return Vec::new();
            }
            self.candles.push_back(candle.clone());
            while self.candles.len() > self.window() {
                self.candles.pop_front();
            }
            if self.candles.len() < self.window() {
                return Vec::new();
            }
            let Some(x) = features(self.candles.make_contiguous()) else {
                return Vec::new();
            };
            let p = match self.model.predict(&x) {
                Ok(p) => p,
                Err(e) => {
                    self.errors += 1;
                    if self.errors == 1 || self.errors.is_multiple_of(WARN_EVERY) {
                        tracing::warn!(strategy_id = %self.id, errors = self.errors, error = %e, "ml inference failed; no signal");
                    }
                    return Vec::new();
                }
            };
            // p is a model probability (f32 ML output), compared as Decimal.
            let Some(pd) = Decimal::from_f32(p) else {
                return Vec::new();
            };
            if pd >= self.params.buy_threshold && ctx.position.is_flat() {
                let size = SignalSize::QuoteAmount(self.params.quote_amount);
                return vec![self.signal(candle, Side::Buy, size, Urgency::Passive, p)];
            }
            if pd <= self.params.sell_threshold && !ctx.position.is_flat() {
                let size = SignalSize::ClosePosition;
                return vec![self.signal(candle, Side::Sell, size, Urgency::Urgent, p)];
            }
            Vec::new()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::test_util::{btc, candle, flat, sid};
        use rust_decimal_macros::dec;

        fn params() -> MlParams {
            MlParams {
                model_path: "/nonexistent/model.onnx".into(),
                window: 20,
                buy_threshold: dec!(0.6),
                sell_threshold: dec!(0.4),
                quote_amount: dec!(100),
            }
        }

        #[test]
        fn params_json_and_validate() {
            let p: MlParams = serde_json::from_str(
                r#"{"model_path":"m.onnx","window":32,"buy_threshold":"0.6","sell_threshold":"0.4","quote_amount":"100"}"#,
            )
            .unwrap();
            assert_eq!(p.window, 32);
            assert!(p.validate().is_ok());
            assert!(serde_json::from_str::<MlParams>(
                r#"{"model_path":"m","window":32,"buy_threshold":"0.6","sell_threshold":"0.4","quote_amount":"100","x":1}"#
            )
            .is_err());
            assert!(params().validate().is_ok());
            for bad in [
                MlParams {
                    window: 19,
                    ..params()
                },
                MlParams {
                    window: MAX_WINDOW + 1,
                    ..params()
                },
                MlParams {
                    model_path: " ".into(),
                    ..params()
                },
                MlParams {
                    sell_threshold: dec!(0),
                    ..params()
                },
                MlParams {
                    sell_threshold: dec!(0.6),
                    ..params()
                },
                MlParams {
                    buy_threshold: dec!(1),
                    ..params()
                },
                MlParams {
                    quote_amount: dec!(0),
                    ..params()
                },
            ] {
                assert!(
                    matches!(bad.validate(), Err(StrategyError::InvalidParams(_))),
                    "{bad:?}"
                );
            }
        }

        #[test]
        fn new_rejects_invalid_params_before_loading() {
            let err = MlStrategy::new(
                sid(),
                btc(),
                Interval::H1,
                MlParams {
                    window: 3,
                    ..params()
                },
            )
            .err();
            assert!(matches!(err, Some(StrategyError::InvalidParams(m)) if m.contains("window")));
        }

        /// Needs a model exported by ml/train.py (window 20):
        /// `MAKERBOOK_TEST_ONNX_MODEL=/path/model.onnx cargo test -p makerbook-strategy --features ml -- --ignored`
        #[test]
        #[ignore = "needs MAKERBOOK_TEST_ONNX_MODEL"]
        fn runs_model_deterministically() {
            let path =
                std::env::var("MAKERBOOK_TEST_ONNX_MODEL").expect("set MAKERBOOK_TEST_ONNX_MODEL");
            let p = MlParams {
                model_path: path,
                ..params()
            };
            let run = || {
                let mut s = MlStrategy::new(sid(), btc(), Interval::H1, p.clone()).unwrap();
                assert_eq!(s.warmup_candles(), 20);
                let pos = flat();
                let ctx = StrategyContext {
                    position: &pos,
                    quote_balance: dec!(1000),
                    top_of_book: None,
                    open_orders: 0,
                };
                let mut out = Vec::new();
                for i in 0..60 {
                    let c = candle(i, Decimal::from(100 + (i * 7) % 13));
                    out.extend(s.on_candle(&c, &ctx));
                }
                (out, s.errors)
            };
            let (a, errors) = run();
            assert_eq!(errors, 0);
            assert_eq!(a, run().0);
            assert!(a
                .iter()
                .all(|s| s.side == Side::Buy && s.reason.starts_with("ml p_up ")));
        }
    }
}
