# C4 — Engine events, control semantics, persistence
Binds engine (06, 07, 10) and API (08). Proto = `proto/engine.proto` (C5). Schema = `api/migrations/00001_init.sql` (C6). Both are final; read them directly.

1. Sequence: engine makes `engine_run_id` (UUIDv4) at start. EngineEvent.seq = 1,2,3… no gaps per run. ts_ms = engine wall clock. Backtests emit no EngineEvents.
2. Ordering per order: order_update before any fill. After each fill: fill → order_update (new filled_qty/status) → position.
3. Buffer/resume: engine keeps last MAKERBOOK_EVENT_BUFFER (10000) events. StreamEvents(run_id, after_seq) replays seq>after_seq then live. Different run_id or after_seq evicted → FAILED_PRECONDITION. run_id="" + after_seq=0 = from oldest buffered.
4. Reconcile (API, on FAILED_PRECONDITION): GetStatus → upsert each StrategyRuntime.position + open_orders; DB-open orders missing from GetStatus → log warning only (never invent status); then StreamEvents(new_run_id, last_seq).
   Untracked live orders (approved 2026-12-20): with live enabled and credentials set, the engine runs the BTCUSDT live executor without a strategy and emits order_update/fill events (strategy_id absent) for makerbook (`mb`-prefixed) orders no running strategy owns, so the engine records fills of untracked `mb` orders; the API stores such a fill under its order's strategy_id. A live start sends as owned_client_order_ids the strategy's DB-open orders plus its orders with a fill newer than the stored position; the engine applies a claimed fill to the position only if its ts_ms > the restored position's updated_ms. Halt also cancels untracked `mb` orders open on the testnet (rule 6).
   Restart-safe risk state (approved 2026-12-20): every start sends StartStrategyRequest.day_start_equity and peak_equity, computed by the API from its fills (+ candle closes of the strategy's symbol/interval as marks) in the QuoteBalance + position accounting: equity at the start of the current UTC day and the peak equity over the strategy's history. The engine seeds the risk manager's day baseline and drawdown peak from them unless it still holds an in-process carry for the strategy (same engine run), which wins.
5. Idempotent writes (API):
   - engine_events: ON CONFLICT (engine_run_id, seq) DO NOTHING; payload = the C7 WS `data` object of that event.
   - orders: upsert by client_order_id; apply only if stored.status.can_transition_to(new) or (same status and new.updated_ms >= stored).
     Reopen (approved 2026-12-20): also apply if stored.status is rejected|expired and new.status is new|partially_filled|filled (C1 reopen: the engine's order_update for a written-off order that reappeared). filled/canceled rows never change status.
   - fills: ON CONFLICT (client_order_id, fill_id) DO NOTHING.
   - positions: upsert (strategy_id, symbol) only if new.updated_ms >= stored.
   - other natural keys: candles (symbol, interval, open_time), backtest_equity (run_id, ts), backtest_fills (run_id, seq).
6. Halt: set halted, cancel all open orders, stop all strategies (strategy_status→stopped each), emit one `halted`, return — all within 1 s (unconfirmed cancels still counted). While halted: StartStrategy → FAILED_PRECONDITION; executors reject new orders. Halt when halted = ok no-op.
7. Resume: clear flag, emit `resumed`. Does not restart strategies.
8. Live gate: StartStrategy MODE_LIVE → FAILED_PRECONDITION unless engine has `--live` AND MAKERBOOK_LIVE_ENABLED=true. GetStatus.live_enabled = result.
9. gRPC codes: INVALID_ARGUMENT bad input (unspecified enum, bad decimal, bad params_json, invalid RiskLimits) · NOT_FOUND unknown strategy/run · ALREADY_EXISTS already running · FAILED_PRECONDITION halted / live off / resume lost · UNAVAILABLE exchange down · INTERNAL else. Messages user-safe, no secrets.
10. Proto codegen: Rust in step 07 (tonic-prost-build; SetExchangeCredentialsRequest gets hand-written redacting Debug, never derived). Go in step 08 (01 §1).
11. jsonb (positions.other_fees added by 00002, approved 2026-12-20: {"ASSET":"decimal"}): strategies.params / backtest_runs.params = C2 params struct for kind; risk_limits = RiskLimits; backtest_runs.metrics = BacktestMetrics. Decimals inside are strings.
12. Engine never connects to Postgres; API is the only DB client. Schema changes after step 02 → stop and report. Approved exception 2026-12-20: api/migrations/00002_trend_vol_kind.sql (kind CHECKs + 'trend_vol', positions.other_fees).
