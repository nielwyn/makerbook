"""Walk-forward every pre-registered spec (grids.py) on the dev data.

Usage (repo root):  nice -n 19 ionice -c3 python3 -I testing/research/meanrev/run_wf.py SPEC [SPEC...]
Writes testing/research/meanrev/out/<SPEC>.json. OOS = 2022-01-01 .. 2025-06-30, stitched.
"""
from __future__ import annotations

import datetime as dt
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
import strategies as S  # noqa: E402
from grids import ADDENDUM, SPECS  # noqa: E402

OOS_START_MS = int(dt.datetime(2022, 1, 1, tzinfo=dt.timezone.utc).timestamp() * 1000)
TEST_BARS = 4380  # 6 months of 1h bars (182.5 days)
OUT = os.path.join(HERE, "out")


def oos_start(b: lib.Bars) -> int:
    return next(i for i, t in enumerate(b.t) if t >= OOS_START_MS)


def oos_eval(b: lib.Bars, w: list[float], s0: int, mult: float = 1.0):
    ob = lib._slice(b, s0, len(b))
    r = lib.run(ob, w[s0:], fee_bps=lib.FEE_BPS * mult, slip_bps=lib.SLIP_BPS * mult)
    bh = lib.run(ob, [1.0] * len(ob), fee_bps=lib.FEE_BPS * mult, slip_bps=lib.SLIP_BPS * mult)
    return ob, r, bh


def passes_edge(m: dict, mb: dict, p: float | None) -> dict:
    ret = m["cagr"] > mb["cagr"] and (p is not None and p <= 0.10)
    risk = (m["sharpe"] >= mb["sharpe"] + 0.25 and m["cagr"] >= 0.8 * mb["cagr"]
            and m["max_dd"] <= 0.7 * mb["max_dd"])
    return {"return_beat": ret, "risk_beat": risk, "any": ret or risk}


def evaluate(b, w, s0, with_p=True):
    res = {}
    for mult in (0.0, 1.0, 1.5, 2.0):
        ob, r, bh = oos_eval(b, w, s0, mult)
        m, mb = lib.metrics(ob, r), lib.metrics(ob, bh)
        p = lib.block_bootstrap_pvalue(r, bh) if (with_p and mult in (1.0, 1.5)) else None
        res[str(mult)] = {"strat": m, "bh": mb, "p": p, "edge": passes_edge(m, mb, p) if mult else None}
    return res


def run_spec(b, name, fn, grid):
    s0 = oos_start(b)
    t0 = time.time()
    make = S.FUNCS[fn]
    w, chosen = lib.walk_forward(b, make, grid, train_bars=s0, test_bars=TEST_BARS)
    res = evaluate(b, w, s0)
    out = {"spec": name, "fn": fn, "grid_size": len(grid), "grid": grid, "chosen": chosen,
           "oos": res, "seconds": round(time.time() - t0, 1)}
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, f"{name}.json"), "w") as f:
        json.dump(out, f, indent=1)
    m, mb = res["1.0"]["strat"], res["1.0"]["bh"]
    print(f"{name:13s} n={len(grid):3d} OOS {lib.fmt(m)} | p={res['1.0']['p']:.3f} "
          f"edge={res['1.0']['edge']['any']} | gross cagr {res['0.0']['strat']['cagr']*100:+.1f}% "
          f"| B&H cagr {mb['cagr']*100:+.1f}% sh {mb['sharpe']:.2f} dd {mb['max_dd']*100:.1f}% "
          f"({out['seconds']}s)", flush=True)
    return out


def main():
    b = lib.load()
    allspecs = {**SPECS, **ADDENDUM}
    for name in sys.argv[1:] or list(allspecs):
        fn, grid = allspecs[name]
        run_spec(b, name, fn, grid)


if __name__ == "__main__":
    main()
