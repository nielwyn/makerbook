# makerbook
BTC/USDT trading bot: Rust engine (market data, indicators, strategies, risk, execution, backtest) · Go API (net/http, goose, pgxpool + sqlc, only DB writer) · SvelteKit UI · PostgreSQL. Paper mode by default; live = Binance testnet, opt-in. Not financial advice.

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
| 07 | 07-rust-grpc-server.md | tonic server wiring | 03–06 | [ ] |
| 08 | 08-go-api.md | API, goose, sqlc, gRPC client, WS fan-out | 02, 07 | [ ] |
| 09 | 09-svelte-ui.md | dashboard, strategies, backtests, orders, kill switch | 08 | [ ] |
| 10 | 10-live-testnet.md | LiveExecutor testnet, key encryption, reconciliation | 06–08 | [ ] |
| 11 | 11-observability-ml.md | Prometheus/Grafana, optional ONNX strategy | 07, 08 | [ ] |
| 12 | 12-deploy.md | docker-compose, env, Makefile | 07–09 | [ ] |
