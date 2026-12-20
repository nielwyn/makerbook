"""Build derived external series under data/research/ext/ (stdlib only, causal, <= 2025-06-30).
Outputs:
  funding.csv      calc_time_ms,rate              (BTCUSDT USD-M perp, 8h settlements)
  premium1h.csv    open_time_ms,close             (BTCUSDT USD-M premium index, 1h)
  ETHUSDT-1h.csv   open_time_ms,open,high,low,close,volume  (same format as BTC dev csv)
  BTC-taker-1h.csv open_time_ms,volume,taker_buy_base       (aggregated from 1m spot zips)
Run: nice -n 19 ionice -c3 python3 -I testing/research/external/data.py
"""
import csv, io, os, sys, zipfile

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import lib  # noqa: E402

ROOT = os.path.join(os.path.dirname(__file__), "..", "..", "..")
EXT = os.path.join(ROOT, "data", "research", "ext")
CUT = lib.DEV_CUTOFF_MS
H = lib.HOUR_MS


def ms(x: str) -> int:
    t = int(x)
    return t // 1000 if t > 10**14 else t   # Binance spot switched to microseconds in 2025


def rows(path):
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            with z.open(name) as f:
                for row in csv.reader(io.TextIOWrapper(f)):
                    if row and row[0][:1].isdigit():
                        yield row


def month_files(d, prefix):
    out = []
    for f in sorted(os.listdir(d)):
        ym = f[len(prefix):len(prefix) + 7]
        if f.startswith(prefix) and f.endswith(".zip") and ym <= "2025-06":
            out.append(os.path.join(d, f))
    return out


def write(name, header, data):
    with open(os.path.join(EXT, name), "w", newline="") as f:
        w = csv.writer(f); w.writerow(header); w.writerows(data)
    print(name, len(data), "rows")


def main():
    fr = []
    for p in month_files(os.path.join(EXT, "fundingRate"), "BTCUSDT-fundingRate-"):
        for r in rows(p):
            t = ms(r[0])
            if t < CUT:
                fr.append((t, r[2]))
    write("funding.csv", ["calc_time_ms", "rate"], sorted(set(fr)))

    pr = {}
    for p in month_files(os.path.join(EXT, "premiumIndex1h"), "BTCUSDT-1h-"):
        for r in rows(p):
            t = ms(r[0])
            if t < CUT:
                pr[t] = r[4]
    write("premium1h.csv", ["open_time_ms", "close"], sorted(pr.items()))

    eth = {}
    for p in month_files(os.path.join(EXT, "ETHUSDT1h"), "ETHUSDT-1h-"):
        for r in rows(p):
            t = ms(r[0])
            if t < CUT:
                eth[t] = r[1:6]
    write("ETHUSDT-1h.csv", ["open_time_ms", "open", "high", "low", "close", "volume"],
          [[t] + v for t, v in sorted(eth.items())])

    agg = {}
    d = os.path.join(ROOT, "data", "binance", "spot", "monthly", "klines", "BTCUSDT", "1m")
    for p in month_files(d, "BTCUSDT-1m-"):
        for r in rows(p):
            t = ms(r[0])
            if t >= CUT:
                continue
            k = t - t % H
            a = agg.get(k)
            if a is None:
                agg[k] = [float(r[5]), float(r[9])]
            else:
                a[0] += float(r[5]); a[1] += float(r[9])
    write("BTC-taker-1h.csv", ["open_time_ms", "volume", "taker_buy_base"],
          [[k, f"{v:.8f}", f"{tb:.8f}"] for k, (v, tb) in sorted(agg.items())])


if __name__ == "__main__":
    main()
