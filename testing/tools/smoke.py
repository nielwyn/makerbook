#!/usr/bin/env python3
"""makerbook SMOKE test (testing/TEST-PLAN.agent.md "SMOKE"). Python stdlib only.

Paper mode only; no exchange keys are read. Creates and deletes its own strategy `smoke-<ts>`.
Halt is global, so it refuses to run (exit 2) while any non-smoke strategy is running, unless
--allow-halt is given. Credentials come from the env file and are never printed.

Checks: S-01 health · S-02 create+start paper DCA · S-03 orders appear · S-04 halt ·
S-05 resume+delete · S-06 Playwright page loads · S-07 log scan · S-08 safety greps.

Exit codes: 0 all checks pass · 1 any FAIL · 2 refused.

Usage:
  python3 testing/tools/smoke.py --api http://localhost:3000/api --env-file .env
  python3 testing/tools/smoke.py --api http://localhost:3100/api --env-file .env.staging
  python3 testing/tools/smoke.py --self-test      # offline, against a local stub API
"""

from __future__ import annotations

import argparse
import datetime as dt
import http.server
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
RUNNING_STATES = {"starting", "running", "stopping"}
SMOKE_PREFIX = "smoke-"

# 01 §9 safety greps. The type and host names are split so that this file never matches them.
SAFETY_GREPS: list[tuple[list[str], str, bool]] = [
    ([], r"\b(" + "f" + "32|f" + "64|float" + "32|float" + "64|parse" + "Float)\b", False),
    ([], r"api\.binance\.com/api/v3/" + "(order|account)", False),
    (["--", "*.rs", "*.go", "*.ts", "*.svelte"], "with" + "draw|trans" + "fer", True),
    ([], r'(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}', False),
]


class Fail(Exception):
    """A check failed; the message is the evidence."""


class Skip(Exception):
    """A check was skipped (counts as pass)."""


# ---------------------------------------------------------------- helpers


def read_env_file(path: Path) -> dict[str, str]:
    """Parses KEY=VALUE lines (no shell expansion). Values are never printed."""
    out: dict[str, str] = {}
    for line in path.read_text().splitlines():
        line = line.strip()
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

    def __init__(self, base: str, timeout: float = 10.0) -> None:
        self.base = base.rstrip("/")
        self.timeout = timeout
        self.token: str | None = None

    def call(self, method: str, path: str, body: object | None = None) -> tuple[int, object]:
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
                status = r.status
        except urllib.error.HTTPError as e:
            raw = e.read()
            status = e.code
        except (urllib.error.URLError, OSError) as e:
            raise Fail(f"{method} {path}: {type(e).__name__}: {getattr(e, 'reason', e)}") from None
        try:
            return status, (json.loads(raw) if raw else None)
        except ValueError:
            return status, None

    def login(self, email: str, password: str) -> None:
        st, body = self.call("POST", "/auth/login", {"email": email, "password": password})
        if st != 200 or not isinstance(body, dict) or not isinstance(body.get("token"), str):
            raise Fail(f"login → HTTP {st}")
        self.token = body["token"]


def err_code(body: object) -> str:
    if isinstance(body, dict) and isinstance(body.get("error"), dict):
        return str(body["error"].get("code"))
    return "-"


class Smoke:
    def __init__(self, args: argparse.Namespace) -> None:
        self.args = args
        self.api = Api(args.api)
        self.start_utc = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
        self.t0 = time.monotonic()
        self.strategy_id: str | None = None
        self.halted_by_us = False
        self.results: list[tuple[str, str, str]] = []
        self.email = ""
        self.password = ""
        self.poll = args.poll_interval
        self.order_timeout = args.order_timeout

    # -- output
    def record(self, cid: str, status: str, evidence: str) -> None:
        self.results.append((cid, status, evidence))
        print(f"{cid} {status:4} {evidence}", flush=True)

    def run_check(self, cid: str, fn) -> bool:  # type: ignore[no-untyped-def]
        try:
            ev = fn()
            self.record(cid, "PASS", ev)
            return True
        except Skip as e:
            self.record(cid, "SKIP", str(e))
            return True
        except Fail as e:
            self.record(cid, "FAIL", str(e))
            return False

    # -- S-01
    def s01(self) -> str:
        deadline = time.monotonic() + 10
        last = "no response"
        while True:
            try:
                st, body = self.api.call("GET", "/health")
                eng = body.get("engine", {}) if isinstance(body, dict) else {}
                if st == 200 and isinstance(eng, dict) and eng.get("connected") is True:
                    return f"200 engine.connected=true live_enabled={eng.get('live_enabled')}"
                last = f"HTTP {st} engine.connected={eng.get('connected') if isinstance(eng, dict) else '?'}"
            except Fail as e:
                last = str(e)
            if time.monotonic() >= deadline:
                raise Fail(f"not healthy within 10 s: {last}")
            time.sleep(min(1.0, self.poll))

    # -- refusal check (before anything is created)
    def running_foreign(self) -> list[str]:
        st, body = self.api.call("GET", "/strategies")
        if st != 200 or not isinstance(body, dict):
            raise Fail(f"GET /strategies → HTTP {st}")
        return [
            str(s.get("name"))
            for s in body.get("items", [])
            if s.get("state") in RUNNING_STATES and not str(s.get("name", "")).startswith(SMOKE_PREFIX)
        ]

    def get_strategy(self) -> dict:
        st, body = self.api.call("GET", f"/strategies/{self.strategy_id}")
        if st != 200 or not isinstance(body, dict):
            raise Fail(f"GET strategy → HTTP {st} {err_code(body)}")
        return body

    # -- S-02
    def s02(self) -> str:
        name = f"{SMOKE_PREFIX}{int(time.time() * 1000)}"
        payload = {
            "name": name,
            "kind": "dca",
            "symbol": "BTCUSDT",
            "interval": "1m",
            "mode": "paper",
            "params": {
                "quote_amount": "10",
                "every_n_candles": 1,
                "max_buys": None,
                "limit_offset_bps": "5",
            },
            "risk_limits": {
                "max_order_quote": "100",
                "max_position_quote": "1000",
                "max_daily_loss_quote": "50",
                "max_drawdown_pct": "20",
                "max_open_orders": 3,
            },
            "initial_quote_balance": "1000",
        }
        st, body = self.api.call("POST", "/strategies", payload)
        if st != 201 or not isinstance(body, dict) or "id" not in body:
            raise Fail(f"create → HTTP {st} {err_code(body)}")
        self.strategy_id = str(body["id"])
        if body.get("mode") != "paper":
            raise Fail(f"created with mode={body.get('mode')}, want paper")
        st, body = self.api.call("POST", f"/strategies/{self.strategy_id}/start")
        if st != 200:
            raise Fail(f"start → HTTP {st} {err_code(body)}")
        deadline = time.monotonic() + 10
        while True:
            state = self.get_strategy().get("state")
            if state == "running":
                return f"{name} created (paper) and running"
            if state == "error" or time.monotonic() >= deadline:
                raise Fail(f"state={state}, want running")
            time.sleep(min(0.5, self.poll))

    # -- S-03
    def s03(self) -> str:
        deadline = time.monotonic() + self.order_timeout
        q = urllib.parse.urlencode({"strategy_id": self.strategy_id})
        polls = 0
        while True:
            polls += 1
            st, body = self.api.call("GET", f"/orders?{q}")
            if st != 200 or not isinstance(body, dict):
                raise Fail(f"GET /orders → HTTP {st} {err_code(body)}")
            items = body.get("items", [])
            if items:
                bad = [
                    o.get("client_order_id")
                    for o in items
                    if not isinstance(o.get("qty"), str)
                    or not (o.get("price") is None or isinstance(o.get("price"), str))
                ]
                if bad:
                    raise Fail(f"price/qty not JSON strings for {len(bad)} order(s)")
                o = items[0]
                if not isinstance(o.get("price"), str):
                    raise Fail("first order has no string price (limit order expected)")
                return (
                    f"{len(items)} order(s) after {polls} poll(s); price/qty are strings; "
                    f"first status={o.get('status')}"
                )
            if time.monotonic() >= deadline:
                raise Fail(f"no order within {self.order_timeout:.0f} s ({polls} polls)")
            time.sleep(self.poll)

    # -- S-04
    def s04(self) -> str:
        t = time.monotonic()
        st, body = self.api.call("POST", "/halt", {"reason": "smoke test"})
        elapsed = time.monotonic() - t
        if st == 200:
            self.halted_by_us = True
        if st != 200 or not isinstance(body, dict):
            raise Fail(f"halt → HTTP {st} {err_code(body)}")
        canceled = body.get("canceled_orders")
        stopped = body.get("stopped_strategies")
        if elapsed >= 1.0:
            raise Fail(f"halt took {elapsed:.3f} s (limit 1.0 s)")
        if not isinstance(canceled, int) or canceled < 1:
            raise Fail(f"canceled_orders={canceled}, want ≥1 (halt {elapsed:.3f} s)")
        deadline = time.monotonic() + 2
        while True:
            state = self.get_strategy().get("state")
            if state == "stopped":
                break
            if time.monotonic() >= deadline:
                raise Fail(f"state={state} 2 s after halt, want stopped")
            time.sleep(0.1)
        st, body = self.api.call("POST", f"/strategies/{self.strategy_id}/start")
        if st != 409:
            raise Fail(f"start while halted → HTTP {st}, want 409")
        return (
            f"halt {elapsed * 1000:.0f} ms, canceled_orders={canceled}, "
            f"stopped_strategies={stopped}; state=stopped; start while halted → 409"
        )

    # -- S-05
    def s05(self) -> str:
        st, body = self.api.call("POST", "/resume", {"reason": "smoke test"})
        if st != 200 or not isinstance(body, dict):
            raise Fail(f"resume → HTTP {st} {err_code(body)}")
        if body.get("halted") is not False:
            raise Fail(f"resume → halted={body.get('halted')}, want false")
        self.halted_by_us = False
        st, body = self.api.call("DELETE", f"/strategies/{self.strategy_id}")
        if st != 204:
            raise Fail(f"delete → HTTP {st} {err_code(body)}, want 204")
        self.strategy_id = None
        return "resume → halted=false; delete → 204"

    # -- S-06
    def s06(self) -> str:
        web = REPO / "web"
        if not (web / "node_modules" / "@playwright" / "test").is_dir() or not shutil.which("npx"):
            raise Skip("Playwright not installed (web/node_modules/@playwright/test missing)")
        base = self.args.api.rstrip("/")
        if base.endswith("/api"):
            base = base[: -len("/api")]
        env = dict(os.environ, E2E_BASE_URL=base, E2E_EMAIL=self.email, E2E_PASSWORD=self.password)
        env.pop("CI", None)
        cmd = ["npx", "playwright", "test", "--grep", "@smoke", "--reporter=line"]
        try:
            p = subprocess.run(
                cmd, cwd=web, env=env, capture_output=True, text=True, timeout=180, check=False
            )
        except subprocess.TimeoutExpired:
            raise Fail("playwright timed out after 180 s") from None
        out = self.redact(p.stdout + p.stderr)
        summary = [ln.strip() for ln in out.splitlines() if re.search(r"\d+ (passed|failed|flaky|skipped)", ln)]
        if p.returncode != 0:
            tail = " | ".join(ln.strip() for ln in out.splitlines() if ln.strip())[-600:]
            raise Fail(f"playwright exit {p.returncode}: {tail}")
        if any("skipped" in s for s in summary):
            raise Fail(f"playwright skipped tests: {'; '.join(summary)}")
        return f"chromium headless, /dashboard /strategies /orders, 0 console errors: {'; '.join(summary) or 'ok'}"

    def redact(self, s: str) -> str:
        for secret in (self.password, self.email, self.api.token or ""):
            if secret:
                s = s.replace(secret, "***")
        return s

    # -- S-07
    def s07(self) -> str:
        if not shutil.which("docker"):
            raise Fail("docker not found")
        since = self.start_utc.strftime("%Y-%m-%dT%H:%M:%SZ")
        cmd = ["docker", "compose", "-p", self.args.project, "logs", "--no-color", "--since", since]  # every service, web (nginx) included
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=60, check=False)
        if p.returncode != 0:
            raise Fail(f"docker compose logs exit {p.returncode}: {self.redact(p.stderr.strip())[-300:]}")
        logs = p.stdout
        tokens = 0
        if self.api.token:
            tokens += logs.count(self.api.token)
        tokens += len(re.findall(r"eyJ[A-Za-z0-9_-]{20,}", logs))
        tokens += len(re.findall(r"[?&]token=[^&\s\"]", logs))
        if self.password:
            tokens += logs.count(self.password)
        errors = [ln for ln in logs.splitlines() if re.search(r'"level"\s*:\s*"ERROR"|\blevel=ERROR\b', ln)]
        nlines = len(logs.splitlines())
        if tokens or errors:
            first = self.redact(errors[0])[:300] if errors else ""
            raise Fail(f"{nlines} lines since {since}: token hits={tokens}, ERROR lines={len(errors)} {first}")
        return f"project {self.args.project}, {nlines} lines since {since}: token hits=0, ERROR lines=0"

    # -- S-08
    def s08(self) -> str:
        if not shutil.which("git"):
            raise Fail("git not found")
        hits = 0
        for extra, pattern, icase in SAFETY_GREPS:
            p = subprocess.run(
                ["git", "diff", *extra], cwd=REPO, capture_output=True, text=True, timeout=60, check=False
            )
            if p.returncode != 0:
                raise Fail(f"git diff exit {p.returncode}: {p.stderr.strip()[:200]}")
            rx = re.compile(pattern, re.IGNORECASE if icase else 0)
            hits += sum(1 for ln in p.stdout.splitlines() if rx.search(ln))
        if hits:
            raise Fail(f"{hits} safety-grep hit(s) in git diff (run the 01 §9 greps to see them)")
        return "4 greps on git diff: 0 hits"

    # -- cleanup: never leave the engine halted or the smoke strategy behind
    def cleanup(self) -> None:
        try:
            if self.halted_by_us:
                self.api.call("POST", "/resume", {"reason": "smoke cleanup"})
                self.halted_by_us = False
            if self.strategy_id:
                self.api.call("POST", f"/strategies/{self.strategy_id}/stop", {"cancel_open_orders": True})
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    st, body = self.api.call("GET", f"/strategies/{self.strategy_id}")
                    if st != 200 or (isinstance(body, dict) and body.get("state") in ("stopped", "error")):
                        break
                    time.sleep(0.5)
                st, _ = self.api.call("DELETE", f"/strategies/{self.strategy_id}")
                print(f"cleanup: smoke strategy delete → HTTP {st}", flush=True)
        except Fail as e:
            print(f"cleanup: {e}", flush=True)

    def run(self, offline_only: bool = False) -> int:
        env_path = Path(self.args.env_file)
        if not env_path.is_absolute():
            env_path = (Path.cwd() / env_path) if (Path.cwd() / env_path).exists() else REPO / env_path
        if not env_path.is_file():
            print(f"FAIL env file not found: {self.args.env_file}")
            return 1
        env = read_env_file(env_path)
        self.email = env.get("MAKERBOOK_BOOTSTRAP_EMAIL", "")
        self.password = env.get("MAKERBOOK_BOOTSTRAP_PASSWORD", "")
        print(f"smoke: api={self.args.api} env={env_path.name} project={self.args.project}", flush=True)

        ok = self.run_check("S-01", self.s01)
        if ok:
            try:
                if not self.email or not self.password:
                    raise Fail("MAKERBOOK_BOOTSTRAP_EMAIL/_PASSWORD missing in env file")
                self.api.login(self.email, self.password)
                foreign = self.running_foreign()
            except Fail as e:
                self.record("S-02", "FAIL", str(e))
                foreign, ok = [], False
            if ok and foreign and not self.args.allow_halt:
                print(
                    f"REFUSED: {len(foreign)} non-smoke strateg{'y is' if len(foreign) == 1 else 'ies are'} "
                    "running and halt is global; stop them or pass --allow-halt",
                    flush=True,
                )
                return 2
        try:
            for cid, fn in (("S-02", self.s02), ("S-03", self.s03), ("S-04", self.s04), ("S-05", self.s05)):
                if not ok:
                    if not any(c == cid for c, _, _ in self.results):
                        self.record(cid, "FAIL", "not run: an earlier check failed")
                    continue
                ok = self.run_check(cid, fn)
        finally:
            self.cleanup()
        if not offline_only:
            self.run_check("S-06", self.s06)
            self.run_check("S-07", self.s07)
            self.run_check("S-08", self.s08)
        failed = [c for c, s, _ in self.results if s == "FAIL"]
        total = time.monotonic() - self.t0
        verdict = "PASS" if not failed else f"FAIL ({', '.join(failed)})"
        print(f"SMOKE {verdict}: {len(self.results)} checks in {total:.1f} s", flush=True)
        return 0 if not failed else 1


# ---------------------------------------------------------------- self-test (offline stub)


class StubState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.halted = False
        self.strategies: dict[str, dict] = {}
        self.orders: dict[str, list[dict]] = {}
        self.extra_running = False
        self.next_id = 0


def make_stub_handler(state: StubState):  # type: ignore[no-untyped-def]
    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a: object) -> None:  # silence
            pass

        def send(self, code: int, body: object | None = None) -> None:
            raw = b"" if body is None else json.dumps(body).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def body(self) -> dict:
            n = int(self.headers.get("Content-Length") or 0)
            return json.loads(self.rfile.read(n)) if n else {}

        def authed(self) -> bool:
            if self.headers.get("Authorization") != "Bearer stub-token":
                self.send(401, {"error": {"code": "unauthorized", "message": "unauthorized"}})
                return False
            return True

        def do_GET(self) -> None:
            u = urllib.parse.urlparse(self.path)
            with state.lock:
                if u.path == "/api/health":
                    return self.send(200, {"status": "ok", "engine": {"connected": True, "halted": state.halted}})
                if not self.authed():
                    return None
                if u.path == "/api/strategies":
                    items = list(state.strategies.values())
                    if state.extra_running:
                        items.append({"id": "x", "name": "user-dca", "state": "running"})
                    return self.send(200, {"items": items})
                if u.path.startswith("/api/strategies/"):
                    s = state.strategies.get(u.path.rsplit("/", 1)[1])
                    return self.send(200, s) if s else self.send(404, {"error": {"code": "not_found"}})
                if u.path == "/api/orders":
                    sid = urllib.parse.parse_qs(u.query).get("strategy_id", [""])[0]
                    s = state.strategies.get(sid)
                    if s and s["state"] == "running" and sid not in state.orders:
                        state.orders[sid] = [
                            {"client_order_id": "c1", "price": "100.5", "qty": "0.1", "status": "new"}
                        ]
                    return self.send(200, {"items": state.orders.get(sid, []), "next_cursor": None})
            return self.send(404, {"error": {"code": "not_found"}})

        def do_POST(self) -> None:
            u = urllib.parse.urlparse(self.path)
            b = self.body()
            with state.lock:
                if u.path == "/api/auth/login":
                    if b.get("email") == "a@example.com" and b.get("password") == "pw-self-test":
                        return self.send(200, {"token": "stub-token", "expires_ms": 0})
                    return self.send(401, {"error": {"code": "unauthorized"}})
                if not self.authed():
                    return None
                if u.path == "/api/strategies":
                    state.next_id += 1
                    sid = f"s{state.next_id}"
                    state.strategies[sid] = dict(b, id=sid, state="stopped")
                    return self.send(201, state.strategies[sid])
                m = re.fullmatch(r"/api/strategies/([^/]+)/(start|stop)", u.path)
                if m and m.group(1) in state.strategies:
                    s = state.strategies[m.group(1)]
                    if m.group(2) == "start":
                        if state.halted or s["state"] == "running":
                            return self.send(409, {"error": {"code": "conflict"}})
                        s["state"] = "running"
                    else:
                        s["state"] = "stopped"
                    return self.send(200, s)
                if u.path == "/api/halt":
                    state.halted = True
                    n = 0
                    for sid, s in state.strategies.items():
                        if s["state"] == "running":
                            s["state"] = "stopped"
                        for o in state.orders.get(sid, []):
                            if o["status"] == "new":
                                o["status"] = "canceled"
                                n += 1
                    return self.send(200, {"canceled_orders": n, "stopped_strategies": 1})
                if u.path == "/api/resume":
                    state.halted = False
                    return self.send(200, {"connected": True, "halted": False})
            return self.send(404, {"error": {"code": "not_found"}})

        def do_DELETE(self) -> None:
            with state.lock:
                if not self.authed():
                    return None
                sid = self.path.rsplit("/", 1)[1]
                s = state.strategies.get(sid)
                if not s:
                    return self.send(404, {"error": {"code": "not_found"}})
                if s["state"] != "stopped":
                    return self.send(409, {"error": {"code": "conflict"}})
                del state.strategies[sid]
                return self.send(204)

    return H


def self_test() -> int:
    import tempfile

    state = StubState()
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), make_stub_handler(state))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    api = f"http://127.0.0.1:{srv.server_address[1]}/api"
    failures = []
    with tempfile.TemporaryDirectory() as d:
        envf = Path(d) / "env"
        envf.write_text("MAKERBOOK_BOOTSTRAP_EMAIL=a@example.com\nMAKERBOOK_BOOTSTRAP_PASSWORD=pw-self-test\n")
        ns = argparse.Namespace(
            api=api, env_file=str(envf), project="stub", allow_halt=False, poll_interval=0.05, order_timeout=5
        )
        print("self-test 1: full S-01..S-05 flow against the stub")
        rc = Smoke(ns).run(offline_only=True)
        if rc != 0 or state.strategies or state.halted:
            failures.append(f"flow rc={rc} leftover={len(state.strategies)} halted={state.halted}")
        print("self-test 2: refuses (exit 2) while a non-smoke strategy runs")
        state.extra_running = True
        rc = Smoke(ns).run(offline_only=True)
        if rc != 2 or state.strategies:
            failures.append(f"refusal rc={rc}")
        print("self-test 3: --allow-halt overrides the refusal")
        ns.allow_halt = True
        rc = Smoke(ns).run(offline_only=True)
        if rc != 0:
            failures.append(f"allow-halt rc={rc}")
        state.extra_running = False
        print("self-test 4: wrong password → FAIL (exit 1), nothing created")
        envf.write_text("MAKERBOOK_BOOTSTRAP_EMAIL=a@example.com\nMAKERBOOK_BOOTSTRAP_PASSWORD=wrong\n")
        rc = Smoke(ns).run(offline_only=True)
        if rc != 1 or state.strategies:
            failures.append(f"bad-login rc={rc}")
    print("self-test 5: env parsing and redaction")
    with tempfile.TemporaryDirectory() as d:
        envf = Path(d) / "e"
        envf.write_text('# c\nA=1\nB="two"\n\nC=x=y\n')
        if read_env_file(envf) != {"A": "1", "B": "two", "C": "x=y"}:
            failures.append("env parse")
    sm = Smoke(argparse.Namespace(api=api, project="p", poll_interval=1, order_timeout=1))
    sm.password = "pw-self-test"
    if "pw-self-test" in sm.redact("x pw-self-test y"):
        failures.append("redact")
    srv.shutdown()
    print("self-test:", "PASS" if not failures else "FAIL " + "; ".join(failures))
    return 0 if not failures else 1


def default_project(env_file: str) -> str:
    return "makerbook-staging" if "staging" in Path(env_file).name else "makerbook"


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description="makerbook 5-minute SMOKE test (paper only; exit 0 pass, 1 fail, 2 refused).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    ap.add_argument("--api", default="http://localhost:3000/api", help="API base URL (default %(default)s)")
    ap.add_argument("--env-file", default=".env", help="env file with the bootstrap login (default %(default)s)")
    ap.add_argument(
        "--project", default=None, help="compose project for S-07 logs (default: makerbook-staging if the "
        "env file name contains 'staging', else makerbook)"
    )
    ap.add_argument("--allow-halt", action="store_true", help="run even if non-smoke strategies are running")
    ap.add_argument("--poll-interval", type=float, default=2.0, help=argparse.SUPPRESS)
    ap.add_argument("--order-timeout", type=float, default=70.0, help=argparse.SUPPRESS)
    ap.add_argument("--self-test", action="store_true", help="offline self-test against a local stub API")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    if args.project is None:
        args.project = default_project(args.env_file)
    return Smoke(args).run()


if __name__ == "__main__":
    sys.exit(main())
