"""Trend / momentum signal family (stdlib only). Every make_w(bars_1h, **params) returns one target
exposure per 1h bar in [0, 1], decided with data up to that bar's close (lib.run fills at next open).

Signals are computed on resampled bars (1d = 24h, 4h) and only change on the LAST 1h bar of each
resampled bar, i.e. at the resampled close. A trailing partial resampled bar (end of a slice) is
evaluated on the data available so far, which is still causal.

Warm-up: an indicator that needs N bars uses the bars available (expanding window) once at least
max(5, N/5) exist, and is flat (0) before that. This only matters at the start of a walk-forward
TRAIN slice (lib slices training data without history); test slices always have full history.
"""
from __future__ import annotations

import math
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import lib  # noqa: E402

HOUR_MS = lib.HOUR_MS
BAND = 0.10  # fractional strategies rebalance only when |Δw| >= BAND (or target hits 0/1)


# ---------------------------------------------------------------- mapping helpers
def to_hourly(b: lib.Bars, tf: int, sig: list[float]) -> list[float]:
    """sig[j] is for resampled bar j (tf hours); hold it from the close of bar j's last hour."""
    span = tf * HOUR_MS
    n = len(b)
    w = [0.0] * n
    j = -1
    prev_key = None
    cur = 0.0
    for i in range(n):
        k = b.t[i] - b.t[i] % span
        if k != prev_key:
            j += 1
            prev_key = k
        last = i == n - 1 or (b.t[i + 1] - b.t[i + 1] % span) != k
        if last:
            cur = sig[j]
        w[i] = cur
    return w


def _minn(n: int) -> int:
    return max(5, n // 5)


def sma(x: list[float], n: int) -> list[float | None]:
    out: list[float | None] = []
    s = 0.0
    for j, v in enumerate(x):
        s += v
        if j >= n:
            s -= x[j - n]
        m = min(n, j + 1)
        out.append(s / m if m >= _minn(n) else None)
    return out


def ema(x: list[float], n: int) -> list[float | None]:
    a = 2.0 / (n + 1)
    out: list[float | None] = []
    e = None
    for j, v in enumerate(x):
        e = v if e is None else e + a * (v - e)
        out.append(e if j + 1 >= _minn(n) else None)
    return out


def realized_vol(c: list[float], n: int, per_year: float) -> list[float | None]:
    """Annualized stdev of log returns over the last n bars (bars j-n+1..j)."""
    r = [0.0] + [math.log(c[j] / c[j - 1]) for j in range(1, len(c))]
    out: list[float | None] = []
    for j in range(len(c)):
        lo = max(1, j - n + 1)
        seg = r[lo:j + 1]
        if len(seg) < _minn(n):
            out.append(None)
            continue
        mu = sum(seg) / len(seg)
        var = sum((v - mu) ** 2 for v in seg) / max(1, len(seg) - 1)
        out.append(math.sqrt(var * per_year))
    return out


def band(target: list[float]) -> list[float]:
    """Turnover control for fractional exposure."""
    out, held = [], 0.0
    for t in target:
        if abs(t - held) >= BAND or (t != held and (t == 0.0 or t == 1.0)):
            held = t
        out.append(held)
    return out


# ---------------------------------------------------------------- resampled-bar signals (0/1 or fraction)
def sig_tsmom(rb: lib.Bars, L: int) -> list[float]:
    c = rb.c
    out = []
    for j in range(len(c)):
        if j >= L:
            out.append(1.0 if c[j] > c[j - L] else 0.0)
        elif j >= _minn(L):
            out.append(1.0 if c[j] > c[0] else 0.0)
        else:
            out.append(0.0)
    return out


def sig_tsmom_ens(rb: lib.Bars, k: float = 1.0, Ls=(7, 14, 28, 56, 84)) -> list[float]:
    sigs = [sig_tsmom(rb, max(1, round(L * k))) for L in Ls]
    return [sum(s[j] for s in sigs) / len(sigs) for j in range(len(rb))]


def sig_sma(rb: lib.Bars, n: int) -> list[float]:
    m = sma(rb.c, n)
    return [1.0 if m[j] is not None and rb.c[j] > m[j] else 0.0 for j in range(len(rb))]


def sig_emax(rb: lib.Bars, fast: int, slow: int) -> list[float]:
    f, s = ema(rb.c, fast), ema(rb.c, slow)
    return [1.0 if f[j] is not None and s[j] is not None and f[j] > s[j] else 0.0 for j in range(len(rb))]


def sig_donchian(rb: lib.Bars, n: int, exit_frac: float) -> list[float]:
    """Long when close breaks above the highest high of the previous n bars; exit when close falls
    below the lowest low of the previous m = round(n*exit_frac) bars (trailing channel)."""
    m = max(2, round(n * exit_frac))
    out, inpos = [], False
    for j in range(len(rb)):
        if j >= _minn(n):
            hh = max(rb.h[max(0, j - n):j])
            ll = min(rb.l[max(0, j - m):j])
            if not inpos and rb.c[j] > hh:
                inpos = True
            elif inpos and rb.c[j] < ll:
                inpos = False
        out.append(1.0 if inpos else 0.0)
    return out


def volscale(rb: lib.Bars, tv: float, vlb: int, tf: int) -> list[float]:
    rv = realized_vol(rb.c, vlb, 365.25 * 24 / tf)
    return [0.0 if v is None else (1.0 if v <= 0 else min(1.0, tv / v)) for v in rv]


# ---------------------------------------------------------------- make_w (1h bars in, 1h targets out)
def w_tsmom(b, tf=24, L=28):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, sig_tsmom(rb, int(L)))


def w_tsmom_ens(b, tf=24, k=1.0):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, band(sig_tsmom_ens(rb, k)))


def w_sma(b, tf=24, n=100):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, sig_sma(rb, int(n)))


def w_emax(b, tf=24, fast=20, slow=100):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, sig_emax(rb, int(fast), int(slow)))


def w_donchian(b, tf=24, n=55, exit_frac=0.5):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, sig_donchian(rb, int(n), exit_frac))


def w_voltarget(b, tf=24, tv=0.5, vlb=30):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, band(volscale(rb, tv, int(vlb), tf)))


def _trend(rb, trend, n):
    if trend == "sma":
        return sig_sma(rb, int(n))
    if trend == "tsmens":
        return sig_tsmom_ens(rb, n)
    raise ValueError(trend)


def w_trendvol(b, tf=24, trend="sma", n=100, tv=0.6, vlb=30):
    rb = lib.resample(b, tf)
    s = _trend(rb, trend, n)
    v = volscale(rb, tv, int(vlb), tf)
    return to_hourly(b, tf, band([s[j] * v[j] for j in range(len(rb))]))


def _ens(rb, k):
    parts = [
        sig_sma(rb, round(100 * k)),
        sig_tsmom(rb, round(28 * k)),
        sig_donchian(rb, round(55 * k), 0.5),
        sig_emax(rb, round(20 * k), round(100 * k)),
    ]
    return [sum(p[j] for p in parts) / len(parts) for j in range(len(rb))]


def w_ens(b, tf=24, k=1.0):
    rb = lib.resample(b, tf)
    return to_hourly(b, tf, band(_ens(rb, k)))


def w_ensvol(b, tf=24, k=1.0, tv=0.6, vlb=30):
    rb = lib.resample(b, tf)
    s = _ens(rb, k)
    v = volscale(rb, tv, int(vlb), tf)
    return to_hourly(b, tf, band([s[j] * v[j] for j in range(len(rb))]))
