"""Walk-forward evaluation of the pre-registered trend/momentum grids (PROTOCOL.md).
Usage: nice -n 19 ionice -c3 python3 -I testing/research/trend/run.py [strategy ...]
Writes testing/research/trend/out/<strategy>.json. Run from the repo root."""
from __future__ import annotations

import datetime as dt
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
from grids import NON_NUMERIC, STRATEGIES  # noqa: E402

OOS_START = int(dt.datetime(2022, 1, 1, tzinfo=dt.timezone.utc).timestamp() * 1000)
TEST_BARS = 4380  # 6 months of 1h bars (182.5 d)
COSTS = {"1x": (10.0, 5.0), "1.5x": (15.0, 7.5), "2x": (20.0, 10.0)}


def oos_eval(b, start, w, mults=("1x", "1.5x", "2x"), pvals=("1x", "1.5x")):
    ob = lib._slice(b, start, len(b))
    ow = w[start:]
    out = {}
    for k in mults:
        fee, slip = COSTS[k]
        r = lib.run(ob, ow, fee, slip)
        bh = lib.run(ob, [1.0] * len(ob), fee, slip)
        m, mb = lib.metrics(ob, r), lib.metrics(ob, bh)
        d = {"strat": m, "bh": mb}
        if k in pvals:
            d["p"] = lib.block_bootstrap_pvalue(r, bh)
        out[k] = d
    return out


def edge(d):
    m, mb = d["strat"], d["bh"]
    ret = m["cagr"] > mb["cagr"] and d.get("p", 1.0) <= 0.10
    risk = (m["sharpe"] >= mb["sharpe"] + 0.25 and m["cagr"] >= 0.8 * mb["cagr"]
            and m["max_dd"] <= 0.7 * mb["max_dd"])
    return ret, risk


def perturbed_grids(grid):
    keys = sorted({k for p in grid for k, v in p.items()
                   if k not in NON_NUMERIC and isinstance(v, (int, float))})
    out = []
    for k in keys:
        for f in (0.8, 1.2):
            g = []
            for p in grid:
                q = dict(p)
                if k in q:
                    v = q[k] * f
                    q[k] = max(2, round(v)) if isinstance(p[k], int) else round(v, 4)
                g.append(q)
            out.append((f"{k}x{f}", g))
    return out


def main(names):
    b = lib.load()
    start = next(i for i in range(len(b)) if b.t[i] >= OOS_START)
    os.makedirs(os.path.join(HERE, "out"), exist_ok=True)
    for name in names:
        make_w, grid = STRATEGIES[name]
        w, chosen = lib.walk_forward(b, make_w, grid, start, TEST_BARS)
        res = oos_eval(b, start, w)
        bh_sharpe = res["1x"]["bh"]["sharpe"]
        # robustness: shift every numeric grid axis by ±20%, re-run the whole walk-forward
        neigh = []
        for label, g in perturbed_grids(grid):
            wn, _ = lib.walk_forward(b, make_w, g, start, TEST_BARS)
            mn = oos_eval(b, start, wn, mults=("1x",), pvals=())["1x"]["strat"]
            neigh.append({"perturb": label, "sharpe": mn["sharpe"], "cagr": mn["cagr"], "max_dd": mn["max_dd"]})
        # informational: every fixed grid config applied unchanged over the whole OOS span
        fixed = []
        for p in grid:
            mf = oos_eval(b, start, make_w(b, **p), mults=("1x",), pvals=())["1x"]["strat"]
            fixed.append({"params": p, "sharpe": mf["sharpe"], "cagr": mf["cagr"], "max_dd": mf["max_dd"],
                          "trades": mf["trades"]})
        e1, e15 = edge(res["1x"]), edge(res["1.5x"])
        rob = sum(1 for n in neigh if n["sharpe"] > bh_sharpe) / len(neigh) if neigh else None
        crit = {
            "c1_return_beat": e1[0], "c1_risk_beat": e1[1],
            "c2_trades>=40": res["1x"]["strat"]["trades"] >= 40,
            "c3_edge_at_1.5x": e15[0] or e15[1],
            "c4_robust>=70%": rob is not None and rob >= 0.7,
        }
        crit["PASS"] = (e1[0] or e1[1]) and crit["c2_trades>=40"] and crit["c3_edge_at_1.5x"] and crit["c4_robust>=70%"]
        out = {"name": name, "grid_size": len(grid), "grid": grid, "chosen": chosen, "oos": res,
               "robust_frac": rob, "neighbours": neigh, "fixed": fixed, "criteria": crit}
        with open(os.path.join(HERE, "out", f"{name}.json"), "w") as f:
            json.dump(out, f, indent=1, default=str)
        m, mb = res["1x"]["strat"], res["1x"]["bh"]
        print(f"{name:10s} n={len(grid):2d} | {lib.fmt(m)} | p={res['1x']['p']:.3f} rob={rob} | "
              f"B&H cagr {mb['cagr']*100:+.1f}% sh {mb['sharpe']:.2f} dd {mb['max_dd']*100:.1f}% | {crit}",
              flush=True)


if __name__ == "__main__":
    main(sys.argv[1:] or list(STRATEGIES))
