#!/usr/bin/env bash
# makerbook soak sampler for the STAGING stack (testing/TEST-PLAN.agent.md "Env").
# Usage: testing/tools/soak.sh --interval S [--results DIR] [--count N | --once]
#                              [--api URL] [--token-file F] [--prom URL]
# Every S seconds (QUICK 600, LONG 3600) appends one JSON line to <results>/soak.jsonl with:
#   recon_rc, recon_diffs (recon.py --json; null if it could not run, e.g. no testnet keys)
#   rss_engine_bytes, rss_api_bytes (docker stats --no-stream)
#   p99_tick_to_order_s, p99_ws_lag_s (histogram_quantile over rate(...[Ss]))
#   bad_events, engine_connected, event_stream_reconnects, ws_reconnects, halted (Prometheus)
#   error_lines (level ERROR in api+engine logs since the previous sample)
# It never stops or changes the stack. Default results dir: testing/results/soak-<UTC ts>.
#   --once       take one sample and exit;  --count N  take N samples and exit
#   --self-test  offline test: stub docker on PATH, stub Prometheus on 127.0.0.1:0, stub recon
#   --help       this text
# Env: COMPOSE_PROJECT (default makerbook-staging), RECON_CMD (default: python3 recon.py --json).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SCRIPT_DIR/../.." && pwd)"
PROJECT="${COMPOSE_PROJECT:-makerbook-staging}"
INTERVAL=""
RESULTS=""
COUNT=0
API="http://localhost:3100/api"
TOKEN_FILE=""
PROM="http://localhost:9190"

usage() { sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

compose() {
	docker compose -f "$REPO/deploy/docker-compose.yml" -f "$REPO/deploy/docker-compose.staging.yml" \
		-p "$PROJECT" --env-file "$REPO/.env.staging" "$@"
}

# Prometheus instant query → one number (max over series for quantiles, sum for counters) or null.
prom() { # mode query
	local out
	out="$(curl -fsS -G --max-time 10 --data-urlencode "query=$2" "$PROM/api/v1/query" 2>/dev/null || true)"
	SOAK_JSON="$out" SOAK_MODE="$1" python3 -c '
import json, math, os
try:
    r = json.loads(os.environ["SOAK_JSON"])["data"]["result"]
    vals = [float(s["value"][1]) for s in r]  # metrics, not money
    vals = [v for v in vals if not math.isnan(v)]
    print(json.dumps((max(vals) if os.environ["SOAK_MODE"] == "max" else sum(vals)) if vals else None))
except Exception:
    print("null")'
}

rss() { # service → bytes or null
	local cid mem
	cid="$(compose ps -q "$1" 2>/dev/null | head -n1 || true)"
	[ -n "$cid" ] || {
		echo null
		return
	}
	mem="$(docker stats --no-stream --format '{{.MemUsage}}' "$cid" 2>/dev/null || true)"
	SOAK_MEM="$mem" python3 -c '
import os, re
m = re.match(r"\s*([0-9.]+)\s*([KMGT]?i?B)", os.environ["SOAK_MEM"])
u = {"B": 1, "KiB": 1024, "MiB": 1024**2, "GiB": 1024**3, "TiB": 1024**4,
     "kB": 1000, "KB": 1000, "MB": 1000**2, "GB": 1000**3, "TB": 1000**4}
print(round(float(m.group(1)) * u.get(m.group(2), 1)) if m else "null")'
}

sample() { # since-ts
	local ts since="$1" rec_out rec_rc diffs errs
	ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
	local recon_args=(--api "$API" --json)
	[ -n "$TOKEN_FILE" ] && recon_args+=(--token-file "$TOKEN_FILE")
	set +e
	# shellcheck disable=SC2086
	rec_out="$(${RECON_CMD:-python3 $SCRIPT_DIR/recon.py} "${recon_args[@]}" 2>&1)"
	rec_rc=$?
	set -e
	diffs="$(SOAK_REC="$rec_out" python3 -c '
import json, os
d = None
for ln in os.environ["SOAK_REC"].splitlines():
    try:
        d = json.loads(ln).get("diffs")
    except Exception:
        pass
print(json.dumps(d))')"
	# keep the full recon output (diff details: client order ids / fill ids only) for any non-clean sample
	if [ "$diffs" != "0" ] || [ "$rec_rc" != "0" ]; then
		mkdir -p "$RESULTS"
		printf '%s\n' "$rec_out" >"$RESULTS/recon-${ts//:/}.txt"
	fi
	errs="$(compose logs --no-color --since "$since" api engine 2>/dev/null |
		grep -cE '"level"[[:space:]]*:[[:space:]]*"ERROR"|level=ERROR' || true)"
	SOAK_TS="$ts" SOAK_INTERVAL="$INTERVAL" SOAK_REC_RC="$rec_rc" SOAK_DIFFS="$diffs" \
		SOAK_RSS_E="$(rss engine)" SOAK_RSS_A="$(rss api)" \
		SOAK_P99_T="$(prom max "histogram_quantile(0.99, rate(makerbook_tick_to_order_seconds_bucket[${INTERVAL}s]))")" \
		SOAK_P99_W="$(prom max "histogram_quantile(0.99, rate(makerbook_ws_lag_seconds_bucket[${INTERVAL}s]))")" \
		SOAK_BAD="$(prom sum makerbook_api_bad_events_total)" \
		SOAK_CONN="$(prom sum makerbook_api_engine_connected)" \
		SOAK_ESR="$(prom sum makerbook_api_event_stream_reconnects_total)" \
		SOAK_WSR="$(prom sum makerbook_ws_reconnects_total)" \
		SOAK_HALT="$(prom sum makerbook_halted)" \
		SOAK_ERRS="${errs:-0}" python3 -c '
import json, os
e = os.environ
j = lambda k: json.loads(e[k])
print(json.dumps({
    "ts": e["SOAK_TS"], "interval_s": int(e["SOAK_INTERVAL"]),
    "recon_rc": int(e["SOAK_REC_RC"]), "recon_diffs": j("SOAK_DIFFS"),
    "rss_engine_bytes": j("SOAK_RSS_E"), "rss_api_bytes": j("SOAK_RSS_A"),
    "p99_tick_to_order_s": j("SOAK_P99_T"), "p99_ws_lag_s": j("SOAK_P99_W"),
    "bad_events": j("SOAK_BAD"), "engine_connected": j("SOAK_CONN"),
    "event_stream_reconnects": j("SOAK_ESR"), "ws_reconnects": j("SOAK_WSR"),
    "halted": j("SOAK_HALT"), "error_lines": int(e["SOAK_ERRS"]),
}, sort_keys=True))' | tee -a "$RESULTS/soak.jsonl"
}

self_test() {
	local tmp fails=0 port line
	tmp="$(mktemp -d)"
	mkdir -p "$tmp/bin"
	cat >"$tmp/bin/docker" <<'EOF'
#!/usr/bin/env bash
case " $* " in
*" ps -q "*) echo "cid-${*: -1}" ;;
*" stats "*) [ "${*: -1}" = cid-engine ] && echo "12.5MiB / 31.2GiB" || echo "1.5GiB / 31.2GiB" ;;
*" logs "*) printf '%s\n' '{"level":"INFO","msg":"a"}' '{"time":"t","level":"ERROR","msg":"b"}' ;;
*) echo "unexpected docker call: $*" >&2; exit 1 ;;
esac
EOF
	cat >"$tmp/recon" <<'EOF'
#!/usr/bin/env bash
echo '{"diffs": 0, "ex_open": 0}'
EOF
	chmod +x "$tmp/bin/docker" "$tmp/recon"
	python3 - "$tmp/port" <<'EOF' &
import http.server, json, sys, urllib.parse
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        q = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)["query"][0]
        if "tick_to_order" in q: res = [{"value": [0, "0.004"]}, {"value": [0, "0.006"]}]
        elif "ws_lag" in q: res = [{"value": [0, "NaN"]}]
        elif q == "makerbook_api_engine_connected": res = [{"value": [0, "1"]}]
        elif q == "makerbook_ws_reconnects_total": res = [{"value": [0, "2"]}, {"value": [0, "3"]}]
        else: res = [{"value": [0, "0"]}]
        raw = json.dumps({"status": "success", "data": {"resultType": "vector", "result": res}}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(raw))); self.end_headers()
        self.wfile.write(raw)
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(srv.server_address[1]))
srv.serve_forever()
EOF
	local spid=$!
	for _ in $(seq 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
	port="$(cat "$tmp/port")"
	if PATH="$tmp/bin:$PATH" RECON_CMD="$tmp/recon" "${BASH_SOURCE[0]}" --interval 600 --once \
		--results "$tmp/res" --prom "http://127.0.0.1:$port" >/dev/null; then
		line="$(cat "$tmp/res/soak.jsonl")"
		SOAK_LINE="$line" python3 -c '
import json, os, sys
d = json.loads(os.environ["SOAK_LINE"])
want = {"recon_rc": 0, "recon_diffs": 0, "rss_engine_bytes": 13107200, "rss_api_bytes": 1610612736,
        "p99_tick_to_order_s": 0.006, "p99_ws_lag_s": None, "bad_events": 0.0, "engine_connected": 1.0,
        "ws_reconnects": 5.0, "halted": 0.0, "error_lines": 1, "interval_s": 600}
bad = {k: (d.get(k), v) for k, v in want.items() if d.get(k) != v}
for k, v in want.items():
    print(("  FAIL " if k in bad else "  PASS ") + f"{k}={d.get(k)!r}")
sys.exit(1 if bad else 0)' || fails=$((fails + 1))
	else
		echo "  FAIL soak.sh --once exited non-zero"
		fails=$((fails + 1))
	fi
	if "${BASH_SOURCE[0]}" --once >/dev/null 2>&1; then
		echo "  FAIL missing --interval rejected"
		fails=$((fails + 1))
	else echo "  PASS missing --interval rejected"; fi
	kill "$spid" 2>/dev/null || true
	wait "$spid" 2>/dev/null || true
	rm -r -- "$tmp"
	if [ "$fails" = 0 ]; then echo "self-test: PASS"; else echo "self-test: FAIL ($fails)"; fi
	[ "$fails" = 0 ]
}

main() {
	while [ $# -gt 0 ]; do
		case "$1" in
		-h | --help)
			usage
			exit 0
			;;
		--self-test)
			self_test
			exit 0
			;;
		--interval) INTERVAL="${2:-}" && shift ;;
		--results) RESULTS="${2:-}" && shift ;;
		--count) COUNT="${2:-}" && shift ;;
		--once) COUNT=1 ;;
		--api) API="${2:-}" && shift ;;
		--token-file) TOKEN_FILE="${2:-}" && shift ;;
		--prom) PROM="${2:-}" && shift ;;
		*)
			echo "soak: unknown argument $1" >&2
			usage >&2
			exit 2
			;;
		esac
		shift
	done
	if ! [[ "$INTERVAL" =~ ^[1-9][0-9]*$ ]] || ! [[ "$COUNT" =~ ^[0-9]+$ ]]; then
		echo "soak: --interval S (seconds, > 0) is required; --count must be a number" >&2
		exit 2
	fi
	RESULTS="${RESULTS:-$REPO/testing/results/soak-$(date -u +%Y%m%dT%H%M%SZ)}"
	mkdir -p "$RESULTS"
	local since n=0 next
	since="$(date -u -d "-${INTERVAL} seconds" +%Y-%m-%dT%H:%M:%SZ)"
	while :; do
		next=$(($(date +%s) + INTERVAL))
		local now
		now="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
		sample "$since"
		since="$now"
		n=$((n + 1))
		if [ "$COUNT" -gt 0 ] && [ "$n" -ge "$COUNT" ]; then break; fi
		sleep $((next - $(date +%s) > 0 ? next - $(date +%s) : 0))
	done
}

main "$@"
