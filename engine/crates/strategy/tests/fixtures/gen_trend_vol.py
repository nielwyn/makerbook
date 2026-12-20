"""Generates trend_vol_reference.json: target exposures of the researched rule
(testing/research/trend/signals.py w_trendvol: sig_sma × volscale, then band) on a fixed
synthetic daily close series. Run from the repo root:

    python3 -I engine/crates/strategy/tests/fixtures/gen_trend_vol.py

Stdlib only. The series is a deterministic LCG random walk with regime changes (bull, crash,
chop, recovery) so both trend states, fractional vol scaling and the band all occur.
"""
from __future__ import annotations

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", "..", "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "testing", "research", "trend"))
import signals  # noqa: E402
import lib  # noqa: E402  (signals put testing/research on sys.path)

DAY_MS = 86_400_000
N_DAYS = 420
PARAMS = [  # (sma_period, target_vol, vol_lookback)
    (50, "0.4", 30),
    (20, "0.6", 10),
    (100, "0.8", 30),
]


def closes() -> list[str]:
    seed = 20261220
    price = 30000.0
    out = []
    for i in range(N_DAYS):
        seed = (seed * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        u = (seed >> 11) / float(1 << 53) - 0.5  # uniform in [-0.5, 0.5)
        if i < 120:
            drift, vol = 0.004, 0.10
        elif i < 180:
            drift, vol = -0.012, 0.18
        elif i < 300:
            drift, vol = 0.0, 0.06
        else:
            drift, vol = 0.006, 0.12
        price *= 1.0 + drift + vol * u
        out.append(f"{price:.2f}")
    return out


def main() -> None:
    cs = closes()
    c = [float(x) for x in cs]
    t = [i * DAY_MS for i in range(N_DAYS)]
    rb = lib.Bars(t, c, c, c, c, [1.0] * N_DAYS)
    cases = []
    for n, tv, vlb in PARAMS:
        s = signals.sig_sma(rb, n)
        v = signals.volscale(rb, float(tv), vlb, 24)
        raw = [s[j] * v[j] for j in range(N_DAYS)]
        held = signals.band(raw)
        # Cross-check: the 1h-bar entry point gives the same daily targets.
        hourly = lib.Bars([], [], [], [], [], [])
        for j in range(N_DAYS):
            for h in range(24):
                hourly.t.append(t[j] + h * 3_600_000)
                for arr in (hourly.o, hourly.h, hourly.l, hourly.c):
                    arr.append(c[j])
                hourly.v.append(1.0)
        w = signals.w_trendvol(hourly, tf=24, trend="sma", n=n, tv=float(tv), vlb=vlb)
        assert all(w[j * 24 + 23] == held[j] for j in range(N_DAYS)), "hourly mismatch"
        cases.append({
            "sma_period": n, "target_vol": tv, "vol_lookback": vlb, "band": str(signals.BAND),
            "raw": [repr(x) for x in raw], "held": [repr(x) for x in held],
        })
    with open(os.path.join(HERE, "trend_vol_reference.json"), "w") as f:
        json.dump({"source": "testing/research/trend/signals.py w_trendvol (tf=24)",
                   "closes": cs, "cases": cases}, f, indent=0)
        f.write("\n")


if __name__ == "__main__":
    main()
