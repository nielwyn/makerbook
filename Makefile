# makerbook Makefile (step 12). `make` = help.
SHELL := /bin/bash
.DEFAULT_GOAL := help

COMPOSE := docker compose -f deploy/docker-compose.yml -p makerbook --env-file .env
DEV_DB  := makerbook-pg

SYMBOL ?= BTCUSDT
FROM   ?=
TO     ?=

.PHONY: help env dev-db dev-db-stop gen test lint build up down logs ps import clean \
	staging-env staging-up staging-down staging-reset smoke e2e backup restore-drill \
	prod-env prod-up prod-down prod-backup

# Staging (testing/TEST-PLAN.agent.md "Env"): separate project, ports 3100/8180/3101/9190, testnet live.
STAGING := docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.staging.yml -p makerbook-staging --env-file .env.staging

# Prod (RUNBOOK.md "Prod (real money)"): Binance spot MAINNET, approved 2026-12-20 with a compiled
# 25 USDT cap. Separate project, ports 3200/8280/3201/9290. Keys only via the prod UI.
PROD := docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.prod.yml -p makerbook-prod --env-file .env.prod

# smoke: make smoke [API=http://localhost:3100/api] [ENV_FILE=.env.staging]
API      ?= http://localhost:3000/api
ENV_FILE ?= .env
# env generator target file and extra sed expressions (staging-env sets both)
ENV_OUT   ?= .env
ENV_EXTRA ?=

help: ## list targets
	@grep -hE '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*## "}{printf "  %-12s %s\n",$$1,$$2}'

env: ## create .env from .env.example with generated secrets (never printed)
	@if [ -f $(ENV_OUT) ]; then echo "$(ENV_OUT) exists; leaving it unchanged"; exit 0; fi; \
	command -v openssl >/dev/null || { echo "openssl is required" >&2; exit 1; }; \
	umask 077; \
	jwt="$$(openssl rand -base64 48 | tr -d '\n')"; \
	kek="$$(openssl rand -base64 32 | tr -d '\n')"; \
	pg="$$(openssl rand -hex 24)"; boot="$$(openssl rand -hex 16)"; graf="$$(openssl rand -hex 16)"; \
	sed -e "s|^MAKERBOOK_JWT_SECRET=.*|MAKERBOOK_JWT_SECRET=$$jwt|" \
	    -e "s|^MAKERBOOK_KEY_ENCRYPTION_KEY=.*|MAKERBOOK_KEY_ENCRYPTION_KEY=$$kek|" \
	    -e "s|^POSTGRES_PASSWORD=change-me$$|POSTGRES_PASSWORD=$$pg|" \
	    -e "s|^MAKERBOOK_BOOTSTRAP_PASSWORD=change-me$$|MAKERBOOK_BOOTSTRAP_PASSWORD=$$boot|" \
	    -e "s|^GRAFANA_ADMIN_PASSWORD=change-me$$|GRAFANA_ADMIN_PASSWORD=$$graf|" \
	    $(ENV_EXTRA) .env.example > $(ENV_OUT); \
	echo "wrote $(ENV_OUT) with generated secrets (see the file for the bootstrap and grafana passwords)"

dev-db: ## start a throwaway postgres:17 on 127.0.0.1:55432 for tests
	docker run --rm -d --name $(DEV_DB) -p 127.0.0.1:55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
	@echo "export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'"

dev-db-stop: ## stop the dev postgres
	docker stop $(DEV_DB)

gen: ## regenerate Go protobuf code and sqlc queries
	protoc --proto_path=proto --go_out=api/internal/enginepb --go_opt=paths=source_relative --go_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb --go-grpc_out=api/internal/enginepb --go-grpc_opt=paths=source_relative --go-grpc_opt=Mengine.proto=github.com/nielwyn/makerbook/api/internal/enginepb engine.proto
	cd api && sqlc generate

test: ## rust + go + web tests
	cd engine && cargo test --workspace
	cd api && go test ./...
	cd web && npm test

lint: ## fmt/clippy, gofmt/vet, eslint/prettier/svelte-check
	cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings
	cd api && test -z "$$(gofmt -l .)" && go vet ./...
	cd web && npm run lint && npm run check

build: ## build the docker images
	$(COMPOSE) build

up: ## start the whole stack (paper mode) on 127.0.0.1
	@mkdir -p data
	$(COMPOSE) up -d --build

down: ## stop the stack (keeps volumes)
	$(COMPOSE) down

logs: ## follow logs
	$(COMPOSE) logs -f --tail=200

ps: ## list services
	$(COMPOSE) ps

import: ## download history: make import SYMBOL=BTCUSDT FROM=2024-01 TO=2024-03 (into ./data)
	@[ -n "$(FROM)" ] && [ -n "$(TO)" ] || { echo "usage: make import SYMBOL=BTCUSDT FROM=YYYY-MM TO=YYYY-MM" >&2; exit 2; }
	@mkdir -p data
	$(COMPOSE) run --rm --no-deps --user "$$(id -u):$$(id -g)" engine makerbook-import --symbol $(SYMBOL) --from $(FROM) --to $(TO) --data-dir /data

clean: ## stop the stack, drop its volumes and local build outputs (keeps ./data and .env)
	-$(COMPOSE) down -v --remove-orphans
	rm -rf engine/target web/build web/.svelte-kit api/bin

staging-env: ## create .env.staging like make env (api host port 8180)
	@$(MAKE) --no-print-directory env ENV_OUT=.env.staging \
	  ENV_EXTRA='-e "s|^MAKERBOOK_API_HOST_PORT=.*|MAKERBOOK_API_HOST_PORT=8180|"'

staging-up: ## start the staging stack (testnet live allowed) on localhost:3100
	@[ -f .env.staging ] || { echo "run make staging-env first" >&2; exit 1; }
	@mkdir -p data
	$(STAGING) up -d --build --wait

staging-down: ## stop the staging stack (keeps volumes)
	$(STAGING) down

staging-reset: ## stop the staging stack and drop its volumes
	$(STAGING) down -v --remove-orphans

smoke: ## 5-minute smoke test: make smoke [API=...] [ENV_FILE=...]
	python3 testing/tools/smoke.py --api $(API) --env-file $(ENV_FILE)

e2e: ## Playwright, chromium (E2E_BASE_URL, default http://localhost:3100)
	cd web && npm run e2e

prod-env: ## create .env.prod (REAL MONEY: mainnet opt-in vars; never exchange keys; api port 8280)
	@$(MAKE) --no-print-directory env ENV_OUT=.env.prod \
	  ENV_EXTRA='-e "s|^MAKERBOOK_API_HOST_PORT=.*|MAKERBOOK_API_HOST_PORT=8280|"'
	@deploy/prod-env.sh .env.prod

prod-up: ## start the PROD stack (MAINNET, REAL MONEY) on localhost:3200
	@[ -f .env.prod ] || { echo "run make prod-env first" >&2; exit 1; }
	@mkdir -p data
	$(PROD) up -d --build --wait

prod-down: ## stop the PROD stack (keeps volumes; open orders stay on Binance: kill switch first)
	$(PROD) down

prod-backup: ## pg_dump the PROD DB into backups/ (gitignored, keeps the newest 14)
	COMPOSE_PROJECT=makerbook-prod deploy/backup.sh

backup: ## pg_dump the staging DB into backups/ (gitignored, keeps the newest 14)
	deploy/backup.sh

restore-drill: ## restore the newest backup into a throwaway postgres, compare row counts, PASS/FAIL
	deploy/restore-drill.sh
