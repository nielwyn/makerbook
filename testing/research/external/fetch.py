"""Download external research data from data.binance.vision (stdlib only), verify .CHECKSUM,
store under data/research/ext/. Hard cap: months <= 2025-06 (holdout is off-limits).
Also verifies the already-present BTCUSDT 1m spot zips for 2020-01..2025-06 against their
official .CHECKSUM files (never opens later months).
Run: nice -n 19 ionice -c3 python3 -I testing/research/external/fetch.py
"""
import hashlib, os, sys, urllib.request

BASE = "https://data.binance.vision/data/"
ROOT = os.path.join(os.path.dirname(__file__), "..", "..", "..")
EXT = os.path.join(ROOT, "data", "research", "ext")
LAST = (2025, 6)


def months(y0=2020, m0=1):
    y, m = y0, m0
    while (y, m) <= LAST:
        yield f"{y:04d}-{m:02d}"
        m += 1
        if m == 13:
            y, m = y + 1, 1


def get(url):
    req = urllib.request.Request(url, headers={"User-Agent": "research-client"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read()


def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch(rel, dest_dir):
    ym = rel.rsplit("-", 2)[-2:]
    assert (int(ym[0]), int(ym[1][:2])) <= LAST, rel
    os.makedirs(dest_dir, exist_ok=True)
    dest = os.path.join(dest_dir, rel.rsplit("/", 1)[1])
    want = get(BASE + rel + ".CHECKSUM").decode().split()[0]
    if not (os.path.exists(dest) and sha(dest) == want):
        data = get(BASE + rel)
        if hashlib.sha256(data).hexdigest() != want:
            raise SystemExit(f"CHECKSUM MISMATCH {rel}")
        with open(dest, "wb") as f:
            f.write(data)
    return dest


def main():
    n = 0
    for ym in months():
        fetch(f"futures/um/monthly/fundingRate/BTCUSDT/BTCUSDT-fundingRate-{ym}.zip", os.path.join(EXT, "fundingRate"))
        fetch(f"futures/um/monthly/premiumIndexKlines/BTCUSDT/1h/BTCUSDT-1h-{ym}.zip", os.path.join(EXT, "premiumIndex1h"))
        fetch(f"spot/monthly/klines/ETHUSDT/1h/ETHUSDT-1h-{ym}.zip", os.path.join(EXT, "ETHUSDT1h"))
        n += 3
    # verify local BTC 1m spot zips (dev months only)
    bad = 0
    loc = os.path.join(ROOT, "data", "binance", "spot", "monthly", "klines", "BTCUSDT", "1m")
    for ym in months():
        rel = f"spot/monthly/klines/BTCUSDT/1m/BTCUSDT-1m-{ym}.zip"
        want = get(BASE + rel + ".CHECKSUM").decode().split()[0]
        p = os.path.join(loc, f"BTCUSDT-1m-{ym}.zip")
        if sha(p) != want:
            print("BTC 1m checksum mismatch", ym); bad += 1
    print(f"downloaded/verified {n} external files; BTC 1m local zips verified, mismatches={bad}")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
