#!/usr/bin/env python3
"""makerbook QUICK tier runner (testing/TEST-PLAN.agent.md "QUICK"), checks Q-03..Q-11. Stdlib only.

Q-01 (gate) and Q-02 (testnet round trip) are run separately, before this runner.
Runs against the STAGING stack. Keys come from MAKERBOOK_TESTNET_API_KEY/SECRET in the environment and
are never printed. Every step writes PASS/FAIL to <results>/status.txt and <results>/quick.log; the run
ends with <results>/summary.md.

Failure policy: a FAIL is recorded and the run continues (overnight runs), except a SAFETY failure
(key/secret/JWT found in logs), which stops the run at once. Exit 0 iff every check passed.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from decimal import Decimal
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "testing" / "tools"
COMPOSE = ["docker", "compose", "-f", str(ROOT / "deploy/docker-compose.yml"), "-f",
           str(ROOT / "deploy/docker-compose.staging.yml"), "-p", "makerbook-staging"]

RISK = {"max_order_quote": "100", "max_position_quote": "1000", "max_daily_loss_quote": "50",
        "max_drawdown_pct": "20", "max_open_orders": 3}


def dca(offset: str, every: int = 1) -> dict:
    return {"quote_amount": "10", "every_n_candles": every, "max_buys": None, "limit_offset_bps": offset}


EMA = {"fast_period": 5, "slow_period": 13, "rsi_period": 14, "rsi_buy_max": "70", "rsi_sell_min": "75",
       "quote_amount": "10"}


class SafetyStop(Exception):
    pass


def env_file(p: Path) -> dict[str, str]:
    out: dict[str, str] = {}
    for line in p.read_text().splitlines():
        line = line.strip()
        if line.startswith("export "):
            line = line[7:]
        if "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            out[k.strip()] = v.strip().strip('"').strip("'")
    return out


class Run:
    def __init__(self, a: argparse.Namespace):
        self.a = a
        self.api = a.api.rstrip("/")
        self.res = Path(a.results)
        self.res.mkdir(parents=True, exist_ok=True)
        self.st = env_file(ROOT / ".env.staging")
        self.results: list[tuple[str, str, str]] = []
        self.token = ""
        self.start = dt.datetime.now(dt.timezone.utc)
        self.secrets = [s for s in (os.environ.get("MAKERBOOK_TESTNET_API_KEY", ""),
                                    os.environ.get("MAKERBOOK_TESTNET_API_SECRET", ""),
                                    self.st.get("MAKERBOOK_BOOTSTRAP_PASSWORD", "")) if s]

    # ---- plumbing
    def log(self, msg: str) -> None:
        for s in self.secrets + ([self.token] if self.token else []):
            msg = msg.replace(s, "***")
        line = f"{dt.datetime.now(dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')} {msg}"
        print(line, flush=True)
        with open(self.res / "quick.log", "a") as f:
            f.write(line + "\n")

    def status(self, msg: str) -> None:
        (self.res / "status.txt").write_text(
            f"{dt.datetime.now(dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')} {msg}\n" +
            "".join(f"{i} {r} {d}\n" for i, r, d in self.results))

    def record(self, qid: str, ok: bool, detail: str) -> None:
        r = "PASS" if ok else "FAIL"
        self.results.append((qid, r, detail))
        self.log(f"{qid} {r} {detail}")
        self.status(f"done {qid}")

    def call(self, method: str, path: str, body=None, auth: bool = True, timeout: float = 20):
        req = urllib.request.Request(self.api + path, method=method,
                                     data=json.dumps(body).encode() if body is not None else None)
        req.add_header("Content-Type", "application/json")
        if auth and self.token:
            req.add_header("Authorization", "Bearer " + self.token)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                raw = r.read()
                return r.status, (json.loads(raw) if raw else None)
        except urllib.error.HTTPError as e:
            raw = e.read()
            try:
                return e.code, json.loads(raw) if raw else None
            except ValueError:
                return e.code, None

    def login(self) -> None:
        s, r = self.call("POST", "/auth/login", {"email": self.st["MAKERBOOK_BOOTSTRAP_EMAIL"],
                                                 "password": self.st["MAKERBOOK_BOOTSTRAP_PASSWORD"]}, auth=False)
        if s != 200:
            raise RuntimeError(f"login {s}")
        self.token = r["token"]

    def strategy(self, name: str, kind: str, mode: str, params: dict) -> dict:
        name = f"{name}-{self.start:%m%dT%H%M}"  # unique per run: names are unique in the DB
        s, r = self.call("POST", "/strategies", {"name": name, "kind": kind, "symbol": "BTCUSDT", "interval": "1m",
                                                 "mode": mode, "params": params, "risk_limits": RISK,
                                                 "initial_quote_balance": "1000"})
        if s != 201:
            raise RuntimeError(f"create {name}: {s} {r}")
        s, r2 = self.call("POST", f"/strategies/{r['id']}/start", timeout=60)  # API allows 30 s
        if s != 200:
            raise RuntimeError(f"start {name}: {s} {r2}")
        return r

    def stop(self, sid: str) -> None:
        self.call("POST", f"/strategies/{sid}/stop", {"cancel_open_orders": True})

    def fills(self, sid: str) -> list[dict]:
        s, r = self.call("GET", f"/fills?strategy_id={sid}&limit=500")
        return r["items"] if s == 200 else []

    def orders(self, sid: str) -> list[dict]:
        s, r = self.call("GET", f"/orders?strategy_id={sid}&limit=500")
        return r["items"] if s == 200 else []

    def unfilled_buy_check(self, orders: list[dict]) -> str:
        """For unfilled paper buy limits: compare each limit with the 1m candle lows since it was
        placed. "MISSED ..." when the market traded below a limit (a fill was owed)."""
        lim = [o for o in orders if o["side"] == "buy" and o.get("price") and Decimal(o["filled_qty"]) == 0]
        if not lim:
            return "no fill and no unfilled buy limit (no order placed?)"
        missed, notes = [], []
        for o in lim:
            end = o["updated_ms"] if o["status"] not in ("pending_new", "new", "partially_filled") else int(time.time() * 1000)
            s, r = self.call("GET", f"/candles?symbol={o['symbol']}&interval=1m&start_ms={o['created_ms']}&end_ms={end}")
            lows = [Decimal(c["low"]) for c in (r.get("items", []) if s == 200 else [])]
            if not lows:
                return f"no fill; no candles to check (status {s})"
            low, px = min(lows), Decimal(o["price"])
            (missed if low < px else notes).append(f"limit {px} low {low} over {len(lows)} candles")
        if missed:
            return "MISSED fill: market traded below the limit: " + "; ".join(missed)
        return "no fill, correct (market never traded below the limit): " + "; ".join(notes)

    def recon(self) -> dict:
        p = subprocess.run([sys.executable, "-I", str(TOOLS / "recon.py"), "--api", self.api, "--json"],
                           capture_output=True, text=True, timeout=120, check=False)
        try:
            d = json.loads(p.stdout.strip().splitlines()[-1])
        except (ValueError, IndexError):
            d = {"diffs": None, "error": (p.stderr or p.stdout)[-300:]}
        d["rc"] = p.returncode
        return d

    def psql(self, sql: str) -> str:
        u = self.st.get("POSTGRES_USER", "makerbook")
        db = self.st.get("POSTGRES_DB", "makerbook")
        p = subprocess.run(COMPOSE + ["--env-file", str(ROOT / ".env.staging"), "exec", "-T", "postgres", "psql",
                                      "-U", u, "-d", db, "-At", "-c", sql],
                           capture_output=True, text=True, timeout=60, check=False)
        return p.stdout.strip()

    def dup_fills(self) -> int:
        out = self.psql("SELECT count(*) FROM (SELECT client_order_id, fill_id FROM fills "
                        "GROUP BY 1,2 HAVING count(*) > 1) d")
        return int(out or "-1")

    def halt_resume(self, reason: str) -> None:
        self.call("POST", "/halt", {"reason": reason})
        time.sleep(2)
        self.call("POST", "/resume", {"reason": reason})

    def safety_scan(self, label: str) -> None:
        since = self.start.strftime("%Y-%m-%dT%H:%M:%SZ")
        p = subprocess.run(COMPOSE + ["--env-file", str(ROOT / ".env.staging"), "logs", "--no-color", "--since", since],
                           capture_output=True, text=True, timeout=120, check=False)
        logs = p.stdout
        hits = sum(logs.count(s) for s in self.secrets) + (logs.count(self.token) if self.token else 0)
        hits += len(re.findall(r"eyJ[A-Za-z0-9_-]{20,}", logs)) + len(re.findall(r"[?&]token=[^&\s\"]", logs))
        hosts = len(re.findall(r"https?://api\.binance\.com", logs))
        self.log(f"safety scan ({label}): {len(logs.splitlines())} lines, secret/token hits={hits}, mainnet trading hosts={hosts}")
        if hits or hosts:
            self.record("SAFETY", False, f"{label}: secret/token hits={hits}, mainnet hosts={hosts}")
            raise SafetyStop(label)

    # ---- checks
    def q03(self) -> None:
        s, h = self.call("GET", "/health", auth=False)
        normal = subprocess.run(["docker", "compose", "-p", "makerbook", "ps", "-q"], capture_output=True, text=True).stdout.strip()
        ok = s == 200 and h["engine"]["connected"] and h["engine"]["live_enabled"] and not normal
        self.record("Q-03", ok, f"health {s} connected={h['engine']['connected']} live_enabled={h['engine']['live_enabled']} normal stack containers={len(normal.split()) if normal else 0}")

    def q04(self) -> None:
        bad = []
        s, _ = self.call("POST", "/auth/login", {"email": self.st["MAKERBOOK_BOOTSTRAP_EMAIL"], "password": "wrong-password"}, auth=False)
        if s != 401:
            bad.append(f"wrong password → {s}")
        s, r = self.call("GET", "/strategies")
        before = len(r["items"])
        invalid = {
            "numeric decimal": ("dca", {**dca("5"), "quote_amount": 10}),
            "ema fast>=slow": ("ema_cross_rsi", {**EMA, "fast_period": 13, "slow_period": 5}),
            "ml params not object": ("ml", "x"),
            "dca negative quote": ("dca", {**dca("5"), "quote_amount": "-1"}),
        }
        for label, (kind, params) in invalid.items():
            s, _ = self.call("POST", "/strategies", {"name": f"q04-bad-{kind}", "kind": kind, "symbol": "BTCUSDT", "interval": "1m",
                                                     "mode": "paper", "params": params, "risk_limits": RISK, "initial_quote_balance": "1000"})
            if s != 400:
                bad.append(f"{label} → {s}")
        s, r = self.call("GET", "/strategies")
        if len(r["items"]) != before:
            bad.append(f"rows changed {before}→{len(r['items'])}")
        for kind, params in (("dca", dca("5")), ("ema_cross_rsi", EMA)):
            body = {"name": f"q04-{kind}", "kind": kind, "symbol": "BTCUSDT", "interval": "1m", "mode": "paper",
                    "params": params, "risk_limits": RISK, "initial_quote_balance": "1000"}
            s, c = self.call("POST", "/strategies", body)
            if s != 201:
                bad.append(f"create {kind} → {s}")
                continue
            s, u = self.call("PUT", f"/strategies/{c['id']}", {**body, "name": f"q04-{kind}-edited"})
            if s != 200 or u.get("name") != f"q04-{kind}-edited":
                bad.append(f"edit {kind} → {s}")
            s, _ = self.call("DELETE", f"/strategies/{c['id']}")
            if s != 204:
                bad.append(f"delete {kind} → {s}")
        self.record("Q-04", not bad, "; ".join(bad) or "wrong pw 401; 4 invalid → 400, no rows; create/edit/delete dca + ema ok")

    def backtest(self) -> dict:
        body = {"kind": "dca", "symbol": "BTCUSDT", "interval": "1m", "params": dca("5"), "risk_limits": RISK,
                "start_ms": 1704067200000, "end_ms": 1704240000000, "initial_quote": "1000",
                "fee_maker_bps": "10", "fee_taker_bps": "10", "slippage_bps": "0"}
        s, r = self.call("POST", "/backtests", body)
        if s != 202:
            raise RuntimeError(f"backtest create {s} {r}")
        return r

    def q05_06_07(self) -> None:
        paper = [self.strategy("q05-dca", "dca", "paper", dca("5")), self.strategy("q05-ema", "ema_cross_rsi", "paper", EMA)]
        live = self.strategy("q07-live", "dca", "live", dca("5"))
        bts = [self.backtest(), self.backtest()]
        self.log("Q-05/06/07 started: 2 paper strategies, 1 live testnet DCA, 2 backtests")
        t0 = time.time()
        q06_done = q07_done = False
        live_offset_fallback = False
        while True:
            el = time.time() - t0
            self.status(f"running Q-05/06/07 for {el/60:.0f} min")
            if not q06_done:
                runs = [self.call("GET", f"/backtests/{b['id']}")[1] for b in bts]
                if all(r["status"] in ("done", "failed", "canceled") for r in runs):
                    q06_done = True
                    hashes = []
                    for r in runs:
                        eq = self.call("GET", f"/backtests/{r['id']}/equity")[1]["items"]
                        fl = self.call("GET", f"/backtests/{r['id']}/fills")[1]["items"]
                        blob = json.dumps({"m": r["metrics"], "e": eq, "f": [{k: v for k, v in f.items() if k != "client_order_id"} for f in fl]}, sort_keys=True)
                        hashes.append(hashlib.sha256(blob.encode()).hexdigest()[:16])
                    ok = all(r["status"] == "done" for r in runs) and hashes[0] == hashes[1]
                    self.record("Q-06", ok, f"statuses {[r['status'] for r in runs]}, sha256 {hashes}, candles {runs[0].get('processed_candles')}")
                elif el > 900:
                    q06_done = True
                    self.record("Q-06", False, f"timeout: {[(r['status'], r.get('processed_candles')) for r in runs]}")
            if not q07_done:
                lf = self.fills(live["id"])
                if lf:
                    q07_done = True
                    self.stop(live["id"])
                    time.sleep(15)
                    rc = self.recon()
                    self.record("Q-07", rc.get("diffs") == 0, f"{len(lf)} testnet fill(s) after {el/60:.1f} min (offset {'0' if live_offset_fallback else '5'}); recon {rc}")
                elif el > 3600 and not live_offset_fallback:
                    self.log("Q-07: no fill in 60 min at offset 5 bps; retrying once at offset 0 (testnet liquidity)")
                    self.stop(live["id"])
                    live = self.strategy("q07-live-0", "dca", "live", dca("0"))
                    live_offset_fallback = True
                elif el > 7200:
                    q07_done = True
                    self.stop(live["id"])
                    self.record("Q-07", False, "no testnet fill in 2 h (offset 5 then 0)")
            if el >= 1800 and len([r for r in self.results if r[0] == "Q-05"]) == 0:
                bad, info = [], []
                s, pos = self.call("GET", "/positions")
                for st in paper:
                    fl = self.fills(st["id"])
                    od = self.orders(st["id"])
                    p = next((x for x in pos["items"] if x["strategy_id"] == st["id"]), None)
                    # C2 (approved 2026-12-20): a fee paid in the base asset reduces the position qty;
                    # fees_paid_quote values every fee in quote (base-asset fee × fill price).
                    base = st["symbol"].removesuffix("USDT") if "symbol" in st else "BTC"
                    qty = sum((Decimal(f["qty"]) * (1 if f["side"] == "buy" else -1)
                               - (Decimal(f["fee"]) if f["fee_asset"] == base else Decimal(0)) for f in fl), Decimal(0))
                    fee = sum((Decimal(f["fee"]) * (Decimal(f["price"]) if f["fee_asset"] == base else Decimal(1))
                               for f in fl), Decimal(0))
                    info.append(f"{st['name']}: {len(od)} orders, {len(fl)} fills")
                    if p is not None and (Decimal(p["qty"]) != qty or Decimal(p["fees_paid_quote"]) != fee):
                        bad.append(f"{st['name']} position qty {p['qty']} vs fills {qty}, fees {p['fees_paid_quote']} vs {fee}")
                    if p is None and fl:
                        bad.append(f"{st['name']} has fills but no position")
                if not self.fills(paper[0]["id"]):
                    # No fill is correct when no trade went through the resting limit (paper
                    # fills need a trade strictly below a buy limit). A missed fill fails.
                    note = self.unfilled_buy_check(self.orders(paper[0]["id"]))
                    (bad if note.startswith("MISSED") else info).append("paper DCA: " + note)
                for st in paper:
                    self.stop(st["id"])
                self.record("Q-05", not bad, "; ".join(bad + info))
            if q06_done and q07_done and any(r[0] == "Q-05" for r in self.results):
                return
            time.sleep(20)

    def q08(self) -> None:
        p = subprocess.run([sys.executable, "-I", str(TOOLS / "killswitch.py"), "--trials", "5", "--api", self.api,
                            "--allow-halt", "--out", str(self.res / "q08.jsonl")],
                           capture_output=True, text=True, timeout=1800, check=False)
        tail = " | ".join(p.stdout.strip().splitlines()[-6:])
        extra = []
        self.call("POST", "/halt", {"reason": "q08 start-while-halted"})
        body = {"name": "q08-halted", "kind": "dca", "symbol": "BTCUSDT", "interval": "1m", "mode": "paper",
                "params": dca("5"), "risk_limits": RISK, "initial_quote_balance": "1000"}
        s, c = self.call("POST", "/strategies", body)
        s2, _ = self.call("POST", f"/strategies/{c['id']}/start") if s == 201 else (None, None)
        if s2 != 409:
            extra.append(f"start while halted → {s2}")
        s3, st = self.call("POST", "/resume", {"reason": "q08"})
        if s3 != 200 or self.call("GET", "/status")[1]["halted"]:
            extra.append(f"resume → {s3}")
        if s == 201:
            self.call("DELETE", f"/strategies/{c['id']}")
        self.record("Q-08", p.returncode == 0 and not extra, f"killswitch rc {p.returncode}: {tail}" + ("; " + "; ".join(extra) if extra else "; start while halted 409; resume ok"))

    def wait_recon(self, label: str, limit: float = 120) -> tuple[bool, dict, float]:
        t0 = time.time()
        rc: dict = {}
        while time.time() - t0 < limit:
            rc = self.recon()
            if rc.get("diffs") == 0:
                return True, rc, time.time() - t0
            time.sleep(10)
        return False, rc, time.time() - t0

    def healthy(self, limit: float = 180) -> bool:
        t0 = time.time()
        while time.time() - t0 < limit:
            s, h = self.call("GET", "/health", auth=False, timeout=5)
            if s == 200 and h and h["engine"]["connected"]:
                return True
            time.sleep(3)
        return False

    def q09(self) -> None:
        st = self.strategy("q09-rest", "dca", "live", dca("300"))
        t0 = time.time()
        while time.time() - t0 < 300 and self.recon().get("ex_open", 0) < 1:
            time.sleep(10)
        parts, ok = [], True
        for sc in ("engine-kill", "api-restart"):
            p = subprocess.run(["bash", str(TOOLS / "chaos.sh"), sc], capture_output=True, text=True, timeout=300, check=False,
                               env={**os.environ, "RESULTS_DIR": str(self.res)})
            up = self.healthy()
            if sc == "api-restart":
                self.login()
            good, rc, secs = self.wait_recon(sc)
            dups = self.dup_fills()
            ok = ok and p.returncode == 0 and up and good and dups == 0
            parts.append(f"{sc}: chaos rc {p.returncode}, healthy={up}, recon diffs={rc.get('diffs')} in {secs:.0f}s (ex_open={rc.get('ex_open')}), dup fills={dups}")
        self.stop(st["id"])
        self.halt_resume("q09 cleanup")
        self.record("Q-09", ok, "; ".join(parts))

    def q10(self) -> None:
        env = {**os.environ, "E2E_EMAIL": self.st["MAKERBOOK_BOOTSTRAP_EMAIL"], "E2E_PASSWORD": self.st["MAKERBOOK_BOOTSTRAP_PASSWORD"],
               "E2E_ALLOW_HALT": "1", "E2E_BASE_URL": self.api.rsplit("/api", 1)[0]}
        p = subprocess.run(["npx", "playwright", "test", "--reporter=line"], cwd=ROOT / "web", env=env,
                           capture_output=True, text=True, timeout=900, check=False)
        (self.res / "q10.log").write_text(re.sub(r"eyJ[A-Za-z0-9_.-]+", "<JWT>", p.stdout + p.stderr))
        summary = " ".join(l.strip() for l in p.stdout.splitlines() if re.search(r"\d+ (passed|failed|flaky)", l))
        self.call("POST", "/resume", {"reason": "q10 cleanup"})
        self.record("Q-10", p.returncode == 0, summary or f"rc {p.returncode}")

    def q11(self) -> None:
        until = dt.datetime.fromisoformat(self.a.until)
        if until.tzinfo is None:
            until = until.astimezone()
        secs = max(0.0, (until - dt.datetime.now().astimezone()).total_seconds())
        count = max(12, int(secs // 600))
        sts = [self.strategy("q11-live", "dca", "live", dca("5", 5)), self.strategy("q11-ema", "ema_cross_rsi", "paper", EMA),
               self.strategy("q11-dca", "dca", "paper", dca("5", 5))]
        soak_dir = self.res / "soak"
        self.log(f"Q-11 soak: {count} samples every 600 s (until {until.isoformat()}), 1 live + 2 paper strategies")
        self.status(f"running Q-11 soak, {count} samples, until {until.isoformat()}")
        p = subprocess.run(["bash", str(TOOLS / "soak.sh"), "--interval", "600", "--count", str(count), "--results", str(soak_dir)],
                           capture_output=True, text=True, timeout=count * 600 + 3600, check=False,
                           env={**os.environ, "COMPOSE_PROJECT": "makerbook-staging"})
        for st in sts:
            self.stop(st["id"])
        self.halt_resume("q11 cleanup")
        lines = [json.loads(l) for l in (soak_dir / "soak.jsonl").read_text().splitlines() if l.strip()] if (soak_dir / "soak.jsonl").exists() else []
        bad = [i for i, l in enumerate(lines) if l.get("recon_diffs") != 0 or (l.get("bad_events") or 0) != 0 or (l.get("error_lines") or 0) != 0]
        rss = [(l.get("rss_engine_bytes"), l.get("rss_api_bytes")) for l in lines]
        p99 = [l.get("p99_tick_to_order_s") for l in lines if l.get("p99_tick_to_order_s") is not None]
        fills = len(self.fills(sts[0]["id"]))
        detail = (f"soak rc {p.returncode}, {len(lines)}/{count} samples, bad samples {bad[:10]}, "
                  f"rss engine/api first {rss[0] if rss else None} last {rss[-1] if rss else None}, "
                  f"tick→order p99 max {max(p99) if p99 else None}s, live fills {fills}")
        self.record("Q-11", p.returncode == 0 and lines and not bad and len(lines) >= count, detail)

    def summary(self) -> None:
        rc = self.recon()
        self.log(f"final recon {rc}")
        ok = all(r == "PASS" for _, r, _ in self.results)
        md = [f"# QUICK test — {'PASS' if ok else 'FAIL'}", "",
              f"- Started {self.start.isoformat()}, finished {dt.datetime.now(dt.timezone.utc).isoformat()}",
              f"- Commit {(self.res / 'commit').read_text().strip() if (self.res / 'commit').exists() else '?'}",
              f"- Final recon: {rc}", "", "| Check | Result | Detail |", "|---|---|---|"]
        md += [f"| {i} | {r} | {d.replace('|', '/')} |" for i, r, d in self.results]
        (self.res / "summary.md").write_text("\n".join(md) + "\n")
        self.status(f"FINISHED {'PASS' if ok else 'FAIL'}")

    def run(self) -> int:
        self.login()
        steps = [("Q-03", self.q03), ("Q-04", self.q04), ("Q-05/06/07", self.q05_06_07), ("Q-08", self.q08),
                 ("Q-09", self.q09), ("Q-10", self.q10), ("Q-11", self.q11)]
        skip = set(self.a.skip.split(",")) if self.a.skip else set()
        try:
            for name, fn in steps:
                if name in skip:
                    continue
                self.status(f"running {name}")
                self.log(f"--- {name}")
                try:
                    fn()
                except SafetyStop:
                    raise
                except Exception as e:  # recorded, run continues (overnight policy)
                    self.record(name, False, f"error: {type(e).__name__}: {e}")
                    try:
                        self.login()
                        self.halt_resume(f"{name} error cleanup")
                    except Exception as e2:
                        self.log(f"cleanup after {name} failed: {e2}")
                self.safety_scan(f"after {name}")
        except SafetyStop as e:
            self.log(f"SAFETY STOP: {e}")
            try:
                self.halt_resume("safety stop")
            except Exception:
                pass
        self.summary()
        return 0 if all(r == "PASS" for _, r, _ in self.results) else 1


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--api", default="http://localhost:3100/api")
    ap.add_argument("--results", required=True)
    ap.add_argument("--until", required=True, help="Q-11 soak end, ISO local time, e.g. 2026-12-20T09:00")
    ap.add_argument("--skip", default="", help="comma list of steps to skip, e.g. Q-10")
    a = ap.parse_args()
    if not (os.environ.get("MAKERBOOK_TESTNET_API_KEY") and os.environ.get("MAKERBOOK_TESTNET_API_SECRET")):
        print("MAKERBOOK_TESTNET_API_KEY/SECRET not set", file=sys.stderr)
        return 2
    return Run(a).run()


if __name__ == "__main__":
    sys.exit(main())
