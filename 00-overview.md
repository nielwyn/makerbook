<!-- read first -->
<!-- https://developers.binance.com/docs/binance-spot-api-docs -->
<!-- https://testnet.binance.vision/ -->
<!-- https://data.binance.vision/  (free historical klines/trades dumps) -->

# 00 — Overview (makerbook)

## 1. What we are building

**makerbook** is a **BTC/USDT trading bot**. The name comes from its two core ideas: it prefers *maker* (limit) orders to keep fees low, and its hot path is built around the live order *book*. It:

1. Takes in live market data from an exchange: trades, order-book depth and candles.
2. Computes indicators incrementally and evaluates **strategies**. The first strategies are an automated **DCA bot** and an **EMA-cross + RSI** rule.
3. Runs every strategy signal through a **risk manager** before any order is sent.
4. Executes orders in one of three **modes**: `backtest` (historical replay), `paper` (simulated fills against the live book) or `live` (real orders; Binance testnet first).
5. Persists everything to PostgreSQL and shows it in a web UI with a global **kill switch**.

The same `Strategy` code runs in all three modes, so the backtest and live behaviour cannot drift apart.

## 2. Reality check (design principles that follow from it)

- **No oracle.** Rule-based strategies react to signals. ML strategies output a probability. Neither one knows the future. The engine's job is to manage **probability and risk**.
- **Fees and slippage decide profitability.** They are first-class inputs to the backtester and the paper executor, never an afterthought.
- **Risk management beats prediction.** Every order passes pre-trade checks: max position size, max daily loss, max drawdown, kill switch.
- **Safe by default.** The mode defaults to `paper`. `live` requires an explicit flag and trade-only API keys with **withdrawal disabled**.
- **Not financial advice.** This is an engineering project.

## 3. Market, pair and exchange

### Pair: BTC/USDT (primary), ETH/USDT (secondary)
- **BTC/USDT** has the deepest liquidity, the tightest spread, the lowest slippage, the best historical data, and is the hardest to manipulate.
- **ETH/USDT** is used only to check that a strategy works beyond one market.
- **No small-cap altcoins.** They have thin books and frequent pump-and-dumps, they can be delisted, and backtests on them are misleading.

### Exchange: Binance first, behind an `Exchange` trait
- Low spot fees, a free **spot testnet** (`testnet.binance.vision`), and free bulk history (`data.binance.vision`).
- The `Exchange` trait (defined in `02-contracts.md`) lets us add OKX, Bybit or MEXC later without touching strategy or risk code.
- Check that the exchange is legal and available in your country, and how gains are taxed there.

### Fee reference (entry tier, spot). These rates change, so verify them on each exchange's fee page before you rely on them.

| Exchange | Maker | Taker | Notes |
|---|---|---|---|
| Binance | 0.10% | 0.10% | ~25% off when paying fees in BNB; testnet + free data |
| OKX | ~0.08% | ~0.10% | Good API |
| Bybit | 0.10% | 0.10% | Has testnet |
| MEXC | ~0% | ~0.05% | Cheapest; weaker regulation |
| Kraken Pro / Coinbase Adv. | 0.25–0.40% | 0.40–0.60% | Too expensive for frequent trading |

**Fee math the engine must respect:** 0.1% per side is about 0.2% per round trip. One round trip a day comes to roughly **70%/year of drag**. So the engine follows these rules:
- **Prefers maker orders** (limit, `post-only` / `LIMIT_MAKER`), and falls back to taker only when the strategy says the order is urgent.
- Treats trade frequency as a cost. Strategies on higher timeframes (1h/4h/1d) are the default.
- Loads fees from config (`fee_maker_bps`, `fee_taker_bps`), never hard-coded.

## 4. Architecture

```
 Binance WS/REST
        │  trades, depth diffs, klines, order updates
        ▼
┌──────────────────────── Rust: engine ────────────────────────┐
│ market ─► indicators ─► strategy ─► risk ─► exec             │
│ (book,     (EMA, RSI,    (DCA,       (limits,  (Paper/Live/   │
│  candles)   ATR, VWAP)    EMA×RSI,    kill      Backtest      │
│                           ML opt.)    switch)   executors)    │
│ backtest: replays historical candles through the same chain   │
│ tonic gRPC server  (proto/engine.proto)                       │
└───────────────┬───────────────────────────────────────────────┘
                │ gRPC: StreamMarket, StreamEvents, Start/StopStrategy,
                │       RunBacktest, Halt
                ▼
┌──────────────────────── Go: api ─────────────────────────────┐
│ net/http ServeMux (Go 1.22+ patterns), hand-written middleware│
│ auth (JWT) · strategy CRUD · backtest jobs · WS fan-out       │
│ pgx/v5 + sqlc store · goose migrations (embedded)             │
│ ONLY writer to PostgreSQL                                     │
└───────────────┬───────────────────────────────┬───────────────┘
                │ REST + WebSocket              │ SQL
                ▼                               ▼
        SvelteKit: web                    PostgreSQL
  dashboard · strategies ·         (TimescaleDB extension optional
  backtests · orders · kill switch   for the candles table)
```

### Responsibilities (who owns what)

| Concern | Owner | Why |
|---|---|---|
| Exchange connections, order book, candles | Rust | Latency + correctness of the hot path |
| Indicators, strategies, risk checks, execution | Rust | Deterministic; shared by backtest/paper/live |
| Backtesting | Rust | Same code as live, so no drift |
| Users, auth, strategy config, job queue | Go | Control plane |
| All database writes | Go | One schema owner, one migration tool (goose) |
| Live updates to the browser | Go (WebSocket) | Rust stays free of HTTP and UI concerns |
| Presentation, kill switch button | SvelteKit | — |

### Data flow examples
- **Live tick:** Binance WS → `market` updates the book and candle → when a candle closes, `strategy.on_candle()` runs → `Signal` → `risk.check()` → `exec.submit()` → `Fill` → `StreamEvents` → the Go API persists it to `fills`/`orders` and pushes it to UI clients.
- **Backtest:** UI `POST /api/backtests` → Go inserts `backtest_runs(status=queued)` → gRPC `RunBacktest` → Rust replays the candles and streams progress and results → Go stores the metrics and equity curve → the UI renders them.
- **Kill switch:** UI `POST /api/halt` → Go gRPC `Halt` → Rust cancels open orders, stops every strategy and rejects new orders until it is resumed.

## 5. Tech stack

| Layer | Choice |
|---|---|
| Rust | `tokio`, `tokio-tungstenite`, `reqwest`, `tonic` + `prost`, `serde`, **`rust_decimal`**, `thiserror`/`anyhow`, `tracing`, `criterion` |
| Go | **`net/http`** (ServeMux: `mux.HandleFunc("POST /api/strategies/{id}/start", h)`, `r.PathValue("id")`), **`pressly/goose`** v3 (SQL migrations, embedded via `embed.FS` + `goose.SetBaseFS`), `jackc/pgx/v5`, `sqlc`, `google.golang.org/grpc`, `coder/websocket`, `log/slog` |
| Frontend | SvelteKit 2, Svelte 5 runes, TypeScript, `lightweight-charts`, Tailwind |
| Database | PostgreSQL 16+ (optional TimescaleDB for `candles`) |
| Ops | Docker Compose, Prometheus, Grafana |
| Optional ML | Offline training in Python, exported to ONNX, inference in Rust via `ort` |

## 6. Final directory layout (target; it grows into this step by step)

```
makerbook/
├── proto/
│   └── engine.proto                 # step 02 — single source of truth for RPCs
├── engine/                          # Rust workspace
│   ├── Cargo.toml
│   ├── crates/
│   │   ├── domain/                  # step 02 — Candle, Signal, Order, Fill, Position, Exchange trait
│   │   ├── market/                  # step 03 — Binance adapter, WS reconnect, book, candle agg
│   │   ├── indicators/              # step 04 — incremental EMA/RSI/ATR/VWAP
│   │   ├── strategy/                # step 04 — Strategy trait, DCA, EmaCrossRsi
│   │   ├── backtest/                # step 05 — replay, fee+slippage model, metrics
│   │   ├── risk/                    # step 06 — pre-trade checks, kill switch
│   │   └── exec/                    # step 06/10 — order state machine, Paper/Live executors
│   └── bin/engine/main.rs           # step 07 — tonic server, wiring
├── api/                             # Go module
│   ├── go.mod
│   ├── cmd/api/main.go              # step 08
│   ├── internal/
│   │   ├── httpapi/                 # routes on http.ServeMux + middleware
│   │   ├── ws/                      # WebSocket hub for UI fan-out
│   │   ├── grpcclient/              # engine client, event consumer
│   │   ├── store/                   # sqlc-generated queries + wrappers
│   │   ├── auth/                    # JWT issue/verify
│   │   └── jobs/                    # backtest job runner
│   ├── migrations/                  # goose SQL: 00001_init.sql, …  (-- +goose Up/Down)
│   └── sqlc.yaml
├── web/                             # SvelteKit
│   └── src/
│       ├── lib/api.ts               # typed API + WS client
│       └── routes/{dashboard,strategies,backtests,orders}/
├── deploy/
│   ├── docker-compose.yml           # step 12
│   └── prometheus.yml
└── Makefile
```

### Naming (use these exact names everywhere)

| Thing | Name |
|---|---|
| Repo / root folder | `makerbook/` |
| Rust crate packages | `makerbook-domain`, `makerbook-market`, `makerbook-indicators`, `makerbook-strategy`, `makerbook-backtest`, `makerbook-risk`, `makerbook-exec` (folders stay `crates/<short>/`) |
| Rust binary | `makerbook-engine` |
| Proto package | `makerbook.engine.v1` |
| Go module | `github.com/<owner>/makerbook/api` (set `<owner>` at step 08) · binary `makerbook-api` |
| Web package | `makerbook-web` |
| Postgres database / role | `makerbook` / `makerbook` |
| Env var prefix | `MAKERBOOK_` (e.g. `MAKERBOOK_MODE=paper`, `MAKERBOOK_DATABASE_URL`) |
| Docker Compose project | `makerbook` |

## 7. Global definition of done (whole project)

- `cargo test --workspace`, `go test ./...` and `npm run check && npm test` (in `web/`) all pass.
- Running a backtest twice on the same input gives byte-identical results.
- A DCA strategy runs in **paper** mode from the UI, and its orders and fills appear in Postgres and on the dashboard.
- The kill switch stops all trading within 1 second.
- 48h soak on the **Binance testnet** with no order-state drift after a restart.
- Live trading on real funds only after all of the above, with small capital, and with the `--live` flag set explicitly.
