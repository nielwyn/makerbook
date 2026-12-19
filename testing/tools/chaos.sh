#!/usr/bin/env bash
# makerbook chaos scenarios for the STAGING stack (testing/TEST-PLAN.agent.md "Env").
# Usage: testing/tools/chaos.sh [--dry-run] <scenario> [seconds]
#   engine-kill        docker kill the engine container, then start it again
#   api-restart        restart the api service
#   pg-restart         restart the postgres service
#   engine-netcut S    disconnect the engine from the compose network for S seconds, then reconnect
#   api-engine-cut S   disconnect the api from the compose network for S seconds, then reconnect
# Every step is logged as "<UTC ts> <scenario> <phase>" to $RESULTS_DIR/chaos.log
# (default testing/results/chaos). Only the staging project is allowed (COMPOSE_PROJECT,
# default makerbook-staging); the normal `makerbook` stack is refused.
# Note: the staging stack has one compose network (<project>_default), used both for internet egress
# and between services, so engine-netcut also cuts the engine from the api, and api-engine-cut also
# cuts the api from postgres and web. Reconnects restore the service DNS alias.
#   --dry-run    print the docker commands instead of running them
#   --self-test  offline test with a stub `docker` on PATH (no daemon, no network)
#   --help       this text
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SCRIPT_DIR/../.." && pwd)"
PROJECT="${COMPOSE_PROJECT:-makerbook-staging}"
RESULTS_DIR="${RESULTS_DIR:-$REPO/testing/results/chaos}"
DRY=0

usage() { sed -n '2,19p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

compose() {
	docker compose -f "$REPO/deploy/docker-compose.yml" -f "$REPO/deploy/docker-compose.staging.yml" \
		-p "$PROJECT" --env-file "$REPO/.env.staging" "$@"
}

run() {
	if [ "$DRY" = 1 ]; then
		echo "+ $*"
	else
		"$@"
	fi
}

log() {
	mkdir -p "$RESULTS_DIR"
	local line
	line="$(date -u +%Y-%m-%dT%H:%M:%S.%3NZ) $1 $2"
	echo "$line" | tee -a "$RESULTS_DIR/chaos.log"
}

container() {
	local id
	id="$(compose ps -q "$1" 2>/dev/null || true)"
	if [ -z "$id" ]; then
		if [ "$DRY" = 1 ]; then
			echo "<${PROJECT}-$1-1>"
			return
		fi
		echo "chaos: no running container for service $1 in project $PROJECT" >&2
		exit 2
	fi
	echo "$id"
}

need_seconds() {
	if ! [[ "${1:-}" =~ ^[0-9]+$ ]]; then
		echo "chaos: $2 needs a duration in seconds, e.g. $2 120" >&2
		exit 2
	fi
}

netcut() { # service seconds scenario
	local svc="$1" secs="$2" scen="$3" net="${PROJECT}_default" cid
	cid="$(container "$svc")"
	log "$scen" "start service=$svc seconds=$secs network=$net"
	run docker network disconnect "$net" "$cid"
	log "$scen" "disconnected"
	run sleep "$secs"
	run docker network connect --alias "$svc" "$net" "$cid"
	log "$scen" "reconnected"
}

scenario() {
	local scen="$1" secs="${2:-}" cid
	case "$scen" in
	engine-kill)
		cid="$(container engine)"
		log "$scen" start
		run docker kill "$cid"
		log "$scen" killed
		run compose start engine
		log "$scen" started
		;;
	api-restart)
		log "$scen" start
		run compose restart api
		log "$scen" restarted
		;;
	pg-restart)
		log "$scen" start
		run compose restart postgres
		log "$scen" restarted
		;;
	engine-netcut)
		need_seconds "$secs" "$scen"
		netcut engine "$secs" "$scen"
		;;
	api-engine-cut)
		need_seconds "$secs" "$scen"
		netcut api "$secs" "$scen"
		;;
	*)
		echo "chaos: unknown scenario '$scen'" >&2
		usage >&2
		exit 2
		;;
	esac
}

self_test() {
	local tmp fails=0
	tmp="$(mktemp -d)"
	mkdir -p "$tmp/bin"
	# Stub docker: records every call; `compose ... ps -q <svc>` prints a fake id.
	cat >"$tmp/bin/docker" <<'EOF'
#!/usr/bin/env bash
echo "$*" >>"$STUB_LOG"
if [ "$1" = compose ] && [[ " $* " == *" ps -q "* ]]; then echo "cid-${*: -1}"; fi
exit 0
EOF
	chmod +x "$tmp/bin/docker"
	check() { # name expected-regex
		if grep -qE -- "$2" "$tmp/calls"; then echo "  PASS $1"; else
			echo "  FAIL $1"
			fails=$((fails + 1))
		fi
	}
	for s in "engine-kill" "api-restart" "pg-restart" "engine-netcut 0" "api-engine-cut 0"; do
		: >"$tmp/calls"
		# shellcheck disable=SC2086
		if ! PATH="$tmp/bin:$PATH" STUB_LOG="$tmp/calls" RESULTS_DIR="$tmp/results" \
			"${BASH_SOURCE[0]}" $s >/dev/null; then
			echo "  FAIL $s exited non-zero"
			fails=$((fails + 1))
			continue
		fi
		case "$s" in
		engine-kill)
			check "engine-kill: docker kill" '^kill cid-engine$'
			check "engine-kill: compose start engine" '-p makerbook-staging .* start engine$'
			;;
		api-restart) check "api-restart" '-p makerbook-staging .* restart api$' ;;
		pg-restart) check "pg-restart" '-p makerbook-staging .* restart postgres$' ;;
		"engine-netcut 0")
			check "engine-netcut: disconnect" '^network disconnect makerbook-staging_default cid-engine$'
			check "engine-netcut: reconnect with alias" '^network connect --alias engine makerbook-staging_default cid-engine$'
			;;
		"api-engine-cut 0")
			check "api-engine-cut: disconnect" '^network disconnect makerbook-staging_default cid-api$'
			check "api-engine-cut: reconnect with alias" '^network connect --alias api makerbook-staging_default cid-api$'
			;;
		esac
	done
	if [ "$(grep -c 'engine-kill' "$tmp/results/chaos.log")" -ge 3 ]; then echo "  PASS log written"; else
		echo "  FAIL log written"
		fails=$((fails + 1))
	fi
	if PATH="$tmp/bin:$PATH" STUB_LOG="$tmp/calls" COMPOSE_PROJECT=makerbook "${BASH_SOURCE[0]}" api-restart >/dev/null 2>&1; then
		echo "  FAIL refuses the normal makerbook project"
		fails=$((fails + 1))
	else echo "  PASS refuses the normal makerbook project"; fi
	if PATH="$tmp/bin:$PATH" STUB_LOG="$tmp/calls" RESULTS_DIR="$tmp/results" "${BASH_SOURCE[0]}" engine-netcut >/dev/null 2>&1; then
		echo "  FAIL netcut without seconds rejected"
		fails=$((fails + 1))
	else echo "  PASS netcut without seconds rejected"; fi
	if PATH="$tmp/bin:$PATH" STUB_LOG="$tmp/calls" "${BASH_SOURCE[0]}" nope >/dev/null 2>&1; then
		echo "  FAIL unknown scenario rejected"
		fails=$((fails + 1))
	else echo "  PASS unknown scenario rejected"; fi
	rm -r -- "$tmp"
	if [ "$fails" = 0 ]; then echo "self-test: PASS"; else echo "self-test: FAIL ($fails)"; fi
	[ "$fails" = 0 ]
}

main() {
	case "${1:-}" in
	-h | --help | "")
		usage
		[ -n "${1:-}" ] || exit 2
		exit 0
		;;
	--self-test)
		self_test
		exit 0
		;;
	--dry-run)
		DRY=1
		shift
		;;
	esac
	if [ "$PROJECT" = makerbook ]; then
		echo "chaos: refusing project 'makerbook' (the normal stack); chaos runs on staging only" >&2
		exit 2
	fi
	scenario "$@"
}

main "$@"
