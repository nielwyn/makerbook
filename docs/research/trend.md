# Research: trend / momentum family (BTC/USDT spot, long or cash)

Rules: `testing/research/PROTOCOL.md` (pre-registered 2026-12-20). All numbers come from `testing/research/lib.py`. They are out of sample (OOS) and stitched by walk-forward: train 24 months, test 6 months, 7 windows, OOS 2022-01-01 .. 2025-06-30 (3.5 years). Costs are 15 bps per side unless the table says otherwise.

## Verdict: no finalist

None of the 9 trend/momentum strategies (72 grid configs) passes the protocol. **None beats buy-and-hold on return.** Every OOS CAGR is at or below B&H's +26.8%. The best, `trendvol` at +27.3%, is +0.5 pp above B&H, which is noise (p = 0.47). No strategy gets anywhere near p ≤ 0.10.

The family does reliably **cut risk**. Max drawdown falls from 67% to 33–45%, and Sharpe rises from 0.71 to 0.80–0.91. This holds across neighbouring parameters and survives 2× costs. Still, no strategy clears the pre-registered risk-adjusted bar: that bar needs Sharpe ≥ B&H + 0.25 = 0.96, and the best is 0.91 (`trendvol`). I did not loosen the bar or add grids after seeing results. Doing so would be the overfitting the protocol exists to prevent.

In plain terms, a trend filter does not make more money than holding BTC over 2022-01..2025-06. It made about the same with roughly half the drawdown. That is a real risk-control property, but it is not proven alpha, and nothing goes to the holdout from this family.

## Finalists

None. Closest misses, for reference only. They are not finalists and should not get holdout runs:

| Strategy | Cost | OOS CAGR | Sharpe | maxDD | p (1×/1.5×) | Changes | Robust | Fails |
|---|---|---|---|---|---|---|---|---|
| B&H | 1× / 1.5× / 2× | +26.8 / +26.8 / +26.7% | 0.71 | 67.4% | — | 1 | — | — |
| trendvol | 1× | +27.3% | 0.91 | 38.5% | 0.47 / 0.49 | 127 | 100% (6/6) | c1: Sharpe +0.20 < +0.25; return beat p ≫ 0.10 |
| trendvol | 1.5× / 2× | +25.8 / +24.3% | 0.88 / 0.84 | 39.4 / 40.3% | | | | |
| ens | 1× | +25.8% | 0.88 | 33.1% | 0.52 / 0.53 | 175 | 100% (2/2) | c1: Sharpe +0.17 |
| ens | 1.5× / 2× | +24.6 / +23.3% | 0.85 / 0.81 | 33.7 / 34.2% | | | | |
| ensvol | 1× | +25.3% | 0.88 | 33.4% | 0.52 / 0.53 | 179 | 100% (6/6) | c1: Sharpe +0.17 |

## Everything tried (9 walk-forward strategies, 72 grid configs, 32 perturbed-grid re-runs)

All grids are in `testing/research/trend/grids.py`. They were fixed before any OOS run and never edited. "Fixed>B&H" is for information only: it counts the grid configs that, held unchanged over the whole OOS span, beat B&H Sharpe. That count is not a protocol criterion, because hindsight picks the config.

| Strategy (signal tf) | Grid | n | OOS 1× CAGR/Sharpe/DD | 1.5× | 2× | p 1×/1.5× | Changes | Robust (neigh.) | Fixed>B&H Sharpe | Params chosen per window |
|---|---|---|---|---|---|---|---|---|---|---|
| tsmom (1d) | L ∈ {7,14,28,42,56,84} d | 6 | +25.8%/0.81/50.5% | +23.6/0.76/51.4 | +21.5/0.71/52.3 | 0.51/0.55 | 81 | 0% (2) | 5/6 | 28,56,56,56,56,28,42 |
| tsmom_ens (1d) | fixed {7,14,28,56,84} d, fractional | 1 | +22.9/0.82/38.6 | +19.9/0.74/40.1 | +16.9/0.66/41.6 | 0.56/0.62 | 482 | 50% (2) | 1/1 | fixed |
| sma: close > SMA | 1d n ∈ {20,30,50,100,150,200}; 4h n ∈ {120,300,600,1200} | 10 | +25.7/0.80/44.3 | +22.7/0.74/46.1 | +19.7/0.67/47.8 | 0.51/0.56 | 115 | 100% (2) | 8/10 | 4h300, 4h300, 1d100, 4h300, 4h1200, 4h300, 1d50 |
| emax: EMA fast > slow | 1d fast {5,10,20} × slow {50,100,200}; 4h fast {30,60,120} × slow {300,600,1200} | 18 | +15.6/0.58/52.6 | +14.8/0.56/53.1 | +14.0/0.54/53.5 | 0.67/0.69 | 33 | 25% (4) | 15/18 | changes every window |
| donchian (1d), trailing exit | n ∈ {20,30,55,100} × exit_frac ∈ {0.25,0.5} | 8 | −0.3/0.16/50.2 | −1.0/0.14/50.7 | −1.6/0.12/51.1 | 0.86/0.86 | 30 | 25% (4) | 1/8 | 20,20,100,100,55,20,20 |
| voltarget: min(1, tv/rv) | tv ∈ {.3,.4,.5,.6,.8} × vol lookback {14,30,60} d | 15 | +22.4/0.70/59.9 | +22.2/0.70/60.0 | +21.9/0.69/60.1 | 0.69/0.70 | 55 | 100% (4) | 14/15 | mostly tv 0.3, lookback 60 |
| trendvol: trend × vol target | trend {SMA50, SMA100, SMA200, TSMOM-ens} × tv {.4,.6,.8}, lookback 30 | 12 | +27.3/0.91/38.5 | +25.8/0.88/39.4 | +24.3/0.84/40.3 | 0.47/0.49 | 127 | 100% (6) | 12/12 | SMA50/.6, ens/.4, SMA100/.8 ×2, SMA200/.4, SMA50/.4 ×2 |
| ens: mean of SMA100, TSMOM28, Donchian55/27, EMA20/100 | fixed | 1 | +25.8/0.88/33.1 | +24.6/0.85/33.7 | +23.3/0.81/34.2 | 0.52/0.53 | 175 | 100% (2) | 1/1 | fixed |
| ensvol: ens × vol target 0.6/30 d | fixed | 1 | +25.3/0.88/33.4 | +24.1/0.84/33.9 | +22.8/0.81/34.5 | 0.52/0.53 | 179 | 100% (6) | 1/1 | fixed |

B&H over the same OOS span: CAGR +26.8%, Sharpe 0.71, maxDD 67.4% at every cost level, because it trades once.

How robustness was measured (criterion 4): every numeric grid axis was scaled ×0.8 and ×1.2 in turn (integers rounded), and the whole walk-forward was re-run. The count is the share of these neighbour runs with OOS Sharpe above B&H's 0.71. For fixed strategies, the lookback scale `k` (and `tv` and the vol lookback where present) was perturbed. Timeframe and trend type are categorical and were not perturbed.

## What failed and why

- **No return edge anywhere.** A long/cash filter is in cash about 45% of the time. Over 2022-01..2025-06 it avoided most of the 2022 bear market, but it gave back most of that gain through late re-entries and chop whipsaws in 2023–2025. Net result: CAGR about equal to B&H and p ≈ 0.5.
- **Risk-adjusted rule just missed.** DD ≤ 0.7× B&H (≤ 47.2%) and CAGR ≥ 0.8× B&H were met by sma, trendvol, ens, ensvol and tsmom_ens. The Sharpe gain (+0.09 to +0.20) never reached +0.25.
- **Breakouts were worst.** donchian chose a different channel in most windows, traded only 30 times, and finished flat.
- **The EMA crossover was unstable.** Walk-forward selection jumped between 18 configs, and the result was worse than almost any single fixed config (15/18 fixed configs beat B&H Sharpe, but the walk-forward did not). That is a selection-noise problem: with about 5–15 trades per 24-month train window, a train Sharpe ranks configs mostly by luck.
- **Single-lookback TSMOM was fragile.** Shifting the L grid by ±20% dropped Sharpe below B&H (robustness 0%).
- **Vol targeting alone** lowered exposure but not risk-adjusted return (Sharpe 0.70 vs 0.71). BTC vol clustering does not pay enough at this horizon to matter with exposure capped at 1.

## Caveats

- The OOS is only 3.5 years: one bear market (2022) and one bull run. Trend filters look best when a large bear market is in the sample. The CIs on Sharpe differences are wide (about ±0.5), and +0.20 is not distinguishable from 0.
- Multiple testing: 72 configs, 9 strategies and 32 robustness re-runs. Even a p = 0.10 result in one of 9 strategies would be expected by chance.
- Params are selected at 1× costs. The 1.5× and 2× rows re-cost the same targets and do not re-select.
- lib slices training data without history, so indicators warm up on an expanding window in the first N/5..N bars of each train slice (`signals.py` header). Test slices always have full history.
- Signals are computed on 1d/4h bars aligned to UTC and executed at the next 1h open. Turnover was controlled for fractional exposure by a fixed 0.10 rebalance band.
- Prior evidence that a trend filter improves BTC risk (e.g. Detzel et al. 2021 on MA ratios; Liu & Tsyvinski 2021 on 1–4 week TSMOM; Harvey et al. 2018 on vol targeting) matches what we see: lower drawdown, not higher return. These are cited from memory, not re-checked.
- I did not test shorting or leverage, because the protocol forbids them. Spot long/cash cannot profit from a falling market. It can only step aside.

## Reproduce

```
nice -n 19 python3 -I testing/research/test_lib.py
nice -n 19 ionice -c3 python3 -I testing/research/trend/test_signals.py   # causality self-test
nice -n 19 ionice -c3 python3 -I testing/research/trend/run.py            # ~7 min; writes testing/research/trend/out/*.json
```
