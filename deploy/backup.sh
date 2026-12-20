#!/usr/bin/env bash
# makerbook database backup (make backup). pg_dump (custom format) of the STAGING postgres into
# backups/<project>-<UTC ts>.dump (gitignored, mode 600), then keeps only the newest $KEEP dumps.
# The dump holds the encrypted testnet credentials: they are only usable together with
# MAKERBOOK_KEY_ENCRYPTION_KEY from .env.staging, so keep an offline copy of both (RUNBOOK.md).
# Env: COMPOSE_PROJECT (default makerbook-staging), BACKUP_DIR (default <repo>/backups), KEEP (14).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SCRIPT_DIR/.." && pwd)"
PROJECT="${COMPOSE_PROJECT:-makerbook-staging}"
BACKUP_DIR="${BACKUP_DIR:-$REPO/backups}"
KEEP="${KEEP:-14}"

pg_container() {
	docker ps -q --filter "label=com.docker.compose.project=$PROJECT" \
		--filter "label=com.docker.compose.service=postgres"
}

PG="$(pg_container)"
[ -n "$PG" ] || { echo "backup: no running postgres in compose project $PROJECT" >&2; exit 1; }

umask 077
mkdir -p "$BACKUP_DIR"
ts="$(date -u +%Y%m%dT%H%M%SZ)"
out="$BACKUP_DIR/$PROJECT-$ts.dump"
tmp="$out.partial"
trap 'rm -f "$tmp"' EXIT

docker exec "$PG" pg_dump -U makerbook -d makerbook -Fc >"$tmp"
# A custom-format dump starts with "PGDMP"; anything else (or an empty file) is a failed dump.
[ "$(head -c 5 "$tmp")" = "PGDMP" ] || { echo "backup: dump is not a pg_dump custom archive" >&2; exit 1; }
docker exec -i "$PG" pg_restore --list >/dev/null <"$tmp" || { echo "backup: pg_restore cannot read the dump" >&2; exit 1; }
mv "$tmp" "$out"
trap - EXIT
echo "backup: wrote $out ($(du -h "$out" | cut -f1))"

# Retention: newest $KEEP dumps of this project.
mapfile -t old < <(ls -1t "$BACKUP_DIR/$PROJECT"-*.dump 2>/dev/null | tail -n +"$((KEEP + 1))")
for f in "${old[@]}"; do
	rm -f -- "$f"
	echo "backup: removed old $f"
done
echo "backup: $(ls -1 "$BACKUP_DIR/$PROJECT"-*.dump | wc -l) dump(s) kept (max $KEEP)"
