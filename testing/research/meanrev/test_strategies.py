"""Causality self-test: python3 -I testing/research/meanrev/test_strategies.py
Targets computed on a truncated history must equal the full-history targets on every bar
before the truncation point (the very last bar may legitimately differ: a partial coarse bar)."""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import lib
import strategies as S
from grids import SPECS

b = lib.load()
full = lib._slice(b, 0, 24 * 500)
cuts = [24 * 400 + 7, 24 * 450 + 13, 24 * 499 + 3]
for name, (fn, grid) in SPECS.items():
    for p in (grid[0], grid[-1]):
        wf = S.FUNCS[fn](full, **p)
        assert len(wf) == len(full) and all(0.0 <= x <= 1.0 for x in wf), name
        for m in cuts:
            wt = S.FUNCS[fn](lib._slice(full, 0, m), **p)
            bad = [i for i in range(m - 1) if abs(wt[i] - wf[i]) > 1e-12]
            assert not bad, (name, p, m, bad[:5])
    print("causal OK", name)
# coarse mapping: a daily decision must only appear from the last hour of that day on
d, gid, last = S.coarse(full, 24)
assert sum(last) == len(d) and S.map_back(list(range(len(d))), gid, last)[23] == 0
print("strategies self-test OK")
