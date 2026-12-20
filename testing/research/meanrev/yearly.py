"""Per-calendar-year OOS returns of the walk-forward strategy vs B&H (1x costs).
Usage (repo root): nice -n 19 ionice -c3 python3 -I testing/research/meanrev/yearly.py SPEC [SPEC...]"""
import datetime as dt, json, os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE); sys.path.insert(0, os.path.join(HERE, ".."))
import lib, strategies as S
from robust import stitched
from run_wf import OUT, oos_eval, oos_start

b = lib.load(); s0 = oos_start(b)
for name in sys.argv[1:]:
    spec = json.load(open(os.path.join(OUT, f"{name}.json")))
    w = stitched(b, S.FUNCS[spec["fn"]], [c["params"] for c in spec["chosen"]], s0)
    ob, r, bh = oos_eval(b, w, s0)
    row = []
    for y in (2022, 2023, 2024, 2025):
        idx = [i for i, t in enumerate(ob.t) if dt.datetime.fromtimestamp(t / 1000, tz=dt.timezone.utc).year == y]
        i0, i1 = max(0, idx[0] - 1), idx[-1]
        row.append(f"{y}: {(r.equity[i1]/r.equity[i0]-1)*100:+.0f}% vs {(bh.equity[i1]/bh.equity[i0]-1)*100:+.0f}%")
    print(name, " | ".join(row))
