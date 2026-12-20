//! RunBacktest: validates the request, loads 1m data, runs the backtester on a blocking
//! thread and streams updates back.

use std::sync::Arc;
use std::time::Duration;

use makerbook_backtest::{
    default_rules, load_1m, run_backtest, BacktestError, BacktestRequest, BacktestUpdate,
};
use makerbook_domain::{Decimal, FeeSchedule};
use makerbook_risk::RiskGuards;
use makerbook_strategy::build_strategy;
use tokio::sync::mpsc;
use tonic::Status;

use crate::config::DEFAULT_BACKTEST_SLIPPAGE_BPS;
use crate::convert;
use crate::pb;
use crate::runtime::Engine;

/// Bounded channel between the backtest thread and the gRPC stream.
const CHANNEL_CAPACITY: usize = 1024;
/// Max wait for exchange rules before falling back to `default_rules`.
const RULES_TIMEOUT: Duration = Duration::from_secs(5);

/// Item type of the RunBacktest response stream.
pub type BacktestItem = Result<pb::BacktestUpdate, Status>;

/// Validates `req` and builds the domain request (rules filled in later).
pub(crate) fn validate(
    req: &pb::RunBacktestRequest,
    default_fees: &FeeSchedule,
) -> Result<BacktestRequest, Status> {
    let run_id = convert::strategy_id_from_pb("run_id", &req.run_id)?;
    let kind = convert::strategy_kind_from_pb(req.kind)?;
    let symbol = convert::symbol_from_pb("symbol", &req.symbol)?;
    let interval = convert::interval_from_pb(req.interval)?;
    build_strategy(run_id, kind, symbol.clone(), interval, &req.params_json)
        .map_err(|e| Status::invalid_argument(format!("invalid params_json: {e}")))?;
    let risk_limits = convert::risk_limits_from_pb(
        req.risk_limits
            .as_ref()
            .ok_or_else(|| Status::invalid_argument("risk_limits is required"))?,
    )?;
    if req.end_ms <= req.start_ms {
        return Err(Status::invalid_argument("end_ms must be > start_ms"));
    }
    let initial_quote = convert::decimal_from_pb("initial_quote", &req.initial_quote)?;
    if initial_quote <= Decimal::ZERO {
        return Err(Status::invalid_argument("initial_quote must be > 0"));
    }
    let bps = |field: &str, s: &str, default: Decimal| -> Result<Decimal, Status> {
        let d = if s.trim().is_empty() {
            default
        } else {
            convert::decimal_from_pb(field, s)?
        };
        if d < Decimal::ZERO {
            return Err(Status::invalid_argument(format!("{field} must be >= 0")));
        }
        Ok(d)
    };
    let fees = FeeSchedule {
        maker_bps: bps("fee_maker_bps", &req.fee_maker_bps, default_fees.maker_bps)?,
        taker_bps: bps("fee_taker_bps", &req.fee_taker_bps, default_fees.taker_bps)?,
    };
    let slippage_bps = bps(
        "slippage_bps",
        &req.slippage_bps,
        DEFAULT_BACKTEST_SLIPPAGE_BPS,
    )?;
    Ok(BacktestRequest {
        run_id,
        kind,
        rules: default_rules(symbol.clone()),
        symbol,
        interval,
        params_json: req.params_json.clone(),
        risk_limits,
        start_ms: req.start_ms,
        end_ms: req.end_ms,
        initial_quote,
        fees,
        slippage_bps,
        // Same guards as paper/live strategies (runtime.rs), so results agree.
        guards: RiskGuards::default(),
    })
}

fn update_to_pb(u: BacktestUpdate) -> pb::BacktestUpdate {
    use pb::backtest_update::Update;
    let update = match u {
        BacktestUpdate::Progress { processed, total } => Update::Progress(pb::BacktestProgress {
            processed_candles: processed,
            total_candles: total,
        }),
        BacktestUpdate::Equity(points) => Update::Equity(pb::EquityChunk {
            points: points
                .iter()
                .map(|p| pb::EquityPoint {
                    ts_ms: p.ts_ms,
                    equity: p.equity.to_string(),
                })
                .collect(),
        }),
        BacktestUpdate::Fill { seq, fill } => Update::Fill(pb::BacktestFill {
            seq,
            fill: Some(convert::fill_to_pb(&fill)),
        }),
    };
    pb::BacktestUpdate {
        update: Some(update),
    }
}

fn backtest_status(e: BacktestError) -> Status {
    match e {
        BacktestError::MissingData(p) => {
            Status::failed_precondition(format!("missing data file {}", p.display()))
        }
        BacktestError::BadData { .. } => Status::failed_precondition(e.to_string()),
        BacktestError::Strategy(_) | BacktestError::Risk(_) | BacktestError::Domain(_) => {
            Status::invalid_argument(e.to_string())
        }
        BacktestError::Canceled => Status::cancelled("backtest canceled"),
        other => Status::internal(format!("backtest failed: {other}")),
    }
}

/// Starts the run. Validation and data loading errors are returned directly; later
/// failures end the stream with an error status.
pub(crate) async fn start(
    engine: &Arc<Engine>,
    req: pb::RunBacktestRequest,
) -> Result<mpsc::Receiver<BacktestItem>, Status> {
    let mut breq = validate(&req, &engine.config.fees)?;
    let data_dir = engine.config.data_dir.clone();
    let (symbol, start_ms, end_ms) = (breq.symbol.clone(), breq.start_ms, breq.end_ms);
    let candles =
        tokio::task::spawn_blocking(move || load_1m(&data_dir, &symbol, start_ms, end_ms))
            .await
            .map_err(|e| Status::internal(format!("data loader failed: {e}")))?
            .map_err(backtest_status)?;
    breq.rules = match tokio::time::timeout(RULES_TIMEOUT, engine.md.symbol_rules(&breq.symbol))
        .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::warn!(symbol = %breq.symbol, error = %e, "symbol rules unavailable; using defaults");
            default_rules(breq.symbol.clone())
        }
        Err(_) => {
            tracing::warn!(symbol = %breq.symbol, "symbol rules timed out; using defaults");
            default_rules(breq.symbol.clone())
        }
    };
    let (tx, rx) = mpsc::channel::<BacktestItem>(CHANNEL_CAPACITY);
    tracing::info!(run_id = %breq.run_id, candles = candles.len(), "backtest started");
    tokio::task::spawn_blocking(move || {
        let progress_tx = tx.clone();
        let mut on_update = |u: BacktestUpdate| {
            // A closed channel means the client went away; `cancel` sees it next candle.
            let _ = progress_tx.blocking_send(Ok(update_to_pb(u)));
        };
        let cancel_tx = tx.clone();
        let cancel = move || cancel_tx.is_closed();
        let res = run_backtest(&breq, &candles, &mut on_update, &cancel);
        match res {
            Ok(report) => {
                tracing::info!(run_id = %breq.run_id, trades = report.metrics.num_trades, "backtest done");
                let _ = tx.blocking_send(Ok(pb::BacktestUpdate {
                    update: Some(pb::backtest_update::Update::Result(convert::metrics_to_pb(
                        &report.metrics,
                    ))),
                }));
            }
            Err(BacktestError::Canceled) => {
                tracing::info!(run_id = %breq.run_id, "backtest canceled by client");
            }
            Err(e) => {
                tracing::warn!(run_id = %breq.run_id, error = %e, "backtest failed");
                let _ = tx.blocking_send(Err(backtest_status(e)));
            }
        }
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use tonic::Code;

    fn req() -> pb::RunBacktestRequest {
        pb::RunBacktestRequest {
            run_id: "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".into(),
            kind: pb::StrategyKind::Dca.into(),
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1h.into(),
            params_json: r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}"#.into(),
            risk_limits: Some(pb::RiskLimits {
                max_order_quote: "100".into(),
                max_position_quote: "1000".into(),
                max_daily_loss_quote: "50".into(),
                max_drawdown_pct: "20".into(),
                max_open_orders: 3,
            }),
            start_ms: 0,
            end_ms: 3_600_000,
            initial_quote: "1000".into(),
            fee_maker_bps: String::new(),
            fee_taker_bps: "7.5".into(),
            slippage_bps: String::new(),
        }
    }

    fn fees() -> FeeSchedule {
        FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(10),
        }
    }

    #[test]
    fn validate_fills_defaults() {
        let b = validate(&req(), &fees()).unwrap();
        assert_eq!(b.fees.maker_bps, dec!(10));
        assert_eq!(b.fees.taker_bps, dec!(7.5));
        assert_eq!(b.slippage_bps, dec!(5));
        assert_eq!(b.initial_quote, dec!(1000));
    }

    type Mutator = Box<dyn Fn(&mut pb::RunBacktestRequest)>;

    #[test]
    fn validate_rejects_bad_input() {
        let cases: Vec<Mutator> = vec![
            Box::new(|r| r.run_id = "x".into()),
            Box::new(|r| r.kind = 0),
            Box::new(|r| r.interval = 0),
            Box::new(|r| r.symbol = "??".into()),
            Box::new(|r| r.params_json = "{}".into()),
            Box::new(|r| r.risk_limits = None),
            Box::new(|r| r.end_ms = r.start_ms),
            Box::new(|r| r.initial_quote = "0".into()),
            Box::new(|r| r.slippage_bps = "-1".into()),
            Box::new(|r| r.fee_maker_bps = "abc".into()),
        ];
        for f in cases {
            let mut r = req();
            f(&mut r);
            assert_eq!(
                validate(&r, &fees()).unwrap_err().code(),
                Code::InvalidArgument
            );
        }
    }

    #[test]
    fn errors_map_to_codes() {
        let e = backtest_status(BacktestError::MissingData("/d/x.zip".into()));
        assert_eq!(e.code(), Code::FailedPrecondition);
        assert!(e.message().contains("/d/x.zip"));
        assert_eq!(
            backtest_status(BacktestError::Canceled).code(),
            Code::Cancelled
        );
    }
}
