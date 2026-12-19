# Step 05 — Rust backtester: historical data, candle-based fills, metrics

## Goal
Crate makerbook-backtest: import Binance 1m kline dumps, replay them through the same Strategy (04), RiskManager + OrderState (06) and CandleAggregator (03) used live, with a deterministic candle-based fill model (fees + slippage), and produce equity curve, fills and C2 BacktestMetrics. Byte-identical output for identical input.

## Depends on
- Steps 02, 03, 04, 06 merged: `cd engine && cargo test --workspace`
- contracts/C1-vocab.md, C2-domain.md (Candle, Fill, Position, Signal, SymbolRules, FeeSchedule, BacktestMetrics, EquityPoint, ClientOrderId::deterministic), C3-traits.md (Strategy), C8-env.md (MAKERBOOK_DATA_DIR)
- Notes from step 06: OrderState rejects only from PendingNew (New → Rejected is illegal); market OrderRequests carry time_in_force Gtc as placeholder; risk sizes QuoteAmount sells from price.
- Crate APIs used: makerbook_market::CandleAggregator; makerbook_strategy::{build_strategy, Strategy, StrategyContext}; makerbook_risk::{RiskManager, RiskInput, KillSwitch, RiskRejection}; makerbook_exec::OrderState.

## Context
Data (mainnet public, allowed):
- URL: `https://data.binance.vision/data/spot/monthly/klines/{SYM}/1m/{SYM}-1m-{YYYY}-{MM}.zip` + same URL with `.CHECKSUM` (`<sha256 hex>  <filename>`).
- Local path: `{data_dir}/binance/spot/monthly/klines/{SYM}/1m/{SYM}-1m-{YYYY}-{MM}.zip` (data_dir = MAKERBOOK_DATA_DIR, default ./data).
- Zip holds one CSV, no header (skip a first row whose first field isn't an integer): open_time, open, high, low, close, volume, close_time, quote_volume, trades, taker_buy_base, taker_buy_quote, ignore.
- Timestamps: ms, but files from 2025 on use µs. Rule: value ≥ 10^14 → divide by 1000.
- Loaded candles: sorted by open_time, dedup by open_time, all closed, filtered to [start_ms, end_ms). Gaps allowed (count them in the report).

Replay loop (per 1m candle c, in order):
1. Fill phase: SimFills against c for every open order (rules below). For each fill: OrderState.apply_fill, Position.apply_fill, quote balance (buy: −(notional + fee); sell: +(notional − fee)), strategy.on_fill, record fill (seq from 0).
2. Aggregate: CandleAggregator(target interval).push(c). If it emits closed target candle k:
   a. mark = k.close; equity = quote_balance + position.qty·mark; push EquityPoint(k.close_time_ms, equity); risk.on_mark(equity, k.close_time_ms) (breach → stop emitting new buy orders; sells still allowed via RiskManager rules).
   b. Synthetic tob: bid = k.close − rules.tick_size, ask = k.close + rules.tick_size (one-tick spread so passive orders at the bid rest instead of crossing), qty = 10^9, ts = k.close_time_ms.
   c. signals = strategy.on_candle(k, ctx{position, quote_balance − reserved, tob, open_orders}).
   d. each signal → risk.check(RiskInput{.., quote_available = quote_balance − OrderState.open_buy_reserved_quote(), mark_price = mark}, ClientOrderId::deterministic(run_id, next_seq), Mode::Backtest, k.close_time_ms); Ok → OrderState.insert + transition New; Err → count rejection (no order).
3. Lookahead guard: an order created at time T may only fill on 1m candles with open_time_ms > T.

SimFills (full fills only; fee = FeeSchedule on notional, fee_asset = quote; slip = slippage_bps/10000):
- Market: next eligible candle's open; buy × (1+slip), sell × (1−slip); taker.
- LimitMaker / Limit GTC resting: buy fills at limit if c.low < limit (strict); sell if c.high > limit; maker. At the first eligible candle, if marketable at c.open (buy limit ≥ open / sell ≤ open): LimitMaker → Expired, reason "would immediately match" (order is already New; C1 forbids New → Rejected); Limit → taker at open with slippage, capped at the limit price.
- Limit IOC/FOK: only first eligible candle open; marketable → taker at open with slip capped at limit; else Expired.
- Pessimistic tick rounding of slipped prices: buy fill price = rules.round_price(p, Side::Sell) (ceil); sell fill price = rules.round_price(p, Side::Buy) (floor).

Metrics (round each to 8 dp, MidpointAwayFromZero):
- initial_equity = initial_quote; final_equity = last equity point (or initial if none).
- total_return_pct = (final/initial − 1)·100. buy_hold_return_pct = (last target close / first target open − 1)·100.
- max_drawdown_pct = max over equity curve of (peak − e)/peak·100.
- sharpe_ratio = mean(r)/std(r)·sqrt(periods_per_year), r = per-target-candle simple returns of equity, std = sample (n−1), periods_per_year = 365·86_400_000 / interval_ms; std = 0 or n < 2 → 0. Needs rust_decimal "maths" (sqrt).
- num_trades = number of fills. win_rate_pct = % of sell fills whose realized_pnl delta > 0 (0 if no sells). fees_paid = Σ fee. exposure_pct = % of target candles with position.qty > 0 at close.
- Default SymbolRules if the caller has none: tick 0.01, step 0.00001, min_qty 0.00001, min_notional 5.

## Files
- engine/Cargo.toml — modify — member "crates/backtest" + workspace deps (zip, csv, sha2, rust_decimal "maths" feature)
- engine/crates/backtest/Cargo.toml — new — package makerbook-backtest; [[bin]] makerbook-import (src/bin/import.rs)
- engine/crates/backtest/src/{lib,error,data,sim,runner,metrics}.rs — new
- engine/crates/backtest/src/bin/import.rs — new — downloader
- engine/crates/backtest/tests/{replay,determinism,lookahead}.rs + tests/fixtures/BTCUSDT-1m-2024-01.zip (tiny, generated by the test helper: 3 days synthetic) — new
Deps: makerbook-domain, makerbook-market, makerbook-strategy, makerbook-risk, makerbook-exec, rust_decimal [serde, maths], serde, serde_json, thiserror, tracing, zip (default-features=false, deflate), csv. Bin only: tokio [rt-multi-thread,macros], reqwest (json+rustls), sha2, anyhow. Dev: tempfile, rust_decimal_macros.

## Interfaces
```rust
#[derive(Debug, thiserror::Error)] #[non_exhaustive]
pub enum BacktestError {
    #[error("missing data file {0}")] MissingData(std::path::PathBuf),
    #[error("bad data in {file}: {msg}")] BadData { file: String, msg: String },
    #[error("io: {0}")] Io(#[from] std::io::Error),
    #[error(transparent)] Strategy(#[from] makerbook_strategy::StrategyError),
    #[error(transparent)] Risk(#[from] makerbook_risk::RiskError),
    #[error(transparent)] Exec(#[from] makerbook_exec::ExecError),
    #[error(transparent)] Domain(#[from] DomainError),
    #[error("canceled")] Canceled,
}
// data.rs
pub fn month_path(data_dir: &std::path::Path, symbol: &Symbol, year: i32, month: u32) -> std::path::PathBuf;
pub fn months_covering(start_ms: TsMs, end_ms: TsMs) -> Vec<(i32, u32)>;
pub fn read_month_zip(path: &std::path::Path, symbol: &Symbol) -> Result<Vec<Candle>, BacktestError>;
pub fn load_1m(data_dir: &std::path::Path, symbol: &Symbol, start_ms: TsMs, end_ms: TsMs) -> Result<Vec<Candle>, BacktestError>;

// runner.rs
#[derive(Debug, Clone, PartialEq)]
pub struct BacktestRequest {
    pub run_id: StrategyId,           // also the strategy id
    pub kind: StrategyKind,
    pub symbol: Symbol,
    pub interval: Interval,
    pub params_json: String,
    pub risk_limits: RiskLimits,
    pub start_ms: TsMs,
    pub end_ms: TsMs,
    pub initial_quote: Decimal,
    pub fees: FeeSchedule,
    pub slippage_bps: Decimal,
    pub rules: SymbolRules,
}
#[derive(Debug, Clone, PartialEq)]
pub enum BacktestUpdate { Progress { processed: u64, total: u64 }, Equity(Vec<EquityPoint>), Fill { seq: u32, fill: Fill } }
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BacktestReport { pub metrics: BacktestMetrics, pub equity: Vec<EquityPoint>, pub fills: Vec<Fill>, pub rejected_signals: u32, pub data_gaps: u32 }
/// Progress at most every 1% (and at the end); Equity in chunks of ≤1000 points; Fill per fill.
/// cancel is polled once per 1m candle; true → Err(Canceled).
pub fn run_backtest(req: &BacktestRequest, candles_1m: &[Candle], on_update: &mut dyn FnMut(BacktestUpdate), cancel: &dyn Fn() -> bool) -> Result<BacktestReport, BacktestError>;
pub fn default_rules(symbol: Symbol) -> SymbolRules;

// metrics.rs
pub fn compute_metrics(initial_quote: Decimal, equity: &[EquityPoint], target_candles: &[Candle], fills: &[Fill], sell_pnl_deltas: &[Decimal], exposed_candles: u32, interval: Interval) -> BacktestMetrics;
```
Bin: `makerbook-import --symbol BTCUSDT --from 2024-01 --to 2024-03 [--data-dir DIR]`: per month download zip + CHECKSUM, verify sha256, write atomically (tmp + rename), skip files already present with a valid checksum; exit non-zero on checksum mismatch.

## Tasks
1. Register crate/deps; `cargo check -p makerbook-backtest`.
2. data.rs + tests (month_path, months_covering across year boundary, CSV parse incl. µs timestamps and header row, dedup/sort, MissingData).
3. sim.rs + tests per fill rule (market slip both sides; resting strict-through; limit_maker expires on marketable open; IOC expire; pessimistic rounding; lookahead: order at T never fills on candle with open ≤ T).
4. metrics.rs + hand-computed tests (return, buy&hold, drawdown, sharpe on a 4-point curve, win rate, exposure, zero-std).
5. runner.rs + tests/replay.rs: DCA over the synthetic fixture → expected number of buys, fills at next-candle prices, equity length = number of target candles, final position consistent with fills.
6. tests/determinism.rs: run twice → identical serde_json bytes of BacktestReport.
7. tests/lookahead.rs: a test-only strategy that buys at market on every candle; every fill price == next 1m open × (1+slip) rounded up.
8. bin/import.rs (network only when run; no tests hit network).
9. fmt, clippy, docs.

## Acceptance
```
cd engine && cargo fmt --check
cd engine && cargo clippy --workspace --all-targets -- -D warnings
cd engine && cargo test -p makerbook-backtest
cd engine && cargo test --workspace
grep -rnE '\bf(32|64)\b' engine/crates/backtest/src                                                    # empty
grep -rnE 'SystemTime|Instant::now|Utc::now|HashMap|HashSet' engine/crates/backtest/src --exclude-dir=bin # empty
```
Network (run + report; not required): `cd engine && cargo run -p makerbook-backtest --bin makerbook-import -- --symbol BTCUSDT --from 2024-01 --to 2024-01 --data-dir ../data` then verify the zip exists and a second run skips it.

## Out of scope
gRPC RunBacktest wiring (07) · storing results (08) · daily dumps, aggTrades/book-level replay · partial fills · ML (11).
