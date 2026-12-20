import sys, json
sys.path.insert(0, "testing/research"); sys.path.insert(0, "testing/research/trend")
import lib, signals as S, grids as G
from run import TEST_BARS
b = lib.load(sys.argv[1], allow_holdout=True)
make_w, grid = G.STRATEGIES["trendvol"] if hasattr(G, "STRATEGIES") else None
start = next(i for i in range(len(b)) if b.t[i] >= lib.DEV_CUTOFF_MS)
train = next(i for i in range(len(b)) if b.t[i] >= 1640995200000)  # same 24-month train length as dev runs
w, chosen = lib.walk_forward(b, make_w, grid, train, TEST_BARS)
# walk_forward rolls from index `train`; we report only the holdout part, windows chosen with data before each
hb = lib._slice(b, start, len(b))
for name, (f, s) in {"1x": (10, 5), "1.5x": (15, 7.5), "2x": (20, 10)}.items():
    r = lib.run(hb, w[start:], f, s); bh = lib.run(hb, [1.0]*len(hb), f, s)
    print(name, "STRAT", lib.fmt(lib.metrics(hb, r)))
    print(name, "B&H  ", lib.fmt(lib.metrics(hb, bh)))
    if name == "1x": print("p", lib.block_bootstrap_pvalue(r, bh))
print("windows:", [ (c["params"]) for c in chosen if c["to"] >= lib.DEV_CUTOFF_MS])
