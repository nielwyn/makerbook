"""Shared research backtest library (stdlib only). Every research agent MUST use this for
reported numbers so results are comparable. Rules: testing/research/PROTOCOL.md.

Model: a strategy outputs a target exposure w[t] in [0, 1] (fraction of equity in BTC, rest USDT)
decided with information up to the CLOSE of bar t. It is executed at the OPEN of bar t+1.
Cost per side = fee_bps + slip_bps applied to traded notional (|Δw| · equity).
No leverage, no shorts (spot). Returns are close-to-close of the asset weighted by exposure,
with the open-execution gap handled exactly (bar t+1 return split at its open).
"""
from __future__ import annotations

import csv
import datetime as dt
import math
import random
from dataclasses import dataclass

DEV_CUTOFF_MS = int(dt.datetime(2025, 7, 1, tzinfo=dt.timezone.utc).timestamp() * 1000)
FEE_BPS = 10.0   # Binance spot default taker
SLIP_BPS = 5.0   # per side, conservative for BTCUSDT at small size
HOUR_MS = 3_600_000


@dataclass
class Bars:
    t: list[int]       # open time ms
    o: list[float]
    h: list[float]
    l: list[float]
    c: list[float]
    v: list[float]

    def __len__(self) -> int:
        return len(self.t)


def load(path: str = "data/research/BTCUSDT-1h-dev.csv", allow_holdout: bool = False) -> Bars:
    t, o, h, l, c, v = [], [], [], [], [], []
    with open(path) as f:
        r = csv.reader(f)
        next(r)
        for row in r:
            ts = int(row[0])
            if ts >= DEV_CUTOFF_MS and not allow_holdout:
                raise RuntimeError("holdout data (>= 2025-07-01) is off-limits to research agents")
            t.append(ts)
            o.append(float(row[1])); h.append(float(row[2])); l.append(float(row[3]))
            c.append(float(row[4])); v.append(float(row[5]))
    return Bars(t, o, h, l, c, v)


def resample(b: Bars, hours: int) -> Bars:
    """Aggregate 1h bars into `hours`-hour bars aligned to UTC epoch multiples (4 → 00/04/08..., 24 → daily)."""
    span = hours * HOUR_MS
    out = Bars([], [], [], [], [], [])
    cur = None
    for i in range(len(b)):
        k = b.t[i] - b.t[i] % span
        if cur != k:
            cur = k
            out.t.append(k); out.o.append(b.o[i]); out.h.append(b.h[i]); out.l.append(b.l[i])
            out.c.append(b.c[i]); out.v.append(b.v[i])
        else:
            out.h[-1] = max(out.h[-1], b.h[i]); out.l[-1] = min(out.l[-1], b.l[i])
            out.c[-1] = b.c[i]; out.v[-1] += b.v[i]
    return out


@dataclass
class Result:
    equity: list[float]     # equity at each bar close, starting 1.0
    exposure: list[float]   # held exposure during each bar
    trades: int             # number of exposure changes
    turnover: float         # Σ|Δw|
    costs: float            # total cost paid as fraction of running equity (approx sum)


def run(b: Bars, w: list[float], fee_bps: float = FEE_BPS, slip_bps: float = SLIP_BPS) -> Result:
    """Backtest target exposures w (len == len(b)); w[t] decided at close t, filled at open t+1."""
    assert len(w) == len(b), "one target per bar"
    cost = (fee_bps + slip_bps) / 1e4
    eq = [1.0]
    held = 0.0
    exp = [0.0]
    trades = 0
    turnover = 0.0
    costs = 0.0
    for i in range(1, len(b)):
        target = min(1.0, max(0.0, w[i - 1]))
        e = eq[-1]
        # gap from previous close to this open at the OLD exposure
        gap = b.o[i] / b.c[i - 1] - 1.0
        e *= 1.0 + held * gap
        if abs(target - held) > 1e-9:
            dw = abs(target - held)
            c = dw * cost
            e *= 1.0 - c
            costs += c
            turnover += dw
            trades += 1
            held = target
        # intrabar open→close at the NEW exposure
        e *= 1.0 + held * (b.c[i] / b.o[i] - 1.0)
        eq.append(e)
        exp.append(held)
    return Result(eq, exp, trades, turnover, costs)


def buy_and_hold(b: Bars) -> Result:
    return run(b, [1.0] * len(b))


def metrics(b: Bars, r: Result) -> dict:
    n = len(r.equity)
    years = (b.t[-1] - b.t[0]) / (365.25 * 24 * HOUR_MS)
    total = r.equity[-1] - 1.0
    cagr = r.equity[-1] ** (1 / years) - 1 if years > 0 and r.equity[-1] > 0 else -1.0
    rets = [r.equity[i] / r.equity[i - 1] - 1 for i in range(1, n)]
    bar_hours = (b.t[1] - b.t[0]) / HOUR_MS if len(b) > 1 else 1
    per_year = 365.25 * 24 / bar_hours
    mu = sum(rets) / len(rets)
    sd = math.sqrt(sum((x - mu) ** 2 for x in rets) / max(1, len(rets) - 1))
    sharpe = mu / sd * math.sqrt(per_year) if sd > 0 else 0.0
    peak, mdd = 1.0, 0.0
    for e in r.equity:
        peak = max(peak, e)
        mdd = max(mdd, 1 - e / peak)
    return {
        "total": total, "cagr": cagr, "sharpe": sharpe, "max_dd": mdd,
        "calmar": cagr / mdd if mdd > 0 else float("inf"),
        "trades": r.trades, "turnover": r.turnover, "costs": r.costs,
        "exposure": sum(r.exposure) / n, "years": years,
    }


def walk_forward(b: Bars, make_w, grid: list[dict], train_bars: int, test_bars: int,
                 score=lambda m: m["sharpe"]) -> tuple[list[float], list[dict]]:
    """Rolling walk-forward. For each window: pick the grid params with the best `score` on the
    train slice (using bars before the test slice only), then apply them UNCHANGED on the next
    test slice. make_w(bars, **params) -> list of targets for those bars (must be causal).
    Returns the stitched out-of-sample target vector over the full series (0 before the first
    test slice) and the chosen params per window."""
    w_all = [0.0] * len(b)
    chosen = []
    start = train_bars
    while start < len(b):
        end = min(len(b), start + test_bars)
        tr = _slice(b, start - train_bars, start)
        best, best_s = None, -1e18
        for p in grid:
            m = metrics(tr, run(tr, make_w(tr, **p)))
            s = score(m)
            if s > best_s:
                best, best_s = p, s
        # compute targets on history+test so indicators are warmed up, keep only test part
        hist = _slice(b, 0, end)
        w = make_w(hist, **best)
        for i in range(start, end):
            w_all[i] = w[i]
        chosen.append({"from": b.t[start], "to": b.t[end - 1], "params": best, "train_score": best_s})
        start = end
    return w_all, chosen


def _slice(b: Bars, i: int, j: int) -> Bars:
    return Bars(b.t[i:j], b.o[i:j], b.h[i:j], b.l[i:j], b.c[i:j], b.v[i:j])


def block_bootstrap_pvalue(strat: Result, bench: Result, block: int = 24 * 30,
                           n: int = 2000, seed: int = 7) -> float:
    """One-sided p-value that the strategy's mean per-bar log return exceeds the benchmark's
    by chance (circular block bootstrap of the excess-return series, centred under H0)."""
    ex = [math.log(strat.equity[i] / strat.equity[i - 1]) - math.log(bench.equity[i] / bench.equity[i - 1])
          for i in range(1, len(strat.equity))]
    m = len(ex)
    obs = sum(ex) / m
    centred = [x - obs for x in ex]
    rng = random.Random(seed)
    hits = 0
    for _ in range(n):
        s = 0.0
        k = 0
        while k < m:
            st = rng.randrange(m)
            for j in range(min(block, m - k)):
                s += centred[(st + j) % m]
            k += block
        if s / m >= obs:
            hits += 1
    return hits / n


def fmt(m: dict) -> str:
    return (f"total {m['total']*100:+.1f}% cagr {m['cagr']*100:+.1f}% sharpe {m['sharpe']:.2f} "
            f"maxDD {m['max_dd']*100:.1f}% calmar {m['calmar']:.2f} trades {m['trades']} "
            f"exposure {m['exposure']*100:.0f}%")
