#!/usr/bin/env python3
"""makerbook strategy lab setup (RUNBOOK "Lab"). Python stdlib only.

Idempotently creates and starts the PAPER forward-test variants shown on the /lab page.
PAPER ONLY: this script never creates, edits, starts or stops a live strategy, and refuses to
run at all (exit 2, nothing written) if any requested name already exists with mode live.
Existing paper strategies with a requested name are never edited: running → left alone;
stopped/error → started again; different settings → warned about, left as they are.

Login: MAKERBOOK_BOOTSTRAP_EMAIL / MAKERBOOK_BOOTSTRAP_PASSWORD from the env file (never
printed). The twin (`lab-tv-50d-twin`) copies the params of the live trend_vol BTCUSDT 1d
strategy when there is exactly one, so it really is the same setup.

Exit codes: 0 ok (or dry run) · 1 an API call failed · 2 refused.

Usage:
  python3 testing/tools/lab_setup.py --api http://localhost:8280/api --env-file .env.prod --dry-run
  python3 testing/tools/lab_setup.py --api http://localhost:8280/api --env-file .env.prod
  python3 testing/tools/lab_setup.py --only lab-tv-20d,lab-tv-200d --api ... --env-file ...
  python3 testing/tools/lab_setup.py --self-test      # offline, against a local stub API
"""

from __future__ import annotations

import argparse
import http.server
import json
import sys
import tempfile
import threading
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

INITIAL_QUOTE = "1000"
RISK_LIMITS = {
    "max_order_quote": "1000",
    "max_position_quote": "1000",
    "max_daily_loss_quote": "300",
    "max_drawdown_pct": "60",
    "max_open_orders": 2,
}


def tv(sma: int) -> dict[str, Any]:
    return {"sma_period": sma, "target_vol": "0.4", "vol_lookback": 30, "band": "0.10"}


# name → (kind, symbol, interval, params). ETHUSDT: the engine runs paper on any symbol
# (public market data + exchangeInfo per symbol, no allow-list), checked 2026-12-21.
LAB: dict[str, tuple[str, str, str, dict[str, Any]]] = {
    "lab-tv-20d": ("trend_vol", "BTCUSDT", "1d", tv(20)),
    "lab-tv-50d-twin": ("trend_vol", "BTCUSDT", "1d", tv(50)),
    "lab-tv-100d": ("trend_vol", "BTCUSDT", "1d", tv(100)),
    "lab-tv-200d": ("trend_vol", "BTCUSDT", "1d", tv(200)),
    "lab-tv-50d-eth": ("trend_vol", "ETHUSDT", "1d", tv(50)),
}
TWIN = "lab-tv-50d-twin"


class ApiFail(Exception):
    """An API call failed; the message is user-safe (no credentials)."""


def read_env_file(path: Path) -> dict[str, str]:
    """Parses KEY=VALUE / export KEY=VALUE lines (no shell expansion). Values are never printed."""
    out: dict[str, str] = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if line.startswith("export "):
            line = line[len("export ") :].strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        v = v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
            v = v[1:-1]
        out[k.strip()] = v
    return out


class Api:
    """Tiny JSON client for the makerbook HTTP API (C7)."""

    def __init__(self, base: str, timeout: float = 15.0) -> None:
        self.base = base.rstrip("/")
        self.timeout = timeout
        self.token: str | None = None

    def call(self, method: str, path: str, body: Any = None) -> Any:
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.base + path, data=data, method=method)
        req.add_header("Accept", "application/json")
        if data is not None:
            req.add_header("Content-Type", "application/json")
        if self.token:
            req.add_header("Authorization", "Bearer " + self.token)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as r:
                raw = r.read()
        except urllib.error.HTTPError as e:
            msg = e.reason
            try:
                msg = json.loads(e.read())["error"]["message"]
            except Exception:  # noqa: BLE001 - keep the HTTP reason
                pass
            raise ApiFail(f"{method} {path}: HTTP {e.code}: {msg}") from None
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            raise ApiFail(f"{method} {path}: {e}") from None
        return json.loads(raw) if raw else None

    def login(self, email: str, password: str) -> None:
        out = self.call("POST", "/auth/login", {"email": email, "password": password})
        self.token = out["token"]


def norm(v: Any) -> Any:
    """Params comparison: decimal strings normalised ("0.10" == "0.1"), keys sorted by json."""
    if isinstance(v, dict):
        return {k: norm(x) for k, x in sorted(v.items())}
    if isinstance(v, str):
        try:
            from decimal import Decimal

            d = Decimal(v).normalize()
            return format(d, "f")
        except Exception:  # noqa: BLE001 - not a decimal
            return v
    return v


def desired(name: str, live_twin_params: dict[str, Any] | None) -> dict[str, Any]:
    kind, symbol, interval, params = LAB[name]
    if name == TWIN and live_twin_params is not None:
        params = live_twin_params
    return {
        "name": name,
        "kind": kind,
        "symbol": symbol,
        "interval": interval,
        "mode": "paper",
        "params": params,
        "risk_limits": RISK_LIMITS,
        "initial_quote_balance": INITIAL_QUOTE,
    }


def same_setup(have: dict[str, Any], want: dict[str, Any]) -> bool:
    return (
        have.get("kind") == want["kind"]
        and have.get("symbol") == want["symbol"]
        and have.get("interval") == want["interval"]
        and norm(have.get("params")) == norm(want["params"])
        and norm(have.get("initial_quote_balance")) == norm(want["initial_quote_balance"])
    )


def run(api: Api, names: list[str], dry_run: bool, out=print) -> int:
    strategies = api.call("GET", "/strategies")["items"]
    by_name = {s["name"]: s for s in strategies}
    # Safety first: refuse before any write if a requested name is a live strategy.
    live_hits = [n for n in names if n in by_name and by_name[n].get("mode") != "paper"]
    if live_hits:
        out(f"REFUSED: {', '.join(live_hits)} exist(s) with mode live; this script never touches live strategies.")
        return 2
    lives = [
        s
        for s in strategies
        if s.get("mode") == "live" and s.get("kind") == "trend_vol" and s.get("symbol") == "BTCUSDT" and s.get("interval") == "1d"
    ]
    twin_params = lives[0]["params"] if len(lives) == 1 else None
    if TWIN in names:
        if twin_params is None:
            out(f"note: {len(lives)} live trend_vol BTCUSDT 1d strategies; {TWIN} uses the default sma 50 params")
        elif norm(twin_params) != norm(LAB[TWIN][3]):
            out(f"note: live params differ from the default; {TWIN} copies the live ones: {json.dumps(twin_params)}")
    status = api.call("GET", "/status")
    if status.get("halted"):
        out("note: engine is HALTED; strategies are created but cannot start until RESUME")
    rc = 0
    for name in names:
        want = desired(name, twin_params)
        assert want["mode"] == "paper"  # never anything else
        have = by_name.get(name)
        try:
            if have is None:
                if dry_run:
                    out(f"[dry-run] would create + start {name}: {want['kind']} {want['symbol']} {want['interval']} {json.dumps(want['params'])}")
                    continue
                have = api.call("POST", "/strategies", want)
                out(f"created {name} ({have['id']})")
            elif not same_setup(have, want):
                out(f"WARN {name} exists with different settings; left unchanged (delete it in the UI to recreate)")
            if have["state"] in ("running", "starting"):
                out(f"ok {name}: {have['state']}")
                continue
            if have["state"] == "stopping":
                out(f"WARN {name}: stopping; run again later")
                continue
            if dry_run:
                out(f"[dry-run] would start {name} (state {have['state']})")
                continue
            if have.get("mode") != "paper":  # re-checked right before the only start call
                out(f"REFUSED: {name} is not paper")
                return 2
            st = api.call("POST", f"/strategies/{have['id']}/start")
            out(f"started {name}: {st['state']}")
        except ApiFail as e:
            out(f"FAIL {name}: {e}")
            rc = 1
    return rc


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--api", help="API base, e.g. http://localhost:8280/api")
    ap.add_argument("--env-file", type=Path, help="file with MAKERBOOK_BOOTSTRAP_EMAIL/PASSWORD")
    ap.add_argument("--dry-run", action="store_true", help="log in and read only; print what would change")
    ap.add_argument("--only", help="comma-separated subset of: " + ",".join(LAB))
    ap.add_argument("--self-test", action="store_true", help="offline test against a local stub API")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    if not a.api or not a.env_file:
        ap.error("--api and --env-file are required")
    names = list(LAB)
    if a.only:
        names = [n.strip() for n in a.only.split(",") if n.strip()]
        unknown = [n for n in names if n not in LAB]
        if unknown:
            ap.error("unknown lab names: " + ",".join(unknown))
    env = read_env_file(a.env_file)
    email, password = env.get("MAKERBOOK_BOOTSTRAP_EMAIL"), env.get("MAKERBOOK_BOOTSTRAP_PASSWORD")
    if not email or not password:
        print("env file lacks MAKERBOOK_BOOTSTRAP_EMAIL / MAKERBOOK_BOOTSTRAP_PASSWORD", file=sys.stderr)
        return 2
    api = Api(a.api)
    try:
        api.login(email, password)
        return run(api, names, a.dry_run)
    except ApiFail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        return 1


# ---------------------------------------------------------------- self-test (offline)


class _Stub(http.server.BaseHTTPRequestHandler):
    strategies: list[dict[str, Any]] = []
    writes: list[str] = []
    halted = False

    def log_message(self, *_: Any) -> None:
        pass

    def _send(self, code: int, body: Any) -> None:
        raw = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _body(self) -> Any:
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n)) if n else None

    def do_GET(self) -> None:  # noqa: N802
        if self.headers.get("Authorization") != "Bearer t":
            return self._send(401, {"error": {"code": "unauthorized", "message": "no"}})
        if self.path == "/api/strategies":
            return self._send(200, {"items": self.strategies})
        if self.path == "/api/status":
            return self._send(200, {"connected": True, "halted": self.halted})
        self._send(404, {"error": {"code": "not_found", "message": "route"}})

    def do_POST(self) -> None:  # noqa: N802
        body = self._body()
        if self.path == "/api/auth/login":
            ok = body == {"email": "e@x", "password": "pw"}
            return self._send(200, {"token": "t", "expires_ms": 1}) if ok else self._send(401, {"error": {"code": "unauthorized", "message": "bad"}})
        if self.headers.get("Authorization") != "Bearer t":
            return self._send(401, {"error": {"code": "unauthorized", "message": "no"}})
        self.writes.append(self.path)
        if self.path == "/api/strategies":
            if body["mode"] != "paper":
                return self._send(400, {"error": {"code": "bad_request", "message": "self-test: not paper"}})
            s = dict(body, id=f"id-{len(self.strategies)}", state="stopped")
            self.strategies.append(s)
            return self._send(201, s)
        for s in self.strategies:
            if self.path == f"/api/strategies/{s['id']}/start":
                if s["mode"] != "paper":
                    return self._send(500, {"error": {"code": "internal", "message": "self-test: started live"}})
                s["state"] = "running"
                return self._send(200, s)
        self._send(404, {"error": {"code": "not_found", "message": "route"}})


def self_test() -> int:
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _Stub)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/api"
    live = {
        "id": "live-1", "name": "trend vol 1d", "kind": "trend_vol", "symbol": "BTCUSDT", "interval": "1d",
        "mode": "live", "state": "running", "params": {"sma_period": 50, "target_vol": "0.4", "vol_lookback": 30, "band": "0.1"},
        "initial_quote_balance": "20",
    }
    failures: list[str] = []

    def check(cond: bool, what: str) -> None:
        print(("PASS " if cond else "FAIL ") + what)
        if not cond:
            failures.append(what)

    with tempfile.TemporaryDirectory() as d:
        env = Path(d) / "env"
        env.write_text("export MAKERBOOK_BOOTSTRAP_EMAIL=e@x\nMAKERBOOK_BOOTSTRAP_PASSWORD='pw'\n")
        args = ["--api", base, "--env-file", str(env)]
        lines: list[str] = []

        _Stub.strategies, _Stub.writes = [dict(live)], []
        rc = main(args + ["--dry-run"])
        check(rc == 0 and _Stub.writes == [], "dry run writes nothing")

        api = Api(base)
        api.login("e@x", "pw")
        rc = run(api, list(LAB), False, out=lines.append)
        names = {s["name"]: s for s in _Stub.strategies}
        check(rc == 0 and all(names[n]["state"] == "running" and names[n]["mode"] == "paper" for n in LAB), "creates + starts all 5 paper")
        check(names[TWIN]["params"] == live["params"], "twin copies the live params")
        check(names["trend vol 1d"] == live, "live strategy untouched")
        check(all(names[n]["risk_limits"] == RISK_LIMITS and names[n]["initial_quote_balance"] == "1000" for n in LAB), "risk limits + 1000 USDT")

        _Stub.writes = []
        rc = run(api, list(LAB), False, out=lines.append)
        check(rc == 0 and _Stub.writes == [], "second run is a no-op (idempotent)")

        names["lab-tv-20d"]["state"] = "stopped"
        _Stub.writes = []
        rc = run(api, list(LAB), False, out=lines.append)
        check(rc == 0 and _Stub.writes == [f"/api/strategies/{names['lab-tv-20d']['id']}/start"], "restarts a stopped paper variant only")

        _Stub.strategies = [dict(live), dict(live, id="live-2", name="lab-tv-100d")]
        _Stub.writes = []
        rc = run(api, list(LAB), False, out=lines.append)
        check(rc == 2 and _Stub.writes == [], "refuses (no writes) when a requested name is live")

        _Stub.strategies, _Stub.writes = [], []
        rc = main(["--api", base, "--env-file", str(env), "--only", "lab-tv-200d"])
        check(rc == 0 and [s["name"] for s in _Stub.strategies] == ["lab-tv-200d"], "--only limits the set")

        env.write_text("MAKERBOOK_BOOTSTRAP_EMAIL=e@x\nMAKERBOOK_BOOTSTRAP_PASSWORD=wrong-secret-value\n")
        import contextlib
        import io

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            rc = main(args)
        check(rc == 1 and "wrong-secret-value" not in buf.getvalue(), "bad login fails without printing the password")
    srv.shutdown()
    print("SELF-TEST " + ("PASS" if not failures else f"FAIL ({len(failures)})"))
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
