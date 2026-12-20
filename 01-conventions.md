# 01 — Conventions (all steps). Contracts override this file; this file overrides step files.

## §1 Toolchains, codegen
- Rust stable ≥1.88 (installed 1.100), edition 2021, via engine/rust-toolchain.toml. Go ≥1.24. Node ≥22. PostgreSQL ≥16 (dev image postgres:17). protoc ≥25. goose v3. sqlc ≥1.25.
- Rust proto code: generated at build by engine/bin/engine/build.rs (step 07), not committed.
- Go proto code: api/internal/enginepb/, committed. Proto has no go_package; generate:
  `protoc --proto_path=proto --go_out=api/internal/enginepb --go_opt=paths=source_relative --go_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb --go-grpc_out=api/internal/enginepb --go-grpc_opt=paths=source_relative --go-grpc_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb engine.proto`
- sqlc output: api/internal/store/db/, committed.

## §2 Money (prices, qty, fees, bps, P&L, balances)
- Rust rust_decimal::Decimal (Price/Qty aliases) · Postgres NUMERIC(38,18) · proto string · JSON string · Go shopspring decimal.Decimal · TS string (display only, no arithmetic).
- Never f32/f64/float32/float64/number/double for money, incl. intermediates and tests. Floats allowed only for non-money (latency, Prometheus, chart pixels, ML features) with a one-line comment.
- Fees in bps as Decimal (7.5 ok), from config or backtest request.
- Rounding only via SymbolRules: buy price floor to tick, sell ceil, qty floor to step.
- Parse with Decimal::from_str_exact / decimal.NewFromString; invalid → error, never zero.
- rust_decimal feature "serde" only (never serde-float / serde-arbitrary-precision).
- pgx: register github.com/jackc/pgx-shopspring-decimal on each pooled conn (§5).

## §3 Time, IDs, determinism
- UTC. Rust/proto/JSON: i64 ms since epoch, field names end `_ms`. Postgres TIMESTAMPTZ; Go converts at store boundary.
- Candle open_time_ms = interval start aligned in UTC.
- Strategy/indicator/risk/backtest code never reads the clock or randomness; time comes from events. Only adapters (market, exec, server) read the clock. Backtests use ClientOrderId::deterministic.
- Reproducible output: iterate BTreeMap/Vec, never HashMap/HashSet.
- UUIDs for strategies, runs, users, credentials (DB gen_random_uuid() or Go uuid.New()). client_order_id ^[A-Za-z0-9_-]{1,36}$. Symbols uppercase no separator (BTCUSDT).

## §4 Rust
- engine/Cargo.toml virtual workspace, resolver 2. Every external dep declared once in [workspace.dependencies]; crates use `{ workspace = true }`. A step adds its own member + any new workspace deps.
- Package names per 00; lib names makerbook_<x>.
- Crate roots: `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]`.
- Errors: thiserror, one #[non_exhaustive] Error enum per lib crate. anyhow only in bin/engine and tests.
- No unwrap/expect/panic!/unreachable!/unchecked indexing outside tests, except `expect("<invariant>")` for self-guaranteed invariants.
- tokio only in adapter/server crates. domain, indicators, strategy, risk: sync, no I/O. async-trait for object-safe async traits.
- tracing with structured fields; subscriber only in bin/engine (MAKERBOOK_LOG filter, MAKERBOOK_LOG_FORMAT).
- serde: enums rename_all snake_case; JSON field names = Rust field names.
- `cargo fmt`; `cargo clippy --workspace --all-targets -- -D warnings`.
- Allowed crates (compatible range; check feature names with `cargo info <crate>` when unsure):
  rust_decimal 1 [serde (+maths if needed)] · rust_decimal_macros 1 · serde 1 [derive] · serde_json 1 · thiserror 2 · anyhow 1 (bin/tests) · uuid 1 [v4,v7,serde] · async-trait 0.1 · futures/futures-core/futures-util 0.3 · tokio 1 (full in bin, narrow in libs) · tokio-stream 0.1 · tokio-tungstenite (rustls webpki roots, no OpenSSL) · reqwest 0.13 (default-features=false, json + rustls) · tonic/tonic-prost/tonic-prost-build/prost 0.14 (lock-step) · tracing 0.1 · tracing-subscriber 0.3 [env-filter,json] · dev: criterion, proptest 1, tempfile 3.
  Others (aes-gcm, ort, prometheus, csv, zip, hmac, sha2…) only if the step names them.

## §5 Go
- Module github.com/nielwyn/makerbook/api; binary makerbook-api from api/cmd/api. Code under api/internal/{httpapi,ws,grpcclient,store,auth,jobs,enginepb,config}; migrations api/migrations; api/sqlc.yaml.
- HTTP: stdlib net/http only; ServeMux 1.22 patterns (`mux.HandleFunc("POST /api/strategies/{id}/start", h)`, `r.PathValue("id")`); middleware `func(http.Handler) http.Handler`, composed by hand. No frameworks/routers.
- DB: pgxpool (github.com/jackc/pgx/v5/pgxpool). One *pgxpool.Pool built in main, passed down; no globals, no database/sql except below.
  - `cfg.AfterConnect = func(ctx context.Context, c *pgx.Conn) error { pgxdecimal.Register(c.TypeMap()); return nil }`
  - Tx: pool.BeginTx + defer tx.Rollback(ctx) + tx.Commit(ctx); sqlc Queries.WithTx(tx).
  - goose at startup gets *sql.DB from stdlib.OpenDBFromPool(pool) (only database/sql use).
- sqlc.yaml: engine postgresql, schema migrations, queries internal/store/queries/*.sql, out internal/store/db, sql_package pgx/v5, overrides:
  ```yaml
  overrides:
    - db_type: "pg_catalog.numeric"
      go_type: "github.com/shopspring/decimal.Decimal"
    - db_type: "pg_catalog.numeric"
      nullable: true
      go_type: { import: "github.com/shopspring/decimal", type: "NullDecimal" }
    - db_type: "uuid"
      go_type: "github.com/google/uuid.UUID"
  ```
- Migrations: goose v3, `//go:embed *.sql` in package migrations + goose.SetBaseFS, goose.Up at startup; CLI `goose -dir api/migrations postgres "$MAKERBOOK_DATABASE_URL" up` must also work.
- Errors: `fmt.Errorf("op %s: %w", x, err)`; errors.Is/As; sentinels in owning pkg (store.ErrNotFound). Handlers map to C7 codes; never leak internals.
- No panics outside main startup; recover middleware → 500 + log.
- ctx first param for I/O; every DB/gRPC call has a deadline.
- slog JSON, structured attrs. Never log Authorization header, credential bodies, `token` query param.
- gofmt -l . empty; go vet ./... clean.
- Allowed modules: pgx/v5 (pgxpool, pgtype, stdlib) · jackc/pgx-shopspring-decimal · shopspring/decimal · pressly/goose/v3 · google/uuid · google.golang.org/grpc + protobuf · coder/websocket · golang-jwt/jwt/v5 · golang.org/x/crypto (bcrypt only) · prometheus/client_golang (step 11). Tests: stdlib testing + httptest only.

## §6 SQL
- Only step 02 writes migrations (api/migrations/NNNNN_name.sql, goose Up/Down). Others: schema change needed → Stop.
- snake_case plural tables; TIMESTAMPTZ; enums text+CHECK (C1 strings); money NUMERIC(38,18); jsonb decimals as strings.
- Engine-sourced inserts idempotent per C4 rule 5.

## §7 Web
- TypeScript only, never JavaScript: .ts modules, .svelte.ts rune modules, `<script lang="ts">` in every .svelte, .ts config files wherever the tool loads them (vite.config.ts, eslint.config.ts). A .js file only where the tool cannot load TS (e.g. svelte.config.js if SvelteKit rejects .ts) — justify it in the report.
- SvelteKit 2, Svelte 5 runes ($state/$derived/$effect/$props), TS strict, no Svelte 4 stores in new code.
- All server calls via web/src/lib/api.ts; types mirror C7 (decimals string, times number ms).
- Tailwind, lightweight-charts, vitest, ESLint+Prettier (`npm run lint`), svelte-check (`npm run check`). Other packages only if step 09 names them. Kill switch on every page.

## §8 Naming
- Exact names from 00 and contracts; no renames.
- Rust snake_case fns, CamelCase types, SCREAMING consts. Go initialisms upper (ID, URL, JSON). TS camelCase vars, PascalCase types/components; JSON fields stay snake_case.
- Proto snake_case fields, prefixed SCREAMING enum values. Enum strings everywhere = C1.

## §9 Config, secrets, safety
- Env vars MAKERBOOK_* per C8; new vars only if the step names them.
- Default mode paper. Live = engine `--live` AND MAKERBOOK_LIVE_ENABLED=true, else MODE_LIVE refused.
- Trading host testnet.binance.vision only; trading client rejects any other host at construction. Market-data endpoints (public WS/REST, data.binance.vision) may be mainnet.
- Approved exception (2026-12-20, "yes, approve real money with $25 cap"): Binance spot mainnet trading ONLY via `engine/crates/market/src/binance/venue.rs` (the one module naming the mainnet trading hosts), only with MAKERBOOK_VENUE=mainnet AND MAKERBOOK_ALLOW_MAINNET=1, only trend_vol on BTCUSDT, one live strategy, compiled cap 25 USDT at risk (engine/bin/engine/src/mainnet.rs), key must pass the apiRestrictions check (no withdrawals/transfers/margin/futures, IP-restricted). Anything beyond needs a new approval.
- No code path, method, endpoint or RPC moves funds out (withdraw/transfer). Keys trade-only.
- Secrets never in logs, errors, Debug, fixtures, commits, UI. Secret-holding types: manual Debug printing "***".
- .env gitignored; only .env.example (placeholders) committed.
- Pre-report greps on your diff (justify or remove any hit):
  ```
  git diff | grep -nE '\b(f32|f64|float32|float64|parseFloat)\b'
  git diff | grep -nE 'api\.binance\.com/api/v3/(order|account)'
  # mainnet hosts: allowed only in the venue module; any hit elsewhere must be justified or removed
  git diff -- . ':(exclude)engine/crates/market/src/binance/venue.rs' | grep -nE '^\+.*(api|stream|ws-api)\.binance\.com'
  git diff -- '*.rs' '*.go' '*.ts' '*.svelte' | grep -niE 'withdraw|transfer'
  # same, minus the read-only key-permission flags and the user warnings (expected hits):
  git diff -- '*.rs' '*.go' '*.ts' '*.svelte' | grep -niE 'withdraw|transfer' | grep -viE 'enable_?withdrawals|enable_?internal_?transfer|permits_?universal_?transfer|withdrawals must be off|no withdrawals|universal/internal transfer permissions'
  git diff | grep -nE '(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}'
  ```

## §10 Tests
- Tests with code; ≥1 per public fn in Interfaces.
- Rust: #[cfg(test)] mod tests + crates/<x>/tests/; dec!() literals. Go: table-driven _test.go, same package.
- No network in unit tests. Network tests: #[ignore] (Rust) / `//go:build integration` (Go); market-data or testnet only.
- DB tests read MAKERBOOK_TEST_DATABASE_URL, t.Skip if unset, fresh schema, clean up. Dev DB:
  `docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17`
  `export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'`
- Deterministic: no sleep-sync (channels / tokio::time::pause), no wall clock, seeded randomness only.

## §11 Commands (repo root)
- Rust fast: `cd engine && cargo check -p <crate>` · full: `cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- Go fast: `cd api && go build ./... && go vet ./...` · full: `cd api && test -z "$(gofmt -l .)" && go vet ./... && go test ./...`
- Web fast: `cd web && npm run check` · full: `cd web && npm run lint && npm run check && npm test`
- Proto: `protoc --proto_path=proto --descriptor_set_out=/dev/null proto/engine.proto`
- SQL: goose up → down-to 0 → up against MAKERBOOK_TEST_DATABASE_URL.

## §12 Git
One commit per step `step NN: <title>` if allowed. Never commit .env, keys, engine/target, web/node_modules, web/.svelte-kit, web/build, data/ (all gitignored).
