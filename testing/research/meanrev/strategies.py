"""Calendar / mean-reversion / regime strategies (stdlib only, causal).

Every make_* takes 1h lib.Bars and returns targets w[i] in [0, 1], decided with data up to the
close of 1h bar i (lib.run fills them at the open of bar i+1). Coarser timeframes are built with
lib.resample; a coarse decision becomes available on the LAST 1h bar of that coarse bar.
"""
from __future__ import annotations

import datetime as dt
import math
import os
import sys
from collections import deque

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import lib  # noqa: E402

H = lib.HOUR_MS


# ---------- timeframe helpers ----------
def coarse(b: lib.Bars, tf: int):
    """Return (coarse bars, group index per 1h bar, is_last flag per 1h bar)."""
    if tf == 1:
        n = len(b)
        return b, list(range(n)), [True] * n
    cb = lib.resample(b, tf)
    span = tf * H
    gid, g, cur = [], -1, None
    for t in b.t:
        k = t - t % span
        if k != cur:
            cur, g = k, g + 1
        gid.append(g)
    n = len(b)
    last = [i == n - 1 or gid[i + 1] != gid[i] for i in range(n)]
    return cb, gid, last


def map_back(wc: list[float], gid: list[int], last: list[bool]) -> list[float]:
    out = []
    for i, g in enumerate(gid):
        if last[i]:
            out.append(wc[g])
        else:
            out.append(wc[g - 1] if g > 0 else 0.0)
    return out


def sma_sd(x: list[float], n: int):
    """Rolling mean and sample sd over the last n values (None until warm)."""
    m, s = [None] * len(x), [None] * len(x)
    s1 = s2 = 0.0
    for i, v in enumerate(x):
        s1 += v; s2 += v * v
        if i >= n:
            o = x[i - n]; s1 -= o; s2 -= o * o
        if i >= n - 1:
            mu = s1 / n
            var = max(0.0, (s2 - n * mu * mu) / (n - 1))
            m[i], s[i] = mu, math.sqrt(var)
    return m, s


def trend_ok(c: list[float], n: int) -> list[bool]:
    m, _ = sma_sd(c, n)
    return [m[i] is not None and c[i] > m[i] for i in range(len(c))]


def rsi(c: list[float], p: int) -> list[float | None]:
    out = [None] * len(c)
    ag = al = 0.0
    for i in range(1, len(c)):
        d = c[i] - c[i - 1]
        g, l = max(d, 0.0), max(-d, 0.0)
        if i <= p:
            ag += g / p; al += l / p
            if i < p:
                continue
        else:
            ag = (ag * (p - 1) + g) / p
            al = (al * (p - 1) + l) / p
        out[i] = 100.0 if al == 0 else 100.0 - 100.0 / (1.0 + ag / al)
    return out


def _hour(t_ms: int) -> int:
    return (t_ms // H) % 24


def _weekday(t_ms: int) -> int:  # Mon=0
    return dt.datetime.fromtimestamp(t_ms / 1000, tz=dt.timezone.utc).weekday()


# ---------- calendar ----------
def make_hod(b: lib.Bars, lb_days: int, k: int) -> list[float]:
    """Long during the next bar iff its UTC hour is among the top-k trailing-mean hours."""
    q = [deque() for _ in range(24)]
    sums = [0.0] * 24
    w = [0.0] * len(b)
    lb_ms = lb_days * 24 * H
    for i in range(1, len(b)):
        h = _hour(b.t[i])
        r = math.log(b.c[i] / b.c[i - 1])
        q[h].append((b.t[i], r)); sums[h] += r
        for hh in range(24):
            dq = q[hh]
            while dq and dq[0][0] <= b.t[i] - lb_ms:
                sums[hh] -= dq.popleft()[1]
        if b.t[i] - b.t[0] < lb_ms:  # not warm
            continue
        means = sorted(range(24), key=lambda hh: (-(sums[hh] / len(q[hh]) if q[hh] else 0.0), hh))
        top = set(means[:k])
        w[i] = 1.0 if _hour(b.t[i] + H) in top else 0.0
    return w


SESS = {"A": range(0, 8), "E": range(8, 16), "U": range(16, 24)}


def make_session(b: lib.Bars, sess: str) -> list[float]:
    hours = set()
    for s in sess:
        hours.update(SESS[s])
    return [1.0 if _hour(t + H) in hours else 0.0 for t in b.t]


def make_dow(b: lib.Bars, lb_days: int, k: int) -> list[float]:
    """Daily: long on the next UTC day iff its weekday is among the top-k trailing-mean weekdays."""
    d, gid, last = coarse(b, 24)
    wc = [0.0] * len(d)
    for j in range(1, len(d)):
        if (d.t[j] - d.t[0]) < lb_days * 24 * H:
            continue
        s, n = [0.0] * 7, [0] * 7
        jj = j
        while jj >= 1 and d.t[jj] > d.t[j] - lb_days * 24 * H:
            wd = _weekday(d.t[jj]); s[wd] += math.log(d.c[jj] / d.c[jj - 1]); n[wd] += 1
            jj -= 1
        order = sorted(range(7), key=lambda x: (-(s[x] / n[x] if n[x] else 0.0), x))
        wc[j] = 1.0 if _weekday(d.t[j] + 24 * H) in set(order[:k]) else 0.0
    return map_back(wc, gid, last)


def make_weekend(b: lib.Bars, mode: str) -> list[float]:
    want_weekend = mode == "weekend"
    return [1.0 if (_weekday(t + H) >= 5) == want_weekend else 0.0 for t in b.t]


# ---------- mean reversion ----------
TREND_DAYS = 200


def make_mr_z(b: lib.Bars, tf: int, n: int, k: float, exit_z: float, trend: int) -> list[float]:
    cb, gid, last = coarse(b, tf)
    c = cb.c
    m, s = sma_sd(c, n)
    up = trend_ok(c, TREND_DAYS * 24 // tf) if trend else [True] * len(c)
    wc, pos = [0.0] * len(c), 0.0
    for i in range(len(c)):
        if m[i] is None or s[i] == 0:
            wc[i] = pos; continue
        z = (c[i] - m[i]) / s[i]
        if pos == 0.0 and z < -k and up[i]:
            pos = 1.0
        elif pos == 1.0 and z > exit_z:
            pos = 0.0
        wc[i] = pos
    return map_back(wc, gid, last)


def make_mr_rsi(b: lib.Bars, tf: int, p: int, lo: float, hi: float, trend: int) -> list[float]:
    cb, gid, last = coarse(b, tf)
    c = cb.c
    r = rsi(c, p)
    up = trend_ok(c, TREND_DAYS * 24 // tf) if trend else [True] * len(c)
    wc, pos = [0.0] * len(c), 0.0
    for i in range(len(c)):
        if r[i] is not None:
            if pos == 0.0 and r[i] < lo and up[i]:
                pos = 1.0
            elif pos == 1.0 and r[i] > hi:
                pos = 0.0
        wc[i] = pos
    return map_back(wc, gid, last)


# ---------- volatility regime ----------
def _daily_rv(c: list[float], n: int) -> list[float | None]:
    lr = [0.0] + [math.log(c[i] / c[i - 1]) for i in range(1, len(c))]
    _, s = sma_sd(lr, n)
    return [None if i < n else s[i] for i in range(len(c))]


def make_vol_regime(b: lib.Bars, n_days: int, m_days: int, side: str) -> list[float]:
    d, gid, last = coarse(b, 24)
    rv = _daily_rv(d.c, n_days)
    wc = [0.0] * len(d)
    for j in range(len(d)):
        if rv[j] is None or j - m_days < n_days:
            continue
        hist = sorted(x for x in rv[j - m_days:j] if x is not None)
        med = hist[len(hist) // 2]
        low = rv[j] < med
        wc[j] = 1.0 if (low if side == "low" else not low) else 0.0
    return map_back(wc, gid, last)


BAND = 0.10


def make_vol_target(b: lib.Bars, target: float, n_days: int) -> list[float]:
    d, gid, last = coarse(b, 24)
    rv = _daily_rv(d.c, n_days)
    wc, pos = [0.0] * len(d), 0.0
    for j in range(len(d)):
        if rv[j] is not None and rv[j] > 0:
            want = min(1.0, target / (rv[j] * math.sqrt(365)))
            if abs(want - pos) > BAND:
                pos = round(want, 4)
        wc[j] = pos
    return map_back(wc, gid, last)


# ---------- drawdown rules ----------
def make_dd_stop(b: lib.Bars, x: float, y: float) -> list[float]:
    d, gid, last = coarse(b, 24)
    wc, pos = [0.0] * len(d), 1.0
    peak = trough = d.c[0]
    for j in range(len(d)):
        c = d.c[j]
        if pos == 1.0:
            peak = max(peak, c)
            if c < peak * (1 - x):
                pos, trough = 0.0, c
        else:
            trough = min(trough, c)
            if c > trough * (1 + y):
                pos, peak = 1.0, c
        wc[j] = pos
    return map_back(wc, gid, last)


def make_dd_buy(b: lib.Bars, l_days: int, x: float) -> list[float]:
    d, gid, last = coarse(b, 24)
    wc, pos = [0.0] * len(d), 0.0
    for j in range(len(d)):
        if j < l_days:
            continue
        hi = max(d.c[j - l_days + 1:j + 1])
        dd = 1 - d.c[j] / hi
        if pos == 0.0 and dd >= x:
            pos = 1.0
        elif pos == 1.0 and dd < x / 2:
            pos = 0.0
        wc[j] = pos
    return map_back(wc, gid, last)


FUNCS = {
    "hod": make_hod, "session": make_session, "dow": make_dow, "weekend": make_weekend,
    "mr_z": make_mr_z, "mr_rsi": make_mr_rsi, "vol_regime": make_vol_regime,
    "vol_target": make_vol_target, "dd_stop": make_dd_stop, "dd_buy": make_dd_buy,
}
