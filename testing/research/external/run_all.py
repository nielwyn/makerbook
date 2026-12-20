"""Run every pre-registered grid through walk-forward, evaluate vs PROTOCOL pass criteria.
Run: nice -n 19 ionice -c3 python3 -I testing/research/external/run_all.py > testing/research/external/results.txt
"""
from __future__ import annotations

import datetime as dt
import functools
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE); sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
import rotation  # noqa: E402
from grids import GRIDS, TOTAL  # noqa: E402
from strategies import Book  # noqa: E402

ORIG_RUN, ORIG_RUN2 = lib.run, rotation.run2
TRAIN_D, TEST_D = 731, 182          # 2020-01-01..2021-12-31 train, ~6-month tests
COSTS = [1.0, 1.5, 2.0]


def set_costs(m):
    """Scale fee+slippage everywhere (training selection AND test), without editing lib."""
    lib.run = functools.partial(ORIG_RUN, fee_bps=lib.FEE_BPS * m, slip_bps=lib.SLIP_BPS * m)
    rotation.run2 = functools.partial(ORIG_RUN2, fee_bps=lib.FEE_BPS * m, slip_bps=lib.SLIP_BPS * m)


def day(ms):
    return dt.datetime.fromtimestamp(ms / 1000, dt.timezone.utc).strftime("%Y-%m-%d")


class Ctx:
    def __init__(self, book, name):
        self.book, self.name = book, name
        self.b = book.bars(name)
        k = 6 if name == "E3_taker_mom_4h" else 1
        self.train, self.test, self.block = TRAIN_D * k, TEST_D * k, 30 * k
        self.rot = name == "R_rotation"

    def wf(self, grid):
        mk = self.book.make_w(self.name)
        if self.rot:
            return rotation.walk_forward2(self.b, self.book.eth_d, mk, grid, self.train, self.test)
        return lib.walk_forward(self.b, mk, grid, self.train, self.test)

    def oos(self, w):
        s = self.train
        b = lib._slice(self.b, s, len(self.b))
        if self.rot:
            e = lib._slice(self.book.eth_d, s, len(self.b))
            r = rotation.run2(b, e, w[s:])
        else:
            r = lib.run(b, w[s:])
        bh = lib.run(b, [1.0] * len(b))
        return b, r, bh

    def evaluate(self, grid):
        w, chosen = self.wf(grid)
        b, r, bh = self.oos(w)
        m, mb = lib.metrics(b, r), lib.metrics(b, bh)
        p = lib.block_bootstrap_pvalue(r, bh, block=self.block)
        ret_beat = m["cagr"] > mb["cagr"] and p <= 0.10
        risk_beat = (m["sharpe"] >= mb["sharpe"] + 0.25 and m["cagr"] >= 0.8 * mb["cagr"]
                     and m["max_dd"] <= 0.7 * mb["max_dd"])
        return {"m": m, "bh": mb, "p": p, "c1": ret_beat or risk_beat, "ret_beat": ret_beat,
                "risk_beat": risk_beat, "chosen": chosen}


def neighbours(grid):
    keys = [k for k, v in grid[0].items() if isinstance(v, (int, float)) and not isinstance(v, bool)]
    out = []
    for k in keys:
        for f in (0.8, 1.2):
            g2 = []
            for p in grid:
                q = dict(p)
                v = p[k]
                if v is None:
                    pass
                elif isinstance(v, int):
                    q[k] = max(1, round(v * f))
                elif k.startswith("q"):
                    q[k] = min(0.99, max(0.01, v * f))
                else:
                    q[k] = v * f
                g2.append(q)
            out.append((f"{k}x{f}", g2))
    return out


def main():
    book = Book()
    print(f"# external-signal family — {TOTAL} pre-registered grid points in {len(GRIDS)} grids")
    print(f"# OOS: walk-forward train {TRAIN_D}d / test {TEST_D}d (4h: x6), first OOS bar "
          f"{day(book.d.t[TRAIN_D])}, last {day(book.d.t[-1])}")
    extra = 0
    summary = []
    for name, grid in GRIDS.items():
        ctx = Ctx(book, name)
        print(f"\n## {name}  ({len(grid)} grid points, bars {'4h' if ctx.train > TRAIN_D else '1d'})")
        res = {}
        for c in COSTS:
            set_costs(c)
            res[c] = ctx.evaluate(grid)
            m, mb = res[c]["m"], res[c]["bh"]
            print(f"  {c:.1f}x cost WF : {lib.fmt(m)}  p={res[c]['p']:.3f}  C1={'Y' if res[c]['c1'] else 'n'}")
            print(f"  {c:.1f}x cost B&H: {lib.fmt(mb)}")
        set_costs(1.0)
        r1 = res[1.0]
        print("  chosen per window (1x):", "; ".join(
            f"{day(x['from'])}:{x['params']}" for x in r1["chosen"]))
        # fixed-parameter diagnostic over the OOS span (NOT a claim; shows grid-wide behaviour)
        better, rows = 0, []
        for p in grid:
            wf = book.rule(name, **p)
            _, r, bh = ctx.oos(wf)
            m = lib.metrics(lib._slice(ctx.b, ctx.train, len(ctx.b)), r)
            mb = lib.metrics(lib._slice(ctx.b, ctx.train, len(ctx.b)), bh)
            better += m["sharpe"] > mb["sharpe"]
            rows.append((m["sharpe"], p, m["cagr"], m["max_dd"], m["trades"]))
        rows.sort(key=lambda x: -x[0])
        print(f"  fixed-param OOS diagnostic: {better}/{len(grid)} grid points have Sharpe > B&H "
              f"{mb['sharpe']:.2f}; best {rows[0][1]} S={rows[0][0]:.2f} CAGR={rows[0][2]*100:+.1f}% "
              f"DD={rows[0][3]*100:.0f}% tr={rows[0][4]}; worst {rows[-1][1]} S={rows[-1][0]:.2f}")
        # robustness: perturb each numeric parameter's whole grid by +-20%
        nb = neighbours(grid)
        ok = 0
        details = []
        for label, g2 in nb:
            e = ctx.evaluate(g2)
            extra += len(g2)
            good = e["m"]["sharpe"] > e["bh"]["sharpe"]
            ok += good
            details.append(f"{label}:S={e['m']['sharpe']:.2f}")
        rob = ok / len(nb) if nb else 0.0
        print(f"  robustness: {ok}/{len(nb)} perturbed grids beat B&H Sharpe ({rob*100:.0f}%) :: "
              + " ".join(details))
        if ctx.rot:
            s = ctx.train
            bb = lib._slice(book.d, s, len(book.d)); be = lib._slice(book.eth_d, s, len(book.d))
            eth = lib.metrics(bb, rotation.run2(bb, be, [(0.0, 1.0)] * len(bb)))
            r_bh = rotation.run2(bb, be, [(1.0, 0.0)] * len(bb))
            r_eh = rotation.run2(bb, be, [(0.0, 1.0)] * len(bb))
            mix = lib.Result([0.5 * x + 0.5 * y for x, y in zip(r_bh.equity, r_eh.equity)],
                             [1.0] * len(bb), 1, 1.0, 0.0015)
            print(f"  ETH B&H         : {lib.fmt(eth)}")
            print(f"  50/50 buy-hold  : {lib.fmt(lib.metrics(bb, mix))}")
        c2 = r1["m"]["trades"] >= 40
        c3 = res[1.5]["c1"]
        c4 = rob >= 0.70
        passed = r1["c1"] and c2 and c3 and c4
        print(f"  CRITERIA: C1 edge={'Y' if r1['c1'] else 'n'} (ret {r1['ret_beat']}, risk {r1['risk_beat']}) "
              f"C2 trades>=40={'Y' if c2 else 'n'} ({r1['m']['trades']}) C3 1.5x={'Y' if c3 else 'n'} "
              f"C4 robust={'Y' if c4 else 'n'} -> {'FINALIST' if passed else 'fail'}")
        summary.append((name, len(grid), r1, res[1.5], res[2.0], rob, passed))
    print("\n# SUMMARY (1x / 1.5x / 2x OOS Sharpe, CAGR, maxDD; B&H at 1x)")
    for name, n, r1, r15, r2, rob, passed in summary:
        print(f"{name:18s} n={n:2d} S {r1['m']['sharpe']:.2f}/{r15['m']['sharpe']:.2f}/{r2['m']['sharpe']:.2f} "
              f"CAGR {r1['m']['cagr']*100:+.1f}/{r15['m']['cagr']*100:+.1f}/{r2['m']['cagr']*100:+.1f}% "
              f"DD {r1['m']['max_dd']*100:.0f}% tr {r1['m']['trades']} p {r1['p']:.3f} rob {rob*100:.0f}% "
              f"| B&H S {r1['bh']['sharpe']:.2f} CAGR {r1['bh']['cagr']*100:+.1f}% DD {r1['bh']['max_dd']*100:.0f}% "
              f"{'FINALIST' if passed else ''}")
    print(f"\n# configs: {TOTAL} pre-registered grid points; {extra} additional grid points evaluated "
          f"only as +-20% robustness neighbours")


if __name__ == "__main__":
    main()
