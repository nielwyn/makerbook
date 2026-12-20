# Checklist verification: execution items 1-6 (2026-12-20)

Method: I read the code end to end, checked it against the official Binance spot docs (rest-api.md, errors.md, filters.md, web-socket-streams.md on github.com/binance/binance-spot-api-docs), and wrote tests in a throwaway worktree (since removed). Every test asserts the code's **current** behaviour, so a passing `bug_*` test means the bug is real. Paths are relative to `engine/`.

Tests written (all passed, which confirms each finding):
- `crates/exec/tests/verify_exec.rs`: 6 tests.
- `crates/market/tests/verify_checklist.rs`: 2 tests.
- `crates/market/src/binance/trade.rs`, test module: `bug_market_timeout_then_2013_posts_twice`.
- `crates/strategy/src/ema_cross_rsi.rs`, `verify_checklist::rejected_entry_is_not_retried_next_candle`.

Command: `nice -n 19 cargo test -j2 -p <crate> ...`. I used a separate CARGO_TARGET_DIR and did not touch docker, the API or the testnet.

---

## 1. Order precision & filters: PARTLY (the checklist is accurate)

**Works**
- `parse_symbol_rules` (crates/market/src/binance/parse.rs:252-281) parses PRICE_FILTER.tickSize, LOT_SIZE.stepSize/minQty, and NOTIONAL.minNotional (falling back to MIN_NOTIONAL).
- `SymbolRules::validate` (crates/domain/src/rules.rs:91-122) enforces the grid, minQty and minNotional for limit and LIMIT_MAKER orders.
- The risk check (crates/risk/src/manager.rs:265-321) rounds price and qty and validates them before submit. A user-set `max_order_quote` caps buy notional.
- `wire_decimal` normalises decimals (trade.rs:330).

**Fails**
- Not parsed or checked anywhere:
  - LOT_SIZE.maxQty
  - MARKET_LOT_SIZE
  - NOTIONAL.maxNotional / applyMinToMarket / applyMaxToMarket
  - PRICE_FILTER minPrice / maxPrice
  - PERCENT_PRICE_BY_SIDE
  - MAX_NUM_ORDERS
  - symbol `status`
- The market-order precheck skips min notional entirely (crates/exec/src/live.rs:241-248). The risk check uses the touch price as the reference, but `LiveExecutor::submit` itself lets a market order through without it.
- Test `precheck_gaps_max_qty_and_market_notional`: a qty of 100000 BTC and a 0.4 USDT market order both pass the precheck and are sent (places == 2).
- Sells have no max cap, because `max_order_quote` applies only to buys (manager.rs:278).
- Rules are fetched once per executor and never refreshed, not even on a -1013 rejection (runtime.rs:285-296 and 387-391 for live; the executor lives until the process exits).

**Severity for real money:** LOW-MED. Binance enforces every filter server-side, so the failure mode is a reject, not a loss. The real risks are a tick-size change while the bot is running (every order is rejected until restart) and a silent freeze on MAX_NUM_ORDERS.

**Smallest fix**
- Parse maxQty, maxNotional and PERCENT_PRICE_BY_SIDE into SymbolRules, and check them in validate and in the market precheck.
- Re-fetch exchangeInfo hourly and on any -1013.
- Refuse to trade unless status == TRADING.

## 2. Partial fills & orphaned orders: PARTLY (claim mostly accurate; the halt fix has a hole)

**Works**
- Partial fills are tracked per fill_id with overfill protection (crates/exec/src/order_state.rs:94-136).
- Fill-driven statuses (live.rs:157-171).
- Orphans left by an engine restart:
  - `warm_live` plus the `forward_unowned` forwarder (runtime.rs:446-462, 1222-1260) record their fills.
  - `set_owned` hands them back to the strategy when it restarts.
  - The halt sweep cancels untracked `mb*` orders (runtime.rs:866-931).

**Fails**
- **An order can stay open with no expiry or re-pricing.**
  - Buys are LIMIT_MAKER GTC at the bid (manager.rs:244-246).
  - EMA returns no signals at all while `open_orders > 0` (crates/strategy/src/ema_cross_rsi.rs:117), and DCA does the same (dca.rs:89).
  - So a buy that fills 10% and hangs freezes the strategy, including its sell exits: the partial BTC position cannot be sold while the rest of the buy rests.
  - Test `partial_fill_rests_forever`: PartiallyFilled stays open through 3 reconciles. The existing `no_signal_with_open_orders` test covers the strategy side.
- **Halt does not guarantee zero open orders.** Test `bug_order_in_flight_survives_halt`:
  - A submit is in flight; halt runs `cancel_all`.
  - The cancel arrives first and gets -2011, so the order is marked NotOpen. The order then lands as NEW.
  - Reconcile does not cancel it, and nothing does while halted.
  - Cause: the kill check sits in `Executor::submit` before the `op` lock and before place_order (live.rs:634-638), so a submit queued behind a reconcile also gets through after halt.
- The halt sweep and cancels run under a 900 ms timeout that drops the future (runtime.rs:850-858). Failed cancels are never retried.

**Severity for real money:** HIGH for the freeze. It leaves unexitable exposure with no stop, which is the classic 10%-fill-and-hang case. MED for the halt hole.

**Smallest fix**
- A per-order TTL (for example N candles): cancel or re-price on expiry. For EMA, allow sell signals when holding even with an open buy, by cancelling the buy first.
- Re-check the kill switch after taking the `op` lock in Core::submit.
- While halted, call `DELETE /api/v3/openOrders?symbol=` on every reconcile.

## 3. Post-only (LIMIT_MAKER) rejections: PARTLY (the checklist's ✅ "retried next candle" is wrong for EMA)

**Works**
- -2010 "Order would immediately match and take." comes back as HTTP 4xx. It is mapped to `Rejected` (parse.rs:297-305) and becomes local Rejected with the reason (live.rs:287-298).
- The strategy gets `RiskRejected` and has no dangling open order, and the order is not auto-resent. The docs confirm the meaning (errors.md -2010).

**Fails: what happens to the strategy afterwards**
- EMA×RSI buys only on the single cross-up candle (`up = pf <= ps && f > s`, ema_cross_rsi.rs:111). A rejected entry is therefore dropped, not retried.
- Test `rejected_entry_is_not_retried_next_candle`: across 30 candles after the cross, with fast > slow and RSI < 99, only 1 buy signal appears.
- DCA increments `buys_emitted` before submit (dca.rs:95), so a rejected buy uses up one of `max_buys` and waits a full period.
- Entries are priced at the bid from top of book, which can be stale by up to the WS idle timeout (see item 5). That makes -2010 more likely in fast markets.

**Severity for real money:** LOW. It means missed trades rather than losses, but it biases live behaviour against the backtest, which assumes the entry happens.

**Smallest fix**
- Retry once on -2010 with a re-read top of book (price = bid − 1 tick), or keep the entry signal armed for K candles.
- Update checklist.md.

## 4. Race conditions & duplicate orders: NOT SATISFIED (the claimed bug is confirmed, plus two more)

**Works**
- clientOrderId is "mb"+UUIDv7 (34 chars).
- `Core::submit` is idempotent per id (live.rs:258-263), and submits and reconciles are serialised by the `op` lock (live.rs:85, 256, 396).
- "Duplicate order sent." leads to get_order (trade.rs:451).
- Strategy tasks are single-threaded.

**Fails**
- **Double execution.** `place_order` (crates/market/src/binance/trade.rs:447-475) handles a Timeout or Network error (5xx is mapped to Network, parse.rs:296) with an immediate GET. If that returns -2013, it POSTs again with the same id.
  - Docs (rest-api.md): newClientOrderId is "A unique id among open orders ... Orders with the same newClientOrderID can be accepted only when the previous one is filled". On a 5xx the execution status is "UNKNOWN and could have been a success".
  - So a filled MARKET sell, or a quickly filled maker order, gets executed a second time.
  - Test `bug_market_timeout_then_2013_posts_twice`: 2 MARKET POSTs with the same id. The existing `timeout_then_not_found_resubmits_once` test asserts this behaviour as intended.
- **-1006 / -1007** ("execution status unknown", errors.md) arriving with any 4xx (400/408) map to Rejected. live.rs:287 then treats the order as "definitely not placed".
  - Test `minus_1006_1007_with_4xx_map_to_rejected`.
  - Test `bug_minus_1007_treated_as_definitely_not_placed`: local Rejected while the exchange order is open, and reconcile cannot revive it.
- **Strategy-level double submit.** On an unknown outcome, submit returns Err and the strategy records a reject (runtime.rs:1452-1460). The PendingNew order is not in `self.open`, so its reserved quote and open count are not deducted.
  - The EMA market sell (ClosePosition) fires on every candle with RSI ≥ sell_min. If the first sell's fills have not arrived, the next candle sends another sell with a new id.
  - It is bounded by spot balance, but a testnet or mainnet account holding extra BTC (other strategies) would sell it.

**Severity for real money:** HIGH.

**Smallest fix**
- Never resubmit after an unknown outcome. Return Err(Timeout) and leave the order PendingNew.
- Map -1006/-1007 to the unknown path for every HTTP status.
- In StrategyTask, insert the PendingNew order into `self.open` when submit returns ExecError::Exchange.

## 5. WebSocket drops & stale state: PARTLY (checklist accurate)

**Works**
- Market WS (crates/market/src/binance/ws.rs:158-230):
  - A 90 s idle timeout, close or read error leads to reconnect with backoff, emitting one Disconnected.
  - The feed resets the book and publishes TOB=None on disconnect (feed.rs:171-175, book.rs:249), so the risk check refuses priced orders until the book resyncs.
  - Book sync follows the documented U/u/lastUpdateId steps, and a gap triggers a refetch (book.rs; matches web-socket-streams.md).
- User stream:
  - It uses the current `userDataStream.subscribe.signature` method.
  - It handles the 90 s idle timeout and eventStreamTerminated.
  - Every resubscribe emits Subscribed, which reconciles every executor (runtime.rs:1290-1297).
  - Missed fills are recovered through myTrades since the last fill, deduplicated by fill_id (live.rs:371-393).
  - A periodic 60 s reconcile is the backstop.

**Fails**
- `serverShutdown` is parsed as Ok(None) on both connections (test `server_shutdown_is_not_an_event`), so it is ignored. web-socket-streams.md says to reconnect "as soon as possible".
- There is no stale-data detection on a socket that stays open but goes silent:
  - The TOB is kept for up to 90 s.
  - The risk check never checks `tob.ts_ms` age (manager.rs:234-242).
  - The Grafana WS-lag alert has `noDataState: OK` (deploy/grafana/provisioning/alerting/rules.yml), so total silence does not alert.
- Candles missed during an outage are not backfilled, so indicators skip bars.
- The user-stream reconnect signs with `time.current().unwrap_or(0)` (user_stream.rs:135). After 600 s without REST traffic the offset has expired, and if the clock is skewed resubscribe fails in a loop. Errors there are only logged (user_stream.rs:215-226).

**Severity for real money:** MED. Fills are not lost thanks to reconcile, but stale prices and blind periods are possible.

**Smallest fix**
- Treat serverShutdown as a Disconnected (reconnect immediately).
- Reject signals when `now - tob.ts_ms > 5 s`.
- Alert on `rate(makerbook_ws_lag_seconds_count[2m]) == 0` (noDataState: Alerting).
- Call `server_now()` before each resubscribe.

## 6. State drift & reconciliation: PARTLY (claims confirmed by test)

**Works**
- Reconcile runs at start, after every resubscribe and every 60 s (live.rs:395-475). It covers fills since the last fill, open orders, a lookup of each locally open order the exchange does not list, and owned-but-unseen ids.
- Restart path: the position comes from the DB, `settled_through_ms` prevents double-applying fills, and `set_owned` re-claims open DB orders.
- The API writes are idempotent.

**Fails**
- **Unknown outcome written off on the first miss.** A PendingNew order that gets NotFound once becomes Rejected (live.rs:449-463).
  - If it then appears, apply_order ignores it because the local order is terminal (live.rs:161-165).
  - Its fills fail with InvalidTransition and are only logged (live.rs:211-214, order_state.rs:117-122).
  - Test `bug_unknown_outcome_written_off_then_fill_dropped`: 0 fill events emitted, local open orders 0, exchange open orders 1 (partially filled).
  - Result: the position and DB are wrong, and an open order is invisible.
- **Vanished orders.** New and PartiallyFilled orders that get NotFound are never resolved.
  - Test `bug_vanished_order_stays_open_forever`: still New after 5 reconciles.
  - It counts toward open_orders, so it also triggers the item-2 freeze. The testnet's monthly reset would cause this.
- There is no automatic engine/DB/exchange balance reconcile in production; the recon only exists in the testing/ harness. Balances (outboundAccountPosition) are ignored.
- The shared executor's fill lookback is fixed when it starts (warm_live uses now − 24 h, runtime.rs:460). A strategy restored after more than 24 h of downtime can miss older fills, and its claimed order can stay New locally.

**Severity for real money:** HIGH. The first bug silently corrupts the position after a single timeout.

**Smallest fix**
- Require N≥3 misses over at least 30 s before rejecting an unknown-outcome order.
- Allow Rejected→New/PartiallyFilled/Filled when the reason is "not found on exchange".
- After N misses for New/PartiallyFilled orders, set Expired ("vanished") and alert.
- Add an hourly balance check against position + quote and alert on any difference.

---

## Note on checklist.md

- Item 3 is marked ✅ "retried next candle". That is false for EMA and only partly true for DCA (a rejected buy consumes one of `max_buys`). It should be ⚠️.
- Item 2 should also mention that a resting partial buy blocks sell exits, which is worse than the "can freeze" wording suggests.
- Items 1, 4, 5 and 6 are accurate.
