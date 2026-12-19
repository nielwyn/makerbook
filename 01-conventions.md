# 01 — Conventions (rules for every step)

These rules apply to every step, `02` through `12`. They are not a step themselves: there is nothing to build here. Where a step file disagrees with this file, this file wins. Where this file disagrees with `02-contracts.md`, `02-contracts.md` wins.

Sections are numbered so step files can cite them, e.g. "follow 01 §2".

---

## §1. Repository layout and toolchains

- Paths are relative to the repo root `makerbook/`. The target layout is in `00-overview.md` §6.
- Toolchains (minimum versions; newer is fine):

| Area | Toolchain | Pinned by |
|---|---|---|
| Rust | stable, **≥ 1.88**, edition **2021** | `engine/rust-toolchain.toml` (`channel = "stable"`, components `rustfmt`, `clippy`) |
| Go | **≥ 1.24** | `go` line in `api/go.mod` |
| Node | **≥ 22**, npm | `"engines"` in `web/package.json` |
| PostgreSQL | **≥ 16** (dev uses the `postgres:17` image) | `deploy/docker-compose.yml` |
| protoc | **≥ 25** | system install |
| goose CLI | v3 | `go install github.com/pressly/goose/v3/cmd/goose@latest` |
| sqlc | v1.25+ | system install |

- Generated code:
  - Rust proto code is generated at build time by `engine/bin/engine/build.rs` (step 07) and is **not** committed.
  - Go proto code is generated into `api/internal/enginepb/` (step 08) and **is** committed. The proto file has no `go_package` option. Generate with:
    ```
    protoc --proto_path=proto \
      --go_out=api/internal/enginepb --go_opt=paths=source_relative \
      --go_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb \
      --go-grpc_out=api/internal/enginepb --go-grpc_opt=paths=source_relative \
      --go-grpc_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb \
      engine.proto
    ```
  - sqlc output goes to `api/internal/store/db/` and **is** committed.

## §2. Money, prices, quantities (the most important rule)

| Where | Type |
|---|---|
| Rust | `rust_decimal::Decimal` (aliases `Price`, `Qty` from `makerbook-domain`) |
| Postgres | `NUMERIC(38,18)` |
| Protobuf | `string` in plain decimal form (`"64250.5"`) |
| JSON (REST, WS, `jsonb` columns) | **string** (`"64250.5"`) |
| Go | `github.com/shopspring/decimal.Decimal` |
| TypeScript | `string`. Format it for display; never do money arithmetic in the UI |

- **Never** use `f32`/`f64`/`float32`/`float64`/`number`/`double` for money, prices, quantities, fees, bps or P&L. That includes intermediate maths and tests.
- Floats are allowed only for things that are not money and never get persisted as money: latency histograms, Prometheus metrics, chart pixel maths, and ML model inputs/outputs (step 11). Each such use needs a one-line comment saying why a float is fine there.
- Fees are in **basis points as `Decimal`** (`7.5` bps is valid). Fees are never hard-coded: they come from config (`MAKERBOOK_FEE_MAKER_BPS`, `MAKERBOOK_FEE_TAKER_BPS`) or from the backtest request.
- Rounding to exchange rules happens in one place, `SymbolRules` (02 §C2). Prices: buys round **down** to the tick, sells round **up** (keeps limit orders passive). Quantities always round **down** to the step.
- Parse decimals with `Decimal::from_str_exact` (Rust) / `decimal.NewFromString` (Go). Reject an invalid string with an error; never default it to zero.
- Rust: enable `rust_decimal`'s `serde` feature (serializes as a JSON string). **Never** enable `serde-float` or `serde-arbitrary-precision`.
- Go + pgx: NUMERIC maps to `decimal.Decimal` through `github.com/jackc/pgx-shopspring-decimal`. Register it on every pooled connection (§5) and set the sqlc override (§5).

## §3. Time and identifiers

- All timestamps are **UTC**. In Rust, proto and JSON they are `i64` **milliseconds since the Unix epoch**, and every field name ends in `_ms` (`ts_ms`, `open_time_ms`, `created_ms`). In Postgres they are `TIMESTAMPTZ`. Go converts at the store boundary.
- A candle's `open_time_ms` is the start of its interval, aligned to the interval in UTC (1d candles open at 00:00 UTC).
- **Determinism:** strategy, indicator, risk and backtest code never reads the wall clock (`SystemTime::now`, `Utc::now`, `Instant::now`). Time comes from the event being processed. Only adapters (market data, executors, the gRPC server) may read the clock.
- No randomness in strategy/backtest code. Backtests use `ClientOrderId::deterministic` (02 §C2).
- In any code whose output must be reproducible, iterate `BTreeMap`/`Vec`, never `HashMap`/`HashSet`.
- IDs: strategies, backtest runs, users and credentials are UUIDs (`uuid` crate / `github.com/google/uuid`). The DB generates UUIDs with `gen_random_uuid()`; Go may generate them with `uuid.New()`. `client_order_id` is a string matching `^[A-Za-z0-9_-]{1,36}$` (Binance's limit).
- Symbols are uppercase with no separator: `BTCUSDT`, `ETHUSDT`.

## §4. Rust rules

- **Workspace:** `engine/Cargo.toml` is a virtual workspace with `resolver = "2"`. Every external dependency is declared **once**, in `[workspace.dependencies]`. Crates use `dep = { workspace = true }`. A step registers its own crate in `members` and nothing else.
- Crate package names come from the naming table in `00-overview.md` (`makerbook-domain`, …). Folders are `engine/crates/<short>/`. Library crate names in code are `makerbook_domain`, etc.
- Every crate root has `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]` (public items get a one-line doc comment).
- **Errors:** library crates define their errors with `thiserror` (one `Error` enum per crate, `#[non_exhaustive]`). `anyhow` is allowed **only** in `bin/engine` and in tests.
- **No panics in non-test code:** no `unwrap()`, `expect()`, `panic!`, `unreachable!`, or slice indexing that can go out of range. One exception: `expect("<invariant>")` on an invariant the code itself guarantees, with the invariant stated in the message.
- **Async:** `tokio` (multi-threaded runtime) only in adapter and server crates. `domain`, `indicators`, `strategy` and `risk` are synchronous and do no I/O (the `async-trait` trait definitions in `domain` are fine). Use `async-trait` for traits that need to be object-safe (`dyn Exchange`).
- **Logging:** `tracing` macros with structured fields (`tracing::info!(symbol = %sym, qty = %q, "order placed")`). `tracing-subscriber` is set up only in `bin/engine`, with a JSON or text format chosen by `MAKERBOOK_LOG_FORMAT` and a filter from `MAKERBOOK_LOG`.
- **Serde:** domain types derive `Serialize, Deserialize` with `#[serde(rename_all = "snake_case")]` on enums. JSON field names are exactly the Rust field names.
- **Formatting and lints:** `cargo fmt` (default config) and `cargo clippy --workspace --all-targets -- -D warnings` must pass.
- **Allowed dependencies** (versions are compatible ranges; Cargo picks the patch). Any crate not on this list needs to be named in the step file.

| Crate | Version | Notes |
|---|---|---|
| `rust_decimal` | 1 | features `["serde"]` (+ `"maths"` if a step needs `sqrt`/`ln`) |
| `rust_decimal_macros` | 1 | `dec!()` in tests and constants |
| `serde` | 1 | `features = ["derive"]` |
| `serde_json` | 1 | |
| `thiserror` | 2 | |
| `anyhow` | 1 | bin + tests only |
| `uuid` | 1 | `features = ["v4", "v7", "serde"]` |
| `async-trait` | 0.1 | |
| `futures` / `futures-core` / `futures-util` | 0.3 | |
| `tokio` | 1 | `features = ["full"]` in bin; narrower in libs |
| `tokio-stream` | 0.1 | |
| `tokio-tungstenite` | latest compatible with `tokio` 1 | rustls TLS (`rustls-tls-webpki-roots`); no OpenSSL |
| `reqwest` | 0.13 | `default-features = false`, `json` + its rustls TLS feature; no `native-tls` |
| `tonic` | 0.14 | keep `tonic`, `tonic-prost`, `tonic-prost-build` and `prost` in lock-step |
| `tonic-prost` | 0.14 | |
| `tonic-prost-build` | 0.14 | build-dependency of `bin/engine` |
| `prost` | 0.14 | |
| `tracing` | 0.1 | |
| `tracing-subscriber` | 0.3 | `features = ["env-filter", "json"]` |
| `criterion` | 0.5+ | dev-dependency, benches only |
| `proptest` | 1 | dev-dependency |
| `tempfile` | 3 | dev-dependency |

  Step-specific crates (`aes-gcm`, `ort`, `prometheus`, `csv`, `zip`, `hmac`/`sha2`, …) are named in the step that needs them.

## §5. Go rules

- Module path: `github.com/nielwyn/makerbook/api` (remote: `git@github.com:nielwyn/makerbook.git`). Binary: `makerbook-api` built from `api/cmd/api`.
- Layout: `api/cmd/api`, `api/internal/{httpapi,ws,grpcclient,store,auth,jobs,enginepb,config}`, `api/migrations`, `api/sqlc.yaml`. Code outside `cmd/` lives under `internal/`.
- **HTTP:** standard library `net/http` only. Routes use Go 1.22+ patterns on `http.ServeMux` (`mux.HandleFunc("POST /api/strategies/{id}/start", h)`, `r.PathValue("id")`). Middleware is plain `func(http.Handler) http.Handler`, composed by hand. No router or web frameworks.
- **Database: `pgxpool`** (`github.com/jackc/pgx/v5/pgxpool`). Use it wherever the API needs a connection. One `*pgxpool.Pool` is created in `main` and passed down; no package-level globals, and no `database/sql`.
  - Register the decimal type on every connection: `cfg.AfterConnect = func(ctx context.Context, c *pgx.Conn) error { pgxdecimal.Register(c.TypeMap()); return nil }` (package `github.com/jackc/pgx-shopspring-decimal`).
  - Transactions: `pool.BeginTx` + `defer tx.Rollback(ctx)` + `tx.Commit(ctx)`. The sqlc `Queries` type is used with `.WithTx(tx)`.
  - The goose migration run at startup gets a `*sql.DB` through `stdlib.OpenDBFromPool(pool)` (`github.com/jackc/pgx/v5/stdlib`). That is the only place `database/sql` is touched.
- **sqlc:** `api/sqlc.yaml` uses `engine: postgresql`, `schema: migrations`, queries in `internal/store/queries/*.sql`, output `internal/store/db`, `sql_package: pgx/v5`, and these overrides:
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
- **Migrations:** goose v3. Files are embedded (`//go:embed migrations/*.sql` in package `migrations`, then `goose.SetBaseFS`) and applied at startup (`goose.Up`). The CLI form `goose -dir api/migrations postgres "$MAKERBOOK_DATABASE_URL" up` must also work.
- **Errors:** wrap with context, `fmt.Errorf("start strategy %s: %w", id, err)`. Compare with `errors.Is`/`errors.As`. Define sentinel errors in the package that owns them (`store.ErrNotFound`). Handlers map errors to the 02 §C7 error codes and never send raw internal errors to clients.
- **No panics** outside `main` startup. A recover middleware turns a panic into a 500 and a log line.
- `context.Context` is the first parameter of anything that does I/O. Every outbound call (DB, gRPC) has a deadline.
- **Logging:** `log/slog` with the JSON handler. Structured attributes (`slog.String("strategy_id", id)`). The request-logging middleware must not log the `Authorization` header, request bodies of credential routes, or the `token` query parameter.
- **Formatting and lints:** `gofmt -l .` prints nothing, and `go vet ./...` passes.
- **Allowed dependencies:**

| Module | Use |
|---|---|
| `github.com/jackc/pgx/v5` (incl. `pgxpool`, `pgtype`, `stdlib`) | Postgres driver and pool |
| `github.com/jackc/pgx-shopspring-decimal` | NUMERIC ↔ decimal |
| `github.com/shopspring/decimal` | money in Go |
| `github.com/pressly/goose/v3` | migrations |
| `github.com/google/uuid` | UUIDs |
| `google.golang.org/grpc`, `google.golang.org/protobuf` | engine client |
| `github.com/coder/websocket` | UI WebSocket |
| `github.com/golang-jwt/jwt/v5` | JWT HS256 |
| `golang.org/x/crypto` (`bcrypt` only) | password hashing |
| `github.com/prometheus/client_golang` | metrics (step 11) |

  Tests use the standard library `testing` + `net/http/httptest` only (no assertion libraries).

## §6. SQL and migration rules

- Migrations live in `api/migrations/`, named `NNNNN_<snake_name>.sql` (5 digits, sequential), each with `-- +goose Up` and `-- +goose Down`. Every Up has a working Down.
- **Only step 02 writes migrations.** No other step adds, edits or deletes a file in `api/migrations/`. A step that needs a schema change stops and reports it (AGENTS.md §6).
- Tables are `snake_case` plural. Columns are `snake_case`. Timestamps are `TIMESTAMPTZ` named `*_at`, `ts`, or `*_time`.
- Enumerations are `text` + `CHECK (col IN (...))` using the 02 §C1 strings, not Postgres `ENUM` types.
- Money is `NUMERIC(38,18)` (§2). JSON blobs are `jsonb`, with decimals inside them as strings.
- Inserts of things that arrive from the engine (orders, fills, events) are idempotent: `ON CONFLICT ... DO UPDATE` / `DO NOTHING` on the natural keys in 02 §C6.

## §7. Web rules (SvelteKit)

- SvelteKit 2, Svelte 5 **runes** (`$state`, `$derived`, `$effect`, `$props`), TypeScript `strict: true`. No Svelte 4 stores in new code (except where SvelteKit itself provides them).
- All server calls go through `web/src/lib/api.ts`. Its types mirror 02 §C7 exactly: decimals are `string`, times are `number` (ms).
- Styling: Tailwind. Charts: `lightweight-charts`. Tests: `vitest`. Lint/format: ESLint + Prettier (`npm run lint`). Type check: `npm run check` (`svelte-check`).
- Other packages need to be named in step 09.
- The kill switch component is on every page (step 09).

## §8. Naming

- Use the naming table in `00-overview.md` §6 and the names in `02-contracts.md` exactly. Don't rename, abbreviate or "improve" them.
- Rust: `snake_case` functions/modules, `CamelCase` types, `SCREAMING_SNAKE` consts. Go: standard Go naming; initialisms stay upper case (`ID`, `URL`, `JSON`). TS: `camelCase` variables, `PascalCase` types and components; JSON field names stay `snake_case` as received.
- Proto: `snake_case` fields, `SCREAMING_SNAKE` enum values with the enum-name prefix.
- Enumeration **strings** (JSON, SQL, logs, URLs) are the 02 §C1 vocabulary. Nothing else.

## §9. Config, secrets and safety

- All configuration is environment variables with the `MAKERBOOK_` prefix, listed in 02 §C8. A step may add variables only if its step file names them.
- Defaults are safe: `MAKERBOOK_MODE=paper`. Live trading needs **both** the engine's `--live` CLI flag and `MAKERBOOK_LIVE_ENABLED=true`; the engine refuses `MODE_LIVE` otherwise.
- Trading endpoints: **testnet only** (`testnet.binance.vision`). The trading client rejects any other host at construction time. Mainnet trading is not part of this plan.
- Market-data endpoints (public WS streams, public REST klines/depth/exchangeInfo, `data.binance.vision`) may be mainnet.
- **No withdrawals.** No code path, trait method, endpoint or RPC may withdraw or transfer funds. API keys are trade-only.
- Secrets (`MAKERBOOK_JWT_SECRET`, `MAKERBOOK_KEY_ENCRYPTION_KEY`, exchange keys) never appear in logs, errors, `Debug` output, test fixtures, commits or the UI. Types holding secrets implement `Debug` by hand and print `"***"`.
- `.env` is gitignored. Only `.env.example` with placeholder values is committed (step 12).
- Before reporting done, grep your diff:
  ```
  git diff | grep -nE '\b(f32|f64|float32|float64|parseFloat)\b'        # money must not be float
  git diff | grep -nE 'api\.binance\.com/api/v3/(order|account)'       # no mainnet trading
  git diff | grep -niE 'withdraw|transfer'                              # no fund movement
  git diff | grep -nE '(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}'    # no hard-coded keys
  ```
  Any hit must be justified in the report (e.g. a float in a latency metric) or removed.

## §10. Tests

- Write tests together with the code (AGENTS.md §4). Every public function in a step's **Interfaces** gets at least one test.
- Rust: unit tests in `#[cfg(test)] mod tests` next to the code; cross-crate behaviour in `crates/<x>/tests/`. Use `dec!()` for decimal literals.
- Go: table-driven `_test.go` files in the same package.
- **Network:** unit tests never touch the network. Tests that need the internet are marked `#[ignore]` (Rust) or use the build tag `//go:build integration` (Go), and they only ever call market-data or testnet endpoints.
- **Database:** Go tests that need Postgres read `MAKERBOOK_TEST_DATABASE_URL` and call `t.Skip` when it is unset. They run migrations on a fresh schema and clean up after themselves. Dev database:
  ```
  docker run --rm -d --name makerbook-pg -p 55432:5432 \
    -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
  export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
  ```
- Tests are deterministic: no sleeps used for synchronisation (use channels / `tokio::time::pause`), no reliance on wall-clock time, no random values without a fixed seed.

## §11. Commands

Run from the repo root unless noted.

| Area | Fast check | Full check |
|---|---|---|
| Rust | `cd engine && cargo check -p <crate>` | `cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` |
| Go | `cd api && go build ./... && go vet ./...` | `cd api && gofmt -l . && go vet ./... && go test ./...` |
| Web | `cd web && npm run check` | `cd web && npm run lint && npm run check && npm test` |
| Proto | `protoc --proto_path=proto --descriptor_set_out=/dev/null proto/engine.proto` | — |
| SQL | `goose -dir api/migrations postgres "$MAKERBOOK_TEST_DATABASE_URL" up` | up → `down-to 0` → up |

## §12. Git

- One commit per step: `step NN: <title>` (AGENTS.md §8), only when commits are allowed.
- Never commit `.env`, keys, `engine/target/`, `web/node_modules/`, `web/.svelte-kit/`, `web/build/`, or downloaded market data (`data/`). These are in the root `.gitignore`.
