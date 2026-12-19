# Step 08 — Go API: net/http, pgxpool + sqlc, goose, gRPC client, event persistence, WS fan-out, backtest jobs

## Goal
Module github.com/nielwyn/makerbook/api, binary makerbook-api: every C7 route except /api/credentials (step 10), the only Postgres client, consumes engine events idempotently (C4), runs backtest jobs, fans out to browsers over WebSocket.

## Depends on
- Step 07 merged: `cd engine && cargo build -p makerbook-engine` · proto/engine.proto · api/migrations/00001_init.sql
- contracts/C1-vocab.md, C4-events-db.md (all), C7-http-ws.md, C8-env.md; C2-domain.md for JSON field names of Order/Fill/Position/Candle/TopOfBook/Trade/Signal/RiskLimits/BacktestMetrics/EquityPoint and params structs.
- Tools: go ≥1.24, protoc + protoc-gen-go + protoc-gen-go-grpc (~/go/bin), sqlc, goose, docker (test DB, 01 §10).

## Context
Startup (cmd/api/main.go): config.Load → pgxpool (AfterConnect registers pgxdecimal) → goose.Up via stdlib.OpenDBFromPool + embedded FS → bootstrap user (MAKERBOOK_BOOTSTRAP_EMAIL/PASSWORD, bcrypt cost 12, only if users table empty) → mark backtest_runs status running → failed "api restarted" → grpc client (insecure, localhost/compose) → start EventConsumer, MarketManager, BacktestRunner goroutines → http.Server (ReadHeaderTimeout 10 s) → graceful shutdown on SIGINT/SIGTERM (ctx cancel, server.Shutdown 10 s).

EventConsumer (internal/grpcclient):
- Resume point at start: latest (engine_run_id, max seq) from engine_events (by max id); none → ("", 0).
- Loop: StreamEvents(run_id, after_seq). Each event, in one tx: insert engine_events (payload = C7 WS data JSON); apply per kind — order_update → orders upsert with transition rule (C4 rule 5; Go port of can_transition_to in store/status.go); fill → fills insert DO NOTHING; position → positions upsert if newer; strategy_status → strategies.state/state_message/updated_at; halted/resumed/signal/risk_rejected → audit only. Commit, then hub.Broadcast({type: kind, data}).
- FAILED_PRECONDITION → reconcile (C4 rule 4): GetStatus; upsert positions + open orders; DB strategies with state in (starting, running, stopping) that GetStatus doesn't list → state stopped, state_message "engine restarted" (never auto-restart); resume from (status.engine_run_id, status.last_seq).
- Unavailable/other → engine status connected=false, broadcast engine_status, backoff 250 ms ×2 max 10 s, retry. ABORTED "lagged" → resume from last persisted seq.
- EngineStatus is kept in memory (GetStatus every 5 s while connected; on change broadcast engine_status).

Strategy start (POST /api/strategies/{id}/start): state must be stopped|error else 409; engine halted → 409; mode live: the API forwards it and the engine enforces the live gate (FAILED_PRECONDITION → 409 with the engine's message). StrategyIn.mode omitted → MAKERBOOK_MODE. initial_position = positions row or absent. initial_quote_balance = strategies.initial_quote_balance + Σ(sell price·qty) − Σ(buy price·qty) − Σ(fee where fee_asset = quote) over that strategy's fills. Call StartStrategy (5 s deadline); on success state = response state. UNAVAILABLE → 503 engine_unavailable.
Stop: StopStrategy(cancel_open_orders); state from response.
Halt/resume: call engine, insert halt_events with user id, return per C7.
Validation (400 bad_request): name 1..100, kind/interval/mode in C1, symbol ^[A-Z0-9]{5,20}$, decimals parse via decimal.NewFromString and > 0 where C2 says, params JSON validated against the kind's C2 struct (DisallowUnknownFields + the C2 validate() rules ported to Go in httpapi/validate.go), RiskLimits rules, initial_quote_balance > 0. Unique (user_id, name) violation → 409.

MarketManager (internal/grpcclient/market.go): refcounted StreamMarket per (symbol, interval). Refs from WS subscriptions and from running strategies (derived from DB state every 10 s). Forwards top_of_book/trade/candle to hub subscribers; closed candles (closed = true) upserted into candles. Stream error → retry with backoff while refs > 0.

BacktestRunner (internal/jobs): one worker. Poll every 1 s: `UPDATE backtest_runs SET status='running', started_at=now() WHERE id = (SELECT id FROM backtest_runs WHERE status='queued' ORDER BY created_at FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING *`. Call RunBacktest with ctx registered for cancel; progress → update processed/total at most 1/s + broadcast backtest_progress; equity chunks → CopyFrom backtest_equity; fills → insert backtest_fills; result → metrics jsonb, status done, finished_at; gRPC error → failed + error message; ctx canceled → canceled. Broadcast backtest_finished. POST /cancel: queued → canceled directly; running → cancel ctx; finished → 409. Fees default: request omitted → empty string to engine (engine uses its config).

Hub (internal/ws): coder/websocket.Accept with OriginPatterns from MAKERBOOK_CORS_ORIGIN host; auth via ?token (verify JWT before Accept, 401 otherwise). Per conn: send chan 256, writer goroutine (write timeout 5 s), reader handles subscribe_market/unsubscribe_market (validate symbol/interval), ping every 30 s. Full send chan → close conn (StatusPolicyViolation "slow consumer"). On connect send engine_status.

HTTP: ServeMux routes per C7; middleware order: recover → request id (X-Request-ID) → slog logging (method, path, status, duration, request_id; never Authorization, never query on /api/ws, never body) → CORS (single origin, credentials false, Authorization+Content-Type headers) → auth (except login, health; /api/ws does its own). JSON bodies ≤ 1 MiB, DisallowUnknownFields. Pagination per C7. Times: DB timestamptz → ms ints in DTOs. Decimal JSON: shopspring marshals quoted strings (keep decimal.MarshalJSONWithoutQuotes = false).

## Files
- api/go.mod, api/go.sum — new
- api/sqlc.yaml — new (01 §5)
- api/migrations/embed.go — new — `package migrations; //go:embed *.sql; var FS embed.FS`
- api/cmd/api/main.go — new
- api/internal/config/config.go (+_test) — new
- api/internal/enginepb/*.pb.go — new — generated (01 §1), + api/internal/enginepb/gen.go with the `//go:generate protoc …` line
- api/internal/store/queries/{users,strategies,orders,fills,positions,candles,backtests,events,halts}.sql — new
- api/internal/store/db/* — new — sqlc generated
- api/internal/store/{store.go,status.go,convert.go} (+_test) — new — Store wrapping pool + Queries; tx helper; can_transition port; pgtype ↔ ms
- api/internal/auth/{password.go,jwt.go,middleware.go} (+_test) — new
- api/internal/httpapi/{router.go,middleware.go,errors.go,dto.go,validate.go,auth.go,strategies.go,orders.go,positions.go,candles.go,backtests.go,engine.go} (+_test) — new
- api/internal/ws/{hub.go,conn.go} (+_test) — new
- api/internal/grpcclient/{client.go,convert.go,events.go,market.go} (+_test) — new
- api/internal/jobs/backtests.go (+_test) — new
- api/internal/testengine/fake.go — new — in-process fake EngineService (grpc server on 127.0.0.1:0, scriptable events/status/backtests) for tests
Deps: exactly the 01 §5 list (no prometheus yet).

## Interfaces
```go
// config
type Config struct { APIListen, EngineAddr, DatabaseURL, CORSOrigin, LogLevel, LogFormat, DefaultMode string; JWTSecret []byte; BootstrapEmail, BootstrapPassword string }
func Load(getenv func(string) string) (Config, error) // required vars missing / JWT < 32 bytes → error

// store
var ErrNotFound, ErrConflict error
type Store struct{ /* pool *pgxpool.Pool; q *db.Queries */ }
func NewPool(ctx context.Context, url string) (*pgxpool.Pool, error)          // AfterConnect pgxdecimal.Register
func Migrate(ctx context.Context, pool *pgxpool.Pool) error                   // goose.Up with migrations.FS
func New(pool *pgxpool.Pool) *Store
func (s *Store) InTx(ctx context.Context, fn func(q *db.Queries) error) error
func CanTransition(from, to string) bool                                      // C1 table
func (s *Store) ApplyEvent(ctx context.Context, runID string, ev *enginepb.EngineEvent) (kind string, data json.RawMessage, err error) // C4 rule 5, idempotent
func (s *Store) Reconcile(ctx context.Context, st *enginepb.GetStatusResponse) error                                                // C4 rule 4
func (s *Store) ResumePoint(ctx context.Context) (runID string, seq uint64, err error)
func (s *Store) QuoteBalance(ctx context.Context, strategyID uuid.UUID) (decimal.Decimal, error)
// + CRUD used by handlers/jobs (names free, sqlc-backed)

// auth
func HashPassword(pw string) (string, error); func CheckPassword(hash, pw string) bool
func IssueToken(secret []byte, userID uuid.UUID, now time.Time) (token string, expires time.Time, err error) // exp 12 h
func VerifyToken(secret []byte, token string, now time.Time) (uuid.UUID, error)
func Middleware(secret []byte) func(http.Handler) http.Handler; func UserID(ctx context.Context) (uuid.UUID, bool)

// grpcclient
type Engine interface { // implemented by *Client; faked in tests
    StartStrategy(ctx context.Context, r *enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error)
    StopStrategy(ctx context.Context, r *enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error)
    Halt(ctx context.Context, reason string) (*enginepb.HaltResponse, error)
    Resume(ctx context.Context, reason string) error
    GetStatus(ctx context.Context) (*enginepb.GetStatusResponse, error)
    RunBacktest(ctx context.Context, r *enginepb.RunBacktestRequest) (enginepb.EngineService_RunBacktestClient, error)
    StreamMarket(ctx context.Context, symbol string, interval enginepb.Interval) (enginepb.EngineService_StreamMarketClient, error)
    StreamEvents(ctx context.Context, runID string, afterSeq uint64) (enginepb.EngineService_StreamEventsClient, error)
}
func Dial(addr string) (*Client, error)
func RunEventConsumer(ctx context.Context, e Engine, s *store.Store, hub *ws.Hub, status *StatusTracker) // blocks until ctx done
type StatusTracker struct{ /* mutex EngineStatus */ }; func (t *StatusTracker) Get() httpapi.EngineStatus  // (or a shared dto pkg to avoid cycles)
// enum + message converters proto ↔ C1 strings / DTO JSON, all tested

// ws
type Hub struct{}; func NewHub(log *slog.Logger) *Hub
func (h *Hub) Broadcast(msgType string, data any)
func (h *Hub) PublishMarket(symbol, interval, msgType string, data any)
func (h *Hub) Handler(secret []byte, origin string, onSub func(symbol, interval string, add bool)) http.Handler

// jobs
func RunBacktests(ctx context.Context, e grpcclient.Engine, s *store.Store, hub *ws.Hub) // blocks
func (r *Runner) Cancel(runID uuid.UUID) bool

// httpapi
type Deps struct { Store *store.Store; Engine grpcclient.Engine; Hub *ws.Hub; Status *grpcclient.StatusTracker; Jobs *jobs.Runner; Cfg config.Config; Log *slog.Logger }
func NewRouter(d Deps) http.Handler
```
Avoid import cycles: put DTO structs + EngineStatus in package httpapi only if grpcclient doesn't import httpapi; otherwise create api/internal/dto (allowed new package) and list it in the report.

## Tasks
1. go mod init github.com/nielwyn/makerbook/api; generate enginepb (01 §1); embed.go; `go build ./...`.
2. config + tests.
3. sqlc.yaml + queries + `sqlc generate`; store (NewPool, Migrate, InTx, CanTransition, conversions) + tests (CanTransition table; DB tests: migrate on fresh DB, order upsert never regresses status, fill duplicate ignored, position older ignored, ApplyEvent idempotent on replay, QuoteBalance).
4. auth + tests (hash/check, token round-trip, expired, bad signature, middleware 401).
5. ws Hub + tests (httptest server: auth required, broadcast received, subscribe filter, slow consumer disconnected).
6. grpcclient (Client, converters, EventConsumer, MarketManager) + tests against testengine fake: ordered persistence + broadcast; resume after reconnect continues seq; FAILED_PRECONDITION → reconcile marks running strategy stopped "engine restarted"; closed candles stored.
7. jobs + tests (queued → running → done with metrics/equity/fills stored; failed; cancel running and queued).
8. httpapi routes + middleware + tests (httptest + fake engine + test DB): login ok/401; every route's happy path and its 400/404/409/503 cases from C7; pagination next_before_ms; decimals serialized as strings; logging middleware never prints the token (capture slog output).
9. cmd/api/main.go wiring + graceful shutdown.
10. gofmt, vet, full tests.

## Acceptance
```
cd api && go build ./... && go vet ./... && test -z "$(gofmt -l .)"
cd api && sqlc diff                                                    # generated code up to date
cd api && go generate ./internal/enginepb && git diff --exit-code internal/enginepb   # proto code up to date
docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
cd api && go test ./...                                                # DB tests run (not skipped): check `go test -v ./internal/store/... | grep -c SKIP` → 0
cd api && go test -race ./internal/ws/... ./internal/grpcclient/... ./internal/jobs/...
docker stop makerbook-pg
git diff main -- api | grep -nE '\bfloat(32|64)\b'                       # empty
```
E2E smoke (run + report): engine (`cd engine && cargo run --release -p makerbook-engine`) + DB + `MAKERBOOK_DATABASE_URL=… MAKERBOOK_JWT_SECRET=$(head -c 48 /dev/urandom | base64) MAKERBOOK_BOOTSTRAP_EMAIL=admin@example.com MAKERBOOK_BOOTSTRAP_PASSWORD=change-me-now go run ./cmd/api`; then with curl: login → POST a DCA paper strategy BTCUSDT 1m (every_n_candles 1, quote_amount "10") → start → within 3 min GET /api/orders returns ≥1 order and GET /api/health shows engine connected → POST /api/halt → strategy state stopped.

## Out of scope
/api/credentials + key encryption (10) · Prometheus (11) · UI (09) · docker-compose (12) · TLS · multi-user permissions beyond "rows belong to user_id".
