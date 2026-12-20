#!/usr/bin/env bash
# make prod-env, step 2 (step 1 = `make env ENV_OUT=.env.prod`): adds the two mainnet opt-in
# variables (REAL MONEY, approved 2026-12-20) and the ntfy topic to the env file. Never writes
# exchange keys (those are entered in the prod UI only) and never prints secret values.
# Topic source: $MAKERBOOK_NTFY_TOPIC from the shell, else the one in .env.staging, else empty.
set -euo pipefail

out="${1:-.env.prod}"
[ -f "$out" ] || { echo "prod-env: $out missing" >&2; exit 1; }
umask 077

if ! grep -q '^MAKERBOOK_VENUE=' "$out"; then
	printf '\n# REAL MONEY (approved 2026-12-20): both are needed for Binance spot mainnet.\nMAKERBOOK_VENUE=mainnet\nMAKERBOOK_ALLOW_MAINNET=1\n' >>"$out"
fi

if ! grep -q '^MAKERBOOK_NTFY_TOPIC=.' "$out"; then
	topic="${MAKERBOOK_NTFY_TOPIC:-}"
	if [ -z "$topic" ] && [ -f .env.staging ]; then
		topic="$(sed -n 's/^MAKERBOOK_NTFY_TOPIC=//p' .env.staging | tail -n 1)"
	fi
	if [ -n "$topic" ]; then
		case "$topic" in
		*[!A-Za-z0-9_-]*) echo "prod-env: MAKERBOOK_NTFY_TOPIC has unexpected characters; set it in $out by hand" >&2 ;;
		*)
			sed -i "s|^MAKERBOOK_NTFY_TOPIC=.*|MAKERBOOK_NTFY_TOPIC=$topic|" "$out"
			echo "prod-env: ntfy topic set (same contact point as staging; alert titles get [PROD])"
			;;
		esac
	else
		echo "prod-env: MAKERBOOK_NTFY_TOPIC is empty; set it in $out for phone alerts"
	fi
fi

echo "prod-env: $out has MAKERBOOK_VENUE=mainnet and MAKERBOOK_ALLOW_MAINNET=1 (no exchange keys)"
