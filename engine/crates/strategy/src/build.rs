//! Building a strategy from its kind and params_json.

use makerbook_domain::{
    DcaParams, EmaCrossRsiParams, Interval, StrategyId, StrategyKind, Symbol, TrendVolParams,
};

use crate::{Dca, EmaCrossRsi, Strategy, StrategyError, TrendVol};

/// Parses and validates params_json for `kind`, then builds the strategy.
pub fn build_strategy(
    id: StrategyId,
    kind: StrategyKind,
    symbol: Symbol,
    interval: Interval,
    params_json: &str,
) -> Result<Box<dyn Strategy>, StrategyError> {
    match kind {
        StrategyKind::Dca => {
            let p: DcaParams = serde_json::from_str(params_json).map_err(invalid)?;
            Ok(Box::new(Dca::new(id, symbol, interval, p)?))
        }
        StrategyKind::EmaCrossRsi => {
            let p: EmaCrossRsiParams = serde_json::from_str(params_json).map_err(invalid)?;
            Ok(Box::new(EmaCrossRsi::new(id, symbol, interval, p)?))
        }
        StrategyKind::TrendVol => {
            let p: TrendVolParams = serde_json::from_str(params_json).map_err(invalid)?;
            Ok(Box::new(TrendVol::new(id, symbol, interval, p)?))
        }
        #[cfg(feature = "ml")]
        StrategyKind::Ml => {
            let p: crate::MlParams = serde_json::from_str(params_json).map_err(invalid)?;
            Ok(Box::new(crate::MlStrategy::new(id, symbol, interval, p)?))
        }
        #[cfg(not(feature = "ml"))]
        StrategyKind::Ml => Err(StrategyError::Unsupported("ml")),
    }
}

fn invalid(e: serde_json::Error) -> StrategyError {
    StrategyError::InvalidParams(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{btc, sid};

    #[test]
    fn builds_dca() {
        let s = build_strategy(
            sid(),
            StrategyKind::Dca,
            btc(),
            Interval::H1,
            r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}"#,
        )
        .unwrap();
        assert_eq!(s.kind(), StrategyKind::Dca);
        assert_eq!(s.id(), sid());
        assert_eq!(s.symbol(), &btc());
        assert_eq!(s.interval(), Interval::H1);
        assert_eq!(s.warmup_candles(), 0);
    }

    #[test]
    fn builds_ema_cross_rsi() {
        let s = build_strategy(
            sid(),
            StrategyKind::EmaCrossRsi,
            btc(),
            Interval::H4,
            r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#,
        )
        .unwrap();
        assert_eq!(s.kind(), StrategyKind::EmaCrossRsi);
        assert_eq!(s.warmup_candles(), 21);
    }

    #[test]
    fn builds_trend_vol() {
        let s = build_strategy(
            sid(),
            StrategyKind::TrendVol,
            btc(),
            Interval::D1,
            r#"{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}"#,
        )
        .unwrap();
        assert_eq!(s.kind(), StrategyKind::TrendVol);
        assert_eq!(s.interval(), Interval::D1);
        assert_eq!(s.warmup_candles(), 50);
        for json in [
            r#"{"sma_period":10,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}"#,
            r#"{"sma_period":50,"target_vol":"3","vol_lookback":30,"band":"0.1"}"#,
            r#"{"sma_period":50,"target_vol":"0.4","vol_lookback":30}"#,
        ] {
            let err =
                build_strategy(sid(), StrategyKind::TrendVol, btc(), Interval::D1, json).err();
            assert!(
                matches!(err, Some(StrategyError::InvalidParams(_))),
                "{json}: {err:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_json_unknown_fields_and_invalid_values() {
        for (kind, json) in [
            (StrategyKind::Dca, "not json"),
            (
                StrategyKind::Dca,
                r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5","x":1}"#,
            ),
            (
                StrategyKind::Dca,
                r#"{"quote_amount":"25","every_n_candles":0,"max_buys":null,"limit_offset_bps":"5"}"#,
            ),
            (
                StrategyKind::EmaCrossRsi,
                r#"{"fast_period":21,"slow_period":9,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#,
            ),
        ] {
            let err = build_strategy(sid(), kind, btc(), Interval::H1, json).err();
            assert!(
                matches!(err, Some(StrategyError::InvalidParams(_))),
                "{json}: {err:?}"
            );
        }
    }

    #[cfg(not(feature = "ml"))]
    #[test]
    fn ml_unsupported() {
        let err = build_strategy(sid(), StrategyKind::Ml, btc(), Interval::H1, "{}").err();
        assert_eq!(err, Some(StrategyError::Unsupported("ml")));
    }

    #[cfg(feature = "ml")]
    #[test]
    fn ml_params_are_parsed_and_validated() {
        for json in [
            "{}",
            r#"{"model_path":"m.onnx","window":5,"buy_threshold":"0.6","sell_threshold":"0.4","quote_amount":"100"}"#,
            r#"{"model_path":"/nonexistent/m.onnx","window":20,"buy_threshold":"0.6","sell_threshold":"0.4","quote_amount":"100"}"#,
        ] {
            let err = build_strategy(sid(), StrategyKind::Ml, btc(), Interval::H1, json).err();
            assert!(
                matches!(err, Some(StrategyError::InvalidParams(_))),
                "{json}: {err:?}"
            );
        }
    }
}
