# Trading-bot risk checklist — VERIFIED 2026-12-20

Each item verified item-by-item (code read end to end, official Binance docs, test-only reproductions). Evidence: `2026-12-20-verify-exec.md` (1–6), `2026-12-20-verify-ops.md` (7–12, test patch `2026-12-20-verify-ops-tests.patch`), `2026-12-20-verify-quant.md` (13–23, scripts in `verify-quant/`).
Legend: ✅ satisfied · ⚠️ partly · ❌ not satisfied · n/a. Plan: **S1** safety fixes (after QUICK #2) · **S2** profit study · **S3** real-money blockers (only if S2 finds an edge). Real money is blocked until every ❌ in S3 is ✅.

## Hard part — exchange, execution, infrastructure

| # | Item | Verdict | Proven gap (test/evidence) | Fix | Plan |
|---|---|---|---|---|---|
| 1 | Order precision & filters | ⚠️ | tick/step/minQty/minNotional OK for limits; maxQty, MARKET_LOT_SIZE, maxNotional, PERCENT_PRICE_BY_SIDE, MAX_NUM_ORDERS, symbol status unchecked; market precheck skips min notional; rules never refreshed (`precheck_gaps_max_qty_and_market_notional`) | parse all filters; refresh rules periodically | S3 |
| 2 | Partial fills & orphaned orders | ⚠️ | restart orphans OK (halt sweep + option B); orders never expire; a partially filled resting buy blocks the exit forever (`partial_fill_rests_forever`); in-flight order survives halt (`bug_order_in_flight_survives_halt`) | order TTL/re-price; re-check kill inside op lock | S3 |
| 3 | Post-only rejections | ⚠️ | -2010 handled, not resent; EMA does NOT retry next candle (`rejected_entry_is_not_retried_next_candle`); DCA counts the reject against max_buys | retry/re-price entry | S3 |
| 4 | Race conditions & duplicate orders | ❌ | timeout + -2013 → same id POSTed again, MARKET executes twice (`bug_market_timeout_then_2013_posts_twice`); -1006/-1007 with 4xx treated as not placed | never resubmit after unknown outcome; treat as unknown + reconcile | S3 |
| 5 | WebSocket drops & stale state | ⚠️ | reconnect/resync/resubscribe+reconcile OK; serverShutdown ignored (`server_shutdown_is_not_an_event`); no top-of-book age check (≤90 s stale prices); lag alert silent on no data | treat serverShutdown as disconnect; refuse signals on stale TOB; stale-data alert | S1 (alert), S3 |
| 6 | State drift & reconciliation | ⚠️ | one NotFound writes off a pending order, later fill dropped (`bug_unknown_outcome_written_off_then_fill_dropped`); vanished New stays open (`bug_vanished_order_stays_open_forever`); no production balance/recon check | ≥3 misses/30 s before write-off, allow undo; resolve vanished orders; hourly recon + alert | S3 |
| 7 | Rate limits & IP bans | ❌ | no backoff after 429 (next request 2 ms later); weight/order headers unread; 429'd halt cancel dropped and skipped by sweep | global limiter honouring Retry-After + weights; retry cancels | S3 |
| 8 | Fee & dust accounting | ❌ | BTC-paid buy fee leaves dust → position never flat → EMA/ML stop after 1st round trip (test); BNB fees ignored; BTC fees not in realized PnL; paper/backtest charge USDT only; fee rates from env | flat = below min tradable qty; account for fee asset; read account fee rates; paper/backtest model fee asset | S3 |
| 9 | Clock sync & timestamps | ⚠️ | NTP synced, recvWindow 5000, offset refresh 10 min; -1021 clears offset but no retry; -1021 on halt cancel treated as "gone" (test) | retry once after resync; don't treat -1021 as gone | S3 |
| 10 | API changes & maintenance | ⚠️ | user-stream method current; unknown JSON fields tolerated; symbol status (HALT/BREAK) not parsed; serverShutdown ignored; 5xx → unknown-outcome path (see 4) | parse symbol status; handle maintenance | S3 |
| 11 | 24/7 uptime & security | ⚠️ | restart unless-stopped, docker at boot, ports 127.0.0.1, AES-GCM keys, sound JWT; strategies stopped after any restart with no alert; no backups; key withdraw/IP restriction unchecked; root .env has plaintext testnet keys (test tools) | strategies-running alert; backups; key-permission check at startup | S1, S3 |
| 12 | Emergency kill switch & breakers | ⚠️ | halt ≈0.3 s; incomplete under 429/-1021/in-flight/900 ms cutoff, no re-sweep while halted; halt lost on engine restart; daily loss resets per start (lost 16 vs limit 10, no breach); no order-rate cap (1000/1000 pass); no account cap, auto-halt, spread/stale breaker | persist + re-send halt; re-sweep while halted; UTC-day loss across restarts; account cap; breakers | S1 (halt persists), S3 |

## Hardest part — market edge, quant, survival

| # | Item | Verdict | Evidence | Fix | Plan |
|---|---|---|---|---|---|
| 13 | Overfitting | ❌ | backtester runs one param set/one range; no sweep, split, or variant count (only ml/train.py walk-forward) | sweep + holdout tooling | S2 |
| 14 | Look-ahead & survivorship | ✅ / n/a | crashed-future test: fills/equity before cutoff identical (EMA 1m/15m/1h, DCA 1m/1h); BTC only | — | — |
| 15 | Unrealistic backtest fills | ⚠️ | strict trade-through OK; backtest drops passive orders when next open ≤ price (`sim.rs:101-105`) → 18–23% of EMA entries missing vs paper/live; no partials/impact | align sim with paper fill rule | S2/S3 |
| 16 | Slippage & spread | ⚠️ | taker-only fixed slippage, default 0 (engine + API); UI hint wrong; no spread/vol model | non-zero default; spread model | S2 |
| 17 | Fee drag | ❌ | round trip 20 bps vs median 1m move 3.2 bps; EMA 1m: 660 trips, −26 bps net/trip, −1.4%/month (−1.7% with 5 bps slippage) | longer intervals / fewer trades | S2 |
| 18 | Regime changes | ❌ | no trend/chop/vol gate; fixed params | regime filter | S2 |
| 19 | Alpha decay | ❌ | no equity/PnL metrics or live-vs-backtest drift monitor | PnL metrics + drift alert | after S2 |
| 20 | Adverse selection | ❌ | 15 min after EMA maker fill: −3.3 bps (1m), −4.4 bps (5m) vs −0.1 random; 71% of fill candles close below limit | different entry logic | S2 |
| 21 | Leverage & liquidation | n/a | spot-only verified: /api/v3 only, testnet hosts, long-only, no margin/futures/withdraw code | — | — |
| 22 | Tail risk | ❌ | no stop-loss; risk checked only at candle close; no stale-data guard, price/spread band, USDT-depeg check; exits are unprotected MARKET | stops, sanity bands, depeg stop | S3 |
| 23 | Position sizing & drawdown | ⚠️ | order/position/balance caps work; spot bounds loss to allocation; EMA 20% DD limit trips only via fee bleed (~13%/month on 1m); after breach live leaves BTC unmanaged, backtest keeps going (disagree); tripped state/peak lost on restart; no account cap | manage position on breach; persist risk state; account cap | S3 |

Summary: ✅ 1 · ⚠️ 11 · ❌ 9 · n/a 1 (+ survivorship n/a). Nothing here loses testnet money; all ❌ block real money.
