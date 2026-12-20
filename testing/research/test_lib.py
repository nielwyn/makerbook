"""Self-test for lib.py: python3 -I testing/research/test_lib.py"""
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
import lib

b = lib.load()
bh = lib.buy_and_hold(b)
# B&H: one buy at open of bar 1, cost 15 bps, then price ratio close[-1]/open[1]
exp = (1 - 0.0015) * b.c[-1] / b.o[1]
assert abs(bh.equity[-1] - exp) / exp < 1e-9, (bh.equity[-1], exp)
# zero exposure = flat equity
z = lib.run(b, [0.0] * len(b)); assert z.equity[-1] == 1.0 and z.trades == 0
# cost scaling: flip every bar pays cost each time
flip = lib.run(lib._slice(b, 0, 101), [i % 2 for i in range(101)], fee_bps=0, slip_bps=0)
assert flip.trades == 99  # first target (0) is no trade
# a cheating strategy that peeks at the NEXT bar's close must look impossibly good, proving
# the honest path (decide at close t, fill at open t+1) is what run() enforces
cheat = [1.0 if i + 1 < len(b) and b.c[i + 1] > b.o[i + 1] else 0.0 for i in range(len(b))]
mc = lib.metrics(b, lib.run(b, cheat, fee_bps=0, slip_bps=0))
assert mc["sharpe"] > 10, mc
d = lib.resample(b, 24); assert abs(d.c[-1] - b.c[-1]) < 1e-9 and len(d) < len(b) / 23
m = lib.metrics(b, bh)
print("B&H dev 2020-01..2025-06:", lib.fmt(m))
try:
    lib.load("/tmp/claude-1000/s/582602513449/scratchpad/holdout/BTCUSDT-1h-holdout.csv"); print("GUARD FAILED"); sys.exit(1)
except RuntimeError:
    print("holdout guard OK")
print("lib self-test OK")
