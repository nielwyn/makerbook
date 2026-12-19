# makerbook — Build Plan (agent-readable, one file per step)

**makerbook** is a BTC/USDT trading bot:
- **Rust** for the hot path: market data, indicators, strategies, risk checks, execution and backtesting.
- **Go** (`net/http` + goose + pgx/sqlc) for the API and as the only writer to the database.
- **SvelteKit** for the UI.
- **PostgreSQL** for storage.

> Not financial advice. The engine works with probabilities and risk. It does not predict the future. It runs in **paper mode by default**, and live trading is opt-in behind a flag, on the Binance testnet first.

## How an agent should use these files

**Agents: read [`AGENTS.md`](AGENTS.md) first and follow it exactly.** It covers the read order, pre-flight checks, scope limits, the execution loop, verification, stop conditions, the report format, and how to dispatch steps (including which steps can run in parallel).

Short version: read `AGENTS.md` → `00` → `01` → the parts of `02` you need → **one** step file. Stay inside that step's file list. You're done when every acceptance command passes. Then report in the §7 format.

## Step order

| # | File | Area | Depends on |
|---|---|---|---|
| 00 | `00-overview.md` | Context, architecture, market/fee rationale, layout | — |
| 01 | `01-conventions.md` | Coding rules for every step | 00 |
| 02 | `02-contracts.md` | Proto, shared domain types, Postgres schema (goose) | 00, 01 |
| 03 | `03-rust-market-data.md` | Binance WS, order book, 1m candles | 02 |
| 04 | `04-rust-indicators-strategy.md` | EMA/RSI/ATR/VWAP, `Strategy` trait, DCA + EMA-cross | 02 |
| 05 | `05-rust-backtester.md` | Historical replay, fees/slippage, metrics | 03, 04 |
| 06 | `06-rust-risk-paper-exec.md` | Order state machine, PaperExecutor, risk, kill switch | 03, 04 |
| 07 | `07-rust-grpc-server.md` | tonic server wiring all crates | 03–06 |
| 08 | `08-go-api.md` | net/http API, goose, sqlc, gRPC client, WS fan-out | 02, 07 |
| 09 | `09-svelte-ui.md` | Dashboard, strategies, backtests, orders, kill switch | 08 |
| 10 | `10-live-testnet.md` | LiveExecutor on Binance testnet, key encryption, reconciliation | 06–08 |
| 11 | `11-observability-ml.md` | Prometheus/Grafana, optional ONNX ML strategy | 07, 08 |
| 12 | `12-deploy.md` | docker-compose, env, Makefile | 07–09 |

## Dependency graph

```
00 ─► 01 ─► 02 ─┬─► 03 ─┬─► 05
                │       ├─► 06 ─┐
                └─► 04 ─┴───────┼─► 07 ─► 08 ─┬─► 09 ─► 12
                                │             ├─► 10
                                │             └─► 11
                                └─────────────────┘
```

Steps **03 and 04** can run in parallel. **05 and 06** can run in parallel once 03 and 04 are done. **09, 10 and 11** can run in parallel after 08.

## Status

- [x] README.md
- [x] AGENTS.md
- [x] 00-overview.md
- [x] 01-conventions.md
- [x] 02-contracts.md
- [ ] 03 – 12
