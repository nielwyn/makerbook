#!/usr/bin/env python3
"""Offline trainer for the makerbook `ml` strategy (not run in CI).

Reads Binance monthly 1m kline dumps from MAKERBOOK_DATA_DIR
({data_dir}/binance/spot/monthly/klines/{SYM}/1m/{SYM}-1m-YYYY-MM.zip), aggregates them to the
strategy interval, builds exactly the features of engine/crates/strategy/src/ml/features.rs,
labels each candle with next close > close, evaluates with walk-forward validation only
(rolling train/test windows in time order, no shuffling, an embargo so no label leaks into a
test window), prints per-fold metrics and exports an ONNX model with input "features" [1, n]
f32 and output "p_up" [1, 1] f32.

No prediction claims: the per-fold numbers are what to look at; a model that does not beat the
base rate out of sample should not be traded.
"""

from __future__ import annotations

import argparse
import csv
import io
import math
import os
import sys
import zipfile
from pathlib import Path

import numpy as np
import pandas as pd

INTERVAL_MS = {
    "1m": 60_000,
    "5m": 300_000,
    "15m": 900_000,
    "1h": 3_600_000,
    "4h": 14_400_000,
    "1d": 86_400_000,
}
MIN_WINDOW = 20  # = features::MIN_WINDOW
PERIOD = 14  # RSI / ATR period
MICROS_THRESHOLD = 100_000_000_000_000  # timestamps >= this are microseconds (2025+ dumps)


# ---------------------------------------------------------------- data
# Prices/volumes are floats here: they only become ML features (01 §2), never money.


def read_zip(path: Path) -> list[tuple[int, float, float, float, float, float]]:
    rows = []
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            if not name.endswith(".csv"):
                continue
            with z.open(name) as f:
                for rec in csv.reader(io.TextIOWrapper(f, encoding="utf-8")):
                    if not rec or not rec[0].strip().isdigit():
                        continue  # header row
                    ts = int(rec[0])
                    if ts >= MICROS_THRESHOLD:
                        ts //= 1000
                    o, h, l, c, v = (float(x) for x in rec[1:6])
                    rows.append((ts, o, h, l, c, v))
    return rows


def load_candles(data_dir: Path, symbol: str, interval: str) -> pd.DataFrame:
    """Closed candles of `interval`, oldest first, aligned to UTC interval starts."""
    root = data_dir / "binance" / "spot" / "monthly" / "klines" / symbol / "1m"
    files = sorted(root.glob(f"{symbol}-1m-*.zip"))
    if not files:
        sys.exit(f"no dumps under {root} (run the engine's import tool first)")
    rows = [r for p in files for r in read_zip(p)]
    df = pd.DataFrame(rows, columns=["open_time", "open", "high", "low", "close", "volume"])
    df = df.drop_duplicates("open_time").sort_values("open_time").reset_index(drop=True)
    step = INTERVAL_MS[interval]
    if step == 60_000:
        return df
    df["bucket"] = df["open_time"] // step * step
    agg = df.groupby("bucket", sort=True).agg(
        open=("open", "first"),
        high=("high", "max"),
        low=("low", "min"),
        close=("close", "last"),
        volume=("volume", "sum"),
        n=("open", "size"),
    )
    # Only complete buckets (the engine only feeds closed candles).
    agg = agg[agg["n"] == step // 60_000].drop(columns="n")
    return agg.rename_axis("open_time").reset_index()


# ---------------------------------------------------------------- features (= features.rs)


def wilder(xs: np.ndarray) -> float:
    avg = float(np.sum(xs[:PERIOD])) / PERIOD
    for x in xs[PERIOD:]:
        avg = (avg * (PERIOD - 1) + float(x)) / PERIOD
    return avg


def ema(closes: np.ndarray, period: int) -> float:
    alpha = 2.0 / (period + 1.0)
    e = float(closes[0])
    for x in closes[1:]:
        e = alpha * float(x) + (1.0 - alpha) * e
    return e


def features(close: np.ndarray, high: np.ndarray, low: np.ndarray, volume: np.ndarray):
    """Feature vector of one window (oldest first), or None. Mirrors features.rs exactly."""
    n = len(close)
    if n < MIN_WINDOW or np.any(close <= 0):
        return None
    prev, cur = close[:-1], close[1:]
    logret = np.log(cur / prev)
    d = cur - prev
    gains, losses = np.maximum(d, 0.0), np.maximum(-d, 0.0)
    h, l = high[1:], low[1:]
    tr = np.maximum(np.maximum(h - l, np.abs(h - prev)), np.abs(l - prev))
    g, lo = wilder(gains), wilder(losses)
    if lo == 0.0:
        rsi = 50.0 if g == 0.0 else 100.0
    else:
        rsi = 100.0 - 100.0 / (1.0 + g / lo)
    mean_vol = float(np.sum(volume)) / n
    vol_ratio = 0.0 if mean_vol == 0.0 else float(volume[-1]) / mean_vol
    out = [*logret.tolist(), rsi / 100.0, ema(close, 9) / ema(close, 21) - 1.0,
           wilder(tr) / float(close[-1]), vol_ratio]
    if not all(math.isfinite(x) for x in out):
        return None
    return np.asarray(out, dtype=np.float64).astype(np.float32)


def dataset(df: pd.DataFrame, window: int):
    """X[t] from candles t-window+1..t, y[t] = close[t+1] > close[t]; time order kept."""
    c, h, l, v = (df[k].to_numpy(dtype=np.float64) for k in ("close", "high", "low", "volume"))
    xs, ys, ts = [], [], []
    for t in range(window - 1, len(df) - 1):
        x = features(c[t - window + 1 : t + 1], h[t - window + 1 : t + 1],
                     l[t - window + 1 : t + 1], v[t - window + 1 : t + 1])
        if x is None:
            continue
        xs.append(x)
        ys.append(int(c[t + 1] > c[t]))
        ts.append(int(df["open_time"].iloc[t]))
    return np.vstack(xs), np.asarray(ys), np.asarray(ts)


# ---------------------------------------------------------------- model


def make_model(seed: int):
    from sklearn.linear_model import LogisticRegression
    from sklearn.pipeline import make_pipeline
    from sklearn.preprocessing import StandardScaler

    return make_pipeline(StandardScaler(), LogisticRegression(C=0.1, max_iter=2000, random_state=seed))


def walk_forward(X, y, ts, train: int, test: int, embargo: int, seed: int) -> None:
    from sklearn.metrics import accuracy_score, log_loss, roc_auc_score

    start, fold = 0, 0
    print(f"{'fold':>4} {'train_from':>13} {'test_from':>13} {'n_test':>6} "
          f"{'base':>6} {'acc':>6} {'auc':>6} {'logloss':>8}")
    while start + train + embargo + test <= len(y):
        tr = slice(start, start + train)
        te = slice(start + train + embargo, start + train + embargo + test)
        if len(np.unique(y[tr])) < 2:
            start += test
            continue
        m = make_model(seed).fit(X[tr], y[tr])
        p = m.predict_proba(X[te])[:, 1]
        yt = y[te]
        auc = roc_auc_score(yt, p) if len(np.unique(yt)) == 2 else float("nan")
        print(f"{fold:>4} {ts[tr.start]:>13} {ts[te.start]:>13} {len(yt):>6} "
              f"{yt.mean():>6.3f} {accuracy_score(yt, p >= 0.5):>6.3f} {auc:>6.3f} "
              f"{log_loss(yt, p, labels=[0, 1]):>8.4f}")
        fold += 1
        start += test
    if fold == 0:
        sys.exit("not enough data for one walk-forward fold; lower --train/--test")


def export_onnx(model, n_features: int, out: Path) -> None:
    import onnx
    from onnx import TensorProto, helper
    from skl2onnx import convert_sklearn
    from skl2onnx.common.data_types import FloatTensorType

    onx = convert_sklearn(
        model,
        initial_types=[("features", FloatTensorType([None, n_features]))],
        options={id(model.steps[-1][1]): {"zipmap": False}},
        target_opset=17,
    )
    g = onx.graph
    probs = next(o.name for o in g.output if "prob" in o.name)
    for name, vals in (("p_up_starts", [1]), ("p_up_ends", [2]), ("p_up_axes", [1])):
        g.initializer.append(helper.make_tensor(name, TensorProto.INT64, [1], vals))
    g.node.append(helper.make_node("Slice", [probs, "p_up_starts", "p_up_ends", "p_up_axes"], ["p_up"]))
    del g.output[:]
    g.output.append(helper.make_tensor_value_info("p_up", TensorProto.FLOAT, [None, 1]))
    onnx.checker.check_model(onx)
    out.write_bytes(onx.SerializeToString())


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--symbol", default="BTCUSDT")
    ap.add_argument("--interval", default="1h", choices=sorted(INTERVAL_MS))
    ap.add_argument("--window", type=int, default=32, help="= MlParams.window (>= 20)")
    ap.add_argument("--train", type=int, default=4000, help="samples per training window")
    ap.add_argument("--test", type=int, default=500, help="samples per test window")
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--out", type=Path, default=Path("model.onnx"))
    a = ap.parse_args()
    if a.window < MIN_WINDOW:
        sys.exit(f"--window must be >= {MIN_WINDOW}")
    data_dir = Path(os.environ.get("MAKERBOOK_DATA_DIR", "./data"))
    df = load_candles(data_dir, a.symbol.upper(), a.interval)
    X, y, ts = dataset(df, a.window)
    print(f"{a.symbol} {a.interval}: {len(df)} candles, {len(y)} samples, {X.shape[1]} features")
    # Embargo of 1 sample: the last training label looks one candle ahead.
    walk_forward(X, y, ts, a.train, a.test, embargo=1, seed=a.seed)
    final = make_model(a.seed).fit(X[-a.train :], y[-a.train :])
    export_onnx(final, X.shape[1], a.out)
    print(f"wrote {a.out} (input 'features' [1, {X.shape[1]}], output 'p_up' [1, 1]); "
          f"use window={a.window} in the strategy params")


if __name__ == "__main__":
    main()
