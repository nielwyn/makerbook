"""PRE-REGISTERED grids for the external-signal family. Fixed 2026-12-20 BEFORE any
out-of-sample run; not to be edited after results are seen (any later addition must be
reported as a new, separately counted grid).

Bars: daily (UTC 00:00 aligned, lib.resample(b, 24)) unless stated; E3 uses 4h.
Walk-forward: train 731 daily bars (2020-01-01..2021-12-31), test 182 bars (~6 months), roll;
score = train Sharpe (lib default). 4h: train 4386, test 1092 bars.
Percentile rank `pr` = rank of today's feature within its trailing 365-day history (incl. today),
needs >= 90 observations, else the strategy is invested (w = 1).
"""
from itertools import product


def g(**axes):
    keys = list(axes)
    return [dict(zip(keys, v)) for v in product(*axes.values())]


GRIDS = {
    # A: funding crowding exit — cash when trailing-N-day mean funding is in the top tail
    "A_fund_crowd_pct": g(n=[1, 3, 7, 14], q_hi=[0.80, 0.90, 0.95]),
    # A-abs: same with absolute 8h-rate thresholds (baseline rate 0.0001 = ~11% APR)
    "A_fund_crowd_abs": g(n=[3, 7], hi=[0.0002, 0.0003, 0.0005]),
    # B: contrarian band — long when funding pr <= q_lo, cash when >= q_hi, else keep state
    "B_fund_band": g(n=[3, 7, 14], q_lo=[0.20, 0.35, 0.50], q_hi=[0.65, 0.80, 0.95]),
    # C: trend (close > SMA L) AND not crowded (funding pr <= q_hi); q_hi=None = pure trend control
    "C_trend_fund": g(l=[50, 100, 200], n=[3, 7], q_hi=[0.80, 0.90, None]),
    # D: premium-index crowding exit (mean 1h premium close over N days)
    "D_prem_crowd": g(n=[1, 3, 7], q_hi=[0.80, 0.90, 0.95]),
    # E1: taker-buy imbalance momentum — long when imbalance pr > q
    "E1_taker_mom": g(n=[1, 3, 7, 14], q=[0.30, 0.50, 0.70]),
    # E2: taker-buy imbalance contrarian — long when imbalance pr < q
    "E2_taker_rev": g(n=[1, 3, 7, 14], q=[0.30, 0.50, 0.70]),
    # E3: E1 on 4h bars, n in 4h bars (1, 3, 7 days)
    "E3_taker_mom_4h": g(n=[6, 18, 42], q=[0.30, 0.50, 0.70]),
    # R: BTC/ETH/USDT relative-strength rotation on trailing L-day return;
    # absf: USDT when best momentum <= 0; band: switch asset only if lead > band
    "R_rotation": g(l=[7, 14, 30, 60, 90], absf=[True, False], band=[0.0, 0.05]),
}

TOTAL = sum(len(v) for v in GRIDS.values())
