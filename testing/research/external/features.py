"""Causal feature series aligned to a Bars series (stdlib only). Bar i spans [t_i, t_i+span) and
its features use only data with timestamps < t_i + span (its close), so they are available when
the decision for bar i is made (filled at the open of bar i+1 by lib.run)."""
from __future__ import annotations

import bisect
import csv
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import lib  # noqa: E402

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..")
EXT = os.path.join(ROOT, "data", "research", "ext")
ETH_PATH = os.path.join(EXT, "ETHUSDT-1h.csv")
DAY = 24 * lib.HOUR_MS


def _csv(name):
    with open(os.path.join(EXT, name)) as f:
        r = csv.reader(f); next(r)
        out = [tuple(row) for row in r]
    for row in out:
        if int(row[0]) >= lib.DEV_CUTOFF_MS:
            raise RuntimeError("holdout-period data found in " + name)
    return out


def load_funding():
    return [(int(t), float(x)) for t, x in _csv("funding.csv")]


def load_premium():
    return [(int(t), float(x)) for t, x in _csv("premium1h.csv")]


def load_taker():
    return [(int(t), float(v), float(tb)) for t, v, tb in _csv("BTC-taker-1h.csv")]


class _Sum:
    """Prefix sums over (time, value...) events for fast [lo, hi) window sums."""
    def __init__(self, ts, *cols):
        self.ts = ts
        self.ps = []
        for col in cols:
            p = [0.0]
            for x in col:
                p.append(p[-1] + x)
            self.ps.append(p)

    def window(self, lo, hi):
        i, j = bisect.bisect_left(self.ts, lo), bisect.bisect_left(self.ts, hi)
        return j - i, [p[j] - p[i] for p in self.ps]


class Features:
    def __init__(self, b: lib.Bars, horizon_ms: int | None = None):
        self.b = b
        self.span = b.t[1] - b.t[0]
        self.close_t = [t + self.span for t in b.t]
        hz = horizon_ms if horizon_ms is not None else lib.DEV_CUTOFF_MS
        fr = [x for x in load_funding() if x[0] < hz]
        self._f = _Sum([x[0] for x in fr], [x[1] for x in fr])
        pm = [x for x in load_premium() if x[0] + lib.HOUR_MS <= hz]
        self._p = _Sum([x[0] for x in pm], [x[1] for x in pm])
        tk = [x for x in load_taker() if x[0] + lib.HOUR_MS <= hz]
        self._k = _Sum([x[0] for x in tk], [x[1] for x in tk], [x[2] for x in tk])
        self._cache = {}

    def _mean(self, s, lookback_ms):
        out = []
        for ct in self.close_t:
            n, (tot,) = s.window(ct - lookback_ms, ct)
            out.append(tot / n if n else None)
        return out

    def fund(self, n_days):
        k = ("fund", n_days)
        if k not in self._cache:
            self._cache[k] = self._mean(self._f, n_days * DAY)
        return self._cache[k]

    def prem(self, n_days):
        k = ("prem", n_days)
        if k not in self._cache:
            self._cache[k] = self._mean(self._p, n_days * DAY)
        return self._cache[k]

    def imb(self, n_bars):
        """(taker buy - taker sell) / volume over the last n_bars bars, from hourly data."""
        k = ("imb", n_bars)
        if k not in self._cache:
            out = []
            for ct in self.close_t:
                n, (v, tb) = self._k.window(ct - n_bars * self.span, ct)
                out.append((2 * tb - v) / v if n and v > 0 else None)
            self._cache[k] = out
        return self._cache[k]

    def pct(self, x, days=365, min_days=90):
        """Percentile rank of x[i] within the trailing `days` window of non-None values (incl. i)."""
        W = int(days * DAY // self.span)
        need = int(min_days * DAY // self.span)
        win, srt, out = [], [], []
        for v in x:
            if v is not None:
                win.append(v); bisect.insort(srt, v)
                if len(win) > W:
                    old = win.pop(0); srt.pop(bisect.bisect_left(srt, old))
            if v is None or len(win) < need:
                out.append(None)
                continue
            lo, hi = bisect.bisect_left(srt, v), bisect.bisect_right(srt, v)
            out.append((lo + 0.5 * (hi - lo)) / len(srt))
        return out

    def sma(self, l):
        c, out, s = self.b.c, [], 0.0
        for i in range(len(c)):
            s += c[i]
            if i >= l:
                s -= c[i - l]
            out.append(s / l if i >= l - 1 else None)
        return out

    def mom(self, l, c=None):
        c = c or self.b.c
        return [c[i] / c[i - l] - 1 if i >= l else None for i in range(len(c))]
