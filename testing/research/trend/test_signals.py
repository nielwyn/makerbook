"""Causality self-test: python3 -I testing/research/trend/test_signals.py
For every strategy (first and last grid config), targets computed on truncated history must equal
targets computed on the full history (except the final bar, whose resampled bar may be partial)."""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, ".."))
import lib  # noqa: E402
from grids import STRATEGIES  # noqa: E402

b = lib.load()
b = lib._slice(b, 0, 24 * 500)
for name, (make_w, grid) in STRATEGIES.items():
    for p in (grid[0], grid[-1]):
        full = make_w(b, **p)
        assert all(0.0 <= x <= 1.0 for x in full), name
        for n in (24 * 300 + 7, 24 * 400 + 23, 24 * 450 + 3):
            tr = make_w(lib._slice(b, 0, n), **p)
            assert tr[: n - 1] == full[: n - 1], (name, p, n)
    print("causal OK", name)
# a signal only moves at resampled closes: daily strategy changes only on hour 23 bars
w = STRATEGIES["sma"][0](b, tf=24, n=50)
assert all((b.t[i] // 3600000) % 24 == 23 for i in range(1, len(w)) if w[i] != w[i - 1])
print("trend signal self-test OK")
