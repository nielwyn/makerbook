# Step 07 — Rust engine binary: tonic gRPC server wiring all crates

## Goal
Package makerbook-engine (binary makerbook-engine): implements every RPC in proto/engine.proto, wiring MarketFeed (03), strategies (04), backtester (05), RiskManager/KillSwitch/PaperExecutor (06) with C4 event semantics (seq, buffer, resume, halt < 1 s, live gate).

## Depends on
- Steps 02–06 merged: `cd engine && cargo test --workspace`
- proto/engine.proto (C5); contracts/C1-vocab.md, C2-domain.md, C3-traits.md, C4-events-db.md (all rules), C8-env.md
- Notes from steps 05/06: PaperExecutor rejects only from PendingNew (first event is New or Rejected); backtest also exposes run_backtest_with_strategy (tests); backtest fill ts = candle open (taker) / close (maker); data in MAKERBOOK_DATA_DIR (repo ./data has BTCUSDT 2024-01).
- Crate APIs: makerbook_market::{BinanceConfig, BinanceMarketData, MarketFeed, MarketFeedHandle}; makerbook_strategy::{build_strategy, Strategy, StrategyContext}; makerbook_backtest::{BacktestRequest, BacktestUpdate, run_backtest, load_1m, default_rules}; makerbook_risk::{RiskManager, RiskInput, KillSwitch}; makerbook_exec::{Executor, ExecEvent, PaperExecutor, SystemClock, Clock}.

## Context
CLI: `makerbook-engine [--live]`. Config from env (C8): ENGINE_LISTEN, LIVE_ENABLED, FEE_MAKER_BPS, FEE_TAKER_BPS, BINANCE_WS_URL, BINANCE_REST_URL, DATA_DIR, EVENT_BUFFER, LOG, LOG_FORMAT. live_enabled = flag && env. Graceful shutdown on SIGINT/SIGTERM: halt (cancel paper orders), stop server.

Runtime model:
- Feeds: one MarketFeed per (symbol, interval), started on first use (StartStrategy or StreamMarket), kept until exit.
- Executors: one PaperExecutor per (symbol, interval), built from that feed's tob/trades. SymbolRules from MarketData::symbol_rules (cached per symbol).
- One tokio task per running strategy owning: Box<dyn Strategy>, RiskManager, Position, quote_balance, order ownership set (client_order_ids it created).
- EventBus: engine_run_id (UUIDv4), next seq (starts 1), ring buffer (VecDeque, cap EVENT_BUFFER), broadcast for live subscribers. publish() is the single place seq is assigned (mutex), so seq is gap-free and buffer order = seq order.

StartStrategy flow: halted → FAILED_PRECONDITION. Already running → ALREADY_EXISTS. Validate (enums, symbol, decimals, params via build_strategy, RiskLimits.validate) → INVALID_ARGUMENT. MODE_LIVE: gate off → FAILED_PRECONDITION; gate on → UNIMPLEMENTED "live executor arrives in step 10". MODE_BACKTEST → INVALID_ARGUMENT. Then: emit strategy_status starting; get feed + executor; warm up: MarketData::klines(symbol, interval, now − (warmup+1)·interval, now, warmup+1) → strategy.on_candle on each (signals discarded); position = initial_position or flat; spawn task; emit strategy_status running; respond RUNNING.

Strategy task loop (select!):
- closed candle: equity = quote_balance + position.qty·close; risk.on_mark → breach → emit strategy_status error (message = breach.reason), cancel this strategy's open orders, exit loop. Else signals = on_candle(ctx); per signal: emit `signal`; risk.check(quote_available = quote_balance − reserved(open own buys), mark = close, ClientOrderId::new_random(), Mode::Paper, candle.close_time_ms) → Ok → executor.submit; Err → emit risk_rejected (reason).
- exec event for an owned order: OrderUpdate → emit order_update; if it follows a Fill of that order, then apply fill to position + quote_balance (buy −(notional+fee), sell +(notional−fee) when fee_asset = quote), strategy.on_fill, emit position. Fill → emit fill (C4 rule 2 order: fill, order_update, position).
- stop request (StopStrategy / Halt): optional cancel own open orders; emit strategy_status stopping then stopped; exit.

Halt: KillSwitch.halt(); concurrently cancel_all on every executor and stop every strategy task; await with 900 ms timeout; emit one `halted` {reason, canceled_orders}; return counts. Idempotent.
Resume: KillSwitch.resume(); emit `resumed`; strategies stay stopped.
StreamEvents: per C4 rule 3 (validate run_id/after_seq against buffer under the EventBus lock, then replay + live; subscriber lagging the broadcast → end stream with ABORTED "lagged"; client resumes from its last seq).
StreamMarket: feed for (symbol, interval); forward TopOfBook throttled to ≤10/s (latest wins), every Trade, every closed Candle.
RunBacktest: validate; load_1m(DATA_DIR) → MissingData → FAILED_PRECONDITION with the path; rules = symbol_rules via REST, fallback default_rules on error; run_backtest in spawn_blocking; forward updates over an mpsc (bounded 1024); client disconnect sets the cancel flag; finish with BacktestMetrics result message. Fees/slippage from request (empty string → engine config fees, slippage 0).
GetStatus: run id, last_seq, halted, live_enabled, version = CARGO_PKG_VERSION, started_ms, strategies (kind, symbol, mode, state, position, own open orders).
SetExchangeCredentials: exchange must be "binance", testnet must be true → else INVALID_ARGUMENT; store in an in-memory `Credentials` (manual Debug "***"); log only "credentials updated". Used by step 10.
Errors map per C4 rule 9; status messages never include secrets.
Proto codegen: build.rs with tonic-prost-build on ../../../proto/engine.proto (path relative to the package). SetExchangeCredentialsRequest must not have a derived Debug: use the builder's skip_debug for "makerbook.engine.v1.SetExchangeCredentialsRequest" (check `cargo doc`/source of tonic-prost-build for the exact method) and impl Debug by hand printing "***".

## Files
- engine/Cargo.toml — modify — member "bin/engine" + workspace deps (tonic, tonic-prost, tonic-prost-build, prost, tokio full, tokio-stream, tracing-subscriber, anyhow, uuid)
- engine/bin/engine/Cargo.toml — new — package makerbook-engine, [[bin]] name makerbook-engine path src/main.rs, lib path src/lib.rs
- engine/bin/engine/build.rs — new
- engine/bin/engine/src/{main,lib,config,convert,events,runtime,server,backtest_svc,credentials}.rs — new
- engine/bin/engine/tests/grpc.rs — new — in-process server on 127.0.0.1:0 + tonic client + FakeMarketData (scripted tob/trades/1m candles, klines for warmup, symbol_rules)
Deps: all workspace crates above + tonic, tonic-prost, prost, tokio [full], tokio-stream, futures-util, async-trait, uuid, rust_decimal, serde_json, thiserror, tracing, tracing-subscriber, anyhow; build: tonic-prost-build. Dev: tempfile, rust_decimal_macros.

## Interfaces
```rust
// lib.rs — testable core; main.rs only parses CLI/env, sets up tracing, calls serve
pub mod pb { tonic::include_proto!("makerbook.engine.v1"); }
#[derive(Clone)] pub struct EngineConfig { pub listen: std::net::SocketAddr, pub live_enabled: bool, pub fees: FeeSchedule, pub data_dir: std::path::PathBuf, pub event_buffer: usize }
impl EngineConfig { pub fn from_env(live_flag: bool) -> anyhow::Result<Self>; }
pub struct Engine; // Arc inner: config, md, EventBus, KillSwitch, feeds, executors, strategies, credentials
impl Engine {
    pub fn new(config: EngineConfig, md: std::sync::Arc<dyn MarketData>, clock: std::sync::Arc<dyn Clock>) -> std::sync::Arc<Self>;
    pub fn service(self: &std::sync::Arc<Self>) -> pb::engine_service_server::EngineServiceServer<EngineGrpc>;
    pub async fn halt(&self, reason: &str) -> (u32, u32); // (canceled_orders, stopped_strategies)
}
pub struct EngineGrpc; // impl pb::engine_service_server::EngineService
pub async fn serve(engine: std::sync::Arc<Engine>, listen: std::net::SocketAddr, shutdown: impl std::future::Future<Output = ()>) -> anyhow::Result<()>;

// events.rs
pub struct EventBus;
impl EventBus {
    pub fn new(capacity: usize) -> Self;
    pub fn run_id(&self) -> &str;
    pub fn publish(&self, ts_ms: TsMs, payload: EventPayload) -> u64;          // returns seq
    pub fn last_seq(&self) -> u64;
    /// Ok((replay, live)) or Err(FailedPrecondition) per C4 rule 3.
    pub fn subscribe_from(&self, run_id: &str, after_seq: u64) -> Result<(Vec<EngineEvent>, tokio::sync::broadcast::Receiver<EngineEvent>), tonic::Status>;
}

// convert.rs — pure, every direction tested (round-trip domain → proto → domain)
pub fn order_to_pb(o: &Order) -> pb::Order;   pub fn fill_to_pb(f: &Fill) -> pb::Fill;
pub fn position_to_pb(p: &Position) -> pb::Position;   pub fn position_from_pb(p: &pb::Position) -> Result<Position, tonic::Status>;
pub fn candle_to_pb(c: &Candle) -> pb::Candle;   pub fn trade_to_pb(t: &Trade) -> pb::Trade;   pub fn tob_to_pb(t: &TopOfBook) -> pb::TopOfBook;
pub fn signal_to_pb(s: &Signal) -> pb::Signal;
pub fn risk_limits_from_pb(r: &pb::RiskLimits) -> Result<RiskLimits, tonic::Status>;
pub fn metrics_to_pb(m: &BacktestMetrics) -> pb::BacktestMetrics;
pub fn event_to_pb(run_id: &str, e: &EngineEvent) -> pb::EngineEvent;
pub fn decimal_from_pb(field: &str, s: &str) -> Result<Decimal, tonic::Status>; // INVALID_ARGUMENT naming the field
// + enum maps for Side, Mode, OrderType, TimeInForce, OrderStatus, Liquidity, Interval, StrategyKind, StrategyState, Urgency (unspecified → INVALID_ARGUMENT)
```

## Tasks
1. Package skeleton, build.rs codegen, `cargo check -p makerbook-engine`.
2. convert.rs + tests (all enums both ways incl. unspecified rejection; decimals as strings; round-trips).
3. config.rs + tests (defaults, live gate = flag && env, bad decimal fee → error).
4. events.rs + tests (seq gap-free under concurrent publish; replay after_seq; evicted → FAILED_PRECONDITION; wrong run_id; empty run_id + 0 = oldest).
5. runtime.rs (feeds, executors, strategy task) + server.rs + credentials.rs.
6. backtest_svc.rs.
7. tests/grpc.rs with FakeMarketData, covering: StartStrategy DCA paper → events strategy_status starting/running, signal, order_update, fill, order_update, position in that order with gap-free seq; StartStrategy twice → ALREADY_EXISTS; MODE_LIVE without gate → FAILED_PRECONDITION; Halt with 50 open orders completes < 1 s, emits halted, later StartStrategy → FAILED_PRECONDITION, Resume → resumed; StreamEvents resume from seq N replays N+1…; GetStatus lists running strategy + position; RunBacktest on a tempdir with a generated zip → progress… then result, MissingData → FAILED_PRECONDITION; SetExchangeCredentials testnet=false → INVALID_ARGUMENT and Debug of the request prints no key.
8. main.rs (clap-free: parse std::env::args for --live/--help), tracing setup, signal handling.
9. fmt, clippy, docs.

## Acceptance
```
cd engine && cargo fmt --check
cd engine && cargo clippy --workspace --all-targets -- -D warnings
cd engine && cargo test -p makerbook-engine
cd engine && cargo test --workspace
cd engine && cargo build --release -p makerbook-engine
cd engine && ./target/release/makerbook-engine --help        # exit 0, lists --live
grep -rnE '\bf(32|64)\b' engine/bin/engine/src                                       # empty, or only latency/metrics with comment
grep -rnE 'api_key|api_secret' engine/bin/engine/src | grep -iE 'info!|debug!|warn!|error!|trace!|println'   # empty
```
Network smoke (run + report; not required): start `MAKERBOOK_LOG=info ./target/release/makerbook-engine` and confirm it listens on 127.0.0.1:50051 and logs no errors for 10 s, then Ctrl-C exits 0.

## Out of scope
LiveExecutor/testnet trading/reconciliation (10) · Prometheus metrics (11) · DB persistence (08) · TLS/auth on gRPC (engine listens on localhost/compose network only) · clap or other CLI crates.
