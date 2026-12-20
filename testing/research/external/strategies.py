"""Strategy rules for the external-signal family. Each make_w(bars, **params) returns causal
targets for exactly those bars by looking up rules precomputed on the full dev series (every
feature at bar i uses only data before bar i's close; see features.py and test_external.py)."""
from __future__ import annotations

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE); sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
import features  # noqa: E402
import rotation  # noqa: E402


class Book:
    def __init__(self):
        b1 = lib.load()
        self.d = lib.resample(b1, 24)
        self.h4 = lib.resample(b1, 4)
        self.eth_d = rotation.align(self.d, lib.resample(lib.load(features.ETH_PATH), 24))[1]
        self.Fd = features.Features(self.d)
        self.F4 = features.Features(self.h4)
        self._cache = {}

    # --- single-asset rules on the full series -------------------------------------------------
    def rule(self, name, **p):
        key = (name, tuple(sorted(p.items())))
        if key in self._cache:
            return self._cache[key]
        F = self.F4 if name == "E3_taker_mom_4h" else self.Fd
        c = F.b.c
        if name == "A_fund_crowd_pct":
            pr = F.pct(F.fund(p["n"]))
            w = [0.0 if x is not None and x > p["q_hi"] else 1.0 for x in pr]
        elif name == "A_fund_crowd_abs":
            f = F.fund(p["n"])
            w = [0.0 if x is not None and x > p["hi"] else 1.0 for x in f]
        elif name == "B_fund_band":
            pr = F.pct(F.fund(p["n"]))
            w, st = [], 1.0
            for x in pr:
                if x is not None:
                    if x <= p["q_lo"]:
                        st = 1.0
                    elif x >= p["q_hi"]:
                        st = 0.0
                w.append(st)
        elif name == "C_trend_fund":
            s = F.sma(p["l"])
            pr = F.pct(F.fund(p["n"]))
            w = []
            for i in range(len(c)):
                base = s[i] is None or c[i] > s[i]
                crowd = p["q_hi"] is not None and pr[i] is not None and pr[i] > p["q_hi"]
                w.append(1.0 if base and not crowd else 0.0)
        elif name == "D_prem_crowd":
            pr = F.pct(F.prem(p["n"]))
            w = [0.0 if x is not None and x > p["q_hi"] else 1.0 for x in pr]
        elif name in ("E1_taker_mom", "E3_taker_mom_4h"):
            pr = F.pct(F.imb(p["n"]))
            w = [1.0 if x is None or x > p["q"] else 0.0 for x in pr]
        elif name == "E2_taker_rev":
            pr = F.pct(F.imb(p["n"]))
            w = [1.0 if x is None or x < p["q"] else 0.0 for x in pr]
        elif name == "R_rotation":
            w = self._rotation(**p)
        else:
            raise KeyError(name)
        self._cache[key] = w
        return w

    def _rotation(self, l, absf, band):
        mb = self.Fd.mom(l, self.d.c)
        me = self.Fd.mom(l, self.eth_d.c)
        cur, out = "B", []
        for i in range(len(mb)):
            if mb[i] is not None and me[i] is not None:
                m = {"B": mb[i], "E": me[i]}
                best = "B" if mb[i] >= me[i] else "E"
                if absf and m[best] <= 0:
                    cur = "U"
                elif cur == "U" or (cur != best and m[best] - m[cur] > band):
                    cur = best
            out.append({"B": (1.0, 0.0), "E": (0.0, 1.0), "U": (0.0, 0.0)}[cur])
        return out

    def bars(self, name):
        return self.h4 if name == "E3_taker_mom_4h" else self.d

    def make_w(self, name):
        full = self.bars(name)
        idx = {t: i for i, t in enumerate(full.t)}

        def mk(b, **p):
            w = self.rule(name, **p)
            return [w[idx[t]] for t in b.t]

        def mk2(bb, be, **p):
            w = self.rule(name, **p)
            return [w[idx[t]] for t in bb.t]
        return mk2 if name == "R_rotation" else mk
