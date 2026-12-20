# makerbook
BTC/USDT trading bot: Rust engine (market data, indicators, strategies, risk, execution, backtest) · Go API (net/http, goose, pgxpool + sqlc, only DB writer) · SvelteKit UI · PostgreSQL. Paper mode by default; live = Binance testnet, opt-in. Not financial advice.

## Overview
```mermaid
flowchart LR
    you(["You (browser)"])

    subgraph stack["docker compose"]
        web["Web UI<br/>SvelteKit · :3000"]
        api["API · Go<br/>login, strategies, orders,<br/>backtests, credentials"]
        db[("PostgreSQL<br/>orders · fills · positions<br/>candles · backtests")]
        subgraph engine["Engine · Rust"]
            md["Market data<br/>book · candles"]
            strat["Strategies<br/>DCA · EMA×RSI"]
            risk["Risk checks<br/>+ kill switch"]
            exec["Executor<br/>paper (default) · live (opt-in)"]
            bt["Backtester"]
            md --> strat --> risk --> exec
        end
        prom["Prometheus"] --> graf["Grafana<br/>dashboard + alerts"]
    end

    pub["Binance public data<br/>prices (read-only)"]
    testnet["Binance TESTNET<br/>orders (fake money)"]

    you --> web -->|HTTP + WebSocket| api
    api -->|only writer| db
    api <-->|gRPC: commands + events| engine
    pub --> md
    exec -->|live only| testnet
    prom -. metrics .-> api
    prom -. metrics .-> engine
```

Agents: start at AGENTS.md. Dispatcher: DISPATCH.md.

| # | Step file | Area | Depends on | Done |
|---|---|---|---|---|
| 00 | 00-overview.md | context, layout, naming | — | [x] |
| 01 | 01-conventions.md | coding rules | 00 | [x] |
| 02 | 02-contracts.md | proto, domain crate, schema (contracts/) | 00, 01 | [x] |
| 03 | 03-rust-market-data.md | Binance WS/REST, book, candles | 02 | [x] |
| 04 | 04-rust-indicators-strategy.md | EMA/RSI/ATR/VWAP, Strategy, DCA, EMA×RSI | 02 | [x] |
| 05 | 05-rust-backtester.md | dump import, replay, fees/slippage, metrics | 03, 04, 06 | [x] |
| 06 | 06-rust-risk-paper-exec.md | order state machine, paper exec, risk, kill switch | 03, 04 | [x] |
| 07 | 07-rust-grpc-server.md | tonic server wiring | 03–06 | [x] |
| 08a | 08a-go-store-auth.md | Go module, enginepb, config, pgxpool+sqlc store, migrations, auth | 02, 07 | [x] |
| 08b | 08b-go-api-services.md | gRPC client, event consumer, WS hub, backtest jobs, HTTP routes, main | 08a | [x] |
| 09 | 09-svelte-ui.md | dashboard, strategies, backtests, orders, kill switch | 08b | [x] |
| 10a | 10a-rust-live-testnet.md | Binance testnet client, LiveExecutor, reconciliation, engine wiring | 07 | [x] |
| 10b | 10b-go-web-credentials.md | AES-GCM credential storage, push to engine, settings page | 08b, 09 | [x] |
| 11 | 11-observability-ml.md | Prometheus/Grafana, optional ONNX strategy | 07, 08b | [x] |
| 12 | 12-deploy.md | docker-compose, env, Makefile | 07, 08b, 09 (+10a, 10b, 11) | [x] |
| 13 | 13-followups-ownership-cursor.md | F1 live-order ownership, F3 compound cursor, F4, F9 | 12 | [x] |
| 14 | 14-followups-backfill-observability.md | F6 candle backfill, F8 live-feed metrics, Grafana health + alerts | 13 | [x] |

## Run
1. `make env` creates `.env` with generated secrets (gitignored; the bootstrap login is in it).
2. `make up` builds and starts postgres, engine, api, web, prometheus and grafana in paper mode on 127.0.0.1.
3. Open http://localhost:3000 (use `localhost`, not 127.0.0.1: the API checks the WebSocket origin) and sign in with MAKERBOOK_BOOTSTRAP_EMAIL / _PASSWORD from `.env`.
4. Grafana is at http://localhost:3001 (admin / GRAFANA_ADMIN_PASSWORD) and Prometheus at http://localhost:9090.
5. `make down` stops the stack. Run `make help` to see every target.
