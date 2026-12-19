# Plan: BTC trading-engine build plan as a set of agent-readable step files

## Context
The user wants a build plan for a Bitcoin buy/sell engine with this stack:
- **Rust**: the performance-critical core.
- **Go**: the backend, using **`net/http`** (Go 1.22+ `ServeMux` method/path patterns) rather than chi, and **goose** for migrations rather than golang-migrate.
- **SvelteKit**: the frontend.
- **PostgreSQL**: the database.

Already decided in chat:
- Main pair **BTC/USDT**, with ETH/USDT second and no small altcoins.
- **Binance** first, because of low fees, a free testnet and free historical data, behind an `Exchange` trait.
- Prefer maker/limit orders.
- Paper trading first, then testnet. Live trading only behind an opt-in flag.

The user asked for the plan to be split into **one file per step** so a coding agent can run each step on its own, accurately. Each step file has to make sense without the others, apart from `00-overview.md` and `01-conventions.md`.

## This round (user request): create only the first 2 files
Write only **`README.md`** and **`00-overview.md`** in `/home/nielwyn/Documents/makerbook-plan/`. Then stop and let the user review them. The remaining files (01–12) come in later rounds, using the same template.

## Output (full set, for reference)
Create the directory `/home/nielwyn/Documents/makerbook-plan/` with these files:

| File | Purpose |
|---|---|
| `README.md` | Index: the step order, a dependency graph, and how an agent should use the files ("read 00 + 01, then exactly one step file") |
| `00-overview.md` | Context, reality check (not an oracle, not financial advice), architecture diagram, pair/exchange/fee rationale and fee table (rates to be verified), final directory layout |
| `01-conventions.md` | Rules for every step: `rust_decimal` for money (never f64); UTC ms timestamps; error handling (`thiserror`/`anyhow`; Go wrapped errors); logging (`tracing` / `log/slog`); naming; test commands; "do not touch files outside this step's list" |
| `02-contracts.md` | `proto/engine.proto` in full (`StreamMarket`, `StreamEvents`, `StartStrategy`, `StopStrategy`, `RunBacktest`, `Halt`); shared domain types (Candle, Signal, Order, Fill, Position); the Postgres schema as goose migration SQL |
| `03-rust-market-data.md` | Binance WS trades + depth, reconnect with backoff, order-book sync (snapshot + diff), 1m candle aggregation |
| `04-rust-indicators-strategy.md` | Incremental EMA/RSI/ATR/VWAP; `Strategy` trait; DCA and EMA-cross+RSI strategies |
| `05-rust-backtester.md` | Historical import (Binance data dumps), event-driven replay, fee + slippage model, metrics against buy-and-hold, determinism and lookahead tests |
| `06-rust-risk-paper-exec.md` | Order state machine, `PaperExecutor`, risk checks (position size, daily loss, max drawdown), kill switch |
| `07-rust-grpc-server.md` | tonic server that implements `02-contracts` and wires the crates together |
| `08-go-api.md` | `net/http` ServeMux routes (`GET /api/strategies`, `POST /api/strategies/{id}/start`, …), middleware chain written by hand (auth JWT, logging, recover), `pgx/v5` + `sqlc`, **goose** migrations (`goose -dir api/migrations postgres "$DATABASE_URL" up`, plus embedding via `goose.SetBaseFS` so they run on startup), gRPC client, `coder/websocket` fan-out to the UI, only writer to the DB |
| `09-svelte-ui.md` | SvelteKit 2 / Svelte 5 runes, `lightweight-charts`, pages for dashboard, strategies, backtests and orders, a kill switch on every page, a typed API client |
| `10-live-testnet.md` | `LiveExecutor` on Binance testnet, AES-GCM key encryption (trade-only keys, no withdrawal), idempotent client order IDs, reconciliation on restart, 48h soak test |
| `11-observability-ml.md` | Prometheus/Grafana (tick→order p99, WS lag); optional ONNX `MlStrategy` through the `ort` crate, using walk-forward validation only |
| `12-deploy.md` | `docker-compose.yml` (postgres, engine, api, web, prometheus, grafana), env vars, `make` targets |

### Template every step file follows
```
# Step NN — <title>
## Goal            (1–2 sentences)
## Depends on      (step numbers + the exact artifacts used)
## Inputs / context (only what this step needs; key types copied in from 02)
## Files to create/modify (exact paths)
## Interfaces      (exact signatures: Rust traits/structs, Go funcs, routes, SQL)
## Tasks           (numbered checklist, small and ordered)
## Acceptance criteria (commands that must pass + observable behavior)
## Out of scope    (what NOT to do in this step)
```

### Key content changes from the earlier draft
- Go: `chi` → `net/http` (`mux.HandleFunc("POST /api/strategies/{id}/start", h)`, `r.PathValue("id")`). `golang-migrate` → `goose` (SQL files `-- +goose Up` / `-- +goose Down`, in `api/migrations/`, numbered sequentially).
- The Go directory layout becomes `api/cmd/api`, `api/internal/{httpapi,ws,grpcclient,store,auth,jobs}`, `api/migrations`.
- The fee section and the BTC/USDT rationale move into `00-overview.md`.

## After approval (also)
- Save a memory: the user prefers Go `net/http` + goose (not chi or golang-migrate), and wants plans split into per-step files that agents can read on their own.

## Verification
- `ls` the directory: 15 files as listed.
- Read each step file back and check that it has every template section, that it names exact file paths and acceptance commands, and that nothing mentions chi or golang-migrate (`grep -ri "chi\b\|golang-migrate"` returns nothing).
- Check that the interfaces in steps 03–08 match `02-contracts.md`: same type names and the same proto RPCs.
