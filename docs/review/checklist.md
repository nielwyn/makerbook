# Trading-bot risk checklist

Status as of 2026-12-20. Legend: ✅ done · ⚠️ partly · ❌ open · ⏳ in progress · n/a not applicable.
Plan: **S1** = step 1 safety fixes (after QUICK test) · **S2** = profit study (running) · **S3** = real-money blockers (only if S2 finds an edge).
Evidence: `docs/review/2026-12-20-*.md`, `DISPATCH.md`.

## Hard part — exchange, execution, infrastructure

| Item | Status | Detail | Plan |
|---|---|---|---|
| Order precision & filters | ⚠️ | tick/lot/min-notional enforced; maxQty, max notional, PERCENT_PRICE_BY_SIDE, MAX_NUM_ORDERS not parsed; rules cached forever | S3 |
| Partial fills & orphaned orders | ⚠️ | partial fills tracked; orphans fixed (halt sweep + option B, testnet-verified); orders never expire/re-price → strategy can freeze | S3 |
| Post-only rejections | ✅ | -2010 LIMIT_MAKER reject recorded; retried next candle | — |
| Race conditions & duplicate orders | ❌ | idempotent clientOrderId, but a timed-out submit can be resent after it filled (trade.rs place_order) | S3 |
| WebSocket drops & stale state | ⚠️ | book resync per docs; user stream resubscribe + reconcile (chaos-tested); no stale-data alert; serverShutdown ignored | S1 (alert), S3 |
| State drift & reconciliation | ⚠️ | 60 s reconcile, recon 0 diffs in tests; vanished orders stay open locally; unknown-status orders written off early; no production recon | S3 (+ hourly recon) |
| Rate limits & IP bans | ❌ | weight headers / Retry-After not used | S3 |
| Fee & dust accounting | ❌ | BTC fee dust can block EMA strategy; BNB fees ignored in PnL; perps funding n/a (spot) | S3 |
| Clock sync & timestamps | ✅ | -1021 resync, verified on staging | — |
| API changes & maintenance | ⚠️ | current user-stream method (listenKey removed 2026-02-20); symbol status / maintenance not handled | S3 |
| 24/7 uptime & security | ⚠️ | secrets encrypted, ports localhost-only; strategies stay stopped after restart (no alert); no backups; no withdraw-disabled key check; IP whitelist needed on mainnet | S1 (alert, backup), S3 (key check) |
| Emergency kill switch | ⚠️ | halt ≈0.3 s (5/5); per-strategy limits; daily limit resets on restart; no account-wide cap; no spread-spike breaker; halt lost on engine restart | S1 (halt persists), S3 |

## Hardest part — market edge, quant, survival

| Item | Status | Detail | Plan |
|---|---|---|---|
| Overfitting / curve-fitting | ⏳ | in-sample 2020–2023, out-of-sample 2024→ | S2 |
| Look-ahead & survivorship bias | ✅ / n/a | no look-ahead found; BTC only | — |
| Unrealistic backtest fills | ⚠️ | strict trade-through (conservative); no queue position/impact; candle-based | S2 caveat |
| Slippage & spread widening | ⚠️ | fixed slippage bps; no spread model | S2 caveat |
| Fee drag | ❌ | EMA×RSI on 1m likely negative after fees | S2 |
| Regime changes | ⏳ | study spans 2020–2025 regimes; no regime detection | S2 |
| Alpha decay | ❌ | only measurable by long paper trading | after S2 |
| Adverse selection | ❌ | passive entry fills mostly when the signal fails | S2/S3 |
| Leverage & liquidation | n/a | spot only, no margin | — |
| Tail risk (hacks, depegs, flash crashes) | ❌ | only kill switch + small account; add USDT-depeg stop, flash-crash breaker | S3 |
| Position sizing & drawdown psychology | ⚠️ | per-strategy limits; first real run capped at $40; no account-wide loss cap | S3 |

## Added to S3 from this checklist
- account-wide daily loss cap
- spread / flash-crash circuit breaker
- order expiry / re-pricing
- USDT depeg stop
