#!/usr/bin/env python3
"""Backtest profitability study: does any makerbook strategy setting beat buy-and-hold?

Stdlib only; run with `python3 -I`. The backtests themselves are run by the offline batch
runner in testing/analysis/harness (a thin wrapper over makerbook_backtest; see its main.rs).
This script writes the job files, then reads the runner's output plus the raw Binance 1m
dumps (for buy-and-hold, market-order DCA and daily marks) and prints markdown tables.

  python3 -I backtest_study.py jobs   OUTDIR
  python3 -I backtest_study.py sens   DATA_DIR OUTDIR   # after ema_is.out exists
  python3 -I backtest_study.py report DATA_DIR OUTDIR   # after all *.out exist

Numbers here are for reporting only (floats); the engine itself uses Decimal.
Windows: in-sample 2020-01..2023-12, out-of-sample 2024-01..2026-11, full 2020-01..2026-11.
"""
import csv
import io
import json
import math
import os
import sys
import zipfile
from datetime import datetime, timezone

DAY = 86_400_000
MIN = 60_000
DUR = {"1m": MIN, "1h": 3_600_000, "4h": 14_400_000, "1d": DAY}
STEP = 1e-5  # BTCUSDT step size used by the backtester's default rules


def ms(y, m):
    return int(datetime(y, m, 1, tzinfo=timezone.utc).timestamp() * 1000)


WINDOWS = {
    "is": (ms(2020, 1), ms(2024, 1)),
    "oos": (ms(2024, 1), ms(2026, 12)),
    "full": (ms(2020, 1), ms(2026, 12)),
    "ref1m": (ms(2024, 1), ms(2024, 4)),
}
BASE_COST = {"maker_bps": "10", "taker_bps": "10", "slippage_bps": "3"}
EMA_QUOTE = 10_000.0
DCA_QUOTE = 100.0

PAIRS = [(f, s) for f in (5, 9, 12, 20, 50) for s in (21, 26, 50, 100, 200) if f < s]
RSI_BUY = ("60", "70", "99")
RSI_SELL = ("75", "80", "100")
EMA_INTERVALS = ("1h", "4h", "1d")
DCA_SCHED = [("1h", 24), ("4h", 6), ("1d", 1), ("1d", 7)]
DCA_OFFSETS = ("0", "5", "20", "50")


def ema_params(f, s, rb, rs):
    return {"fast_period": f, "slow_period": s, "rsi_period": 14, "rsi_buy_max": rb,
            "rsi_sell_min": rs, "quote_amount": str(int(EMA_QUOTE))}


def ema_name(iv, f, s, rb, rs):
    return f"ema {iv} {f}/{s} rsi<={rb} exit>={rs}"


def job(name, kind, iv, params, win, initial, cost=BASE_COST):
    s, e = WINDOWS[win]
    return {"name": name, "kind": kind, "interval": iv, "params": params, "start_ms": s,
            "end_ms": e, "initial_quote": initial, **cost}


def write_jobs(path, jobs):
    with open(path, "w") as f:
        for j in jobs:
            f.write(json.dumps(j) + "\n")


def cmd_jobs(out):
    for win in ("is", "oos"):
        jobs = [job(ema_name(iv, f, s, rb, rs), "ema_cross_rsi", iv, ema_params(f, s, rb, rs),
                    win, "1000000")
                for iv in EMA_INTERVALS for (f, s) in PAIRS for rb in RSI_BUY for rs in RSI_SELL
                if float(rb) < float(rs)]
        write_jobs(os.path.join(out, f"ema_{win}.jsonl"), jobs)
        if win == "is":  # same grid with zero fees/slippage: is there a gross edge at all?
            zero = {"maker_bps": "0", "taker_bps": "0", "slippage_bps": "0"}
            write_jobs(os.path.join(out, "ema_is_gross.jsonl"), [{**j, **zero} for j in jobs])
    for win in ("is", "oos", "full"):
        jobs = [job(f"dca {iv} every {n} offset {o}bps", "dca", iv,
                    {"quote_amount": str(int(DCA_QUOTE)), "every_n_candles": n, "max_buys": None,
                     "limit_offset_bps": o}, win, "10000000")
                for (iv, n) in DCA_SCHED for o in DCA_OFFSETS]
        write_jobs(os.path.join(out, f"dca_{win}.jsonl"), jobs)
    ref = [job(ema_name("1m", f, s, rb, rs), "ema_cross_rsi", "1m", ema_params(f, s, rb, rs),
               "ref1m", "1000000")
           for (f, s, rb, rs) in [(9, 21, "70", "80"), (20, 100, "70", "80"), (50, 200, "99", "100")]]
    write_jobs(os.path.join(out, "ema_ref1m.jsonl"), ref)


def load_out(path):
    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def round_trips(fills, last_close):
    """(net return incl. both fees, entry ts, exit ts or None) per round trip."""
    trips, pos = [], None
    for x in fills:
        p, q, fee = float(x["price"]), float(x["qty"]), float(x["fee"])
        if x["side"] == "buy":
            assert pos is None, "EMA strategy holds at most one entry"
            pos = (p * q + fee, q, x["ts"])
        else:
            cost, bq, ts0 = pos
            assert abs(q - bq) < 1e-9, "sell must close the whole entry"
            trips.append(((p * q - fee) / cost - 1.0, ts0, x["ts"], cost, q))
            pos = None
    if pos is not None:
        cost, bq, ts0 = pos
        trips.append((last_close * bq / cost - 1.0, ts0, None, cost, bq))
    return trips


def compounded_curve(trips, daily, d0, d1):
    """Daily equity (start 1.0) if every entry used the whole balance."""
    eq, mult, out, i = 1.0, 1.0, [], 0
    for d in range(d0, d1):
        while i < len(trips) and trips[i][2] is not None and trips[i][2] // DAY <= d:
            mult *= 1.0 + trips[i][0]
            i += 1
        eq = mult
        if i < len(trips) and trips[i][1] // DAY <= d:
            _, _, _, cost, q = trips[i]
            eq = mult * daily[d] * q / cost
        out.append(eq)
    return out


def max_dd(curve):
    peak, dd = -1.0, 0.0
    for v in curve:
        peak = max(peak, v)
        if peak > 0:
            dd = max(dd, 1.0 - v / peak)
    return dd * 100


def cagr(mult, days):
    return (mult ** (365.25 / days) - 1.0) * 100 if mult > 0 else -100.0


def scan(data_dir, start, end, need):
    """Daily last close and the open of every minute in `need`, from the 1m zip dumps."""
    daily, opens = {}, {}
    base = os.path.join(data_dir, "binance/spot/monthly/klines/BTCUSDT/1m")
    y, m = datetime.fromtimestamp(start / 1000, timezone.utc).timetuple()[:2]
    while ms(y, m) < end:
        with zipfile.ZipFile(os.path.join(base, f"BTCUSDT-1m-{y:04d}-{m:02d}.zip")) as z:
            names = z.namelist()
            assert len(names) == 1
            with z.open(names[0]) as fh:
                for row in csv.reader(io.TextIOWrapper(fh, "ascii")):
                    try:
                        t = int(row[0])
                    except ValueError:
                        continue
                    if t >= 100_000_000_000_000:
                        t //= 1000
                    if not start <= t < end:
                        continue
                    daily[t // DAY] = float(row[4])
                    if t in need:
                        opens[t] = float(row[1])
        y, m = (y + 1, 1) if m == 12 else (y, m + 1)
    return daily, opens


def buy_qty(quote, price):
    return math.floor(quote / price / STEP + 1e-9) * STEP


class Market:
    def __init__(self, data_dir, win, need=()):
        self.start, self.end = WINDOWS[win]
        need = set(need) | {self.start}
        self.daily, self.opens = scan(data_dir, self.start, self.end, need)
        self.d0, self.d1 = self.start // DAY, self.end // DAY
        self.days = self.d1 - self.d0
        self.last = self.daily[self.d1 - 1]

    def buy_hold(self, fee_bps=10, slip_bps=3):
        entry = self.opens[self.start] * (1 + slip_bps / 1e4) * (1 + fee_bps / 1e4)
        curve = [self.daily[d] / entry for d in range(self.d0, self.d1)]
        mult = self.last / entry
        return {"ret": (mult - 1) * 100, "cagr": cagr(mult, self.days), "dd": max_dd(curve)}


def ema_row(r, mk):
    trips = round_trips(r["fills"], mk.last)
    curve = compounded_curve(trips, mk.daily, mk.d0, mk.d1)
    mult = curve[-1] if curve else 1.0
    m = r["metrics"]
    buys = sum(1 for x in r["fills"] if x["side"] == "buy")
    return {"name": r["name"], "ret": (mult - 1) * 100, "cagr": cagr(mult, mk.days),
            "dd": max_dd(curve), "trips": len(trips), "fills": len(r["fills"]),
            "win": 100 * sum(1 for t in trips if t[0] > 0) / len(trips) if trips else 0.0,
            "exposure": float(m["exposure_pct"]), "fees": float(m["fees_paid"]),
            "unfilled_buys": r["buy_signals"] - buys, "buy_signals": r["buy_signals"],
            "engine_ret": float(m["total_return_pct"]), "gaps": r["gaps"],
            "stuck_days": stuck_days(r, mk.end)}


def stuck_days(r, end):
    """Days the last buy order sat unfilled at window end (0 if none)."""
    sigs, fills = r["signals"], r["fills"]
    if sigs and sigs[-1][1] == "buy" and (not fills or fills[-1]["ts"] < sigs[-1][0]):
        return (end - sigs[-1][0]) / DAY
    return 0.0


def dca_schedule(iv, n, start, end):
    d = DUR[iv]
    k, out = 0, []
    while start + (k + 1) * d <= end:
        if k % n == 0:
            out.append(start + (k + 1) * d - 1)  # close time of candle k
        k += 1
    return out


def dca_rows(rows, data_dir, win):
    """DCA run vs a market-order DCA buying DCA_QUOTE at every scheduled point (next 1m open,
    taker 10 bps + 3 bps slip), with the same cash budget: unspent cash stays as USDT."""
    start, end = WINDOWS[win]
    scheds = {(iv, n): dca_schedule(iv, n, start, end) for (iv, n) in DCA_SCHED}
    need = {t + 1 for s in scheds.values() for t in s if t + 1 < end}
    mk = Market(data_dir, win, need)
    out, base = [], {}
    for (iv, n), s in scheds.items():
        spent = btc = 0.0
        for t in s:
            if t + 1 not in mk.opens:
                continue
            p = mk.opens[t + 1] * (1 + 3 / 1e4)
            q = buy_qty(DCA_QUOTE, p)
            spent += p * q * (1 + 10 / 1e4)
            btc += q
        base[(iv, n)] = {"sched": len(s), "spent": spent, "btc": btc, "val": btc * mk.last}
    for r in rows:
        _, iv, _, n = r["name"].split()[:4]
        b = base[(iv, int(n))]
        spent = sum(float(x["price"]) * float(x["qty"]) + float(x["fee"]) for x in r["fills"])
        btc = sum(float(x["qty"]) for x in r["fills"])
        sigs = r["signals"]
        fill_ts = [x["ts"] for x in r["fills"]]
        # one order at a time: a signal's fill (if any) comes before the next signal
        improv, j, filled_sig = [], 0, 0
        for i, (t, _, _) in enumerate(sigs):
            nxt = sigs[i + 1][0] if i + 1 < len(sigs) else float("inf")
            while j < len(fill_ts) and fill_ts[j] < t:
                j += 1
            if j < len(fill_ts) and fill_ts[j] < nxt:
                filled_sig += 1
                m = mk.opens.get(t + 1)
                if m:
                    mkt = m * (1 + 3 / 1e4) * (1 + 10 / 1e4)
                    paid = float(r["fills"][j]["price"]) * (1 + 10 / 1e4)
                    improv.append((mkt - paid) / mkt * 1e4)
        stuck_days = 0.0
        if sigs and (not fill_ts or fill_ts[-1] < sigs[-1][0]):
            stuck_days = (end - sigs[-1][0]) / DAY
        improv.sort()
        wealth = btc * mk.last + (b["spent"] - spent)  # same cash budget as market-DCA
        out.append({
            "name": r["name"], "sched": b["sched"], "signals": len(sigs), "fills": len(fill_ts),
            "expired": len(sigs) - filled_sig - (1 if stuck_days else 0),
            "deployed": spent / b["spent"] * 100, "stuck_days": stuck_days,
            "last_fill": datetime.fromtimestamp(fill_ts[-1] / 1000, timezone.utc).strftime("%Y-%m")
            if fill_ts else "-",
            "improv_bps": improv[len(improv) // 2] if improv else float("nan"),
            "wealth_vs_mkt": (wealth / b["val"] - 1) * 100,
            "ret_on_spent": (btc * mk.last / spent - 1) * 100 if spent else 0.0,
            "mkt_ret": (b["val"] / b["spent"] - 1) * 100, "gaps": r["gaps"]})
    return out, mk


def best_is(rows, iv, k=3, min_trips=8):
    c = [r for r in rows if r["name"].split()[1] == iv and r["trips"] >= min_trips]
    return sorted(c, key=lambda r: -r["ret"])[:k]


def cmd_sens(out, data_dir):
    rows = load_out(os.path.join(out, "ema_is.out"))
    mk = Market(data_dir, "is")
    ema = [ema_row(r, mk) for r in rows]
    best = max((r for r in ema if r["trips"] >= 8), key=lambda r: r["ret"])
    by_name = {r["name"]: r for r in rows}
    src = None
    for line in open(os.path.join(out, "ema_is.jsonl")):
        j = json.loads(line)
        if j["name"] == best["name"]:
            src = j
    assert src and best["name"] in by_name
    for win in ("is", "oos"):
        jobs = []
        for tag, cost in [("bnb 7.5/7.5 slip3", {"maker_bps": "7.5", "taker_bps": "7.5", "slippage_bps": "3"}),
                          ("10/10 slip10", {"maker_bps": "10", "taker_bps": "10", "slippage_bps": "10"}),
                          ("zero cost", {"maker_bps": "0", "taker_bps": "0", "slippage_bps": "0"})]:
            jobs.append(job(f"{best['name']} | {tag}", "ema_cross_rsi", src["interval"],
                            src["params"], win, "1000000", cost))
        write_jobs(os.path.join(out, f"sens_{win}.jsonl"), jobs)
    print(best["name"])


def f1(x):
    return f"{x:,.1f}"


def cmd_report(data_dir, out):
    res = {}
    print("## Buy-and-hold baselines (entry: taker 10 bps + 3 bps slip; marked at last close)\n")
    print("| window | return % | CAGR % | max DD % |\n|---|---:|---:|---:|")
    mks = {}
    for win in ("is", "oos", "full", "ref1m"):
        mks[win] = Market(data_dir, win)
        bh = mks[win].buy_hold()
        res[f"bh_{win}"] = bh
        print(f"| {win} | {f1(bh['ret'])} | {f1(bh['cagr'])} | {f1(bh['dd'])} |")
    bh7 = mks["is"].buy_hold(7.5)
    res["bh_is_bnb"] = bh7

    ema = {win: [ema_row(r, mks[win[:3].rstrip("_")]) for r in load_out(os.path.join(out, f"ema_{win}.out"))]
           for win in ("is", "oos", "is_gross")}
    oos_by = {r["name"]: r for r in ema["oos"]}
    hdr = ("| setting | IS ret % | IS CAGR % | IS DD % | IS trips | IS win % | IS expo % "
           "| OOS ret % | OOS CAGR % | OOS DD % | OOS trips | OOS win % | OOS unfilled buys "
           "| OOS stuck at end (days) |")
    print("\n## EMA x RSI: top 3 in-sample per interval, then the same settings out-of-sample\n")
    print(hdr + "\n|" + "---|" * 14)
    picks = []
    for iv in EMA_INTERVALS:
        for r in best_is(ema["is"], iv):
            o = oos_by[r["name"]]
            picks.append((r, o))
            print(f"| {r['name']} | {f1(r['ret'])} | {f1(r['cagr'])} | {f1(r['dd'])} | {r['trips']} "
                  f"| {f1(r['win'])} | {f1(r['exposure'])} | {f1(o['ret'])} | {f1(o['cagr'])} "
                  f"| {f1(o['dd'])} | {o['trips']} | {f1(o['win'])} | {o['unfilled_buys']}/{o['buy_signals']} | {o['stuck_days']:.0f} |")
    res["ema_picks"] = [(a, b) for a, b in picks]

    print("\n## EMA x RSI grid summary (all settings)\n")
    print("| window | interval | settings | beat B&H return | median ret % | best ret % (hindsight) "
          "| median trips | settings with >0 ret | stuck >90 d at end |")
    print("|---|---|---:|---:|---:|---:|---:|---:|---:|")
    for win in ("is", "is_gross", "oos"):
        bh = res[f"bh_{win[:3].rstrip('_')}"]["ret"]
        for iv in EMA_INTERVALS:
            rs = [r for r in ema[win] if r["name"].split()[1] == iv]
            rets = sorted(r["ret"] for r in rs)
            trips = sorted(r["trips"] for r in rs)
            best = max(rs, key=lambda r: r["ret"])
            stuck = sum(1 for r in rs if r["stuck_days"] > 90)
            print(f"| {win} | {iv} | {len(rs)} | {sum(1 for x in rets if x > bh)} "
                  f"| {f1(rets[len(rets) // 2])} | {f1(best['ret'])} ({best['name']}) "
                  f"| {trips[len(trips) // 2]} | {sum(1 for x in rets if x > 0)} | {stuck} |")

    print("\n## Cost sensitivity for the best in-sample setting\n")
    print("| run | window | ret % | CAGR % | DD % | trips | win % |\n|---|---|---:|---:|---:|---:|---:|")
    for win in ("is", "oos"):
        p = os.path.join(out, f"sens_{win}.out")
        if os.path.exists(p):
            for r in load_out(p):
                e = ema_row(r, mks[win])
                print(f"| {e['name']} | {win} | {f1(e['ret'])} | {f1(e['cagr'])} | {f1(e['dd'])} "
                      f"| {e['trips']} | {f1(e['win'])} |")

    print("\n## EMA x RSI on 1m (reference, 2024-01..2024-03)\n")
    print("| setting | ret % | DD % | trips | win % | unfilled buys | fees per $10k ticket |"
          "\n|---|---:|---:|---:|---:|---:|---:|")
    for r in load_out(os.path.join(out, "ema_ref1m.out")):
        e = ema_row(r, mks["ref1m"])
        print(f"| {e['name']} | {f1(e['ret'])} | {f1(e['dd'])} | {e['trips']} | {f1(e['win'])} "
              f"| {e['unfilled_buys']}/{e['buy_signals']} | {f1(e['fees'])} |")
    print(f"\n(B&H ref1m: {f1(res['bh_ref1m']['ret'])} %)")

    print("\n## DCA ($100 per scheduled buy) vs market-order DCA on the same schedule\n")
    print("| window | setting | scheduled | orders placed | filled | expired unfilled "
          "| stuck at end (days) | last fill | cash deployed % | median entry gain per fill (bps) "
          "| final wealth vs market-DCA % | market-DCA return on spent % |")
    print("|---|---|---:|---:|---:|---:|---:|---|---:|---:|---:|---:|")
    for win in ("is", "oos", "full"):
        rows, _ = dca_rows(load_out(os.path.join(out, f"dca_{win}.out")), data_dir, win)
        for d in rows:
            print(f"| {win} | {d['name']} | {d['sched']} | {d['signals']} | {d['fills']} "
                  f"| {d['expired']} | {d['stuck_days']:.0f} | {d['last_fill']} | {f1(d['deployed'])} "
                  f"| {d['improv_bps']:.1f} | {d['wealth_vs_mkt']:+.1f} | {f1(d['mkt_ret'])} |")
    gaps = {r["gaps"] for f in os.listdir(out) if f.endswith(".out") for r in load_out(os.path.join(out, f))}
    print(f"\n(data gaps seen by the backtester per window: {sorted(gaps)})")


if __name__ == "__main__":
    c = sys.argv[1]
    if c == "jobs":
        cmd_jobs(sys.argv[2])
    elif c == "sens":
        cmd_sens(sys.argv[3], sys.argv[2])
    elif c == "report":
        cmd_report(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
