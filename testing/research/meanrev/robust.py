"""Robustness (PROTOCOL criterion 4) + fixed-param grid scan for a finished spec.

Usage (repo root): nice -n 19 ionice -c3 python3 -I testing/research/meanrev/robust.py SPEC
Neighbours: for each numeric parameter, shift the walk-forward-chosen value one grid step
up (resp. down) in EVERY window (clamped at the grid edge for windows already at the edge),
re-stitch OOS, compare OOS Sharpe (1x costs) with B&H Sharpe. Categorical (string) params
are not perturbed. Also reports the OOS Sharpe of every grid point held fixed (no selection).
"""
from __future__ import annotations

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
import strategies as S  # noqa: E402
from run_wf import OUT, TEST_BARS, oos_eval, oos_start  # noqa: E402


def axes(grid):
    ax = {}
    for p in grid:
        for k, v in p.items():
            ax.setdefault(k, [])
            if v not in ax[k]:
                ax[k].append(v)
    return ax


def stitched(b, make, plist, s0):
    w = [0.0] * len(b)
    start, wi = s0, 0
    while start < len(b):
        end = min(len(b), start + TEST_BARS)
        ww = make(lib._slice(b, 0, end), **plist[wi])
        w[start:end] = ww[start:end]
        start, wi = end, wi + 1
    return w


def main():
    name = sys.argv[1]
    with open(os.path.join(OUT, f"{name}.json")) as f:
        spec = json.load(f)
    b = lib.load()
    s0 = oos_start(b)
    make = S.FUNCS[spec["fn"]]
    grid = spec["grid"]
    ax = axes(grid)
    base = [c["params"] for c in spec["chosen"]]
    _, _, bh = oos_eval(b, [1.0] * len(b), s0)
    bh_sh = lib.metrics(lib._slice(b, s0, len(b)), bh)["sharpe"]
    neigh = []
    for k, vals in ax.items():
        if len(vals) < 2 or isinstance(vals[0], str):
            continue
        for step in (-1, 1):
            pl = []
            for p in base:
                q = dict(p)
                j = min(len(vals) - 1, max(0, vals.index(p[k]) + step))
                q[k] = vals[j]
                pl.append(q)
            if pl == base:
                continue
            ob, r, _ = oos_eval(b, stitched(b, make, pl, s0), s0)
            m = lib.metrics(ob, r)
            neigh.append({"param": k, "step": step, "sharpe": m["sharpe"], "cagr": m["cagr"],
                          "max_dd": m["max_dd"], "beats_bh_sharpe": m["sharpe"] > bh_sh})
            print(f"  {k}{step:+d}: {lib.fmt(m)}", flush=True)
    frac = sum(x["beats_bh_sharpe"] for x in neigh) / len(neigh) if neigh else None
    fixed = []
    for p in grid:
        ob, r, _ = oos_eval(b, make(b, **p), s0)
        m = lib.metrics(ob, r)
        fixed.append({"params": p, "sharpe": m["sharpe"], "cagr": m["cagr"], "max_dd": m["max_dd"],
                      "trades": m["trades"]})
    fx = sum(x["sharpe"] > bh_sh for x in fixed) / len(fixed)
    out = {"spec": name, "bh_sharpe": bh_sh, "neighbours": neigh, "neighbour_frac_beat": frac,
           "fixed_grid": fixed, "fixed_frac_beat": fx}
    with open(os.path.join(OUT, f"{name}.robust.json"), "w") as f:
        json.dump(out, f, indent=1)
    best = max(fixed, key=lambda x: x["sharpe"])
    print(f"{name}: neighbours beating B&H Sharpe {frac} ({len(neigh)}); fixed grid beating "
          f"{fx*100:.0f}% of {len(fixed)}; best fixed {best['params']} sh {best['sharpe']:.2f}")


if __name__ == "__main__":
    main()
