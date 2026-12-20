# Verify ops checklist items 7-12 (2026-12-20)

Method: I read every code path end to end and checked against the official Binance docs (raw github.com/binance/binance-spot-api-docs: rest-api.md, web-socket-streams.md, CHANGELOG.md). I read the compose files and alert rules, and ran `docker inspect` read-only. I wrote test-only code in a throwaway worktree (`verify-ops`, since removed) and ran it under `nice -n 19 cargo test -j2`. The patch with all 8 tests is kept at
/tmp/claude-1000/s/582602513449/scratchpad/verify-ops-tests.patch (apply with `git apply` to re-run). A test that fails means it proved a gap.

Tests written. 7 failed, each proving a gap, and 1 passed, confirming the expected behaviour:

| Test | Crate | Result |
|---|---|---|
| verify_ops_halt_cancel_under_rate_limit_leaves_order_open | exec/tests/live_fake.rs | FAIL: `cancel_all returned 0 orders, remote status new, cancel calls 1, local open 1` |
| verify_ops_no_backoff_after_rate_limit | exec/tests/live_fake.rs | FAIL: place_order called inside the Retry-After window |
| verify_ops_halt_cancel_minus_1021_silently_skipped | exec/tests/live_fake.rs | FAIL: `-1021 on halt cancel: cancel_all 0 orders, remote new` |
| verify_ops_429_does_not_gate_next_request | market trade.rs tests | FAIL: next request sent 2.1 ms after a 429 |
| verify_ops_cancel_minus_1021_is_not_retried | market trade.rs tests | FAIL: `Err(Rejected{-1021})`, 1 exchange call (offset invalidated, so only the next call resyncs) |
| verify_ops_btc_fee_dust_blocks_rebuy | strategy ema_cross_rsi.rs | FAIL: `dust 0.00000877 BTC`, `buys with clean exit = 5, with BTC-fee dust = 1` |
| verify_ops_dust_close_rejected | risk/tests/verify_ops.rs | PASS (proves the reject): `BelowMinimum "qty 0.00000877 rounds to 0 at step 0.00001"` |
| verify_ops_no_order_rate_limit | risk/tests/verify_ops.rs | FAIL: `1000/1000 back-to-back orders accepted at the same ts` |
| verify_ops_daily_loss_resets_on_restart | risk/tests/verify_ops.rs | FAIL: 16 lost on the same UTC day (limit 10) gives `breach None` after a new RiskManager |

---

## 7. Rate limits & IP bans: NOT SATISFIED (checklist ❌ is correct, and it is worse than written)

**Works**
- 429 and 418 map to `RateLimited{retry_after_ms}` (parse.rs:291-295).
- The `Retry-After` header is parsed (trade.rs:255-259, binance/mod.rs:129).
- A rate-limited submit is not blindly resubmitted (trade.rs:885 test). It becomes Rejected (live.rs:287).
- Steady-state weight is low: a 60 s reconcile costs about 6 + 20×(up to 8 myTrades windows) + 4 per missing order, against 6000/min.

**Fails**
- No consumer of `retry_after_ms`. Nothing reads `X-MBX-USED-WEIGHT-*` or `X-MBX-ORDER-COUNT-*`, and there is no shared governor (grep finds no use). Test verify_ops_429_does_not_gate_next_request: the next request goes out 2 ms after a 429. The docs say "When a 429 is received, it's your obligation as an API to back off", and repeated violations bring a 418 ban of 2 min to 3 days.
- None of these back off on 429: the periodic reconcile (live.rs:477-490, every 60 s), the per-signal `balances()` (runtime.rs:1466, weight 20), the subscribe-triggered reconcile, and the depth snapshot retry. The snapshot retry has its own 250 ms–30 s backoff but ignores Retry-After.
- **Can it exit when throttled? No.**
  - A 429 on a cancel during halt is logged ("live cancel failed") and dropped.
  - `cancel_all` reports 0 canceled. The order is still counted as tracked, so the halt sweep skips it (runtime.rs:834-842, 906). Neither halt nor the following reconciles retry it.
  - Proved by verify_ops_halt_cancel_under_rate_limit_leaves_order_open: the order stays `new` on the exchange after halt.
  - The halt `Halted{canceled_orders}` event under-reports, and the "Engine halted" alert looks fine.
- Urgent ClosePosition sells under 429 become Rejected, and the strategy retries only on the next candle.
- `since_ms` advances only on a fill (live.rs:198), so with no fills each reconcile scans up to 7 days (8 × weight 20).

**Severity (real money):** HIGH. It bites when volatility forces many calls, which is exactly when you need to cancel or exit. On mainnet the market data and trading share one IP budget.

**Smallest fix:**
- Add one `RateGate` in BinanceTestnet: after a 429/418, block non-cancel requests until `now + Retry-After` (or 60 s if absent). Track `X-MBX-USED-WEIGHT-1M` and pause at 80 %.
- Let cancels and `DELETE /api/v3/openOrders` (weight 1) bypass the soft gate, but never the 418 hard gate.
- In halt, after cancel_all, call `DELETE /api/v3/openOrders?symbol=` and repeat it on every reconcile while halted.

## 8. Fee & dust accounting: NOT SATISFIED (checklist ❌ is correct)

**Works**
- Live fills carry the real commission and asset: REST `commission/commissionAsset` (parse.rs:475-476, 580-581) and stream `n/N` (parse.rs:718-722).
- Base-asset fees reduce qty (position.rs:106-115). Quote fees reduce realized_pnl and quote_balance (position.rs:103-105, runtime.rs:1586-1588).
- Risk sizes buys with taker_bps (manager.rs:302-309), which is conservative.
- Paper and backtest charge maker or taker by liquidity (paper.rs:88, runner.rs:226-268).
- Perps funding: n/a (spot only).

**Fails**
- **EMA strategy gets stuck on dust: proved.**
  - Mechanism: a buy fee in BTC leaves an off-step qty. ClosePosition rounds down (manager.rs:264-268), which leaves dust (0.00000877 BTC in the test).
  - `is_flat()` is `qty == 0` (position.rs:50), so EmaCrossRsi takes the "holding" branch (ema_cross_rsi.rs:120-133). It only ever emits Sells, and risk rejects each one BelowMinimum (verify_ops_dust_close_rejected).
  - verify_ops_btc_fee_dust_blocks_rebuy: 5 buys with a clean exit against 1 with dust. The strategy is dead after the first round trip.
  - The ML strategy has the same pattern (`!is_flat()`, ml/mod.rs:205-209).
- BNB or other-asset fees are ignored completely. Position, quote_balance and risk equity all overstate (position.rs "fee in any other asset: no change"; runtime.rs:1586).
- Base-asset fees are not in realized_pnl or avg_entry. Realized PnL overstates by about fee×price per round trip. Equity stays right.
- Paper and backtest always charge the fee in quote (paper.rs:89, runner.rs:257), so they never produce dust. **Paper and backtest therefore cannot reproduce the live dust freeze.**
- The fee rate is static from env (config.rs:54-65), not read from the account commission (`GET /api/v3/account/commission`), and ignores the BNB discount.

**Severity:** HIGH for live trading of the EMA and ML strategies (silent freeze). MED for PnL reporting.

**Smallest fix:**
- Strategies: treat `qty < rules.step_size` (or below min_qty or min_notional) as flat. Pass a `dust_threshold` in StrategyContext, or add `Position::is_effectively_flat(rules)`.
- In paper/backtest, optionally charge the buy fee in base, to match live.
- Fold base fees into avg_entry. Reject or flag non-symbol fee assets (require "pay fees with BNB" to be off on mainnet).

## 9. Clock sync & timestamp errors: PARTLY (checklist ✅ is too generous)

**Works**
- Host NTP is synchronized (`timedatectl`: NTPSynchronized=yes).
- recvWindow is 5000 ms (trade.rs:34), as the docs recommend.
- Midpoint server-time offset, refreshed every 600 s (trade.rs:143-157, 275-288).
- -1021 invalidates the offset, so the next request resyncs (trade.rs:316-319). The test confirms the offset is cleared.
- The user stream resyncs before the first subscribe (user_stream.rs:233).

**Fails**
- The request that hit -1021 is not retried (verify_ops_cancel_minus_1021_is_not_retried: 1 call, error returned).
- **During halt, a -1021 on a cancel is treated as "already gone".** Core.cancel maps `Rejected` to NotOpen (live.rs:337-343), and cancel_all drops NotOpen silently, without even a warning (live.rs:654).
  - Proved by verify_ops_halt_cancel_minus_1021_silently_skipped: the order is still `new` after halt.
  - The same path catches any `Rejected` code on a cancel: -1021, -1022 (mapped to Auth separately), -1003 in a 4xx, and so on.
- A submit with -1021 becomes Rejected, which is correct (not placed). The strategy retries next candle.
- A user-stream reconnect signs with `time.current().unwrap_or(0)` (user_stream.rs:135) after the offset expires. Today that is masked by the 60 s REST reconcile.

**Severity:** MED. A normal NTP host rarely skews more than 1 s, but the halt hole is real.

**Smallest fix:**
- In `signed()`, on -1021: resync, then retry once. The timestamp is re-signed, so this is safe for cancels and queries. Submits are safe too, because -1021 means not placed.
- In Core.cancel, treat only -2011 / -2013 / NotFound as "already gone". Return other codes as an Exchange error so they are logged and retried.

## 10. API breaking changes & maintenance: PARTLY (checklist ⚠️ is correct)

**Works**
- The user data stream uses `userDataStream.subscribe.signature` (user_stream.rs:83). CHANGELOG: added 2025-08-12. The listenKey REST and WS methods were "no longer available starting from 2026-02-20". So it is current.
- `eventStreamTerminated` and `listenKeyExpired` lead to reconnect (user_stream.rs:118-127).
- 24 h drop, ping and idle handling with reconnect (ws.rs).
- Serde structs have no `deny_unknown_fields` (grep), and exchangeInfo filters are read as `Value`, so new fields are tolerated.
- Undecodable stream messages are logged, not fatal (user_stream.rs:192).

**Fails**
- Symbol `status` is never parsed (ExchangeSymbol has only symbol + filters, parse.rs:233-237). There is no TRADING, HALT, BREAK or CANCEL_ONLY gating.
- Rules are cached forever (runtime.rs:285-296), so a tick or step change, or a status change, is never seen.
- `serverShutdown` is ignored on both WS connections. The docs say "establish a new connection as soon as possible". It is in the WS API since 2026-03-09.
- Maintenance: 5xx and 503 map to Network, which goes down the "unknown outcome" path and then the timeout resubmit (trade.rs:447-474, the known double-order bug). There is no maintenance detection or pause, and no -1016 handling.
- An unknown future enum value in an order status or type fails decoding of that message. The message is skipped, not crashed on, which is acceptable.

**Severity:** MED. During BREAK or HALT, orders are simply rejected. The danger is 5xx storms, which combine with the resubmit bug.

**Smallest fix:**
- Parse `status` and refuse submits unless TRADING (allow cancels in CANCEL_ONLY).
- Refresh exchangeInfo hourly and on -1013.
- Reconnect on a `serverShutdown` event.
- Treat a run of 5xx as "venue degraded": pause submits and alert.

## 11. 24/7 uptime & security: PARTLY (checklist ⚠️ is correct)

**Works**
- Every staging container is `unless-stopped` (docker inspect), and docker is enabled at boot (`systemctl is-enabled docker` = enabled). Compose has healthchecks for postgres, engine, api, web, prometheus and grafana.
- Published ports are all on 127.0.0.1 (staging 3100/8180/3101/9190 confirmed live; engine and postgres not published).
- Credentials are AES-256-GCM in the DB (api/internal/crypto/box.go), and the DB enforces CHECK(testnet).
- `.env` and `.env.staging` are mode 0600 and gitignored.
- JWT: HS256, secret of at least 32 bytes, 12 h lifetime.
- No withdraw or transfer code path.

**Fails**
- **After a host reboot or engine restart:**
  - Containers come back, but API Reconcile stops every DB-active strategy with "engine restarted" (api/internal/store/events.go:228-231). Strategies do not resume.
  - Live orders stay on the exchange, unowned until a strategy restarts or a halt sweep runs.
  - No alert fires. rules.yml has 5 rules and none on `strategies_running`. "Engine disconnected" (noDataState Alerting, for 1m) only fires if Grafana is up during the outage, which it is not after a host reboot.
  - "Engine halted" uses noDataState OK, and `makerbook_halted` resets to 0 on restart, so the alert silently resolves.
- No backups (no pg_dump target). The encryption key exists only in `.env`.
- No withdrawal-disabled or IP-restriction check (grep for apiRestrictions/enableWithdrawals finds nothing). `/sapi` is not on testnet, so this is a mainnet requirement.
- The IP whitelist is a manual mainnet step.
- Root `.env` holds the testnet API key and secret in plaintext (variable names only were checked), used by testing/tools. That defeats the DB encryption for those keys. Acceptable for testnet only.
- Engine gRPC is plaintext and unauthenticated on the docker network.
- Container logs are not rotated.

**Severity:** HIGH (no alert after a restart, no backups). Before mainnet, also the key-permission check.

**Smallest fix:**
- Add a Grafana rule `makerbook_strategies_running < expected` or `changes(engine_run_id)`.
- Add an external heartbeat.
- Add a `make backup` target (nightly `pg_dump -Fc`) and keep an offline copy of `.env`.
- On mainnet, at startup call `GET /sapi/v1/account/apiRestrictions` and refuse unless enableWithdrawals=false and ipRestrict=true.

## 12. Emergency kill switch & circuit breakers: PARTLY (checklist ⚠️ is correct, but halt "completeness" is weaker than written)

**Works**
- The KillSwitch is a single AtomicBool checked in risk (manager.rs:178), in LiveExecutor.submit (live.rs:629) and in start_strategy (runtime.rs:470).
- Halt stops strategies, cancels through the executors and sweeps untracked "mb" orders, in parallel with a 900 ms budget (runtime.rs:798-866). The checklist's ≈0.3 s measurement is plausible.
- Per-strategy max_order_quote, max_position_quote and max_open_orders.
- Daily loss and drawdown are checked on every closed candle. A breach sets the strategy to Error and cancels its orders (runtime.rs:1437-1440, 1641-1647).
- The daily baseline resets at the UTC day boundary (manager.rs:348-352).

**Fails**
- **Halt is not complete:**
  - A 429 on a cancel leaves the order open (proved in item 7).
  - A -1021 or other `Rejected` code on a cancel is skipped silently (proved in item 9).
  - An in-flight submit that lands after the snapshot is not caught (live.rs:629-641).
  - The sweep future is dropped at 900 ms. Nothing re-sweeps while halted.
- **Halt is lost on engine restart.** KillSwitch is memory-only, and the API OnConnect hook pushes only credentials (api/cmd/api/main.go:140, grpcclient/status.go). halt_events is audit-only.
- **The daily loss limit resets on every strategy start.** day_start_equity = initial_equity (manager.rs:158-159). Proved by verify_ops_daily_loss_resets_on_restart: 16 lost in one UTC day against a limit of 10 gives no breach. Peak equity for drawdown resets too.
- **No account-wide cap.** Each strategy has its own manager, and nothing auto-halts the engine (the only `engine.halt` caller is gRPC, server.rs:288).
- **No order-rate breaker.** verify_ops_no_order_rate_limit: 1000/1000 accepted. In practice built-in strategies emit at most one signal per closed candle (the smallest interval is 1m), so a runaway is bounded at about 1 order/min/strategy. But max_open_orders does not bound market or IOC churn.
- **No spread-spike or stale-book breaker** (grep for "spread" finds no guard).
- Breach marks are candle close only: up to a full interval late on 1h candles.
- A breach does not flatten the position; it stops the strategy holding it.
- No alert for a strategy entering Error.

**Severity:** HIGH. Halt can report success with orders still open, a halt does not survive a restart, and the daily-loss limit can be reset.

**Smallest fix:**
- After a halt, `DELETE /api/v3/openOrders?symbol=` with retry until `openOrders` is empty, repeated by the reconcile loop while halted. Spawn the sweep instead of dropping it.
- In the API OnConnect hook, re-assert Halt when the last halt_events row is `halt`.
- On start, have the API send today's starting equity and peak, computed from the DB.
- Add an account-wide daily-loss check that calls `engine.halt`.
- Reject buys when `(ask-bid)/mid > max_spread_bps` or the book is older than N s.
- Add a per-strategy orders-per-minute cap.
