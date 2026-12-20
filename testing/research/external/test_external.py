"""Self-test: nice -n 19 python3 -I testing/research/external/test_external.py"""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE); sys.path.insert(0, os.path.join(HERE, ".."))
import lib, rotation, features  # noqa: E401

btc = lib.resample(lib.load(), 24)
eth = lib.resample(lib.load(features.ETH_PATH), 24)
bb, be = rotation.align(btc, eth)
assert len(bb) == len(btc), "BTC/ETH daily bars should align fully"
import random
rng = random.Random(1)
ws = [rng.choice([0.0, 0.3, 1.0]) for _ in range(len(bb))]
# BTC-only targets reproduce lib.run exactly; ETH-only reproduce lib.run on ETH bars
r1 = rotation.run2(bb, be, [(x, 0.0) for x in ws]); r2 = lib.run(bb, ws)
assert max(abs(a - b) for a, b in zip(r1.equity, r2.equity)) < 1e-12 and r1.trades == r2.trades
r1 = rotation.run2(bb, be, [(0.0, x) for x in ws]); r2 = lib.run(be, ws)
assert max(abs(a - b) for a, b in zip(r1.equity, r2.equity)) < 1e-12
# a BTC->ETH switch pays two sides
r = rotation.run2(lib._slice(bb, 0, 4), lib._slice(be, 0, 4), [(1, 0), (0, 1), (0, 1), (0, 1)])
assert abs(r.costs - (0.0015 + 0.003)) < 1e-12 and r.trades == 2
# weights clipped to sum <= 1
r = rotation.run2(lib._slice(bb, 0, 3), lib._slice(be, 0, 3), [(1, 1)] * 3)
assert r.exposure[-1] == 1.0
# walk_forward2 with a 1-point grid == plain run2 of that rule after the train span
mk = lambda b, e, k: [(1.0, 0.0) if i % k else (0.0, 1.0) for i in range(len(b))]
w, ch = rotation.walk_forward2(bb, be, mk, [{"k": 3}], 731, 182)
assert all(w[i] == mk(bb, be, 3)[i] for i in range(731, len(bb))) and all(x == (0.0, 0.0) for x in w[:731])
# features are causal: values at bar i must not change when future bars are removed
F = features.Features(btc)
cut = 1000
Fc = features.Features(lib._slice(btc, 0, cut + 1), horizon_ms=btc.t[cut] + 24 * lib.HOUR_MS)
for name, fa, fb in [("fund", F.fund(7), Fc.fund(7)), ("prem", F.prem(3), Fc.prem(3)),
                     ("imb", F.imb(3), Fc.imb(3)), ("pr", F.pct(F.fund(7)), Fc.pct(Fc.fund(7))),
                     ("sma", F.sma(50), Fc.sma(50))]:
    assert fa[: cut + 1] == fb[: cut + 1], name
# funding mean for a day uses only settlements strictly before the bar close
d = 800; t0, t1 = btc.t[d], btc.t[d] + 24 * lib.HOUR_MS
ev = [r for (tt, r) in features.load_funding() if t0 <= tt < t1]
assert abs(F.fund(1)[d] - sum(ev) / len(ev)) < 1e-15 and len(ev) == 3
print("external self-test OK")
