# Research family: external signals (funding rate, premium index, taker-buy imbalance, BTC/ETH rotation)

Protocol: `testing/research/PROTOCOL.md` (pre-registered 2026-12-20). All numbers come from `testing/research/lib.py`
(rotation uses `testing/research/external/rotation.py`, which uses the same cost and timing model and is tested against `lib.run`).
Raw output: `testing/research/external/results.txt`.

## Verdict

**No finalist. None of the 9 strategies beat buy-and-hold BTC out-of-sample.** Across 125 pre-registered grid points,
every walk-forward result has a lower Sharpe and a lower CAGR than B&H over 2022-01..2025-06.
Every p-value is ≥ 0.67. Nothing goes to the holdout.

- **Funding rate / premium index** (perp crowding). Going to cash when funding is high only skips some of the
  upside. Buying when funding is low (contrarian) lost money. Funding added to a trend filter made the trend
  filter worse: with the funding filter switched off, the "control" rows did better.
- **Taker-buy imbalance** from spot 1m data, as momentum or as reversal, on 1d or 4h bars. No signal survives
  costs. All of these strategies lost money out-of-sample.
- **BTC/ETH/USDT relative-strength rotation** cut max drawdown (42% vs 67%). But it gave up most of the return
  (CAGR +8.5% vs +26%) and fell apart at 1.5× costs. ETH lagged BTC badly over this period (ETH B&H −11% CAGR),
  so rotating into ETH mostly hurt.

## Finalists

None. Here is each strategy's walk-forward OOS result against BTC B&H, 2022-01-01..2025-06-30
(daily bars unless noted). B&H at 1×: CAGR +26.0%, Sharpe 0.70, maxDD 67.0%.

| strategy (grid size) | Sharpe 1× / 1.5× / 2× | CAGR 1× / 1.5× / 2× | maxDD 1× | exposure changes | p (1×) | robustness | fails |
|---|---|---|---|---|---|---|---|
| A funding crowd-exit, pct rank (12) | 0.52 / 0.51 / 0.50 | +14.2 / +13.8 / +13.5% | 67% | 15 | 0.93 | 0% | C1, C2, C3, C4 |
| A funding crowd-exit, absolute (6) | 0.60 / 0.60 / 0.60 | +19.5 / +19.3 / +19.0% | 67% | 9 | 0.87 | 0% | C1, C2, C3, C4 |
| B funding contrarian band (27) | −0.01 / −0.02 / −0.02 | −9.9 / −10.1 / −10.2% | 67% | 7 | 0.97 | 0% | all |
| C trend SMA + funding filter (18) | 0.54 / 0.50 / 0.46 | +13.7 / +12.1 / +10.5% | 51% | 67 | 0.68 | 33% | C1, C3, C4 |
| D premium-index crowd-exit (9) | 0.46 / 0.45 / 0.45 | +11.1 / +10.7 / +10.3% | 67% | 17 | 0.91 | 0% | all |
| E1 taker imbalance momentum (12) | −0.19 / −0.03 / 0.03 | −13.8 / −7.8 / −6.0% | 72% | 176 | 0.98 | 0% | C1, C3, C4 |
| E2 taker imbalance reversal (12) | 0.16 / −0.01 / −0.11 | −2.7 / −10.0 / −14.0% | 67% | 227 | 0.94 | 0% | C1, C3, C4 |
| E3 taker imbalance momentum, 4h (9) | 0.19 / −0.18 / −0.34 | −0.2 / −14.1 / −19.4% | 73% | 329 | 0.91 | 0% | C1, C3, C4 |
| R BTC/ETH/USDT rotation (20) | 0.41 / 0.24 / 0.28 | +8.5 / −0.5 / +1.7% | 42% | 205 | 0.77 | 0% | C1, C3, C4 |

Rotation benchmarks over the same span: ETH B&H CAGR −11.2%, Sharpe 0.18, maxDD 74%. 50/50 BTC/ETH buy-and-hold
(no rebalancing) CAGR +11.2%, Sharpe 0.47, maxDD 69%.

How to read the table:
- **Costs.** At 1.5× and 2× costs, the walk-forward is re-run with the higher cost in both training (parameter
  choice) and test. That is why the number of trades can change.
- **p-value.** Circular block bootstrap with 30-day blocks (30 bars on 1d, 180 bars on 4h).
- **Robustness.** Each numeric parameter's whole grid is scaled by ×0.8 and ×1.2 and the walk-forward is re-run.
  The figure is the share of these perturbed grids whose OOS Sharpe beats B&H's.

### Fixed-parameter diagnostic (not a claim)

Each grid point is run with fixed parameters over the whole OOS span. Selecting from this view would be
overfitting. It is shown only to describe the grid.

| strategy | grid points beating the B&H Sharpe | best point (OOS Sharpe) |
|---|---|---|
| A pct | 0/12 | n=14, q_hi=0.95 (0.66) |
| A abs | 1/6 | n=7, hi=0.0003 (0.71, 7 trades: essentially B&H) |
| B | 0/27 | n=14, q_lo=0.5, q_hi=0.8 (0.35) |
| C | 10/18 | **l=200 with the funding filter OFF** (1.06). The funding filter does not add value; the SMA trend belongs to the trend family. |
| D | 0/9 | n=3, q_hi=0.9 (0.51) |
| E1 | 2/12 | n=14, q=0.3 (0.83), not picked by walk-forward |
| E2 | 0/12 | n=7, q=0.7 (0.58) |
| E3 | 1/9 | n=18, q=0.3 (0.72) |
| R | 0/20 | l=60, absf, band=0.05 (0.49) |

Walk-forward does not pick the best fixed points, even where they exist (C, E1). The parameters chosen in
training do not carry over to the test windows, which is the overfitting failure the protocol guards against.

## Everything tried (multiple-testing count)

All grids are in `testing/research/external/grids.py` and were fixed before any OOS run.
- **125 pre-registered grid points** in 9 grids, each run through walk-forward at 3 cost levels.
- **590 extra grid points**, run only as the ±20% robustness neighbours.
- No grid was added or changed after seeing results.

Walk-forward setup:
- Train 731 daily bars (2020-01-01..2021-12-31), then test 182 bars (about 6 months), and roll.
- Parameters are chosen by in-sample Sharpe.
- The first OOS bar is 2022-01-01. There are 8 windows; the last one is 3 days.
- On 4h bars, all window lengths are ×6.

| id | rule (target exposure) | grid |
|---|---|---|
| A_fund_crowd_pct | 0 if pct-rank(mean funding over N days) > q_hi, else 1 | n ∈ {1,3,7,14} × q_hi ∈ {0.8,0.9,0.95} |
| A_fund_crowd_abs | 0 if mean funding over N days > hi (per 8h), else 1 | n ∈ {3,7} × hi ∈ {0.0002,0.0003,0.0005} |
| B_fund_band | 1 if pr ≤ q_lo, 0 if pr ≥ q_hi, else keep the previous state | n ∈ {3,7,14} × q_lo ∈ {.2,.35,.5} × q_hi ∈ {.65,.8,.95} |
| C_trend_fund | 1 if close > SMA(l) and not (funding pr > q_hi) | l ∈ {50,100,200} × n ∈ {3,7} × q_hi ∈ {.8,.9,off} |
| D_prem_crowd | as A_pct, using the mean 1h premium-index close | n ∈ {1,3,7} × q_hi ∈ {.8,.9,.95} |
| E1_taker_mom | 1 if pr(imbalance over N days) > q | n ∈ {1,3,7,14} × q ∈ {.3,.5,.7} |
| E2_taker_rev | 1 if pr(imbalance) < q | same as E1 |
| E3_taker_mom_4h | E1 on 4h bars, N in 4h bars | n ∈ {6,18,42} × q ∈ {.3,.5,.7} |
| R_rotation | hold whichever of BTC/ETH has the higher L-day return. absf: USDT if the best return ≤ 0. Switch only if the lead > band. | l ∈ {7,14,30,60,90} × absf ∈ {T,F} × band ∈ {0,0.05} |

Definitions:
- **imbalance** = (taker buy − taker sell) / volume. It comes from spot 1m klines (column 10, taker-buy base
  volume), aggregated to 1h.
- **pr** = percentile rank within the trailing 365 days, including today. It needs at least 90 days of history;
  before that, the strategy is invested.
- **Feature timing.** A bar's features use only data stamped before that bar's close. Funding settlements count
  only if they fall strictly before the close. Causality is asserted in `test_external.py`: features are
  recomputed on truncated history and must match.

## What failed and why (dev data only)

- **Funding / premium (A, B, D).** High-funding days rarely came in 2022–2025, so A and D trade 9–17 times. That
  is below the 40-trade minimum, and their exits mostly skipped rallies. B's contrarian state machine stayed in
  cash for long stretches of the 2023–24 uptrend, which is why it lost money.
- **Funding as a trend overlay (C).** The walk-forward kept switching the SMA length between windows. In the
  fixed-parameter view, removing the funding filter helped.
- **Taker imbalance (E1–E3).** It has a short horizon and flips often (126–329 changes). Gross edge is about
  zero, so costs make it negative; at 1.5× cost every variant loses money. Imbalance from Binance spot volume is
  also distorted during the zero-fee BTCUSDT period (2022-07..2023-03).
- **Rotation (R).** ETH underperformed BTC by roughly 37 percentage points a year over the OOS span. Short lookbacks
  (the 7-day pick in 2022–23) churn, with 205 exposure changes, each switch costing two sides. Drawdown fell to
  42%, but CAGR fell to a third of B&H's. That is short of the risk-adjusted criterion (needs Sharpe ≥ 0.95,
  CAGR ≥ 20.8%, maxDD ≤ 46.9%).

## Caveats

- **Small sample.** The OOS span is one 3.5-year path containing one bear market and one bull market; 30-day
  bootstrap blocks give about 42 independent blocks.
- **No survivorship issue** for BTC and ETH. The rotation universe was fixed in advance to these two coins.
- **Perp data quality.** Funding and premium cover 2020-01 onward. Funding settles every 8h for this whole
  period; no interval changes were seen.
- **Scaling costs.** Costs are scaled by monkey-patching `lib.run`'s defaults inside `run_all.py`; lib.py itself
  is unmodified.
- **Rotation cost.** A BTC→ETH switch is costed as two legs via USDT, which is conservative: the ETHBTC pair
  would be one leg.
- **50/50 benchmark** is plain buy-and-hold of both coins, not rebalanced.
- **Holdout.** No data from on or after 2025-07-01 was downloaded, opened or used. The BTC 1m zips for later
  months exist locally, but the code filters them out by filename and timestamp (`data.py`, `features.py`), and
  the holdout guard raises an error if such data shows up.

## Data

Downloaded from https://data.binance.vision, each file SHA-256 verified against its `.CHECKSUM`
(`testing/research/external/fetch.py`), months 2020-01..2025-06, stored in the gitignored `data/research/ext/`:
- `futures/um/monthly/fundingRate/BTCUSDT`: 66 files
- `futures/um/monthly/premiumIndexKlines/BTCUSDT/1h`: 66 files
- `spot/monthly/klines/ETHUSDT/1h`: 66 files

The BTCUSDT 1m spot zips already on disk (2020-01..2025-06, 66 files) were verified against the official
checksums. All matched. Their 1h volume equals the dev CSV exactly.

## Reproduce

```
nice -n 19 ionice -c3 python3 -I testing/research/external/fetch.py      # download + verify
nice -n 19 ionice -c3 python3 -I testing/research/external/data.py       # derived series
nice -n 19 python3 -I testing/research/external/test_external.py         # self-test
nice -n 19 ionice -c3 python3 -I testing/research/external/run_all.py > testing/research/external/results.txt
```

The full run takes about 15 s and is deterministic.
