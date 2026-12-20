# Research family: calendar / mean-reversion / regime (BTC/USDT spot, long or cash)

## Verdict

**No finalist. None of the 12 pre-registered strategy specs (214 configurations) beats buy-and-hold out-of-sample under PROTOCOL.md.** Nothing from this family goes to the holdout.

- **Calendar effects** (hour of day, session, day of week, weekend) have some gross edge at best. The US/EU/Asia session rule made +29.8%/yr gross against B&H's +26.8%. But they trade every day, and at 15 bps per side the costs wipe them out (−57% to −99% CAGR net). Long-only spot cannot harvest an intraday seasonal edge of a few bps per hour.
- **Short-horizon mean reversion** on 1h/4h (z-score and RSI dips, with or without the 200-day uptrend filter) either loses money (z-score) or makes far less than B&H (RSI +8%/yr vs +27%). The RSI variants do cut drawdown (31% vs 67%). Their Sharpe (0.45) is still below B&H (0.71), and only 36–42 exposure changes happened.
- **Volatility regime and volatility targeting** come closest, as did the drawdown stop. These are the only specs with OOS Sharpe above B&H. The margin is about 0.1, while the protocol requires +0.25. Bootstrap p is 0.39–0.51, far from 0.10. In plain terms, volatility targeting is a real but small risk reducer, not an edge that is proven here.

Plain-language answer for the owner: on 2022-01..2025-06 out-of-sample data, simply holding BTC was as good as or better than every rule in this family. The best ones mostly cut the 2022 crash and then gave back the gain by missing the 2023–24 rally.

## Near misses (none passes; shown for honesty, not as candidates)

OOS = stitched walk-forward 2022-01-01..2025-06-30 (7 windows; 24-month train, 6-month test; params re-chosen per window by train Sharpe). B&H over the same span is +26.8% CAGR, Sharpe 0.71, maxDD 67.4% at 1×, and 26.7% / 0.71 at 2×.

| Spec | Cost | CAGR | Sharpe | maxDD | p (excess) | Exp. changes | Neighbours > B&H Sharpe | Fails |
|---|---|---|---|---|---|---|---|---|
| VOL_TARGET | 0× (gross) | 30.7% | 0.82 | 54.1% | – | 128 | | |
| | 1× | 29.2% | 0.80 | 54.5% | 0.386 | 128 | 4/4 (100%) | C1: p>0.10; Sharpe +0.09 < +0.25; DD 0.81×B&H > 0.7 |
| | 1.5× | 28.5% | 0.79 | 54.7% | 0.416 | | | C3 |
| | 2× | 27.9% | 0.78 | 54.9% | – | | | |
| VOL_REGIME | 0× | 33.1% | 0.94 | 46.9% | – | 104 | | |
| | 1× | 27.2% | 0.82 | 48.4% | 0.511 | 104 | 2/4 (50%) | C1: p>0.10; Sharpe +0.11; C4 |
| | 1.5× | 24.4% | 0.76 | 49.1% | 0.558 | | | C3 |
| | 2× | 21.7% | 0.70 | 49.7% | – | | | |
| DD_STOP | 1× | 25.9% | 0.76 | 36.0% | 0.504 | **13** | 2/4 (50%) | C1 (Sharpe +0.05); C2 (13 < 40); C4 |
| | 1.5× / 2× | 25.5% / 25.2% | 0.76 / 0.75 | 36.2% / 36.6% | 0.509 / – | | | |
| MR_RSI | 1× | 8.4% | 0.45 | 30.7% | 0.725 | 36 | 2/8 (25%) | C1, C2, C4 |
| | 1.5× / 2× | 7.6% / 6.8% | 0.41 / 0.38 | 30.7% | 0.735 / – | | | |

Calendar-year OOS returns (strategy vs B&H, 1×): these show where the near misses come from.

| Spec | 2022 | 2023 | 2024 | 2025 H1 |
|---|---|---|---|---|
| VOL_TARGET | −50% vs −65% | +145% vs +156% | +71% vs +121% | +17% vs +15% |
| VOL_REGIME | −31% vs −65% | +108% vs +156% | +65% vs +121% | −2% vs +15% |
| DD_STOP | −31% vs −65% | +29% vs +156% | +121% vs +121% | +15% vs +15% |
| MR_RSI | −13% vs −65% | +10% vs +156% | +21% vs +121% | +15% vs +15% |

All of the near misses' advantage comes from 2022. That is one bear market, which is not a repeatable edge you can count on.

Walk-forward param choices were unstable for VOL_REGIME: side flipped from "low" to "high" after window 1, and n_days moved 7→30→7. This means selection was largely picking noise. VOL_TARGET switched target between 0.4 and 0.8. Its fixed-grid scan (no selection) shows that all 9 points have OOS Sharpe 0.71–0.87, at or above B&H. This is the one robust-in-sign result in the family. The size of the gain is small, and it grows as exposure gets lower: a classic volatility-managed effect that reduces risk at a similar return.

## Everything tried (pre-registered in `testing/research/meanrev/grids.py` before any OOS run; no addendum specs)

| Spec | Idea | Grid (count) | OOS CAGR 1× | Sharpe | maxDD | Exp. changes | Gross CAGR (0 cost) |
|---|---|---|---|---|---|---|---|
| SEAS_HOD | long in top-k UTC hours by trailing mean 1h return | lb_days {90,180,365} × k {6,12,18} (9) | −99.3% | −10.87 | 100% | 12048 | +17.5% |
| SEAS_SESSION | long only in fixed sessions A 00-08 / E 08-16 / U 16-24 UTC | 6 non-trivial subsets (6) | −56.6% | −1.60 | 94.9% | 2553 | +29.8% |
| SEAS_DOW | long on top-k weekdays by trailing mean daily return | lb_days {180,365} × k {3,4,5,6} (8) | −7.7% | 0.07 | 71.3% | 411 | +10.2% |
| SEAS_WKND | hold weekdays only / weekend only | 2 fixed rules (2) | −4.2% | 0.12 | 69.0% | 369 | +12.3% |
| MR_Z | z=(c−SMA_n)/SD_n; enter z<−k, exit z>exit_z; opt. 200-day trend filter | tf {1h,4h} × n {20,50} × k {1.5,2,2.5} × exit_z {0,1} × trend {0,1} (48) | −19.6% | −0.50 | 68.6% | 192 | −12.7% |
| MR_RSI | Wilder RSI(p); enter <lo, exit >hi; opt. trend filter | tf {1h,4h} × p {3,7,14} × lo {20,30} × hi {55,70} × trend {0,1} (48) | +8.4% | 0.45 | 30.7% | 36 | +10.1% |
| MR_Z_UP | buy-the-dip only in uptrend (z) | as MR_Z, trend=1 (24) | −2.8% | −0.02 | 41.1% | 172 | +4.7% |
| MR_RSI_UP | buy-the-dip only in uptrend (RSI) | as MR_RSI, trend=1 (24) | +7.3% | 0.42 | 30.7% | 42 | +9.2% |
| VOL_REGIME | in market when n-day realized vol below / above its m-day median | n {7,14,30} × m {90,180,365} × side {low,high} (18) | +27.2% | 0.82 | 48.4% | 104 | +33.1% |
| VOL_TARGET | exposure=min(1, target/annualised n-day vol), 0.10 rebalance band | target {0.4,0.6,0.8} × n {7,14,30} (9) | +29.2% | 0.80 | 54.5% | 128 | +30.7% |
| DD_STOP | exit on x drawdown from peak; re-enter on y bounce from trough | x {.10,.15,.20,.30} × y {.05,.10,.20} (12) | +25.9% | 0.76 | 36.0% | 13 | +26.6% |
| DD_BUY | contrarian: enter on ≥x drawdown from l-day high, exit when <x/2 | l {30,90} × x {.1,.2,.3} (6) | −5.5% | 0.01 | 58.8% | 18 | −4.8% |

**Total: 12 walk-forward specs, 214 grid configurations** (each evaluated in all 7 train windows). The MR_*_UP grids are subsets of MR_*, so there are 166 distinct configs.

Diagnostics run after the OOS results (not used for selection): 27 neighbour re-stitches (robust.py on VOL_REGIME, DD_STOP, SEAS_SESSION, VOL_TARGET, MR_RSI, MR_RSI_UP), 117 fixed-param OOS scans over the same six specs, and calendar-year splits (yearly.py). No grid, spec or rule was changed after seeing OOS.

## What failed and why

- **Costs vs turnover (calendar).** Hour and session rules change exposure 2.5k–12k times in 3.5 years. Even the best gross result (EU session, +29.8%/yr) cannot pay 30 bps a round trip every day. The gross excess over B&H was +3%/yr, which is worth about 1 bp per day. Day-of-week and weekend rules trade about twice a week and also lose their thin gross edge. This matches the literature, which finds strong periodicity in BTC *volatility and volume* but weak, non-persistent *return* anomalies (Baur et al. 2019, FRL; Aleti & Mizrach 2021, arXiv:2109.12142).
- **Mean reversion fights the trend.** Dip-buying at 1h/4h z-scores had negative gross returns. In a trending asset, a "dip" is often the start of a move down. The trend filter helped (MR_Z_UP gross +4.7% vs −12.7%) but not enough to cover about 172 trades of cost. RSI dips with a 4h RSI(14) were the only MR variant that was positive. They sit in cash about 80% of the time, so they miss most of the bull market.
- **Regime and drawdown rules are bear-market insurance.** They beat B&H in 2022 by sitting out part of the crash, then lag in 2023–24. The bootstrap p of about 0.4–0.5 says this outperformance is indistinguishable from luck over one cycle. DD_STOP also has too few trades (13) to judge.
- **Selection instability.** Chosen parameters flipped between windows (VOL_REGIME side, DD_STOP x from 0.10 to 0.30, MR_RSI trend on/off). With only 7 windows, the walk-forward mostly picks noise.

## Caveats

- One OOS span, 2022-01..2025-06, about one cycle: a −65% year followed by about +150% and +120% years. B&H is a very strong benchmark in that span. A family that mainly reduces risk can only win clearly if bears dominate.
- Robustness was measured by shifting each numeric param one grid step in every window, clamped at grid edges. Categorical params (session, side, mode) were not perturbed.
- 1.5× and 2× cost results re-price the 1×-selected exposures; they do not re-select at higher cost. B&H is costed identically.
- 200-day/365-day indicators warm up inside each 24-month train slice, because lib.walk_forward trains on the slice alone. This penalises long lookbacks in selection a little. OOS targets use the full history.
- Volatility targeting gives fractional exposure. That is implementable with market orders on daily bars, but each rebalance is a small order. Fee/dust effects are not modelled beyond 15 bps/side.

## Reproduce (repo root, about 2 min with 2 processes)

```
nice -n 19 python3 -I testing/research/test_lib.py
nice -n 19 ionice -c3 python3 -I testing/research/meanrev/test_strategies.py        # causality self-test
nice -n 19 ionice -c3 python3 -I testing/research/meanrev/run_wf.py                 # all specs -> meanrev/out/*.json
nice -n 19 ionice -c3 python3 -I testing/research/meanrev/robust.py VOL_TARGET      # per spec
nice -n 19 ionice -c3 python3 -I testing/research/meanrev/yearly.py VOL_TARGET VOL_REGIME DD_STOP MR_RSI
```
Files: `grids.py` (frozen grids), `strategies.py` (signals; coarse timeframes mapped back causally), `run_wf.py`, `robust.py`, `yearly.py`, `test_strategies.py`, `out/` (raw JSON results).
