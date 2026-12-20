"""Offline analysis of exported backtest fills against 1m klines (stdlib only)."""
import csv, io, sys, zipfile, random, statistics as st
from decimal import Decimal as D
from collections import defaultdict

zpath, fills_path = sys.argv[1], sys.argv[2]
rows = []
with zipfile.ZipFile(zpath) as z:
    for n in z.namelist():
        for r in csv.reader(io.TextIOWrapper(z.open(n), encoding="utf-8")):
            if r and r[0].isdigit():
                t = int(r[0]); t = t // 1000 if t >= 10**14 else t
                rows.append((t, float(r[1]), float(r[2]), float(r[3]), float(r[4])))
rows.sort()
idx = {r[0]: i for i, r in enumerate(rows)}
MIN = 60_000

def close_at(ts):  # close of the 1m candle containing ts
    i = idx.get(ts - ts % MIN)
    return None if i is None else rows[i][4]

def close_after(ts, mins):
    i = idx.get(ts - ts % MIN)
    if i is None or i + mins >= len(rows): return None
    return rows[i + mins][4]

# 1. Candle-level facts relevant to the fill model
n = len(rows) - 1
gap_down = sum(1 for a, b in zip(rows, rows[1:]) if b[1] <= a[4] - 0.01)
open_eq_close = sum(1 for a, b in zip(rows, rows[1:]) if abs(b[1] - a[4]) < 1e-9)
print(f"1m candles: {len(rows)}")
print(f"next open <= prev close - 1 tick (LimitMaker at bid=close-tick expires in sim): {gap_down/n:.1%}")
print(f"next open == prev close: {open_eq_close/n:.1%}")
# touch-without-through for a bid at close - 1 tick over the next 60 minutes
touch_only = through = 0
for i in range(0, len(rows) - 61, 7):
    lim = rows[i][4] - 0.01
    lows = [rows[j][3] for j in range(i + 1, i + 61)]
    m = min(lows)
    if m < lim - 1e-9: through += 1
    elif abs(m - lim) < 1e-9: touch_only += 1
print(f"bid@close-tick within 60m: traded through {through}, touched-only (real fill possible, sim no fill) {touch_only}")
ranges = [(r[2] - r[3]) / r[4] * 1e4 for r in rows]
print(f"1m high-low range bps: median {st.median(ranges):.1f}, p90 {sorted(ranges)[int(.9*len(ranges))]:.1f}, p99 {sorted(ranges)[int(.99*len(ranges))]:.1f}")
absret = [abs(b[4] / a[4] - 1) * 1e4 for a, b in zip(rows, rows[1:])]
print(f"|1m close-close| bps: median {st.median(absret):.2f}")
for h in (60, 240):
    r = [abs(rows[i + h][4] / rows[i][4] - 1) * 1e4 for i in range(0, len(rows) - h, h)]
    print(f"|{h}m return| bps: median {st.median(r):.1f}")

# 2. Fills per scenario: round-trip gross edge vs cost; post-fill drift of buys
fills = defaultdict(list)
with open(fills_path) as f:
    for r in csv.DictReader(f, delimiter="\t"):
        fills[r["scenario"]].append(r)

random.seed(1)
def drift(ts_list, h):
    out = []
    for ts in ts_list:
        p0, p1 = close_at(ts), close_after(ts, h)
        if p0 and p1: out.append((p1 / p0 - 1) * 1e4)
    return out

rand_ts = [rows[random.randrange(len(rows) - 300)][0] for _ in range(20000)]
base = {h: st.mean(drift(rand_ts, h)) for h in (1, 5, 15, 60, 240)}
print("\nrandom-time mean forward return bps:", {h: round(v, 2) for h, v in base.items()})

print("\nscenario | round trips | mean gross bps/rt | median gross | fee+slip bps/rt | net bps/rt | maker buys | buy-fill fwd ret bps (1/5/15/60/240m)")
for sc, fs in fills.items():
    if not sc.endswith("_f10_s5"):
        continue
    trips, buy = [], None
    buys = [r for r in fs if r["side"] == "Buy"]
    for r in fs:
        if r["side"] == "Buy":
            buy = r
        elif buy is not None:
            pb, ps = float(buy["price"]), float(r["price"])
            q = float(r["qty"])
            gross = (ps / pb - 1) * 1e4
            cost = (float(buy["fee"]) + float(r["fee"])) / (pb * q) * 1e4
            trips.append((gross, cost))
            buy = None
    maker_b = sum(1 for b in buys if b["liq"] == "Maker")
    fwd = [st.mean(drift([int(b["ts_ms"]) for b in buys], h)) if buys else float("nan") for h in (1, 5, 15, 60, 240)]
    if trips:
        g = [t[0] for t in trips]; c = [t[1] for t in trips]
        print(f"{sc} | {len(trips)} | {st.mean(g):.2f} | {st.median(g):.2f} | {st.mean(c):.2f} | {st.mean(g)-st.mean(c):.2f} | {maker_b}/{len(buys)} | " + "/".join(f"{x:.1f}" for x in fwd))
    else:
        print(f"{sc} | 0 | - | - | - | - | {maker_b}/{len(buys)} | " + "/".join(f"{x:.1f}" for x in fwd))

# 3. Adverse selection, EMA 1m: post-fill drift of maker entry vs the signal-time close
# (signal at candle close; maker fill time = close of fill candle)
print("\nAdverse selection: buy fill price vs close at fill time and 15/60 min later (ema_*_f10_s5)")
for sc in ("ema_1m_f10_s5", "ema_5m_f10_s5", "ema_15m_f10_s5", "ema_1h_f10_s5", "dca_1h_f10_s5", "dca_1m_f10_s5"):
    buys = [r for r in fills[sc] if r["side"] == "Buy"]
    d15 = [(close_after(int(b["ts_ms"]), 15) / float(b["price"]) - 1) * 1e4 for b in buys if close_after(int(b["ts_ms"]), 15)]
    d60 = [(close_after(int(b["ts_ms"]), 60) / float(b["price"]) - 1) * 1e4 for b in buys if close_after(int(b["ts_ms"]), 60)]
    neg = sum(1 for x in d15 if x < 0) / max(1, len(d15))
    print(f"{sc}: n={len(buys)} mean(close+15m / fill -1) {st.mean(d15):.2f} bps, share<0 {neg:.0%}; +60m {st.mean(d60):.2f} bps")

print("\nSE check")
for sc in ("ema_1m_f10_s5", "ema_5m_f10_s5", "dca_1m_f10_s5"):
    buys = [r for r in fills[sc] if r["side"] == "Buy"]
    d15 = [(close_after(int(b["ts_ms"]), 15) / float(b["price"]) - 1) * 1e4 for b in buys if close_after(int(b["ts_ms"]), 15)]
    print(sc, f"mean {st.mean(d15):.2f} se {st.stdev(d15)/len(d15)**0.5:.2f}")
# fill-candle close vs limit for maker buys: how far through
for sc in ("ema_1m_f10_s5", "dca_1m_f10_s5"):
    buys = [r for r in fills[sc] if r["side"] == "Buy"]
    d0 = [(close_at(int(b["ts_ms"])) / float(b["price"]) - 1) * 1e4 for b in buys]
    print(sc, f"close of fill candle vs limit: mean {st.mean(d0):.2f} bps, share below {sum(x<0 for x in d0)/len(d0):.0%}")
