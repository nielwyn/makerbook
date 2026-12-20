# makerbook: market edge & survival checklist, verified item by item (2026-12-20)

Scope: the tooling and design only. Profitability is being studied elsewhere (docs/review/2026-12-21-backtest.md).
Data: the one month already in the repo, BTCUSDT 1m 2024-01 (44,640 candles, buy-and-hold +0.70%).
Method: read the code end to end. Then ran a scratch integration test (copy kept at `/tmp/claude-1000/s/582602513449/scratchpad/verify_quant.rs`; the worktree is removed) and stdlib Python analyses (`analyze.py`, `sig.py`). All of it ran under nice -n 19 with -j2. Docker, the API and testnet were not touched.
Artifacts kept: `/tmp/claude-1000/s/582602513449/scratchpad/out/{summary.tsv,fills.tsv,signals.tsv}`, `/tmp/claude-1000/s/582602513449/scratchpad/analyze.py`, `/tmp/claude-1000/s/582602513449/scratchpad/sig.py`.

Run settings: EMA defaults from the UI (9/21, RSI 14, buy ≤70, sell ≥80, 100 USDT per buy). DCA defaults from the UI (25 USDT every 24 candles, 5 bps below the close). Fees 10/10 bps. Slippage 0 or 5 bps. Initial balance 10k. Risk limits loose unless stated.

---

## 1. Overfitting / curve-fitting: NOT SATISFIED (rule strategies) / PARTLY (ML)
- Works: `ml/train.py:160-182` does walk-forward with rolling train/test windows in time order, no shuffling, and a 1-sample embargo, which is correct for a 1-candle label. The docstring warns against trading a model that doesn't beat the base rate out of sample.
- Fails:
  - The backtester (`runner.rs`, `backtest_svc.rs`, the API and the UI) runs one parameter set over one range. There is no sweep, no train/test split, no walk-forward, no holdout lock, and no deflated or multiple-testing-adjusted metric.
  - Nothing records how many variants were tried on the same range. Re-running in the UI until the curve looks good is the easiest workflow, and that encourages curve fitting.
  - The final ML model is fit on the most recent `--train` samples (`train.py:226`). Nothing stops a later backtest of that model over the same period, which would be in-sample.
  - The checklist entry "in-sample 2020–2023 / OOS 2024→" describes the other agent's study, not a property of the tool.
- Severity for real money: high. Any parameter picked in the UI is in-sample.
- Smallest fix: a `makerbook-sweep` bin, or a test-style harness, that takes a param grid plus a train range and a test range, picks on train, and reports test only. Store `n_variants_tried` per data range. Train ML up to a cutoff and refuse backtests that overlap the training window.

## 2. Look-ahead & survivorship bias: SATISFIED (survivorship n/a)
- Proven with a perturbation test. Every candle at or after T (mid-month, mid-hour) was replaced with a crashed, rescaled future. Every fill and every equity point before T stayed byte-identical, and final equity changed, so the test isn't vacuous.
  - EMA 1m: 652 fills / 22,033 equity points identical
  - EMA 15m: 59 / 1,468
  - EMA 1h: 15 / 367
  - DCA 1h: 16 / 367
  - DCA 1m: 100 / 22,033
- Why it holds:
  - Orders are stamped with the target candle's `close_time_ms` (`runner.rs:334-341`).
  - Only 1m candles with `open_time > created_ms` can fill them (`sim.rs:36-38`).
  - The fill phase runs before aggregation (`runner.rs:205` vs `:281`).
  - The aggregator emits only closed windows.
  - Strategies drop unclosed and duplicate candles (`strategy/src/lib.rs:62-76`).
  - Indicators return None until warmed up (EMA is seeded with the SMA).
  - Live warmup drops still-forming REST klines (`parse.rs:194-225`).
  - The existing `tests/lookahead.rs` also passes.
- Minor issues:
  - Live warmup feeds only `warmup+1` candles (`runtime.rs:683-701`), so the live EMA/RSI start from a short seed. Backtest values differ from live for the first ~100 candles: a divergence, not look-ahead.
  - The "forming" filter uses the local clock.
- Severity: none. Fix (optional): warm up with about 5× the slow period.

## 3. Unrealistic backtest fills: PARTLY
- Backtest model (`sim.rs`):
  - Takers fill at the next 1m open ± slippage, rounded against you.
  - Makers fill at the limit only when price trades strictly through it (`low < limit` / `high > limit`).
  - Fills are always full size. No queue, no partial fills, no market impact.
  - The book is synthetic: ±1 tick around the close, so 2 ticks wide (`runner.rs:300-313`).
- Paper (`paper.rs:186-221`): takers fill at the opposite best price with no depth walk. Makers fill when `ask < limit` or a trade prints `< limit`. Also full size.
- Strict-through is a fair stand-in for queue position on BTCUSDT. In this month, a bid at close−tick was touched without trading through in only 110 of 6,262 one-hour windows, so "at touch" vs "through" barely matters.
- Fails:
  - **Backtest and paper/live disagree on passive entries.**
    - In the backtest, a LimitMaker that is marketable at the first eligible open expires ("would immediately match", `sim.rs:101-105`).
    - The EMA entry is at bid = close−tick. Whenever the next open is ≤ that bid, the backtest drops the entry. That is 19.5% of all 1m candles and 18–23% of EMA buy signals (858 signals → 660 fills on 1m).
    - In reality, and in paper, that order was placed at the real bid, rests, and most likely fills as price ticks down: the classic adverse fill.
    - The measured 60-minute forward return of those dropped entries is too noisy to sign (−1.4 ± 4.1 bps on 1m). Still, the backtest models a different order lifecycle than production.
  - No partial fills and no size-dependent impact. Fine at 25–100 USDT, wrong above a few BTC.
  - Fills within a 1m candle have no ordering (OHLC only).
- Severity: medium (low at today's sizes).
- Smallest fix: in `sim_order`, treat a passive order as placed against the book at `created_ms` (the synthetic TOB). Only expire it if it would cross *that* book. Then let it rest, so a gap-down fills it at the limit (maker). Optional: an aggTrades-based fill mode for validation.

## 4. Slippage & spread widening: PARTLY
- Works: fixed `slippage_bps` applies to every taker fill, in both directions, with tick rounding against you (`sim.rs:40-47`). Makers get no slippage, which is correct.
- Fails:
  - **The default is 0.** It is 0 in the engine (`backtest_svc.rs:65`) and in the API (`api/internal/httpapi/validate.go:283`).
  - The UI label says "empty = engine config" (`BacktestForm.svelte:392`), but there is no engine config for slippage (grepped config.rs and .env.example).
  - No spread model: always 1 tick on each side of the close. No volatility- or depth-dependent slippage.
  - Paper takers fill at the touch with no slippage.
- Measured effect of slippage alone: EMA 1m goes from −1.40% to −1.73% per month at 5 bps.
- Severity: medium. Spread and impact on BTCUSDT at 100 USDT is roughly 0 in calm markets, but default-zero hides crash conditions.
- Smallest fix:
  - Default 2–5 bps and make it a real `MAKERBOOK_BACKTEST_SLIPPAGE_BPS`.
  - Optionally scale slippage with the 1m range, e.g. `k·(high−low)/close`, which has a median of 5.5 bps and a p99 of 39 bps this month.

## 5. Fee drag: NOT SATISFIED (accounting OK, strategies bleed)
- Works:
  - Fees are charged on every backtest and paper fill, in quote.
  - Maker/taker selection is correct: LimitMaker fills are maker, Market and marketable Limit fills are taker.
  - The pre-trade check reserves the taker fee (`manager.rs:298-305`).
- Round trip: maker buy 10 bps + market sell 10 bps = **20 bps**, plus slippage.

| Strategy | Round trips / month | Mean gross per round trip | Median gross | Net per round trip | Return at f0 / f10 / f10+s5 |
|---|---|---|---|---|---|
| EMA 1m | 660 | −6.2 bps | −12.1 bps | −26.2 bps | −0.08% / −1.40% / −1.73%. Fees 131.7 USDT on 10k |
| EMA 5m | 143 | −4.7 bps | — | −24.7 bps | — |
| EMA 15m | 59 | +4.9 bps | — | −15.1 bps | — |
| EMA 1h | 15 | −27.7 bps | — | — | — |
| EMA 4h | 1 | — | — | — | — |

- Buy-and-hold over the same month: +0.70%.
- Typical move: the median |1m| move is 3.2 bps and the median |60m| move is 23 bps. Only ≥1h horizons move more than the round-trip cost.
- Not a strategy matter, but a fill-rate one: DCA 1m posted only 198 of 1,860 scheduled buys, because resting orders block the next buy (B1 confirmed).
- Accounting gaps:
  - `win_rate` leaves out the buy fee, because it is booked to realized PnL at the buy (`position.rs:102-105`, `runner.rs:269`).
  - With a base-asset (BTC) fee, `qty -= fee` but realized PnL never subtracts the cost of that BTC (`position.rs:106-114`). Realized PnL is overstated by the fee, though equity is correct.
  - BNB fees are ignored (`position.rs:60`).
- Refuted: the claim in the 2026-12-20 review (B7) that "Sharpe is annualized from 1m returns" is wrong. It uses strategy-interval equity points and `interval.duration_ms()` (`metrics.rs:45-82`).
- Severity: high. EMA on 1m/5m loses 1–1.4% a month at retail fees.
- Smallest fix:
  - Block or warn when the expected move at the interval is smaller than k× the round-trip cost.
  - Add a fee-sensitivity column (f0/f7.5/f10) and gross-vs-net to the metrics.
  - Count buy fees in per-trade PnL. Book the cost of BTC fees in realized PnL.

## 6. Regime changes: NOT SATISFIED
- No trend/chop or volatility filter, and no adaptivity. RSI is only an entry/exit gate. The ATR indicator exists but only the ML features use it.
- Parameters are fixed for the life of a run.
- Severity: medium-high. Cross strategies are regime-sensitive by construction.
- Smallest fix: an optional regime gate in `EmaCrossRsi`, e.g. trade only when ADX or |EMA slope| or ATR% is above a threshold, or when the close is above a 200-period EMA. Then evaluate it per regime in the OOS harness from item 1.

## 7. Alpha decay: NOT SATISFIED
- Engine metrics (`bin/engine/src/metrics.rs:33-53`) track latency, WS, orders, fills, rejections, halted and running state. There is no equity, PnL, slippage or fill-rate metric.
- Grafana has no PnL panel and the alerts are plumbing-only (`deploy/grafana/provisioning/alerting/rules.yml`).
- Nothing compares live/paper against a backtest of the same window.
- Severity: high before real money. Decay would go unnoticed.
- Smallest fix:
  - Per-strategy gauges for equity, realized PnL, fees, fill rate and maker share, plus an equity-vs-buy-and-hold panel.
  - A nightly job that backtests each running strategy over its live window and alerts when the gap exceeds X% (also catches the fill-model divergence in item 3).

## 8. Adverse selection / toxic flow: NOT SATISFIED (present; the sim partly hides it)
- Measured (bps, mean ± standard error):

| Measure | EMA 1m (n=660) | EMA 5m (n=144) | Random-time baseline |
|---|---|---|---|
| Close 15 min after a maker buy fill, vs the fill price | −3.3 ± 1.2 | −4.4 ± 1.6 | ≈ −0.1 |
| Share of fills underwater after 15 min | 55% | 62% | — |
| Fill candle closes below the limit | 71% of fills (mean −1.8 bps) | — | — |

- So passive entries fill mainly as price moves through them.
- DCA: +3.3 ± 3.3 bps, not significant.
- The backtest drops the 18–23% of EMA entries where price gaps below the bid at the next open (item 3), which live would fill. So live adverse selection should be at least as bad as measured here.
- Design issues:
  - Entries are passive at the bid after a momentum signal, with no TTL (B1). The strategy gets filled when the signal fails and misses when it works.
  - Exits are Market (urgent), which pays taker fees on the way out.
- Severity: high for the EMA strategy.
- Smallest fix: make the EMA entry urgent (taker) or add a TTL of N candles plus a re-price/cancel. Backtest both versions, after the sim fix in item 3.

## 9. Leverage & liquidation: N/A (confirmed spot-only)
- The only signed endpoints are `/api/v3/{order,openOrders,account,myTrades,time}`. There is no `/sapi` margin, no `/fapi` or `/dapi`, no `sideEffectType` and no `isIsolated` anywhere.
- Trading hosts are hard-limited to `*.testnet.binance.vision` (`trade.rs:24-32,96`).
- Long-only is enforced: a sell must be ≤ the position (`manager.rs:208-229`), and the sim/paper apply a shortfall check (`runner.rs:230-233`).
- No withdraw or transfer code.
- Severity: none.

## 10. Tail risk / black swans: NOT SATISFIED
- What exists:
  - Manual kill switch, about 0.3 s per the earlier tests, with a Grafana alert when halted.
  - Alerts on WS lag and engine disconnect.
  - Small allocations.
  - The risk manager trips on daily loss or drawdown.
- Missing:
  - **No stop-loss in any strategy.** Risk is checked only at the strategy's candle close (`runtime.rs:1436-1442`). A 1h strategy can't react to a crash inside the hour, and DCA never sells.
  - No stale-data guard. A frozen feed means no candles, so no risk checks at all. The TOB used for pricing has no age check (grepped: no stale/age logic in risk/runtime).
  - No price-sanity band: no check of signal price vs the last trade, no max spread, no deviation from a reference.
  - Urgent exits are unprotected MARKET orders, which sell into a flash-crash book.
  - No USDT-depeg monitor. All accounting is in USDT.
  - No handling of exchange outage or maintenance beyond reconnect.
- Severity: high for real money. Spot with no leverage keeps the worst case bounded at the position value.
- Smallest fix:
  - Run `risk.on_mark` on TOB/trade ticks, not only at candle close.
  - Halt the strategy if the TOB or candle is older than N seconds.
  - Reject orders when spread > X bps or price is more than Y% from the 1m VWAP.
  - Make urgent exits IOC limits at bid × (1−band) instead of MARKET.
  - Halt when the USDT/USDC (or USDT/DAI) price moves outside a band.

## 11. Position sizing & drawdown: PARTLY
- Sizing:
  - Fixed quote per signal, capped by `max_order_quote`, `max_position_quote` and free quote plus the taker fee (`manager.rs:283-305`).
  - Live also caps by the account's free USDT (`runtime.rs:1467-1480`).
  - Long-only spot, no leverage: the worst case is losing the position value, so risk of ruin is bounded by the allocation.
- Defaults (`validate.ts:117-140`): allocation 1000, EMA 100 per buy, max position 1000, daily loss 50, drawdown 20%.
  - EMA holds one 100 USDT position at a time. The 20% drawdown limit (200 USDT) can't be reached from a single position. It only trips on accumulated fee bleed: about 13% a month on 1m (132 USDT per month per 100-USDT-size round-trip stream), so after roughly 1.5 months.
  - DCA can reach a 1000 position with 100% BTC exposure, where 20% drawdown ≈ BTC −20%.
- Fails:
  - **Live and backtest behave differently after a breach.**
    - Live: `fail()` cancels orders, sets the strategy to Error and leaves the BTC unmanaged (`runtime.rs:1641-1648`).
    - Backtest: logs the breach and keeps running with buys blocked and sells allowed (`runner.rs:293-295`).
    - Proven with a scratch test: with drawdown 0.01%, the backtest ran to the end (44,640 equity points), made 4 buy fills instead of 660, and rejected 1,069 signals.
  - The tripped flag, peak equity and day baseline live only in memory. A restart builds a new `RiskManager` from current equity (`runtime.rs:704-712`), so a restart clears the trip and resets the drawdown peak.
  - No account-wide cap across strategies. Limits apply per strategy, and drawdown is diluted by the unallocated quote.
- Severity: medium-high.
- Smallest fix:
  - One breach policy shared by both: either "stop + hold + ntfy alert" or "flatten", implemented in a shared function that the backtest runner also calls.
  - Persist the trip, peak and day-start equity.
  - Add an account-level max loss and max BTC exposure.
  - Base the drawdown limit on the position as well as the strategy equity.

---

## Corrections to the existing docs
- checklist "Unrealistic backtest fills ⚠️ conservative": only partly conservative. The marketable-at-open expiry drops 18–23% of EMA passive entries that live would fill (item 3).
- checklist "Slippage: fixed slippage bps": true, but the default is **0** and the UI hint "engine config" refers to a config that doesn't exist.
- 2026-12-20-trading.md B7 "Sharpe annualized from 1m returns": wrong. It is annualized per strategy interval.
- B6 (breach leaves the position unmanaged; backtest differs) is confirmed by a test. B1 (deadlock) is confirmed: DCA 1m placed 198 of 1,860 scheduled buys. W3 (adverse selection) is confirmed by measurement.
