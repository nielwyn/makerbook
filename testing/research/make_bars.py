"""Build 1h BTCUSDT bars from Binance monthly 1m zips (stdlib only).

Writes data/research/BTCUSDT-1h-dev.csv (open_time < 2025-07-01 UTC) and
data/research/BTCUSDT-1h-holdout.csv (2025-07-01 UTC .. end).
Research agents use ONLY the dev file; the holdout is evaluated once by the dispatcher.
Run: nice -n 19 python3 -I testing/research/make_bars.py
"""
import csv
import datetime as dt
import glob
import io
import os
import zipfile

SRC = "data/binance/spot/monthly/klines/BTCUSDT/1m"
OUT = "data/research"
CUT = int(dt.datetime(2025, 7, 1, tzinfo=dt.timezone.utc).timestamp() * 1000)
HOUR = 3_600_000


def to_ms(v: str) -> int:
    t = int(v)
    return t // 1000 if t > 10**14 else t  # newer dumps use microseconds


def main() -> None:
    bars: dict[int, list] = {}  # hour -> [first_t, open, high, low, last_t, close, volume]
    for z in sorted(glob.glob(f"{SRC}/*.zip")):
        with zipfile.ZipFile(z) as zf:
            for name in zf.namelist():
                for row in csv.reader(io.TextIOWrapper(zf.open(name))):
                    if not row or not row[0].isdigit():
                        continue
                    t = to_ms(row[0])
                    o, hi, lo, c, v = (float(x) for x in row[1:6])
                    h = t - t % HOUR
                    b = bars.get(h)
                    if b is None:
                        bars[h] = [t, o, hi, lo, t, c, v]
                        continue
                    if t < b[0]:
                        b[0], b[1] = t, o
                    if t > b[4]:
                        b[4], b[5] = t, c
                    b[2] = max(b[2], hi)
                    b[3] = min(b[3], lo)
                    b[6] += v
    os.makedirs(OUT, exist_ok=True)
    hours = sorted(bars)
    n_dev = n_hold = 0
    with open(f"{OUT}/BTCUSDT-1h-dev.csv", "w", newline="") as fd, \
         open(f"{OUT}/BTCUSDT-1h-holdout.csv", "w", newline="") as fh:
        wd, wh = csv.writer(fd), csv.writer(fh)
        for w in (wd, wh):
            w.writerow(["open_time_ms", "open", "high", "low", "close", "volume"])
        for h in hours:
            b = bars[h]
            row = [h, b[1], b[2], b[3], b[5], round(b[6], 8)]
            if h < CUT:
                wd.writerow(row); n_dev += 1
            else:
                wh.writerow(row); n_hold += 1
    print(f"dev bars {n_dev} ({dt.datetime.fromtimestamp(hours[0]/1000, dt.timezone.utc):%Y-%m-%d} .. 2025-06-30), holdout bars {n_hold}")


if __name__ == "__main__":
    main()
