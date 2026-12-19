# Step 08b — Go API services: gRPC client + event consumer, market streams, WS hub, backtest jobs, HTTP routes, main

## Goal
Binary makerbook-api serving every C7 route except /api/credentials (10b): consumes engine events via 08a's Store, fans out to browsers, runs backtest jobs, forwards control calls to the engine.

## Depends on
- Step 08a merged: `cd api && go build ./... && go test ./internal/store/... ./internal/auth/...` (with test DB)
- contracts/C1-vocab.md, C4-events-db.md (rules 3, 4, 6, 7, 9), C7-http-ws.md (all), C8-env.md
- Existing packages: api/internal/{config, store, auth, enginepb}. Read their exported APIs (go doc) before starting; use them, don't duplicate.

## Context
Notes from 08a (run `go doc ./internal/store` for full signatures): ApplyEvent(ctx, runID, ev) → (kind, data, applied, err); Reconcile; ResumePoint; QuoteBalance; GetPosition (ErrNotFound → no initial_position); ListOrders/ListFills/ListBacktests return (items, next *int64, err); ClaimQueuedBacktest (ErrNotFound = none); CancelQueued returns ErrConflict + current run when not queued (then cancel via Runner if running); FinishBacktest; InsertEquity/InsertBacktestFills take enginepb types; converters *FromProto produce C2 DTOs; auth.WithUserID for WS token auth; every DB call gets a 10 s default timeout.
Bad-event policy: if ApplyEvent fails for a non-DB reason (conversion error: bad decimal/uuid/unspecified enum), log error with run/seq/kind, count it, and advance past that seq (never stall the stream). DB errors (connection, timeout) → retry the same event with backoff.
Startup (cmd/api/main.go): config.Load(os.Getenv) → store.NewPool → store.Migrate → EnsureBootstrapUser (if both env set) → FailRunningOnStartup ("api restarted") → grpcclient.Dial(EngineAddr) (insecure) → goroutines: RunEventConsumer, MarketManager, StatusPoller, backtest Runner → http.Server{ReadHeaderTimeout 10 s} → SIGINT/SIGTERM: cancel ctx, Shutdown(10 s).

EventConsumer: (run, seq) = Store.ResumePoint. Loop StreamEvents(run, seq): each event → Store.ApplyEvent → if applied: hub.Broadcast(kind, data); seq = ev.seq, run = ev.engine_run_id. Errors: FAILED_PRECONDITION → GetStatus → Store.Reconcile → (run, seq) = (status.engine_run_id, status.last_seq) → hub.Broadcast("engine_status"); ABORTED → resume from last applied; UNAVAILABLE/other → status connected=false + broadcast, backoff 250 ms ×2 max 10 s.
StatusTracker: GetStatus every 5 s (2 s deadline); EngineStatus{connected, engine_run_id, halted, live_enabled, version, started_ms}; change → broadcast engine_status.
MarketManager: refcounted StreamMarket per (symbol, interval); refs from WS subscribers + running strategies (DB, refreshed every 10 s). Frames → hub.PublishMarket; closed candles → Store.UpsertCandle. Stream error → backoff retry while refs > 0; refs 0 → cancel.
Backtest Runner: one worker; every 1 s Store.ClaimQueuedBacktest → RunBacktest(ctx registered by run id) → progress: UpdateBacktestProgress ≤ 1/s + broadcast backtest_progress; equity chunks → InsertEquity; fills → InsertBacktestFills; result → FinishBacktest(done, metrics); grpc error → failed + message; ctx canceled → canceled; broadcast backtest_finished. Cancel(runID): queued → CancelQueued; running → cancel ctx; else false.
Handlers (all JSON per C7; body ≤ 1 MiB, DisallowUnknownFields; validation → 400 bad_request):
- login: UserByEmail + CheckPassword → IssueToken; same 401 message for unknown user / wrong password.
- strategies CRUD: validate name 1..100, C1 enums, symbol regex, decimals > 0 where C2 requires, params JSON against the kind's C2 struct + its validate() rules (port to httpapi/validate.go), RiskLimits rules, initial_quote_balance > 0; mode omitted → cfg.DefaultMode. PUT/DELETE 409 unless stopped.
- start: state stopped|error else 409; status.halted → 409; StartStrategy{params_json, risk_limits, initial_quote_balance = Store.QuoteBalance, initial_position = positions row if any} (5 s); FAILED_PRECONDITION/ALREADY_EXISTS → 409 with engine message; UNAVAILABLE → 503 engine_unavailable; success → SetStrategyState(response state).
- stop: StopStrategy(cancel_open_orders) → state.
- halt/resume: engine call + InsertHaltEvent(user) → C7 responses.
- lists: pagination per C7.
- backtests: create (BacktestIn validated; status queued; 202), get/list/equity/fills, cancel (409 if finished).
- health (no auth): {status:"ok", engine: StatusTracker.Get()}; status (auth).
WS hub (coder/websocket): verify ?token before Accept (401); OriginPatterns = host of CORS origin; per conn send chan 256 + writer goroutine (5 s write timeout); reader handles subscribe_market/unsubscribe_market (validated) → MarketManager refs; ping 30 s; full chan → close StatusPolicyViolation "slow consumer"; on connect send engine_status.
Middleware order: recover → request id (X-Request-ID) → slog access log (method, route pattern, status, duration_ms, request_id; never Authorization, query of /api/ws, or bodies) → CORS (single origin; Authorization, Content-Type) → auth (except login, health, ws).

## Files
- api/cmd/api/main.go — new
- api/internal/grpcclient/{client.go, events.go, status.go, market.go, convert.go} (+_test) — new
- api/internal/ws/{hub.go, conn.go} (+_test) — new
- api/internal/jobs/backtests.go (+_test) — new
- api/internal/httpapi/{router.go, middleware.go, errors.go, dto.go, validate.go, auth.go, strategies.go, orders.go, positions.go, candles.go, backtests.go, engine.go} (+_test) — new
- api/internal/dto/dto.go — new (only if needed to avoid import cycles: EngineStatus + shared DTOs)
- api/internal/testengine/fake.go — new — in-process fake EngineService on 127.0.0.1:0 (scriptable events, status, StartStrategy results, backtest streams)
- api/internal/store/* — modify only to add missing query methods (+ sqlc regen); never change existing behaviour
Deps: 01 §5 list (coder/websocket new here).

## Interfaces
```go
// grpcclient
type Engine interface {
    StartStrategy(ctx context.Context, r *enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error)
    StopStrategy(ctx context.Context, r *enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error)
    Halt(ctx context.Context, reason string) (*enginepb.HaltResponse, error)
    Resume(ctx context.Context, reason string) error
    GetStatus(ctx context.Context) (*enginepb.GetStatusResponse, error)
    RunBacktest(ctx context.Context, r *enginepb.RunBacktestRequest) (enginepb.EngineService_RunBacktestClient, error)
    StreamMarket(ctx context.Context, symbol string, interval enginepb.Interval) (enginepb.EngineService_StreamMarketClient, error)
    StreamEvents(ctx context.Context, runID string, afterSeq uint64) (enginepb.EngineService_StreamEventsClient, error)
    SetExchangeCredentials(ctx context.Context, r *enginepb.SetExchangeCredentialsRequest) error
}
func Dial(addr string) (*Client, error) // *Client implements Engine
type StatusTracker struct{}; func NewStatusTracker() *StatusTracker; func (t *StatusTracker) Get() dto.EngineStatus
func RunStatusPoller(ctx context.Context, e Engine, t *StatusTracker, hub *ws.Hub)
func RunEventConsumer(ctx context.Context, e Engine, s *store.Store, hub *ws.Hub, t *StatusTracker)
type MarketManager struct{}; func NewMarketManager(e Engine, s *store.Store, hub *ws.Hub) *MarketManager
func (m *MarketManager) Run(ctx context.Context); func (m *MarketManager) Ref(symbol, interval string, delta int)
// ws
type Hub struct{}; func NewHub(log *slog.Logger) *Hub
func (h *Hub) Broadcast(msgType string, data any); func (h *Hub) PublishMarket(symbol, interval, msgType string, data any)
func (h *Hub) Handler(secret []byte, origin string, status func() any, onSub func(symbol, interval string, delta int)) http.Handler
// jobs
type Runner struct{}; func NewRunner(e grpcclient.Engine, s *store.Store, hub *ws.Hub) *Runner
func (r *Runner) Run(ctx context.Context); func (r *Runner) Cancel(ctx context.Context, runID uuid.UUID) (bool, error)
// httpapi
type Deps struct { Store *store.Store; Engine grpcclient.Engine; Hub *ws.Hub; Status *grpcclient.StatusTracker; Markets *grpcclient.MarketManager; Jobs *jobs.Runner; Cfg config.Config; Log *slog.Logger }
func NewRouter(d Deps) http.Handler
```

## Tasks
1. testengine fake + grpcclient Client/convert + tests.
2. ws Hub + tests (httptest: no/invalid token 401; broadcast delivered; market subscription filter; slow consumer closed; engine_status on connect).
3. EventConsumer + StatusTracker + tests vs fake (ordered persistence + broadcast; reconnect resumes after last seq; replayed duplicates not re-broadcast; FAILED_PRECONDITION → reconcile marks running strategy stopped "engine restarted"; disconnected status broadcast).
4. MarketManager + tests (refcount start/stop; closed candle stored; open candle not stored).
5. jobs Runner + tests (queued → running → done with metrics/equity/fills; failed; cancel queued and running).
6. httpapi middleware + handlers + tests (httptest + fake engine + test DB): every C7 route happy path and its listed 400/401/404/409/503 cases; pagination next_before_ms; decimals as JSON strings; access log never contains the token or Authorization (capture slog).
7. cmd/api/main.go + graceful shutdown.
8. gofmt, vet, tests (incl. -race).

## Acceptance
```
cd api && go build ./... && go vet ./... && test -z "$(gofmt -l .)"
cd api && sqlc diff
docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
cd api && go test ./...
cd api && go test -race ./internal/ws/... ./internal/grpcclient/... ./internal/jobs/... ./internal/httpapi/...
docker stop makerbook-pg
git diff main -- api | grep -nE '\bfloat(32|64)\b'                         # empty
```
E2E smoke (run + report): DB + engine (`cd engine && cargo run --release -p makerbook-engine`) + `cd api && MAKERBOOK_DATABASE_URL=… MAKERBOOK_JWT_SECRET=$(head -c 48 /dev/urandom | base64) MAKERBOOK_BOOTSTRAP_EMAIL=admin@example.com MAKERBOOK_BOOTSTRAP_PASSWORD=change-me-now go run ./cmd/api`; curl: login → create DCA paper BTCUSDT 1m (every_n_candles 1, quote_amount "10", limit_offset_bps "5") → start → within 3 min GET /api/orders has ≥1 order, GET /api/health engine.connected true → POST /api/halt → strategy state stopped.

## Out of scope
/api/credentials + encryption (10b) · Prometheus (11) · UI (09) · compose (12) · TLS.
