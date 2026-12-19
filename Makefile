# makerbook Makefile (step 12). `make` = help.
SHELL := /bin/bash
.DEFAULT_GOAL := help

COMPOSE := docker compose -f deploy/docker-compose.yml -p makerbook --env-file .env
DEV_DB  := makerbook-pg

SYMBOL ?= BTCUSDT
FROM   ?=
TO     ?=

.PHONY: help env dev-db dev-db-stop gen test lint build up down logs ps import clean

help: ## list targets
	@grep -hE '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*## "}{printf "  %-12s %s\n",$$1,$$2}'

env: ## create .env from .env.example with generated secrets (never printed)
	@if [ -f .env ]; then echo ".env exists; leaving it unchanged"; exit 0; fi; \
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
	    .env.example > .env; \
	echo "wrote .env with generated secrets (see the file for the bootstrap and grafana passwords)"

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
