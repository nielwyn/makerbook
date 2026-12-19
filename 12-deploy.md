# Step 12 — Deploy: Dockerfiles, docker-compose, env, Makefile

## Goal
`make up` brings up the whole stack locally (postgres, engine, api, web, prometheus, grafana) in paper mode, bound to 127.0.0.1, with healthchecks; `make` targets for dev, test, lint, codegen, data import.

## Depends on
- Steps 07, 08b, 09 merged (10a, 10b, 11 if present): `cd engine && cargo build --release -p makerbook-engine` · `cd api && go build ./...` · `cd web && npm run build`
- contracts/C8-env.md (all variables); deploy/prometheus.yml + deploy/grafana/** from step 11 if present (else create minimal ones here).
- docker with compose v2.

## Context
Notes from 09/11:
- From 10b: the API refuses to start without MAKERBOOK_KEY_ENCRYPTION_KEY (base64 that decodes to exactly 32 bytes). Put it in .env.example with a placeholder and a generation hint (`openssl rand -base64 32`), and pass it to the api service only. Engine SIGTERM waits until the API closes its streams, so stop the api first or use stop_grace_period.
- Metrics: engine MAKERBOOK_METRICS_LISTEN=0.0.0.0:9100, api MAKERBOOK_METRICS_LISTEN=0.0.0.0:9101 (deploy/prometheus.yml already scrapes engine:9100 and api:9101). Add MAKERBOOK_METRICS_LISTEN to .env.example. Metrics ports are never published to the host.
- Grafana: mount deploy/grafana/provisioning → /etc/grafana/provisioning and deploy/grafana/dashboards → /var/lib/grafana/dashboards (files from 11 exist).
- Engine image: default build without the `ml` feature. The ml build is optional: `--features makerbook-strategy/ml` downloads ONNX Runtime at build time.
- Web: TypeScript-only SPA (svelte.config.ts, adapter-static → web/build); the web Dockerfile serves web/build and proxies /api (+ WS upgrade) to the api service.
- jq is not installed; acceptance uses python3.
- Compose project name makerbook. All published ports bind 127.0.0.1 only: web 3000, api 8080 (debug), grafana 3001, prometheus 9090. postgres and engine not published.
- Services:
  - postgres: postgres:17, volume pgdata, healthcheck pg_isready, POSTGRES_USER/PASSWORD/DB from .env.
  - engine: build engine/Dockerfile (rust:1-bookworm builder → debian:bookworm-slim runtime with ca-certificates, non-root user), command `makerbook-engine` (no `--live`), env MAKERBOOK_ENGINE_LISTEN=0.0.0.0:50051, MAKERBOOK_LIVE_ENABLED=false, MAKERBOOK_METRICS_LISTEN=0.0.0.0:9100, MAKERBOOK_DATA_DIR=/data (volume ../data:/data, read-write so import can write), healthcheck: TCP connect 50051 (bash /dev/tcp or a tiny `makerbook-engine --healthcheck` flag only if step 07/11 has one; otherwise `nc -z`, installed in image).
  - api: build api/Dockerfile (golang:1-bookworm builder, CGO_ENABLED=0 → gcr.io/distroless/static-debian12:nonroot), env MAKERBOOK_DATABASE_URL=postgres://…@postgres:5432/makerbook?sslmode=disable, MAKERBOOK_ENGINE_ADDR=engine:50051, MAKERBOOK_API_LISTEN=0.0.0.0:8080, MAKERBOOK_METRICS_LISTEN=0.0.0.0:9101, MAKERBOOK_CORS_ORIGIN=http://localhost:3000, secrets from .env; depends_on postgres (healthy), engine (started); healthcheck via `makerbook-api` itself is impossible in distroless without a flag → add `--healthcheck` flag to cmd/api (GET http://127.0.0.1:8080/api/health, exit 0/1) — allowed modification listed below.
  - web: build web/Dockerfile (node:22 builder `npm ci && npm run build` → nginx:1-alpine serving /usr/share/nginx/html with deploy/nginx.conf: SPA fallback to index.html, proxy /api and /api/ws (Upgrade headers) to api:8080).
  - prometheus: prom/prometheus, ./deploy/prometheus.yml, scrape engine:9100, api:9101.
  - grafana: grafana/grafana, provisioning from ./deploy/grafana, admin password from .env, anonymous off.
- .env.example (committed; placeholders only): POSTGRES_PASSWORD=change-me, MAKERBOOK_JWT_SECRET=<generate: openssl rand -base64 48>, MAKERBOOK_KEY_ENCRYPTION_KEY=<generate: openssl rand -base64 32>, MAKERBOOK_BOOTSTRAP_EMAIL=admin@example.com, MAKERBOOK_BOOTSTRAP_PASSWORD=change-me, GRAFANA_ADMIN_PASSWORD=change-me, MAKERBOOK_FEE_MAKER_BPS=10, MAKERBOOK_FEE_TAKER_BPS=10, MAKERBOOK_LIVE_ENABLED=false. `make env` copies it to .env and fills generated secrets with openssl if .env doesn't exist.
- Images: no secrets baked in; .dockerignore per context (target/, node_modules/, .svelte-kit/, build/, data/, .env*).
- Live mode is not enabled by compose. Document in a comment how a human would opt in (add `--live` + MAKERBOOK_LIVE_ENABLED=true in a local override file) — do not create that override.

## Files
- engine/Dockerfile, engine/.dockerignore — new
- api/Dockerfile, api/.dockerignore — new
- api/cmd/api/main.go — modify — `--healthcheck` flag only
- web/Dockerfile, web/.dockerignore — new
- deploy/docker-compose.yml, deploy/nginx.conf — new
- deploy/prometheus.yml, deploy/grafana/** — new only if step 11 didn't create them
- .env.example — new
- Makefile — new — targets: help (default), env, dev-db, dev-db-stop, gen (protoc Go + sqlc), test (rust+go+web), lint, build, up, down, logs, ps, import (SYMBOL/FROM/TO → makerbook-import), clean
- README.md — modify — append a "Run" section (5 lines: make env, make up, open http://localhost:3000)

## Interfaces
Make targets exactly as listed; `make up` = `docker compose -f deploy/docker-compose.yml -p makerbook --env-file .env up -d --build`.

## Tasks
1. Dockerfiles + .dockerignore; build each image.
2. nginx.conf (SPA + /api proxy + ws upgrade).
3. docker-compose.yml with healthchecks and 127.0.0.1 bindings.
4. api --healthcheck flag + test.
5. .env.example + Makefile (env target generates secrets; never prints them).
6. Bring up, verify, tear down.

## Acceptance
```
docker compose -f deploy/docker-compose.yml -p makerbook --env-file .env.example config -q
make env && test -f .env && ! grep -q '<generate' .env                     # generated secrets replaced the placeholders
make up
sleep 60 && docker compose -f deploy/docker-compose.yml -p makerbook ps --format json | python3 -c "import sys,json;print(sorted({json.loads(l).get('Health','') for l in sys.stdin if l.strip()}))"   # only 'healthy' (and '' for services without healthchecks)
curl -fsS http://127.0.0.1:3000/api/health | python3 -c "import sys,json;sys.exit(0 if json.load(sys.stdin)['engine']['connected'] else 1)"
curl -fsS http://127.0.0.1:3000/ | grep -q '<html'
curl -fsS http://127.0.0.1:9090/-/ready
docker compose -f deploy/docker-compose.yml -p makerbook ps --format json | python3 -c "import sys,json;print(sorted({p.get('URL','') for l in sys.stdin if l.strip() for p in (json.loads(l).get('Publishers') or [])}))"    # only '127.0.0.1' (or '')
docker compose -f deploy/docker-compose.yml -p makerbook exec -T engine env | grep -E '^MAKERBOOK_LIVE_ENABLED=false$'
make down
git status --porcelain | grep -E '(^|/)\.env$'                                     # empty (.env not tracked)
```

## Out of scope
Cloud deploy, TLS, Kubernetes, CI pipelines, backups, image registry pushes, enabling live mode.
