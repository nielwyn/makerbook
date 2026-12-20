"""PRE-REGISTERED grids for the calendar / mean-reversion / regime family.

Frozen 2026-12-20 BEFORE any out-of-sample (2022-01..2025-06) number was computed.
Do not edit after the first run of run_wf.py; any later idea goes into a NEW spec
listed under ADDENDUM with its own count (multiple-testing honesty).

Every spec is a separate walk-forward (train 24 months, test 6 months, roll; params
re-chosen per window by best TRAIN Sharpe = lib.walk_forward default score).
All strategies run on the 1h dev bars; coarser timeframes are built inside the
strategy with lib.resample and mapped back causally (strategies.py).
"""
from itertools import product


def _g(**axes):
    keys = list(axes)
    return [dict(zip(keys, vals)) for vals in product(*(axes[k] for k in keys))]


SPECS = {
    # ---- calendar / seasonality (effects estimated on trailing data only) ----
    # long during the k UTC hours with the best trailing-mean 1h log return over `lb_days`
    "SEAS_HOD": ("hod", _g(lb_days=[90, 180, 365], k=[6, 12, 18])),
    # long only in fixed UTC sessions: A=00-08, E=08-16, U=16-24 (all non-trivial subsets)
    "SEAS_SESSION": ("session", _g(sess=["A", "E", "U", "AE", "AU", "EU"])),
    # long on the k weekdays with best trailing-mean daily log return over `lb_days`
    "SEAS_DOW": ("dow", _g(lb_days=[180, 365], k=[3, 4, 5, 6])),
    # fixed weekend rules: hold only Mon-Fri, or only Sat-Sun (UTC days)
    "SEAS_WKND": ("weekend", _g(mode=["weekdays", "weekend"])),
    # ---- short-horizon mean reversion on 1h / 4h ----
    # z = (close - SMA_n) / SD_n ; enter z < -k ; exit z > exit_z ; optional trend filter
    # trend=1: entries only while close > SMA(200 days) on the same timeframe
    "MR_Z": ("mr_z", _g(tf=[1, 4], n=[20, 50], k=[1.5, 2.0, 2.5], exit_z=[0.0, 1.0], trend=[0, 1])),
    # Wilder RSI(p): enter RSI < lo ; exit RSI > hi ; optional trend filter
    "MR_RSI": ("mr_rsi", _g(tf=[1, 4], p=[3, 7, 14], lo=[20, 30], hi=[55, 70], trend=[0, 1])),
    # "buy the dip only in uptrend": same signals, trend filter forced on
    "MR_Z_UP": ("mr_z", _g(tf=[1, 4], n=[20, 50], k=[1.5, 2.0, 2.5], exit_z=[0.0, 1.0], trend=[1])),
    "MR_RSI_UP": ("mr_rsi", _g(tf=[1, 4], p=[3, 7, 14], lo=[20, 30], hi=[55, 70], trend=[1])),
    # ---- volatility regime (daily) ----
    # rv = stdev of daily log returns over n_days; in market when rv below (side=low) or
    # above (side=high) the median of rv over the previous m_days
    "VOL_REGIME": ("vol_regime", _g(n_days=[7, 14, 30], m_days=[90, 180, 365], side=["low", "high"])),
    # exposure = min(1, target / annualised rv); rebalanced daily only if |change| > 0.10
    "VOL_TARGET": ("vol_target", _g(target=[0.4, 0.6, 0.8], n_days=[7, 14, 30])),
    # ---- drawdown rules (daily) ----
    # start long; exit when close < peak_since_entry*(1-x); re-enter when close > trough*(1+y)
    "DD_STOP": ("dd_stop", _g(x=[0.10, 0.15, 0.20, 0.30], y=[0.05, 0.10, 0.20])),
    # contrarian: enter when drawdown from l_days high >= x ; exit when drawdown < x/2
    "DD_BUY": ("dd_buy", _g(l_days=[30, 90], x=[0.10, 0.20, 0.30])),
}

# ADDENDUM (specs added after the first OOS run; counted separately)
ADDENDUM = {}
