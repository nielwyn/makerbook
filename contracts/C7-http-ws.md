# C7 — HTTP + WebSocket API (impl step 08, used by step 09)
General
- Base /api. JSON. snake_case fields; decimals = strings; times = `*_ms` ints; enums = C1 strings.
- Auth: `Authorization: Bearer <JWT>` HS256 (MAKERBOOK_JWT_SECRET), claims sub=user id, exp=12h. All routes except POST /api/auth/login, GET /api/health.
- Error: HTTP status + `{"error":{"code","message"}}`. codes: bad_request 400, unauthorized 401, forbidden 403, not_found 404, conflict 409, engine_unavailable 503, internal 500.
- Paginated lists: `?limit` (default 100, max 500) `&cursor` (opaque string from the previous page), newest first, ordered by (list's time field DESC, primary key DESC) → `{"items":[...],"next_cursor":string|null}`. next_cursor is non-null only when the page is full. The cursor encodes (time_ms, primary key) of the last item; the next page holds rows strictly after it in that order, so rows sharing a millisecond are never skipped or repeated. Invalid cursor → 400 bad_request. Clients must treat it as opaque. Unpaginated → `{"items":[...]}`.

DTOs (Position includes other_fees {asset: decimal string}, approved 2026-12-20): Order, Fill, Position, Candle, TopOfBook, Trade, Signal, RiskLimits, BacktestMetrics, EquityPoint = serde JSON of C2 types exactly. Plus:
```
Strategy     {id,name,kind,symbol,interval,mode,params,risk_limits,initial_quote_balance,state,state_message|null,created_ms,updated_ms}
StrategyIn   {name,kind,symbol,interval,mode,params,risk_limits,initial_quote_balance}
BacktestRun  {id,kind,symbol,interval,params,risk_limits,start_ms,end_ms,initial_quote,fee_maker_bps,fee_taker_bps,slippage_bps,status,processed_candles,total_candles,metrics|null,error|null,created_ms,started_ms|null,finished_ms|null}
BacktestIn   {kind,symbol,interval,params,risk_limits,start_ms,end_ms,initial_quote,fee_maker_bps?,fee_taker_bps?,slippage_bps?}  // fees default to engine config
EngineStatus {connected,engine_run_id|null,halted,live_enabled,version|null,started_ms|null}
Credential   {id,exchange,label,testnet,created_ms}   // keys never returned
CredentialIn {exchange,label,api_key,api_secret}       // testnet always true
```
Routes (method path: body → response; notes)
- POST /api/auth/login: {email,password} → {token,expires_ms}; 401 same msg for unknown user/wrong pw
- GET /api/health: → {status:"ok",engine:EngineStatus,venue:"testnet"|"mainnet",mainnet_cap_quote?:decimal string}; no auth (venue added 2026-12-20 for the UI real-money banner, approved mainnet scope; mainnet_cap_quote only on mainnet = the real at-risk cap in USDT from MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE, default 25) (approved 2026-12-20, mainnet support)
- GET /api/status: → EngineStatus
- GET /api/strategies: → {items:[Strategy]}
- POST /api/strategies: StrategyIn → Strategy 201; 400 on invalid params/risk
- GET /api/strategies/{id}: → Strategy
- PUT /api/strategies/{id}: StrategyIn → Strategy; 409 unless stopped
- DELETE /api/strategies/{id}: → 204; 409 unless stopped
- POST /api/strategies/{id}/start: → Strategy; 409 halted/running; 503 engine down
- POST /api/strategies/{id}/stop: {cancel_open_orders} → Strategy
- GET /api/orders ?strategy_id&status&limit&cursor: paginated Order (created_ms, client_order_id)
- GET /api/fills ?strategy_id&limit&cursor: paginated Fill (ts_ms, fills.id row id)
- GET /api/positions: → {items:[Position]}
- GET /api/candles ?symbol&interval&start_ms&end_ms: → {items:[Candle]} oldest first, max 1000
- POST /api/backtests: BacktestIn → BacktestRun 202 (queued)
- GET /api/backtests ?limit&cursor: paginated BacktestRun (created_ms, id)
- GET /api/backtests/{id}: → BacktestRun
- GET /api/backtests/{id}/equity: → {items:[EquityPoint]} oldest first
- GET /api/backtests/{id}/fills: → {items:[Fill]} oldest first
- POST /api/backtests/{id}/cancel: → BacktestRun; 409 if finished
- POST /api/halt: {reason} → {canceled_orders,stopped_strategies}; writes halt_events
- POST /api/resume: {reason} → EngineStatus; writes halt_events
- GET /api/credentials → {items:[Credential]} · POST /api/credentials CredentialIn → Credential 201 (body never logged) · DELETE /api/credentials/{id} → 204  (step 10)
- GET /api/ws?token=<jwt>: WS upgrade; token never logged

WS frames: JSON text `{"type","data"}`
- s→c: each C1 event kind (order_update, fill, position, strategy_status, signal, risk_rejected, halted, resumed); data = that EventPayload variant's C2 serde data
- s→c: top_of_book|trade|candle → TopOfBook|Trade|Candle (subscribed markets only)
- s→c: backtest_progress {run_id,processed_candles,total_candles}; backtest_finished {run_id,status}
- s→c: engine_status EngineStatus (on connect + every change)
- c→s: subscribe_market | unsubscribe_market {symbol,interval}
Engine events → all authenticated conns. Slow client (send buffer full) → disconnect; UI reconnects + refetches.
