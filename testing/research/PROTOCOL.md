# Strategy research protocol (pre-registered 2026-12-20 — do not change during the search)

Goal: find a BTC/USDT spot strategy that beats buy-and-hold (B&H) out-of-sample, after costs, robustly — or show honestly that none was found. "Proof" here = passes every rule below AND the hidden holdout.

## Data
- Dev: `data/research/BTCUSDT-1h-dev.csv` (1h bars 2020-01-01 .. 2025-06-30 UTC; build: `nice -n 19 python3 -I testing/research/make_bars.py`, then the dispatcher moves the holdout file out of the repo). Resample with `lib.resample`.
- Holdout 2025-07-01 .. 2026-11-30: HIDDEN. Agents never load, download, inspect or reason from it (no data after 2025-06-30 from any source, including derived data like funding rates). Don't use the conclusions of docs/review/2026-12-21-backtest.md about 2024–2026 to tune anything.
- External data (funding rates, premium index, other symbols) only from https://data.binance.vision with checksums verified, truncated at 2025-06-30, stored under gitignored `data/research/ext/`.

## Rules for every reported number
- Use `testing/research/lib.py` (`run`, `metrics`, `walk_forward`, `block_bootstrap_pvalue`). Spot only: exposure in [0, 1], no leverage, no shorts. Decide at bar close, fill at next bar open (enforced by `run`). Multi-asset strategies (e.g. BTC/ETH/USDT rotation) may extend lib in a separate module with the identical cost and timing model.
- Costs: 10 bps fee + 5 bps slippage per side (lib defaults). Also report at 1.5× and 2× costs.
- Out-of-sample = walk-forward over dev: train 24 months, test 6 months, roll (first OOS bar 2022-01). Params are re-chosen per window from a grid fixed in advance; stitched OOS is the only performance that counts. In-sample numbers may be shown but never used for claims.
- Benchmark: B&H over the same OOS span, same costs.
- Count and report EVERY configuration and grid tried (multiple-testing honesty).

## Pass criteria (all required) → finalist for the holdout
1. Edge, one of:
   - **Return beat:** OOS CAGR > B&H CAGR, and block-bootstrap p ≤ 0.10 on excess log returns; or
   - **Risk-adjusted beat:** OOS Sharpe ≥ B&H Sharpe + 0.25, OOS CAGR ≥ 0.8 × B&H CAGR, and max drawdown ≤ 0.7 × B&H max drawdown.
2. ≥ 40 exposure changes OOS (≈ 20 round trips).
3. Still meets criterion 1 at 1.5× costs.
4. Robustness: perturbing each parameter ±20% (or one grid step), ≥ 70% of neighbours still have OOS Sharpe > B&H Sharpe.
5. Implementable in the engine later: uses only data available at bar close, market or passive orders on 1h+ bars, no lookahead in indicators.
- At most 3 finalists per research family, each specified exactly (signal, grid, walk-forward rule).

## Holdout (dispatcher only, once)
Each finalist is run once on the hidden period with the same walk-forward procedure (training uses only data before each test window), at 1× and 1.5× costs, vs B&H. Results are reported as-is; no re-tuning after seeing them. A strategy that passes dev and holdout is a candidate for weeks of paper trading in the engine; nothing goes near real money before that.

## Deliverables per family
`docs/research/<family>.md`: verdict first (plain language), table of finalists (OOS metrics vs B&H at 1×/1.5×/2× costs, p-value, trades, robustness %), every config/grid tried with counts, what failed and why, caveats. Code in `testing/research/<family>/` (stdlib Python only, run with `python3 -I`, under `nice -n 19`).
