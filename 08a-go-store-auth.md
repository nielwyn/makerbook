# Step 08a — Go API foundation: module, proto codegen, config, pgxpool + sqlc store, migrations, auth

## Goal
Module github.com/nielwyn/makerbook/api with generated enginepb, embedded goose migrations, config, the Store (only Postgres client; all queries incl. idempotent engine-event persistence per C4) and auth (bcrypt + JWT). No HTTP server, no gRPC runtime yet (step 08b).

## Depends on
- Step 07 merged: `cd engine && cargo build -p makerbook-engine` · proto/engine.proto · api/migrations/00001_init.sql
- contracts/C1-vocab.md, C4-events-db.md (rules 4, 5, 11, 12), C7-http-ws.md (DTO field names, auth), C8-env.md; C2-domain.md for JSON field names (Order, Fill, Position, Candle, Signal, RiskLimits, BacktestMetrics, EquityPoint, params structs)
- Tools: go ≥1.24, protoc + protoc-gen-go + protoc-gen-go-grpc (~/go/bin), sqlc, goose, docker (test DB, 01 §10).

## Context
- Event persistence (Store.ApplyEvent, one tx per event): insert engine_events (payload = C7 WS `data` JSON for that kind: the C2 serde shape of the payload — snake_case, decimals strings, C1 enum strings) ON CONFLICT DO NOTHING; if the event row already existed → return without applying (replay is a no-op). Then by kind: order_update → orders upsert applying only if CanTransition(stored, new) or (same status && new.updated_ms ≥ stored); fill → fills insert DO NOTHING; position → positions upsert only if newer; strategy_status → strategies.state/state_message/updated_at; others → audit only. Returns (kind, data) for broadcasting.
- Reconcile(GetStatusResponse): upsert each runtime position + open orders (same rules); DB strategies in (starting, running, stopping) absent from status → stopped, state_message "engine restarted". Open DB orders missing from status → log warn only.
- ResumePoint: (engine_run_id, seq) of the engine_events row with max id; none → ("", 0).
- QuoteBalance(strategy) = initial_quote_balance + Σ sell price·qty − Σ buy price·qty − Σ fee where fee_asset = strategy symbol's quote (from fills).
- Conversions: proto enums ↔ C1 strings (prefix rule, C1); proto decimal strings → decimal.Decimal (invalid → error); ms ↔ pgtype.Timestamptz.
- Auth: bcrypt cost 12; JWT HS256 claims sub (user uuid), exp = now + 12 h, iat; reject alg ≠ HS256. Middleware: `Authorization: Bearer` → user id in ctx; failure → 401 C7 error body (code unauthorized).
- Bootstrap: Store.EnsureBootstrapUser(email, password) creates the user only if the users table is empty.

## Files
- api/go.mod, api/go.sum — new (go 1.24; module github.com/nielwyn/makerbook/api)
- api/internal/enginepb/{engine.pb.go, engine_grpc.pb.go, gen.go} — new (gen.go holds the `//go:generate protoc …` line from 01 §1, paths relative to api/internal/enginepb)
- api/migrations/embed.go — new — `package migrations` + `//go:embed *.sql` + `var FS embed.FS`
- api/sqlc.yaml — new (01 §5)
- api/internal/config/config.go (+_test) — new
- api/internal/store/queries/{users,strategies,orders,fills,positions,candles,backtests,events,halts}.sql — new
- api/internal/store/db/* — new — sqlc generated
- api/internal/store/{store.go, status.go, convert.go, events.go, strategies.go, orders.go, backtests.go, candles.go, users.go} (+_test) — new
- api/internal/auth/{password.go, jwt.go, middleware.go} (+_test) — new
Deps (01 §5): pgx/v5 (pgxpool, pgtype, stdlib), pgx-shopspring-decimal, shopspring/decimal, goose/v3, google/uuid, grpc + protobuf (generated code), golang-jwt/jwt/v5, x/crypto/bcrypt.

## Interfaces
```go
// config
type Config struct { APIListen, EngineAddr, DatabaseURL, CORSOrigin, LogLevel, LogFormat, DefaultMode string; JWTSecret []byte; BootstrapEmail, BootstrapPassword string }
func Load(getenv func(string) string) (Config, error) // C8 defaults; DATABASE_URL + JWT_SECRET required; JWT < 32 bytes → error; DefaultMode ∈ {paper, live}

// store
var ErrNotFound, ErrConflict error
func NewPool(ctx context.Context, url string) (*pgxpool.Pool, error) // AfterConnect: pgxdecimal.Register
func Migrate(ctx context.Context, pool *pgxpool.Pool) error          // goose.SetBaseFS(migrations.FS); goose.Up via stdlib.OpenDBFromPool
type Store struct{ /* pool, *db.Queries */ }
func New(pool *pgxpool.Pool) *Store
func (s *Store) InTx(ctx context.Context, fn func(q *db.Queries) error) error
func CanTransition(from, to string) bool
func EnumString(v protoreflect.Enum) string                          // C1 prefix rule; UNSPECIFIED → ""
func (s *Store) ApplyEvent(ctx context.Context, runID string, ev *enginepb.EngineEvent) (kind string, data json.RawMessage, applied bool, err error)
func (s *Store) Reconcile(ctx context.Context, st *enginepb.GetStatusResponse) error
func (s *Store) ResumePoint(ctx context.Context) (runID string, seq uint64, err error)
func (s *Store) QuoteBalance(ctx context.Context, strategyID uuid.UUID) (decimal.Decimal, error)
func (s *Store) EnsureBootstrapUser(ctx context.Context, email, password string) error
// Typed CRUD used by 08b (Go structs mirror C7 DTOs; times as int64 ms):
// users: UserByEmail · strategies: List/Get/Create/Update/Delete(user, …) with ErrNotFound/ErrConflict (unique name, not stopped) · SetStrategyState
// orders: ListOrders(user, strategyID?, status?, limit, beforeMs) · fills: ListFills(...) · positions: ListPositions(user)
// candles: UpsertCandle, ListCandles(symbol, interval, startMs, endMs, max 1000)
// backtests: CreateBacktest, GetBacktest, ListBacktests, ClaimQueuedBacktest (FOR UPDATE SKIP LOCKED), UpdateBacktestProgress, InsertEquity (CopyFrom), InsertBacktestFills, FinishBacktest(status, metrics?, error?), CancelQueued, FailRunningOnStartup, ListEquity, ListBacktestFills
// halts: InsertHaltEvent(action, reason, userID)
// Exact method names are yours; document them in the report for 08b.

// auth
func HashPassword(pw string) (string, error); func CheckPassword(hash, pw string) bool
func IssueToken(secret []byte, userID uuid.UUID, now time.Time) (token string, expires time.Time, err error)
func VerifyToken(secret []byte, token string, now time.Time) (uuid.UUID, error)
func Middleware(secret []byte) func(http.Handler) http.Handler
func UserID(ctx context.Context) (uuid.UUID, bool)
```

## Tasks
1. go mod init; generate enginepb; embed.go; `go build ./...`.
2. config + tests.
3. sqlc.yaml + queries + `sqlc generate`; NewPool, Migrate, InTx, conversions, CanTransition, EnumString + tests.
4. Store event methods + DB tests: migrate on fresh DB; order upsert never regresses status (filled then new → stays filled); same-status older updated_ms ignored; duplicate fill ignored; older position ignored; ApplyEvent replay of the same (run, seq) → applied=false and no changes; strategy_status updates state; payload JSON uses snake_case + decimal strings + C1 enums.
5. Reconcile + ResumePoint + QuoteBalance + EnsureBootstrapUser + tests.
6. CRUD methods + tests (pagination by before_ms newest first; ErrNotFound; unique-name ErrConflict; ClaimQueuedBacktest claims each run once under two concurrent callers; InsertEquity CopyFrom).
7. auth + tests (hash/check, round-trip, expired, wrong secret, alg none rejected, middleware 401 body).
8. gofmt, vet, full tests.

## Acceptance
```
cd api && go build ./... && go vet ./... && test -z "$(gofmt -l .)"
cd api && sqlc diff
cd api && go generate ./internal/enginepb && git diff --exit-code internal/enginepb
docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
cd api && go test ./...
cd api && go test -v ./internal/store/... 2>&1 | grep -c -- '--- SKIP'     # 0
cd api && go test -race ./internal/store/...
docker stop makerbook-pg
git diff main -- api | grep -nE '\bfloat(32|64)\b'                         # empty
```

## Out of scope
HTTP routes/middleware chain, gRPC client, event consumer loop, WS hub, backtest runner, cmd/api/main.go (08b) · credentials (10b) · metrics (11).
