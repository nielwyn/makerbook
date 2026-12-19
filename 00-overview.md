# 00 — Overview
makerbook = BTC/USDT spot trading bot. Prefers maker (limit / LIMIT_MAKER) orders; hot path built on the live order book.

Pipeline (same Strategy code in all modes, so backtest ≡ live):
market data (trades, depth, candles) → indicators → strategy → Signal → risk check → executor (backtest | paper | live) → Fill → events → Go API → Postgres + UI.

Principles
- No prediction claims; manage probability and risk. Every order passes risk checks (order/position size, daily loss, drawdown, kill switch).
- Fees + slippage are first-class: from config (MAKERBOOK_FEE_*_BPS), never hard-coded. 0.1%/side ≈ 0.2%/round trip → prefer maker, low trade frequency, 1h/4h/1d timeframes by default.
- Safe by default: mode paper. Live needs `--live` + MAKERBOOK_LIVE_ENABLED=true, testnet only, trade-only keys, no fund movement.
- Pairs: BTCUSDT primary, ETHUSDT secondary only. Exchange: Binance (spot testnet testnet.binance.vision; history data.binance.vision), behind MarketData/Exchange traits.

Ownership
- Rust engine: exchange connections, book, candles, indicators, strategies, risk, execution, backtests, tonic gRPC server. Never touches Postgres.
- Go API: auth (JWT), strategy CRUD, backtest jobs, WS fan-out to UI, the only Postgres client, goose migrations (embedded, run at startup).
- SvelteKit: UI + kill switch on every page.

Flows
- Live tick: WS → book/candle → on candle close strategy.on_candle → Signal → risk → exec.submit → Fill → StreamEvents → API persists orders/fills/positions + pushes WS.
- Backtest: POST /api/backtests → backtest_runs(queued) → gRPC RunBacktest (stream) → API stores progress, equity, fills, metrics.
- Kill switch: POST /api/halt → gRPC Halt → cancel all, stop strategies, reject new orders until Resume (< 1 s).

Stack
- Rust: tokio, tokio-tungstenite, reqwest, tonic+prost, serde, rust_decimal, thiserror/anyhow, tracing, criterion.
- Go: net/http ServeMux (1.22+ patterns), goose v3, pgx/v5 pgxpool, sqlc, grpc-go, coder/websocket, slog, shopspring/decimal.
- Web: SvelteKit 2, Svelte 5 runes, TS, Tailwind, lightweight-charts. DB: PostgreSQL 16+. Ops: Docker Compose, Prometheus, Grafana. Optional ML: ONNX via `ort`.

Layout (target)
```
proto/engine.proto                       02
contracts/C*.md                          02 (contract docs)
engine/Cargo.toml, rust-toolchain.toml   workspace
engine/crates/domain                     02  types, MarketData/Exchange traits
engine/crates/market                     03  Binance adapter, book, candle agg, feed
engine/crates/indicators                 04
engine/crates/strategy                   04  Strategy trait, DCA, EmaCrossRsi
engine/crates/backtest                   05
engine/crates/risk                       06
engine/crates/exec                       06/10 order state machine, Paper/Live executors
engine/bin/engine/main.rs                07  tonic server, wiring
api/go.mod, cmd/api/main.go              08
api/internal/{httpapi,ws,grpcclient,store,auth,jobs,enginepb,config}
api/migrations/00001_init.sql            02
api/sqlc.yaml                            08
web/src/lib/api.ts, web/src/routes/{dashboard,strategies,backtests,orders}   09
deploy/docker-compose.yml, deploy/prometheus.yml, Makefile, .env.example     12
```

Naming (exact)
- Rust packages: makerbook-domain, -market, -indicators, -strategy, -backtest, -risk, -exec (folders crates/<short>); binary makerbook-engine.
- Proto package makerbook.engine.v1. Go module github.com/nielwyn/makerbook/api, binary makerbook-api. Web package makerbook-web.
- Postgres db/role makerbook/makerbook. Env prefix MAKERBOOK_. Compose project makerbook.

Global done
- cargo test --workspace, go test ./..., (web) npm run check && npm test pass.
- Same backtest input twice → byte-identical results.
- DCA in paper from UI → orders/fills in Postgres + dashboard.
- Kill switch stops trading < 1 s.
- 48 h testnet soak, no order-state drift across restart.
