"""Two-asset (BTC, ETH, rest USDT) extension of lib.run with the IDENTICAL cost and timing model:
targets (wb, we) decided at close t, executed at open t+1; gap close->open at the old weights;
cost per side (fee+slip) on traded notional sum|dw| (a BTC->ETH switch = sell + buy through
USDT, i.e. two sides); open->close at the new weights. Exposure clipped to wb, we >= 0, wb+we <= 1.
Result.exposure records wb+we. Use lib.metrics / lib.block_bootstrap_pvalue on the Result.
"""
from __future__ import annotations

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import lib  # noqa: E402


def align(a: lib.Bars, b: lib.Bars) -> tuple[lib.Bars, lib.Bars]:
    """Keep only bars whose open time exists in both series."""
    common = set(a.t) & set(b.t)
    ia = [i for i in range(len(a)) if a.t[i] in common]
    ib = [i for i in range(len(b)) if b.t[i] in common]
    pick = lambda x, idx: lib.Bars(*[[getattr(x, f)[i] for i in idx] for f in "tohlcv"])
    return pick(a, ia), pick(b, ib)


def run2(bb: lib.Bars, be: lib.Bars, w: list[tuple[float, float]],
         fee_bps: float = lib.FEE_BPS, slip_bps: float = lib.SLIP_BPS) -> lib.Result:
    assert len(bb) == len(be) == len(w) and bb.t == be.t
    cost = (fee_bps + slip_bps) / 1e4
    eq, exp = [1.0], [0.0]
    hb = he = 0.0
    trades, turnover, costs = 0, 0.0, 0.0
    for i in range(1, len(bb)):
        tb = min(1.0, max(0.0, w[i - 1][0]))
        te = min(1.0 - tb, max(0.0, w[i - 1][1]))
        e = eq[-1]
        e *= 1.0 + hb * (bb.o[i] / bb.c[i - 1] - 1.0) + he * (be.o[i] / be.c[i - 1] - 1.0)
        dw = abs(tb - hb) + abs(te - he)
        if dw > 1e-9:
            c = dw * cost
            e *= 1.0 - c
            costs += c
            turnover += dw
            trades += 1
            hb, he = tb, te
        e *= 1.0 + hb * (bb.c[i] / bb.o[i] - 1.0) + he * (be.c[i] / be.o[i] - 1.0)
        eq.append(e)
        exp.append(hb + he)
    return lib.Result(eq, exp, trades, turnover, costs)


def _sl(x: lib.Bars, i: int, j: int) -> lib.Bars:
    return lib._slice(x, i, j)


def walk_forward2(bb, be, make_w, grid, train_bars, test_bars, score=lambda m: m["sharpe"]):
    """Same procedure as lib.walk_forward, for two-asset targets."""
    w_all = [(0.0, 0.0)] * len(bb)
    chosen = []
    start = train_bars
    while start < len(bb):
        end = min(len(bb), start + test_bars)
        trb, tre = _sl(bb, start - train_bars, start), _sl(be, start - train_bars, start)
        best, best_s = None, -1e18
        for p in grid:
            m = lib.metrics(trb, run2(trb, tre, make_w(trb, tre, **p)))
            s = score(m)
            if s > best_s:
                best, best_s = p, s
        w = make_w(_sl(bb, 0, end), _sl(be, 0, end), **best)
        for i in range(start, end):
            w_all[i] = w[i]
        chosen.append({"from": bb.t[start], "to": bb.t[end - 1], "params": best, "train_score": best_s})
        start = end
    return w_all, chosen
