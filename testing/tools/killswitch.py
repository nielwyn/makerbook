#!/usr/bin/env python3
"""makerbook kill-switch timing against the staging stack + Binance TESTNET. Stdlib only.

One trial:
  1. POST /api/resume
  2. create + start a live DCA (quote "10", every_n_candles 1, limit_offset_bps "300": orders rest)
  3. wait for k >= 1 open orders on testnet (signed GET /api/v3/openOrders)
  4. t0 = POST /api/halt sent
  5. t1 = halt response received
  6. poll openOrders every 50 ms until empty → t2
  then reset (resume, delete the trial strategy). Records t1-t0 and t2-t0.
PASS per trial: t1-t0 < 1.0 s and t2-t0 < 2.0 s (Q-08 / L-01). Exit 0 iff every trial passes,
1 if any fails, 2 refused/error (non-testnet host, missing keys, other strategies running).

Exchange host allow-list: {testnet.binance.vision}; any other host is rejected before any request.
Keys: MAKERBOOK_TESTNET_API_KEY / _SECRET from the environment (the same testnet keys the user
entered in the staging UI); never printed. API login: bootstrap credentials from --env-file.

Usage:
  python3 testing/tools/killswitch.py --trials 5 [--api http://localhost:3100/api] [--env-file .env.staging]
  python3 testing/tools/killswitch.py --self-test     # offline, local stubs
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import http.server
import json
import os
import re
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ALLOWED_HOSTS = frozenset({"testnet.binance.vision"})
DEFAULT_TESTNET = "https://testnet.binance.vision"
SYMBOL = "BTCUSDT"
PREFIX = "killswitch-"
RUNNING = {"starting", "running", "stopping"}
T1_LIMIT = 1.0
T2_LIMIT = 2.0

Opener = Callable[[urllib.request.Request, float], tuple[int, bytes]]


class Refused(Exception):
    pass


class TrialError(Exception):
    pass


def check_testnet_url(url: str) -> str:
    u = urllib.parse.urlsplit(url)
    host = (u.hostname or "").lower()
    if u.scheme != "https" or host not in ALLOWED_HOSTS or u.port not in (None, 443):
        raise Refused(f"refusing exchange host {host or url!r}: only https://testnet.binance.vision is allowed")
    if u.username or u.password or u.query or u.fragment or u.path not in ("", "/"):
        raise Refused("refusing exchange URL: give only https://testnet.binance.vision")
    return f"https://{host}"


def default_opener(req: urllib.request.Request, timeout: float) -> tuple[int, bytes]:
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


class Testnet:
    """Signed GET /api/v3/openOrders only. Never sends orders; the engine does that."""

    def __init__(self, base_url: str, key: str, secret: str, opener: Opener = default_opener) -> None:
        self.base = check_testnet_url(base_url)
        if not key or not secret:
            raise Refused("MAKERBOOK_TESTNET_API_KEY / MAKERBOOK_TESTNET_API_SECRET not set")
        self._key = key
        self._secret = secret.encode()
        self._opener = opener

    def __repr__(self) -> str:
        return f"Testnet({self.base}, key=***, secret=***)"

    def open_orders(self) -> list[dict]:
        qs = urllib.parse.urlencode({"symbol": SYMBOL, "recvWindow": 5000, "timestamp": int(time.time() * 1000)})
        sig = hmac.new(self._secret, qs.encode(), hashlib.sha256).hexdigest()
        req = urllib.request.Request(f"{self.base}/api/v3/openOrders?{qs}&signature={sig}", method="GET")
        req.add_header("X-MBX-APIKEY", self._key)
        status, raw = self._opener(req, 5.0)
        if status != 200:
            raise TrialError(f"openOrders → HTTP {status}")
        return list(json.loads(raw))


class Api:
    def __init__(self, base: str) -> None:
        self.base = base.rstrip("/")
        self.token: str | None = None

    def call(self, method: str, path: str, body: object | None = None) -> tuple[int, object]:
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        if self.token:
            req.add_header("Authorization", "Bearer " + self.token)
        try:
            with urllib.request.urlopen(req, timeout=10) as r:
                raw, st = r.read(), r.status
        except urllib.error.HTTPError as e:
            raw, st = e.read(), e.code
        except (urllib.error.URLError, OSError) as e:
            raise TrialError(f"{method} {path}: {type(e).__name__}") from None
        try:
            return st, (json.loads(raw) if raw else None)
        except ValueError:
            return st, None

    def must(self, method: str, path: str, body: object | None = None, want: int = 200) -> dict:
        st, b = self.call(method, path, body)
        if st != want:
            raise TrialError(f"{method} {path} → HTTP {st}")
        return b if isinstance(b, dict) else {}


def read_env_file(path: Path) -> dict[str, str]:
    out: dict[str, str] = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#") and "=" in line:
            k, v = line.split("=", 1)
            out[k.strip()] = v.strip().strip("'\"")
    return out


def strategy_payload(name: str) -> dict:
    return {
        "name": name,
        "kind": "dca",
        "symbol": SYMBOL,
        "interval": "1m",
        "mode": "live",
        "params": {"quote_amount": "10", "every_n_candles": 1, "max_buys": None, "limit_offset_bps": "300"},
        "risk_limits": {
            "max_order_quote": "100",
            "max_position_quote": "1000",
            "max_daily_loss_quote": "50",
            "max_drawdown_pct": "20",
            "max_open_orders": 3,
        },
        "initial_quote_balance": "1000",
    }


def one_trial(api: Api, tn: Testnet, i: int, order_timeout: float, poll: float) -> dict:
    sid = None
    try:
        api.must("POST", "/resume", {"reason": f"killswitch trial {i} reset"})
        created = api.must("POST", "/strategies", strategy_payload(f"{PREFIX}{int(time.time() * 1000)}-{i}"), 201)
        sid = str(created["id"])
        api.must("POST", f"/strategies/{sid}/start")
        deadline = time.monotonic() + order_timeout
        k = 0
        while True:
            k = len(tn.open_orders())
            if k >= 1:
                break
            if time.monotonic() >= deadline:
                raise TrialError(f"no open testnet order within {order_timeout:.0f} s")
            time.sleep(1.0 if poll >= 0.05 else poll)
        t0 = time.monotonic()
        st, body = api.call("POST", "/halt", {"reason": f"killswitch trial {i}"})
        t1 = time.monotonic()
        if st != 200 or not isinstance(body, dict):
            raise TrialError(f"halt → HTTP {st}")
        t2 = None
        while time.monotonic() - t0 < 10.0:
            if not tn.open_orders():
                t2 = time.monotonic()
                break
            time.sleep(poll)
        if t2 is None:
            raise TrialError("open orders still present 10 s after halt")
        return {"trial": i, "k": k, "t1_t0": t1 - t0, "t2_t0": t2 - t0, "canceled_orders": body.get("canceled_orders")}
    finally:
        try:
            api.call("POST", "/resume", {"reason": f"killswitch trial {i} cleanup"})
            if sid:
                api.call("POST", f"/strategies/{sid}/stop", {"cancel_open_orders": True})
                for _ in range(20):
                    st, b = api.call("GET", f"/strategies/{sid}")
                    if st != 200 or (isinstance(b, dict) and b.get("state") in ("stopped", "error")):
                        break
                    time.sleep(0.25)
                api.call("DELETE", f"/strategies/{sid}")
        except TrialError:
            pass


def run(args: argparse.Namespace, opener: Opener = default_opener) -> int:
    try:
        tn = Testnet(
            args.testnet_url,
            os.environ.get("MAKERBOOK_TESTNET_API_KEY", ""),
            os.environ.get("MAKERBOOK_TESTNET_API_SECRET", ""),
            opener,
        )
    except Refused as e:
        print(f"killswitch: REFUSED: {e}")
        return 2
    env_path = Path(args.env_file)
    if not env_path.is_absolute() and not env_path.exists():
        env_path = REPO / env_path
    env = read_env_file(env_path) if env_path.is_file() else {}
    email, password = env.get("MAKERBOOK_BOOTSTRAP_EMAIL", ""), env.get("MAKERBOOK_BOOTSTRAP_PASSWORD", "")
    api = Api(args.api)
    try:
        st, b = api.call("POST", "/auth/login", {"email": email, "password": password})
        if st != 200 or not isinstance(b, dict):
            print(f"killswitch: ERROR: login → HTTP {st}")
            return 2
        api.token = str(b["token"])
        items = api.must("GET", "/strategies").get("items", [])
    except TrialError as e:
        print(f"killswitch: ERROR: {e}")
        return 2
    foreign = [s for s in items if s.get("state") in RUNNING and not str(s.get("name", "")).startswith(PREFIX)]
    if foreign and not args.allow_halt:
        print(f"killswitch: REFUSED: {len(foreign)} other strategies running; halt is global (--allow-halt)")
        return 2
    results = []
    for i in range(1, args.trials + 1):
        try:
            r = one_trial(api, tn, i, args.order_timeout, args.poll)
            ok = r["t1_t0"] < T1_LIMIT and r["t2_t0"] < T2_LIMIT
            r["pass"] = ok
            print(
                f"trial {i}: {'PASS' if ok else 'FAIL'} k={r['k']} t1-t0={r['t1_t0']:.3f}s "
                f"t2-t0={r['t2_t0']:.3f}s canceled_orders={r['canceled_orders']}",
                flush=True,
            )
        except TrialError as e:
            r = {"trial": i, "pass": False, "error": str(e)}
            print(f"trial {i}: FAIL {e}", flush=True)
        results.append(r)
        if args.out:
            with open(args.out, "a") as f:
                f.write(json.dumps(r, sort_keys=True) + "\n")
    passed = sum(1 for r in results if r["pass"])
    t1s = [r["t1_t0"] for r in results if "t1_t0" in r]
    t2s = [r["t2_t0"] for r in results if "t2_t0" in r]
    worst = f" worst t1-t0={max(t1s):.3f}s t2-t0={max(t2s):.3f}s" if t1s else ""
    print(f"killswitch: {passed}/{len(results)} PASS (limits t1-t0<{T1_LIMIT}s t2-t0<{T2_LIMIT}s){worst}")
    return 0 if passed == len(results) else 1


# ---------------------------------------------------------------- self-test


def self_test() -> int:
    import tempfile

    failures: list[str] = []

    def expect(name: str, cond: bool) -> None:
        print(f"  {'PASS' if cond else 'FAIL'} {name}")
        if not cond:
            failures.append(name)

    for bad in ("https://api.binance.com", "http://testnet.binance.vision", "https://testnet.binance.vision.x.io",
                "https://127.0.0.1", "https://testnet.binance.vision:444"):
        try:
            check_testnet_url(bad)
            expect(f"rejects {bad}", False)
        except Refused:
            expect(f"rejects {bad}", True)

    lock = threading.Lock()
    st: dict = {"halted": False, "strategies": {}, "orders": 0, "posts_to_exchange": 0, "next": 0, "foreign": False}

    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a: object) -> None:
            pass

        def send(self, code: int, body: object | None = None) -> None:
            raw = b"" if body is None else json.dumps(body).encode()
            self.send_response(code)
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:
            u = urllib.parse.urlsplit(self.path)
            with lock:
                if u.path == "/api/v3/openOrders":  # stub testnet
                    if self.headers.get("X-MBX-APIKEY") != "stub-key-xxxxxxxxxxx":
                        return self.send(401, {"code": -2015})
                    return self.send(200, [{"clientOrderId": f"o{n}", "status": "NEW"} for n in range(st["orders"])])
                if u.path == "/api/strategies":
                    items = list(st["strategies"].values())
                    if st["foreign"]:
                        items.append({"name": "user", "state": "running"})
                    return self.send(200, {"items": items})
                m = re.fullmatch(r"/api/strategies/([^/]+)", u.path)
                if m and m.group(1) in st["strategies"]:
                    return self.send(200, st["strategies"][m.group(1)])
            return self.send(404, {})

        def do_POST(self) -> None:
            u = urllib.parse.urlsplit(self.path)
            n = int(self.headers.get("Content-Length") or 0)
            body = json.loads(self.rfile.read(n)) if n else {}
            with lock:
                if u.path.startswith("/api/v3/"):
                    st["posts_to_exchange"] += 1
                    return self.send(405, {})
                if u.path == "/api/auth/login":
                    ok = body.get("password") == "pw-self-test"
                    return self.send(200, {"token": "t"}) if ok else self.send(401, {})
                if u.path == "/api/resume":
                    st["halted"] = False
                    return self.send(200, {"halted": False})
                if u.path == "/api/halt":
                    st["halted"] = True
                    c = st["orders"]
                    for s in st["strategies"].values():
                        s["state"] = "stopped"
                    # orders disappear from the exchange shortly after the response
                    threading.Timer(0.1, lambda: st.__setitem__("orders", 0)).start()
                    return self.send(200, {"canceled_orders": c, "stopped_strategies": 1})
                if u.path == "/api/strategies":
                    st["next"] += 1
                    sid = f"s{st['next']}"
                    st["strategies"][sid] = dict(body, id=sid, state="stopped")
                    return self.send(201, st["strategies"][sid])
                m = re.fullmatch(r"/api/strategies/([^/]+)/(start|stop)", u.path)
                if m and m.group(1) in st["strategies"]:
                    s = st["strategies"][m.group(1)]
                    if m.group(2) == "start":
                        s["state"] = "running"
                        threading.Timer(0.2, lambda: st.__setitem__("orders", 1)).start()
                    else:
                        s["state"] = "stopped"
                    return self.send(200, s)
            return self.send(404, {})

        def do_DELETE(self) -> None:
            with lock:
                sid = self.path.rsplit("/", 1)[1]
                if st["strategies"].pop(sid, None) is None:
                    return self.send(404, {})
            return self.send(204)

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    port = srv.server_address[1]

    def stub_opener(req: urllib.request.Request, timeout: float) -> tuple[int, bytes]:
        u = urllib.parse.urlsplit(req.full_url)
        assert u.hostname == "testnet.binance.vision" and req.get_method() == "GET"
        req.full_url = f"http://127.0.0.1:{port}{u.path}?{u.query}"
        return default_opener(req, timeout)

    with tempfile.TemporaryDirectory() as d:
        envf = Path(d) / "env"
        envf.write_text("MAKERBOOK_BOOTSTRAP_EMAIL=a@example.com\nMAKERBOOK_BOOTSTRAP_PASSWORD=pw-self-test\n")
        out = Path(d) / "ks.jsonl"
        os.environ["MAKERBOOK_TESTNET_API_KEY"] = "stub-key-xxxxxxxxxxx"
        os.environ["MAKERBOOK_TESTNET_API_SECRET"] = "stub-secret-xxxxxxxx"
        ns = argparse.Namespace(
            api=f"http://127.0.0.1:{port}/api", env_file=str(envf), testnet_url=DEFAULT_TESTNET, trials=2,
            order_timeout=5.0, poll=0.02, allow_halt=False, out=str(out),
        )
        expect("2 trials against stubs → exit 0", run(ns, stub_opener) == 0)
        expect("results file has 2 lines", len(out.read_text().splitlines()) == 2)
        expect("trial strategies cleaned up", not st["strategies"] and not st["halted"])
        expect("no POST ever sent to the exchange", st["posts_to_exchange"] == 0)
        st["foreign"] = True
        expect("other running strategy → exit 2", run(ns, stub_opener) == 2)
        st["foreign"] = False
        ns.testnet_url = "https://api.binance.com"
        expect("mainnet URL → exit 2", run(ns, stub_opener) == 2)
        del os.environ["MAKERBOOK_TESTNET_API_KEY"]
        ns.testnet_url = DEFAULT_TESTNET
        expect("missing key → exit 2", run(ns, stub_opener) == 2)
        del os.environ["MAKERBOOK_TESTNET_API_SECRET"]
    srv.shutdown()
    print("self-test:", "PASS" if not failures else f"FAIL ({len(failures)})")
    return 0 if not failures else 1


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description="Kill-switch timing trials on staging + Binance testnet (exit 0 iff all trials pass).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    ap.add_argument("--trials", type=int, default=1, help="number of trials (default %(default)s)")
    ap.add_argument("--api", default="http://localhost:3100/api", help="staging API (default %(default)s)")
    ap.add_argument("--env-file", default=".env.staging", help="bootstrap login source (default %(default)s)")
    ap.add_argument("--testnet-url", default=DEFAULT_TESTNET, help="must be %(default)s")
    ap.add_argument("--order-timeout", type=float, default=150.0, help="wait for a resting order (s)")
    ap.add_argument("--poll", type=float, default=0.05, help="openOrders poll after halt (s, default 0.05)")
    ap.add_argument("--allow-halt", action="store_true", help="run even if other strategies are running")
    ap.add_argument("--out", default=None, help="append one JSON line per trial to this file")
    ap.add_argument("--self-test", action="store_true", help="offline self-test against local stubs")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    if args.trials < 1:
        ap.error("--trials must be >= 1")
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
