#!/usr/bin/env python3
"""makerbook reconciliation: Binance TESTNET account vs the staging database. Stdlib only.

Exchange side (signed GET only, host allow-list {testnet.binance.vision}, symbol BTCUSDT,
24 h window): /api/v3/openOrders, /api/v3/allOrders, /api/v3/myTrades, and /api/v3/order for trades whose
order was created before the window (allOrders filters by order creation time, myTrades by trade time, so
a resting order that fills >24 h after it was placed would otherwise show up as an unmapped trade).
DB side: `docker compose ... exec -T postgres psql -At -F,` with read-only SELECTs (live orders/fills).

Diffs counted:
  open      open set by client_order_id (present on one side only, or status differs)
  fills     fills by (client_order_id, fill_id) present on one side only
  sums      per order Σqty and Σquote (qty*price) differ (python Decimal, compared as strings)
Prints counts only (never keys, ids, prices). Exit 0 iff 0 diffs; 1 diffs; 2 error/refused.

Keys come from MAKERBOOK_TESTNET_API_KEY / MAKERBOOK_TESTNET_API_SECRET in the environment; they
are never printed or written to disk. --api/--token-file (optional) add an API status line.

Usage:
  MAKERBOOK_TESTNET_API_KEY=... MAKERBOOK_TESTNET_API_SECRET=... \\
    python3 testing/tools/recon.py --api http://localhost:3100/api --token-file F
  python3 testing/tools/recon.py --self-test      # offline, local stubs
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import http.server
import json
import os
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable
from decimal import Decimal, InvalidOperation
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ALLOWED_HOSTS = frozenset({"testnet.binance.vision"})
DEFAULT_TESTNET = "https://testnet.binance.vision"
SYMBOL = "BTCUSDT"
WINDOW_MS = 24 * 60 * 60 * 1000
RECV_WINDOW = 5000
STATUS_MAP = {
    "NEW": "new",
    "PARTIALLY_FILLED": "partially_filled",
    "FILLED": "filled",
    "CANCELED": "canceled",
    "PENDING_CANCEL": "new",
    "REJECTED": "rejected",
    "EXPIRED": "expired",
    "EXPIRED_IN_MATCH": "expired",
}
OPEN_DB = ("pending_new", "new", "partially_filled")
STAGING_COMPOSE = [
    "docker", "compose",
    "-f", str(REPO / "deploy/docker-compose.yml"),
    "-f", str(REPO / "deploy/docker-compose.staging.yml"),
    "-p", "makerbook-staging",
    "--env-file", str(REPO / ".env.staging"),
]

Opener = Callable[[urllib.request.Request, float], tuple[int, bytes]]


class Refused(Exception):
    """Configuration that must never run (non-testnet host, missing keys)."""


def check_testnet_url(url: str) -> str:
    """Returns the normalized base URL; raises Refused for anything but https://testnet.binance.vision."""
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
    """Signed GET-only client for Binance spot testnet. Holds keys; never prints them."""

    PATHS = frozenset({"/api/v3/openOrders", "/api/v3/allOrders", "/api/v3/myTrades", "/api/v3/order"})

    def __init__(self, base_url: str, key: str, secret: str, opener: Opener = default_opener) -> None:
        self.base = check_testnet_url(base_url)
        if not key or not secret:
            raise Refused("MAKERBOOK_TESTNET_API_KEY / MAKERBOOK_TESTNET_API_SECRET not set")
        self._key = key
        self._secret = secret.encode()
        self._opener = opener

    def __repr__(self) -> str:
        return f"Testnet({self.base}, key=***, secret=***)"

    def get(self, path: str, params: dict[str, object]) -> object:
        if path not in self.PATHS:
            raise Refused(f"path {path} is not on the read-only allow-list")
        q = dict(params, recvWindow=RECV_WINDOW, timestamp=int(time.time() * 1000))
        qs = urllib.parse.urlencode(q)
        sig = hmac.new(self._secret, qs.encode(), hashlib.sha256).hexdigest()
        req = urllib.request.Request(f"{self.base}{path}?{qs}&signature={sig}", method="GET")
        req.add_header("X-MBX-APIKEY", self._key)
        status, raw = self._opener(req, 15.0)
        if status != 200:
            code = "-"
            try:
                code = str(json.loads(raw).get("code"))
            except (ValueError, AttributeError):
                pass
            raise RuntimeError(f"GET {path} → HTTP {status} (binance code {code})")
        return json.loads(raw)

    def open_orders(self) -> list[dict]:
        return list(self.get("/api/v3/openOrders", {"symbol": SYMBOL}))  # type: ignore[arg-type]

    def all_orders(self, start_ms: int, end_ms: int) -> list[dict]:
        p = {"symbol": SYMBOL, "startTime": start_ms, "endTime": end_ms, "limit": 1000}
        return list(self.get("/api/v3/allOrders", p))  # type: ignore[arg-type]

    def order(self, order_id: int) -> dict:
        """GET /api/v3/order (read-only query of one order; works for orders older than the allOrders window)."""
        return dict(self.get("/api/v3/order", {"symbol": SYMBOL, "orderId": order_id}))  # type: ignore[arg-type]

    def my_trades(self, start_ms: int, end_ms: int) -> list[dict]:
        p = {"symbol": SYMBOL, "startTime": start_ms, "endTime": end_ms, "limit": 1000}
        return list(self.get("/api/v3/myTrades", p))  # type: ignore[arg-type]


def psql(compose: list[str], sql: str) -> list[list[str]]:
    """Runs one read-only SELECT in the staging postgres; returns rows of strings."""
    if not sql.lstrip().upper().startswith("SELECT"):
        raise Refused("only SELECT is allowed")
    cmd = [
        *compose, "exec", "-T", "-e", "PGOPTIONS=-c default_transaction_read_only=on",
        "postgres", "psql", "-U", "makerbook", "-d", "makerbook",
        "-v", "ON_ERROR_STOP=1", "-At", "-F,", "-c", sql,
    ]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=60, check=False)
    if p.returncode != 0:
        raise RuntimeError(f"psql exit {p.returncode}: {p.stderr.strip()[:200]}")
    return [ln.split(",") for ln in p.stdout.splitlines() if ln]


def dec(s: object) -> Decimal:
    try:
        return Decimal(str(s))
    except InvalidOperation:
        raise RuntimeError("non-decimal value in input") from None


def norm(d: Decimal) -> str:
    """Canonical string so that 1.50 and 1.5000 compare equal."""
    s = format(d.normalize(), "f")
    return "0" if s in ("-0", "") else s


def db_snapshot(query: Callable[[str], list[list[str]]], start_ms: int) -> tuple[dict, list]:
    open_rows = query(
        "SELECT client_order_id, status FROM orders WHERE mode = 'live' AND symbol = '%s' "
        "AND status IN ('pending_new', 'new', 'partially_filled')" % SYMBOL
    )
    fill_rows = query(
        "SELECT client_order_id, fill_id, qty::text, price::text FROM fills WHERE mode = 'live' "
        "AND symbol = '%s' AND ts >= to_timestamp(%d / 1000.0)" % (SYMBOL, start_ms)
    )
    return {r[0]: r[1] for r in open_rows}, fill_rows


def reconcile(
    ex_open: list[dict],
    ex_orders: list[dict],
    ex_trades: list[dict],
    db_open: dict[str, str],
    db_fills: list,
    extra_coids: dict[int, str] | None = None,
    details: dict | None = None,
) -> dict[str, int]:
    """Pure diff (no I/O). Returns counts; fills `details` (client order ids / fill ids only) if given.

    extra_coids maps exchange orderId -> clientOrderId for orders outside the allOrders window."""
    ex_open_map = {o["clientOrderId"]: STATUS_MAP.get(o["status"], o["status"].lower()) for o in ex_open}
    only_ex = set(ex_open_map) - set(db_open)
    only_db = set(db_open) - set(ex_open_map)
    status_diff = sum(1 for c in set(ex_open_map) & set(db_open) if ex_open_map[c] != db_open[c])

    coid_by_order_id = {o["orderId"]: o["clientOrderId"] for o in ex_orders}
    for o in ex_open:
        coid_by_order_id.setdefault(o["orderId"], o["clientOrderId"])
    for oid, c in (extra_coids or {}).items():
        coid_by_order_id.setdefault(oid, c)
    unmapped = 0
    unmapped_ids: list[int] = []
    ex_fills: dict[tuple[str, str], tuple[Decimal, Decimal]] = {}
    for t in ex_trades:
        coid = coid_by_order_id.get(t["orderId"])
        if coid is None:
            unmapped += 1
            unmapped_ids.append(t["orderId"])
            continue
        ex_fills[(coid, str(t["id"]))] = (dec(t["qty"]), dec(t["price"]))
    db_fill_map = {(r[0], r[1]): (dec(r[2]), dec(r[3])) for r in db_fills}
    fills_only_ex = set(ex_fills) - set(db_fill_map)
    fills_only_db = set(db_fill_map) - set(ex_fills)

    def sums(m: dict[tuple[str, str], tuple[Decimal, Decimal]]) -> dict[str, tuple[str, str]]:
        acc: dict[str, tuple[Decimal, Decimal]] = {}
        for (coid, _), (q, p) in sorted(m.items()):
            sq, sv = acc.get(coid, (Decimal(0), Decimal(0)))
            acc[coid] = (sq + q, sv + q * p)
        return {k: (norm(v[0]), norm(v[1])) for k, v in acc.items()}

    ex_sums, db_sums = sums(ex_fills), sums(db_fill_map)
    sum_diff = sum(1 for c in set(ex_sums) | set(db_sums) if ex_sums.get(c) != db_sums.get(c))
    if details is not None:
        details.update({
            "open_only_exchange": sorted(only_ex),
            "open_only_db": sorted(only_db),
            "open_status_diffs": sorted(c for c in set(ex_open_map) & set(db_open) if ex_open_map[c] != db_open[c]),
            "fills_only_exchange": sorted(f"{c}/{f}" for c, f in fills_only_ex),
            "fills_only_db": sorted(f"{c}/{f}" for c, f in fills_only_db),
            "trades_unmapped_order_ids": sorted(set(unmapped_ids)),
            "sum_diffs": sorted(c for c in set(ex_sums) | set(db_sums) if ex_sums.get(c) != db_sums.get(c)),
        })
    counts = {
        "ex_open": len(ex_open_map),
        "db_open": len(db_open),
        "open_only_exchange": len(only_ex),
        "open_only_db": len(only_db),
        "open_status_diffs": status_diff,
        "ex_fills": len(ex_fills),
        "db_fills": len(db_fill_map),
        "fills_only_exchange": len(fills_only_ex),
        "fills_only_db": len(fills_only_db),
        "trades_unmapped": unmapped,
        "sum_diffs": sum_diff,
    }
    counts["diffs"] = (
        len(only_ex) + len(only_db) + status_diff + len(fills_only_ex) + len(fills_only_db) + unmapped + sum_diff
    )
    return counts


def api_status(api: str, token_file: str) -> str:
    tok = Path(token_file).read_text().strip()
    req = urllib.request.Request(api.rstrip("/") + "/status")
    req.add_header("Authorization", "Bearer " + tok)
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            s = json.loads(r.read())
        return f"api: connected={s.get('connected')} halted={s.get('halted')} live_enabled={s.get('live_enabled')}"
    except (urllib.error.URLError, OSError, ValueError) as e:
        return f"api: unavailable ({type(e).__name__})"


def run(args: argparse.Namespace, opener: Opener = default_opener, query=None) -> int:  # type: ignore[no-untyped-def]
    try:
        tn = Testnet(
            args.testnet_url,
            os.environ.get("MAKERBOOK_TESTNET_API_KEY", ""),
            os.environ.get("MAKERBOOK_TESTNET_API_SECRET", ""),
            opener,
        )
    except Refused as e:
        print(f"recon: REFUSED: {e}")
        return 2
    if query is None:
        def query(sql: str) -> list[list[str]]:
            return psql(STAGING_COMPOSE, sql)
    end_ms = int(time.time() * 1000)
    start_ms = end_ms - WINDOW_MS
    try:
        ex_open = tn.open_orders()
        ex_orders = tn.all_orders(start_ms, end_ms)
        ex_trades = tn.my_trades(start_ms, end_ms)
        db_open, db_fills = db_snapshot(query, start_ms)
        known = {o["orderId"] for o in ex_orders} | {o["orderId"] for o in ex_open}
        extra = {}
        for oid in sorted({t["orderId"] for t in ex_trades} - known):
            extra[oid] = tn.order(oid)["clientOrderId"]
        details: dict = {}
        counts = reconcile(ex_open, ex_orders, ex_trades, db_open, db_fills, extra, details)
    except (RuntimeError, Refused, KeyError, OSError, ValueError, urllib.error.URLError) as e:
        print(f"recon: ERROR: {type(e).__name__}: {e}")
        return 2
    if args.api and args.token_file:
        print(api_status(args.api, args.token_file))
    if counts["diffs"] and getattr(args, "details", True):
        # one JSON line before the counts line (consumers read the last line); ids only, no keys/prices
        print(json.dumps({"details": details}, sort_keys=True) if args.json else f"recon: details {json.dumps(details, sort_keys=True)}")
    if args.json:
        print(json.dumps(counts, sort_keys=True))
    else:
        print("recon: " + " ".join(f"{k}={v}" for k, v in counts.items()))
        print(f"recon: {'PASS' if counts['diffs'] == 0 else 'FAIL'} diffs={counts['diffs']}")
    return 0 if counts["diffs"] == 0 else 1


# ---------------------------------------------------------------- self-test


def self_test() -> int:
    failures: list[str] = []

    def expect(name: str, cond: bool) -> None:
        print(f"  {'PASS' if cond else 'FAIL'} {name}")
        if not cond:
            failures.append(name)

    print("host allow-list:")
    for bad in (
        "https://api.binance.com", "http://testnet.binance.vision", "https://testnet.binance.vision.evil.com",
        "https://evil.com/testnet.binance.vision", "https://testnet.binance.vision:8443",
        "https://user@testnet.binance.vision", "https://127.0.0.1", "https://testnet.binance.vision/api",
    ):
        try:
            check_testnet_url(bad)
            expect(f"rejects {bad}", False)
        except Refused:
            expect(f"rejects {bad}", True)
    expect("accepts https://testnet.binance.vision", check_testnet_url(DEFAULT_TESTNET) == DEFAULT_TESTNET)
    try:
        Testnet(DEFAULT_TESTNET, "", "")
        expect("missing keys refused", False)
    except Refused:
        expect("missing keys refused", True)
    tn_repr = repr(Testnet(DEFAULT_TESTNET, "k" * 20, "s" * 20))
    expect("repr hides keys", "k" * 20 not in tn_repr and "s" * 20 not in tn_repr)

    print("pure diff:")
    ex_open = [{"clientOrderId": "a", "orderId": 1, "status": "NEW"}]
    ex_orders = [{"clientOrderId": "a", "orderId": 1}, {"clientOrderId": "b", "orderId": 2}]
    ex_trades = [
        {"orderId": 2, "id": 10, "qty": "0.00010", "price": "50000.00"},
        {"orderId": 2, "id": 11, "qty": "0.0001", "price": "50001"},
    ]
    db_fills = [["b", "10", "0.000100000000000000", "50000.000000000000000000"], ["b", "11", "0.0001", "50001"]]
    c = reconcile(ex_open, ex_orders, ex_trades, {"a": "new"}, db_fills)
    expect("matching sets → 0 diffs", c["diffs"] == 0 and c["ex_fills"] == 2)
    c = reconcile(ex_open, ex_orders, ex_trades, {"a": "partially_filled", "z": "new"}, db_fills[:1])
    expect("status + only-db + missing fill + sum diff", c["open_status_diffs"] == 1 and c["open_only_db"] == 1
           and c["fills_only_exchange"] == 1 and c["sum_diffs"] == 1 and c["diffs"] == 4)
    old_tr = [*ex_trades, {"orderId": 3, "id": 12, "qty": "0.0002", "price": "50002"}]
    old_fills = [*db_fills, ["c", "12", "0.0002", "50002"]]
    det: dict = {}
    c = reconcile(ex_open, ex_orders, old_tr, {"a": "new"}, old_fills, None, det)
    expect("order older than the allOrders window, unresolved → unmapped + only-db + sum diff", c["trades_unmapped"] == 1
           and c["fills_only_db"] == 1 and c["sum_diffs"] == 1 and c["diffs"] == 3
           and det["trades_unmapped_order_ids"] == [3] and det["fills_only_db"] == ["c/12"])
    c = reconcile(ex_open, ex_orders, old_tr, {"a": "new"}, old_fills, {3: "c"})
    expect("same, resolved via /api/v3/order → 0 diffs", c["diffs"] == 0)
    c = reconcile([], [], [], {}, [])
    expect("empty account → 0 diffs", c["diffs"] == 0)

    print("signed GET against a local stub (opener rewrites testnet.binance.vision → 127.0.0.1):")
    seen: list[str] = []

    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a: object) -> None:
            pass

        def do_GET(self) -> None:
            u = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(u.query)
            qs_wo_sig = u.query.rsplit("&signature=", 1)[0]
            want = hmac.new(b"stub-secret-xxxxxxxx", qs_wo_sig.encode(), hashlib.sha256).hexdigest()
            ok = self.headers.get("X-MBX-APIKEY") == "stub-key-xxxxxxxxxxx" and q.get("signature") == [want]
            seen.append(u.path)
            body: object = {"code": -1022} if not ok else {
                "/api/v3/openOrders": ex_open, "/api/v3/allOrders": ex_orders, "/api/v3/myTrades": ex_trades,
            }.get(u.path, {"code": -1})
            raw = json.dumps(body).encode()
            self.send_response(200 if ok else 400)
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_POST(self) -> None:  # must never be called
            seen.append("POST " + self.path)
            self.send_response(405)
            self.end_headers()

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    port = srv.server_address[1]

    def stub_opener(req: urllib.request.Request, timeout: float) -> tuple[int, bytes]:
        u = urllib.parse.urlsplit(req.full_url)
        assert u.hostname == "testnet.binance.vision" and req.get_method() == "GET"
        req.full_url = f"http://127.0.0.1:{port}{u.path}?{u.query}"
        return default_opener(req, timeout)

    def fake_query(sql: str) -> list[list[str]]:
        assert sql.startswith("SELECT")
        return [["a", "new"]] if "FROM orders" in sql else db_fills

    os.environ["MAKERBOOK_TESTNET_API_KEY"] = "stub-key-xxxxxxxxxxx"
    os.environ["MAKERBOOK_TESTNET_API_SECRET"] = "stub-secret-xxxxxxxx"
    ns = argparse.Namespace(testnet_url=DEFAULT_TESTNET, api=None, token_file=None, json=False)
    rc = run(ns, stub_opener, fake_query)
    expect("stub run → exit 0", rc == 0)
    expect("only the 3 signed GETs were sent", sorted(seen) == sorted(Testnet.PATHS - {"/api/v3/order"}))
    ns.testnet_url = "https://api.binance.com"
    expect("mainnet URL → exit 2", run(ns, stub_opener, fake_query) == 2)
    expect("no request after a refusal", len(seen) == 3)
    del os.environ["MAKERBOOK_TESTNET_API_KEY"], os.environ["MAKERBOOK_TESTNET_API_SECRET"]
    ns.testnet_url = DEFAULT_TESTNET
    expect("missing keys → exit 2", run(ns, stub_opener, fake_query) == 2)
    try:
        psql(["true"], "DELETE FROM orders")
        expect("psql refuses non-SELECT", False)
    except Refused:
        expect("psql refuses non-SELECT", True)
    srv.shutdown()
    print("self-test:", "PASS" if not failures else f"FAIL ({len(failures)})")
    return 0 if not failures else 1


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description="Reconcile the Binance testnet account with the staging DB (exit 0 iff 0 diffs).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    ap.add_argument("--api", default="http://localhost:3100/api", help="staging API (default %(default)s)")
    ap.add_argument("--token-file", default=None, help="file holding a JWT for the API status line")
    ap.add_argument("--testnet-url", default=DEFAULT_TESTNET, help="must be %(default)s")
    ap.add_argument("--json", action="store_true", help="print the counts as one JSON object")
    ap.add_argument("--self-test", action="store_true", help="offline self-test against local stubs")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
