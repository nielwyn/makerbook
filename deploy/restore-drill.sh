#!/usr/bin/env bash
# makerbook restore drill (make restore-drill). Restores the newest backups/<project>-*.dump into a
# throwaway postgres:17 container (no network, removed afterwards), then compares the row count of
# every table with the live STAGING database. Prints one line per table and PASS or FAIL.
# FAIL if: the restore errors, a live table is missing in the restore, a table that has rows live
# is empty in the restore, or the goose migration version differs. Live tables keep growing after
# the dump, so "restored < live" is normal and reported as a diff, not a failure.
# Env: COMPOSE_PROJECT (default makerbook-staging), BACKUP_DIR (default <repo>/backups), DUMP (a file).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SCRIPT_DIR/.." && pwd)"
PROJECT="${COMPOSE_PROJECT:-makerbook-staging}"
BACKUP_DIR="${BACKUP_DIR:-$REPO/backups}"
DRILL="makerbook-restore-drill"

dump="${DUMP:-$(ls -1t "$BACKUP_DIR/$PROJECT"-*.dump 2>/dev/null | head -n 1 || true)}"
[ -n "$dump" ] && [ -f "$dump" ] || { echo "restore-drill: no dump in $BACKUP_DIR (run make backup)" >&2; exit 1; }

LIVE="$(docker ps -q --filter "label=com.docker.compose.project=$PROJECT" \
	--filter "label=com.docker.compose.service=postgres")"
[ -n "$LIVE" ] || { echo "restore-drill: no running postgres in compose project $PROJECT" >&2; exit 1; }
if docker ps -a -q --filter "name=^${DRILL}$" | grep -q .; then
	echo "restore-drill: container $DRILL already exists; remove it first (docker rm -f $DRILL)" >&2
	exit 1
fi

cleanup() { docker rm -f "$DRILL" >/dev/null 2>&1 || true; }
trap cleanup EXIT

echo "restore-drill: dump $dump"
# Throwaway password: the container has no network and is deleted at the end.
docker run -d --rm --name "$DRILL" --network none \
	-e POSTGRES_USER=makerbook -e POSTGRES_DB=makerbook -e POSTGRES_PASSWORD=drill \
	postgres:17 >/dev/null
for _ in $(seq 1 60); do
	# pg_isready also answers during the init-time restart; require a real query to succeed.
	docker exec "$DRILL" psql -U makerbook -d makerbook -Atc 'select 1' >/dev/null 2>&1 && break
	sleep 1
done
sleep 2
docker exec "$DRILL" psql -U makerbook -d makerbook -Atc 'select 1' >/dev/null

docker exec -i "$DRILL" pg_restore -U makerbook -d makerbook --no-owner --exit-on-error <"$dump"

COUNTS_SQL="select table_name || '|' || (xpath('/row/c/text()', query_to_xml(format('select count(*) as c from %I.%I', table_schema, table_name), false, true, '')))[1]::text
from information_schema.tables where table_schema = 'public' and table_type = 'BASE TABLE' order by table_name"
VERSION_SQL="select coalesce(max(version_id), 0) from goose_db_version where is_applied"

declare -A live restored
while IFS='|' read -r t c; do [ -n "$t" ] && live[$t]=$c; done \
	< <(docker exec "$LIVE" psql -U makerbook -d makerbook -Atc "$COUNTS_SQL")
while IFS='|' read -r t c; do [ -n "$t" ] && restored[$t]=$c; done \
	< <(docker exec "$DRILL" psql -U makerbook -d makerbook -Atc "$COUNTS_SQL")

fail=0
printf '%-28s %12s %12s %10s  %s\n' table live restored diff check
for t in $(printf '%s\n' "${!live[@]}" | sort); do
	l=${live[$t]}
	r=${restored[$t]:-}
	if [ -z "$r" ]; then
		printf '%-28s %12s %12s %10s  %s\n' "$t" "$l" "-" "-" "FAIL missing"
		fail=1
		continue
	fi
	check=ok
	if [ "$l" -gt 0 ] && [ "$r" -eq 0 ]; then check="FAIL empty"; fail=1; fi
	printf '%-28s %12s %12s %10s  %s\n' "$t" "$l" "$r" "$((l - r))" "$check"
done
[ "${#live[@]}" -gt 0 ] || { echo "restore-drill: live database has no tables" >&2; fail=1; }

lv="$(docker exec "$LIVE" psql -U makerbook -d makerbook -Atc "$VERSION_SQL")"
rv="$(docker exec "$DRILL" psql -U makerbook -d makerbook -Atc "$VERSION_SQL")"
echo "goose version: live $lv, restored $rv"
[ "$lv" = "$rv" ] || { echo "goose version differs"; fail=1; }

if [ "$fail" -eq 0 ]; then echo "restore-drill: PASS ($(basename "$dump"))"; else echo "restore-drill: FAIL ($(basename "$dump"))"; exit 1; fi
