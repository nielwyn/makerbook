//! Replay loop: 1m candles → fills → aggregation → strategy → risk → orders.

use std::collections::BTreeSet;

use makerbook_domain::{
    BacktestMetrics, BookLevel, Candle, ClientOrderId, Decimal, EquityPoint, FeeSchedule, Fill,
    Interval, Mode, OrderStatus, OrderType, Position, RiskLimits, Side, StrategyId, StrategyKind,
    Symbol, SymbolRules, TopOfBook, TsMs,
};
use makerbook_exec::OrderState;
use makerbook_market::CandleAggregator;
use makerbook_risk::{
    is_effectively_flat, strategy_view, KillSwitch, RiskGuards, RiskInput, RiskManager,
};
use makerbook_strategy::{build_strategy, Strategy, StrategyContext};
use rust_decimal::RoundingStrategy;

use crate::metrics::compute_metrics;
use crate::sim::{is_eligible, sim_order, would_match_on_placement, SimOutcome};
use crate::BacktestError;

/// Max equity points per [`BacktestUpdate::Equity`] chunk.
const EQUITY_CHUNK: usize = 1000;

/// Everything needed to run one backtest.
#[derive(Debug, Clone, PartialEq)]
pub struct BacktestRequest {
    /// Run id; also used as the strategy id.
    pub run_id: StrategyId,
    /// Strategy kind.
    pub kind: StrategyKind,
    /// Traded symbol.
    pub symbol: Symbol,
    /// Strategy interval (1m candles are aggregated to it).
    pub interval: Interval,
    /// Strategy params JSON.
    pub params_json: String,
    /// Risk limits.
    pub risk_limits: RiskLimits,
    /// Start (inclusive) of the replayed 1m open times.
    pub start_ms: TsMs,
    /// End (exclusive) of the replayed 1m open times.
    pub end_ms: TsMs,
    /// Starting quote balance.
    pub initial_quote: Decimal,
    /// Fee schedule.
    pub fees: FeeSchedule,
    /// Taker slippage in bps.
    pub slippage_bps: Decimal,
    /// Exchange rules.
    pub rules: SymbolRules,
    /// Order-rate and price-band guards (the engine passes the same ones as paper/live).
    pub guards: RiskGuards,
}

/// Streaming progress of a run.
#[derive(Debug, Clone, PartialEq)]
pub enum BacktestUpdate {
    /// 1m candles processed out of total.
    Progress {
        /// Candles processed.
        processed: u64,
        /// Candles in the run.
        total: u64,
    },
    /// A chunk of the equity curve (≤ 1000 points, in order).
    Equity(Vec<EquityPoint>),
    /// One fill, numbered from 0.
    Fill {
        /// Fill sequence number.
        seq: u32,
        /// The fill.
        fill: Fill,
    },
}

/// Result of a finished run.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BacktestReport {
    /// Summary metrics.
    pub metrics: BacktestMetrics,
    /// Equity at every target-candle close.
    pub equity: Vec<EquityPoint>,
    /// Every fill in order.
    pub fills: Vec<Fill>,
    /// Signals rejected by risk.
    pub rejected_signals: u32,
    /// Gaps (missing 1m candles) in the input, counted once per gap.
    pub data_gaps: u32,
}

/// Rules used when the caller has none: tick 0.01, step 0.00001, min_qty 0.00001,
/// min_notional 5.
pub fn default_rules(symbol: Symbol) -> SymbolRules {
    SymbolRules::new(
        symbol,
        Decimal::new(1, 2),
        Decimal::new(1, 5),
        Decimal::new(1, 5),
        Decimal::from(5),
    )
    .expect("default rules are valid")
}

/// Builds the strategy from the request and replays `candles_1m` through it.
///
/// Progress at most every 1% (and at the end); Equity in chunks of ≤1000 points; Fill per fill.
/// cancel is polled once per 1m candle; true → Err(Canceled).
pub fn run_backtest(
    req: &BacktestRequest,
    candles_1m: &[Candle],
    on_update: &mut dyn FnMut(BacktestUpdate),
    cancel: &dyn Fn() -> bool,
) -> Result<BacktestReport, BacktestError> {
    let mut strategy = build_strategy(
        req.run_id,
        req.kind,
        req.symbol.clone(),
        req.interval,
        &req.params_json,
    )?;
    run_backtest_with_strategy(req, strategy.as_mut(), candles_1m, on_update, cancel)
}

fn sat_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Emits Progress when the whole-percent value advances (so at most 100 times, the last
/// one at processed == total).
fn emit_progress(
    on_update: &mut dyn FnMut(BacktestUpdate),
    processed: u64,
    total: u64,
    last_pct: &mut u64,
) {
    let pct = processed
        .saturating_mul(100)
        .checked_div(total)
        .unwrap_or(100);
    if pct > *last_pct {
        *last_pct = pct;
        on_update(BacktestUpdate::Progress { processed, total });
    }
}

/// Like [`run_backtest`] but with a caller-supplied strategy (`req.kind` and
/// `req.params_json` are ignored). Used by tests and custom strategies.
pub fn run_backtest_with_strategy(
    req: &BacktestRequest,
    strategy: &mut dyn Strategy,
    candles_1m: &[Candle],
    on_update: &mut dyn FnMut(BacktestUpdate),
    cancel: &dyn Fn() -> bool,
) -> Result<BacktestReport, BacktestError> {
    let rules = &req.rules;
    let mut risk = RiskManager::new(
        req.risk_limits.clone(),
        req.fees.clone(),
        KillSwitch::new(),
        req.initial_quote,
        req.start_ms,
    )?
    .with_guards(req.guards.clone());
    let mut orders = OrderState::new();
    let mut seen: BTreeSet<ClientOrderId> = BTreeSet::new();
    let mut position = Position::flat(req.run_id, req.symbol.clone(), req.start_ms);
    let mut quote = req.initial_quote;
    let mut agg = CandleAggregator::new(req.symbol.clone(), req.interval);
    let mut next_order_seq: u64 = 0;

    let mut fills: Vec<Fill> = Vec::new();
    let mut sell_pnl_deltas: Vec<Decimal> = Vec::new();
    let mut equity: Vec<EquityPoint> = Vec::new();
    let mut chunk: Vec<EquityPoint> = Vec::new();
    let mut target_candles: Vec<Candle> = Vec::new();
    let mut exposed: u32 = 0;
    let mut rejected: u32 = 0;
    let mut gaps: u32 = 0;
    let mut prev_open: Option<TsMs> = None;

    let minute = Interval::M1.duration_ms();
    let input: Vec<&Candle> = candles_1m
        .iter()
        .filter(|c| {
            c.closed
                && c.interval == Interval::M1
                && c.symbol == req.symbol
                && c.open_time_ms >= req.start_ms
                && c.open_time_ms < req.end_ms
        })
        .collect();
    let total = input.len() as u64;
    let mut last_pct: u64 = 0;

    for (i, c) in input.iter().enumerate() {
        if cancel() {
            return Err(BacktestError::Canceled);
        }
        let processed = i as u64 + 1;
        if prev_open.is_some_and(|p| c.open_time_ms <= p) {
            emit_progress(on_update, processed, total, &mut last_pct);
            continue; // out of order or duplicate
        }
        if prev_open.is_some_and(|p| c.open_time_ms - p > minute) {
            gaps = gaps.saturating_add(1);
        }
        prev_open = Some(c.open_time_ms);

        // 1. Fill phase.
        for o in orders.open_orders() {
            if !is_eligible(&o, c) {
                continue;
            }
            let first = seen.insert(o.client_order_id.clone());
            let (price, liquidity) = match sim_order(&o, c, first, req.slippage_bps, rules) {
                SimOutcome::Rest => continue,
                SimOutcome::Expire { reason } => {
                    orders.transition(
                        &o.client_order_id,
                        OrderStatus::Expired,
                        c.open_time_ms,
                        Some(reason),
                    )?;
                    continue;
                }
                SimOutcome::Fill { price, liquidity } => (price, liquidity),
            };
            let qty = o.qty - o.filled_qty;
            let notional = price * qty;
            // Like live Binance spot (no BNB): buy fee in base, sell fee in quote.
            let (fee, fee_asset) = req
                .fees
                .spot_fee(&req.symbol, o.side, price, qty, liquidity);
            let fee = fee.round_dp_with_strategy(18, RoundingStrategy::MidpointAwayFromZero);
            let quote_fee = if fee_asset == req.symbol.quote() {
                fee
            } else {
                Decimal::ZERO
            };
            let shortfall = match o.side {
                Side::Buy => {
                    (notional + quote_fee > quote).then_some("insufficient balance at fill")
                }
                Side::Sell => (qty > position.qty).then_some("insufficient position at fill"),
            };
            if let Some(reason) = shortfall {
                orders.transition(
                    &o.client_order_id,
                    OrderStatus::Expired,
                    c.open_time_ms,
                    Some(reason.to_string()),
                )?;
                continue;
            }
            let ts_ms = match liquidity {
                makerbook_domain::Liquidity::Taker => c.open_time_ms,
                makerbook_domain::Liquidity::Maker => c.close_time_ms,
            };
            let seq = sat_u32(fills.len());
            let fill = Fill {
                fill_id: seq.to_string(),
                client_order_id: o.client_order_id.clone(),
                strategy_id: Some(req.run_id),
                symbol: req.symbol.clone(),
                side: o.side,
                price,
                qty,
                fee,
                fee_asset,
                liquidity,
                mode: Mode::Backtest,
                ts_ms,
            };
            orders.apply_fill(&fill)?;
            let realized_before = position.realized_pnl;
            position.apply_fill(&fill)?;
            match o.side {
                Side::Buy => quote -= notional + quote_fee,
                Side::Sell => {
                    quote += notional - quote_fee;
                    sell_pnl_deltas.push(position.realized_pnl - realized_before);
                }
            }
            strategy.on_fill(&fill);
            on_update(BacktestUpdate::Fill {
                seq,
                fill: fill.clone(),
            });
            fills.push(fill);
        }

        // 2. Aggregate; act on a closed target candle.
        if let Some(k) = agg.push(c) {
            let mark = k.close;
            let eq = quote + position.qty * mark;
            let point = EquityPoint {
                ts_ms: k.close_time_ms,
                equity: eq,
            };
            equity.push(point.clone());
            chunk.push(point);
            if chunk.len() >= EQUITY_CHUNK {
                on_update(BacktestUpdate::Equity(std::mem::take(&mut chunk)));
            }
            risk.on_close(mark);
            if let Some(breach) = risk.on_mark(eq, k.close_time_ms) {
                // Breach policy (same as paper/live): stop new entries (cancel open buys,
                // risk blocks further buys), keep the strategy running so it can exit.
                tracing::debug!(reason = %breach.reason, ts_ms = breach.ts_ms, "backtest risk breach");
                for o in orders.open_orders().iter().filter(|o| o.side == Side::Buy) {
                    orders.transition(
                        &o.client_order_id,
                        OrderStatus::Canceled,
                        k.close_time_ms,
                        Some(format!("risk breach: {}", breach.reason)),
                    )?;
                }
            }
            if !is_effectively_flat(position.qty, mark, rules) {
                exposed = exposed.saturating_add(1);
            }

            // Synthetic one-tick spread around the close.
            let book_qty = Decimal::from(1_000_000_000);
            let tob = TopOfBook {
                symbol: req.symbol.clone(),
                bid: BookLevel {
                    price: mark - rules.tick_size,
                    qty: book_qty,
                },
                ask: BookLevel {
                    price: mark + rules.tick_size,
                    qty: book_qty,
                },
                ts_ms: k.close_time_ms,
            };
            let signals = {
                let view = strategy_view(&position, rules, mark);
                let ctx = StrategyContext {
                    position: &view,
                    quote_balance: quote - orders.open_buy_reserved_quote(),
                    top_of_book: Some(&tob),
                    open_orders: orders.open_orders().len(),
                };
                strategy.on_candle(&k, &ctx)
            };
            for signal in &signals {
                let input = RiskInput {
                    signal,
                    position: &position,
                    quote_available: quote - orders.open_buy_reserved_quote(),
                    open_orders: orders.open_orders().len(),
                    top_of_book: Some(&tob),
                    mark_price: mark,
                    rules,
                };
                let id = ClientOrderId::deterministic(req.run_id, next_order_seq);
                match risk.check(&input, id, Mode::Backtest, k.close_time_ms) {
                    Ok(order_req) => {
                        next_order_seq += 1;
                        orders.insert(&order_req);
                        // Like the paper executor: a LimitMaker that would match the book it
                        // is placed against is rejected; otherwise it rests.
                        let crosses = order_req.order_type == OrderType::LimitMaker
                            && order_req.price.is_some_and(|p| {
                                would_match_on_placement(
                                    order_req.side,
                                    p,
                                    tob.bid.price,
                                    tob.ask.price,
                                )
                            });
                        let (status, reason) = if crosses {
                            (
                                OrderStatus::Rejected,
                                Some("would immediately match".to_string()),
                            )
                        } else {
                            (OrderStatus::New, None)
                        };
                        orders.transition(
                            &order_req.client_order_id,
                            status,
                            k.close_time_ms,
                            reason,
                        )?;
                    }
                    Err(rej) => {
                        rejected = rejected.saturating_add(1);
                        tracing::debug!(code = ?rej.code, reason = %rej.reason, "backtest signal rejected");
                    }
                }
            }
            target_candles.push(k);
        }

        emit_progress(on_update, processed, total, &mut last_pct);
    }
    if total == 0 {
        on_update(BacktestUpdate::Progress {
            processed: 0,
            total: 0,
        });
    }
    if !chunk.is_empty() {
        on_update(BacktestUpdate::Equity(chunk));
    }

    let metrics = compute_metrics(
        req.initial_quote,
        &equity,
        &target_candles,
        &fills,
        &sell_pnl_deltas,
        exposed,
        req.interval,
    );
    Ok(BacktestReport {
        metrics,
        equity,
        fills,
        rejected_signals: rejected,
        data_gaps: gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use std::cell::Cell;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").expect("valid")
    }

    fn m1(i: i64, o: Decimal, h: Decimal, l: Decimal, c: Decimal) -> Candle {
        Candle {
            symbol: btc(),
            interval: Interval::M1,
            open_time_ms: i * 60_000,
            close_time_ms: i * 60_000 + 59_999,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: dec!(1),
            quote_volume: dec!(100),
            trades: 1,
            closed: true,
        }
    }

    fn flat_candles(n: i64) -> Vec<Candle> {
        (0..n)
            .map(|i| m1(i, dec!(100), dec!(101), dec!(99), dec!(100)))
            .collect()
    }

    fn req(n: i64) -> BacktestRequest {
        BacktestRequest {
            run_id: "01234567-89ab-cdef-0123-456789abcdef".parse().expect("uuid"),
            kind: StrategyKind::Dca,
            symbol: btc(),
            interval: Interval::M1,
            params_json: r#"{"quote_amount":"25","every_n_candles":2,"max_buys":null,"limit_offset_bps":"50"}"#.into(),
            risk_limits: RiskLimits {
                max_order_quote: dec!(100),
                max_position_quote: dec!(10000),
                max_daily_loss_quote: dec!(1000),
                max_drawdown_pct: dec!(50),
                max_open_orders: 3,
            },
            start_ms: 0,
            end_ms: n * 60_000,
            initial_quote: dec!(1000),
            fees: FeeSchedule { maker_bps: dec!(10), taker_bps: dec!(10) },
            slippage_bps: dec!(5),
            rules: default_rules(btc()),
            guards: RiskGuards::default(),
        }
    }

    #[test]
    fn default_rules_values() {
        let r = default_rules(btc());
        assert_eq!(r.tick_size, dec!(0.01));
        assert_eq!(r.step_size, dec!(0.00001));
        assert_eq!(r.min_qty, dec!(0.00001));
        assert_eq!(r.min_notional, dec!(5));
    }

    #[test]
    fn dca_fills_resting_buys_and_tracks_equity() {
        let r = req(10);
        let mut updates = Vec::new();
        let rep =
            run_backtest(&r, &flat_candles(10), &mut |u| updates.push(u), &|| false).expect("run");
        // Buys emitted on candles 0,2,4,6,8; limit 99.5 > low 99 → each fills on the next candle.
        assert_eq!(rep.fills.len(), 5);
        assert_eq!(rep.equity.len(), 10);
        for f in &rep.fills {
            assert_eq!(f.price, dec!(99.5));
            assert_eq!(f.liquidity, makerbook_domain::Liquidity::Maker);
            assert_eq!(f.side, Side::Buy);
        }
        assert_eq!(rep.metrics.num_trades, 5);
        let fills: Vec<_> = updates
            .iter()
            .filter(|u| matches!(u, BacktestUpdate::Fill { .. }))
            .collect();
        assert_eq!(fills.len(), 5);
        assert!(matches!(
            updates.last(),
            Some(BacktestUpdate::Equity(v)) if v.len() == 10
        ));
        assert!(updates.contains(&BacktestUpdate::Progress {
            processed: 10,
            total: 10
        }));
    }

    #[test]
    fn progress_is_throttled() {
        let r = req(1000);
        let mut progress = 0;
        run_backtest(
            &r,
            &flat_candles(1000),
            &mut |u| {
                if matches!(u, BacktestUpdate::Progress { .. }) {
                    progress += 1
                }
            },
            &|| false,
        )
        .expect("run");
        assert_eq!(progress, 100);
    }

    #[test]
    fn equity_chunks_at_most_1000() {
        let r = req(2500);
        let mut sizes = Vec::new();
        run_backtest(
            &r,
            &flat_candles(2500),
            &mut |u| {
                if let BacktestUpdate::Equity(v) = u {
                    sizes.push(v.len())
                }
            },
            &|| false,
        )
        .expect("run");
        assert_eq!(sizes, vec![1000, 1000, 500]);
    }

    #[test]
    fn cancel_is_honoured() {
        let r = req(10);
        let calls = Cell::new(0);
        let res = run_backtest(&r, &flat_candles(10), &mut |_| {}, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 3
        });
        assert!(matches!(res, Err(BacktestError::Canceled)));
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn counts_gaps_and_empty_input() {
        let mut c = flat_candles(10);
        c.remove(5);
        c.remove(2);
        let rep = run_backtest(&req(10), &c, &mut |_| {}, &|| false).expect("run");
        assert_eq!(rep.data_gaps, 2);

        let mut updates = Vec::new();
        let rep = run_backtest(&req(10), &[], &mut |u| updates.push(u), &|| false).expect("run");
        assert_eq!(rep.metrics.final_equity, dec!(1000));
        assert_eq!(
            updates,
            vec![BacktestUpdate::Progress {
                processed: 0,
                total: 0
            }]
        );
    }

    #[test]
    fn bad_params_error() {
        let mut r = req(10);
        r.params_json = "{}".into();
        assert!(matches!(
            run_backtest(&r, &flat_candles(10), &mut |_| {}, &|| false),
            Err(BacktestError::Strategy(_))
        ));
    }
}
