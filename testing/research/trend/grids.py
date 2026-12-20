"""PRE-REGISTERED grids for the trend/momentum family. Fixed 2026-12-20 before any out-of-sample
run; never edited after seeing results. Each entry = one walk-forward strategy: params are re-chosen
per window (best train Sharpe, lib default) from its grid. tf = signal timeframe in hours."""
from itertools import product

import signals as S


def _g(**axes):
    keys = list(axes)
    return [dict(zip(keys, vals)) for vals in product(*axes.values())]


STRATEGIES = {
    # 1) time-series momentum: long if close > close L days ago (1..12 weeks)
    "tsmom": (S.w_tsmom, _g(tf=[24], L=[7, 14, 28, 42, 56, 84])),
    # 2) multi-lookback TSMOM ensemble, exposure = fraction of {7,14,28,56,84}d lookbacks positive (fixed)
    "tsmom_ens": (S.w_tsmom_ens, _g(tf=[24], k=[1.0])),
    # 3) price above SMA, daily (20..200d) and 4h (120..1200 bars = 20..200d)
    "sma": (S.w_sma, _g(tf=[24], n=[20, 30, 50, 100, 150, 200]) + _g(tf=[4], n=[120, 300, 600, 1200])),
    # 4) dual EMA crossover, daily and 4h (same day-equivalent lengths)
    "emax": (S.w_emax, _g(tf=[24], fast=[5, 10, 20], slow=[50, 100, 200])
             + _g(tf=[4], fast=[30, 60, 120], slow=[300, 600, 1200])),
    # 5) Donchian breakout with trailing exit channel
    "donchian": (S.w_donchian, _g(tf=[24], n=[20, 30, 55, 100], exit_frac=[0.25, 0.5])),
    # 6) volatility targeting alone: w = min(1, tv / realized vol)
    "voltarget": (S.w_voltarget, _g(tf=[24], tv=[0.3, 0.4, 0.5, 0.6, 0.8], vlb=[14, 30, 60])),
    # 7) trend filter x vol target (trend: SMA n days, or TSMOM ensemble scaled by n)
    "trendvol": (S.w_trendvol, _g(tf=[24], trend=["sma"], n=[50, 100, 200], tv=[0.4, 0.6, 0.8], vlb=[30])
                 + _g(tf=[24], trend=["tsmens"], n=[1.0], tv=[0.4, 0.6, 0.8], vlb=[30])),
    # 8) equal-weight ensemble of SMA100, TSMOM28, Donchian55/27, EMA20/100 (fixed)
    "ens": (S.w_ens, _g(tf=[24], k=[1.0])),
    # 9) same ensemble x vol target 0.6 (fixed)
    "ensvol": (S.w_ensvol, _g(tf=[24], k=[1.0], tv=[0.6], vlb=[30])),
}

NON_NUMERIC = {"tf", "trend"}
