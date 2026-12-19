# TEST-PLAN.agent.md — binding for test agents (human copy: TEST-PLAN.md)
Status: ENV + SMOKE approved by the user (2026-12-20). Playwright (@playwright/test, chromium only) is an approved web devDependency. QUICK/LONG need separate approval. Precedence: AGENTS.md > 01-conventions.md > this file.

## Rules
- Testnet only. Never set mainnet hosts. Live mode only in staging, via deploy/docker-compose.staging.yml. Never touch the default compose or the default config's MAKERBOOK_LIVE_ENABLED=false.
- Keys: the user enters them in the staging UI. Tools read MAKERBOOK_TESTNET_API_KEY/SECRET from the environment, never print them, and never write them to disk.
- Don't touch chronohook-db (host port 5432) or llama-server (host port 8080). Stop only what you start.
- Python stdlib only for tools. Any new dependency → Stop (exception: Playwright, if the user approved it).
- Every check prints PASS/FAIL plus evidence. A failure → write a defect to testing/results/defects.md (id, phase, repro, evidence) and Stop the phase. Never weaken a criterion.
- Results go to testing/results/<phase>/ (gitignored except summary.md).

## Env (ENV tier builds it once)
- Compose project `makerbook-staging`: `docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.staging.yml -p makerbook-staging --env-file .env.staging`
- Host ports, all on 127.0.0.1: web 3100, api 8180 (MAKERBOOK_API_HOST_PORT), grafana 3101, prometheus 9190. Its own volumes.
- The override sets only: the port remaps, engine `command: ["makerbook-engine","--live"]`, MAKERBOOK_LIVE_ENABLED=true, MAKERBOOK_CORS_ORIGIN=http://localhost:3100, and `name: makerbook-staging` volumes.
- `.env.staging` is generated like `make env` and gitignored (`.env.*` is already ignored). Make targets: `staging-env`, `staging-up`, `staging-down`, `staging-reset` (down -v).
- Tools in testing/tools/:
  - `recon.py --api http://localhost:3100/api --token-file F`:
    - Testnet: signed GET only, on host allow-list {testnet.binance.vision}: /api/v3/openOrders, /api/v3/allOrders, /api/v3/myTrades, symbol BTCUSDT, windowed 24 h.
    - DB: `docker compose ... exec -T postgres psql -At -F, -c` (read-only SELECT).
    - Diff: open set by client_order_id (status match); fills by (client_order_id, fill_id); Σqty and Σquote per order as Decimal strings (python decimal).
    - Exit 0 iff 0 diffs. Prints counts only.
  - `killswitch.py --trials N`, one trial:
    1. resume
    2. start a live DCA, limit_offset_bps "300", so orders rest
    3. wait for k≥1 open orders on testnet
    4. t0 = POST /api/halt
    5. t1 = response
    6. poll openOrders every 50 ms until empty → t2
    Record t1−t0 and t2−t0, then reset.
  - `chaos.sh <scenario>`, with scenarios:
    - engine-kill: `docker kill`, then start
    - api-restart
    - pg-restart
    - engine-netcut S: `docker network disconnect` from the external network for S seconds, then reconnect
    - api-engine-cut S: disconnect api from the internal network
    - Each logs ts and scenario to results.
  - `soak.sh --interval S` (QUICK 600, LONG 3600), each interval:
    - recon.py
    - `docker stats --no-stream` RSS of engine and api
    - Prometheus instant queries:
      - `histogram_quantile(0.99, rate(makerbook_tick_to_order_seconds_bucket[${S}s]))`
      - `histogram_quantile(0.99, rate(makerbook_ws_lag_seconds_bucket[${S}s]))`
      - `makerbook_api_bad_events_total`, `makerbook_api_engine_connected`, `makerbook_api_event_stream_reconnects_total`, `makerbook_ws_reconnects_total`, `makerbook_halted`
    - Count of ERROR log lines.
    - Appends one JSON line to <results dir>/soak.jsonl. It never stops the stack.
  - Browser:
    - If Playwright is approved: web/e2e/*.spec.ts, project chromium only (user decision); `npm run e2e` against :3100; all TypeScript.
    - Otherwise: testing/browser-checklist.md, run via Claude in Chrome with screenshots.

## Tiers
- ENV (once): build the environment above. Acceptance:
  - `make staging-up`: all services healthy; `curl -fsS localhost:3100/api/health` → engine.connected
  - `docker compose -p makerbook ps` unaffected
  - recon.py on an empty account → exit 0
  - every tool has `--help` and a dry-run self-test against local stubs (no network)
  - browser: Playwright chromium project only (`npx playwright install chromium`), if approved
- SMOKE (≤ 5 min; after every `make up`, deploy or merge; required before QUICK). `make smoke` runs testing/tools/smoke.py.
  - Paper only; no keys read. Target: `--api http://localhost:3000/api` (normal stack), or :3100 (staging).
  - Creates and deletes its own strategy `smoke-<ts>`. Never touches other strategies, except that halt is global: refuse to run (exit 2) if any non-smoke strategy is running, unless `--allow-halt`.
  - Output: one line per check plus the total time; exit 0 iff all pass.
- QUICK (about ½ day; run after any change, and always right before LONG). Runs in order and stops at the first FAIL. Output: testing/results/quick-<ts>/summary.md.
- LONG (about 1 week). Precondition: a SMOKE PASS, then a QUICK PASS, on the same git commit (record the hash). Output: testing/results/long-<ts>/.
- A LONG failure → fix, then a QUICK PASS, then rerun the failed LONG phase. An L3 failure restarts its 72 h clock.

## SMOKE
- S-01: GET /api/health → 200 and engine.connected=true, within 10 s.
- S-02: login with the bootstrap credentials from the env file (never printed); POST a paper DCA BTCUSDT 1m, quote "10", every_n_candles 1, offset "5"; start → running.
- S-03: poll /api/orders?strategy_id every 2 s for ≤ 70 s → ≥1 order; price and qty are JSON strings.
- S-04: POST /api/halt, timed: response < 1.0 s; canceled_orders ≥ 1; strategy state `stopped` within 2 s; start → 409.
- S-05: resume → halted=false; delete the smoke strategy → 204.
- S-06: Playwright chromium headless: /dashboard, /strategies and /orders load with 0 console errors. If Playwright is not installed → SKIP (counts as pass, printed as SKIP).
- S-07: `docker compose logs --since <start>` for api and engine: token count 0; level=ERROR count 0.
- S-08: the 01 §9 safety greps → empty.
- Exit: 0 all pass; 1 any FAIL; 2 refused (running non-smoke strategies).
- Files: testing/tools/smoke.py (stdlib only), Makefile target `smoke` (`API=` override). Both are built in the ENV tier.

## QUICK
- Q-01 gate:
  ```
  make dev-db && export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
  make lint && make test ; make dev-db-stop
  ```
  Then the 01 §9 safety greps → empty.
- Q-02: `cd engine && cargo test -p makerbook-market --test testnet -- --ignored`, keys in env. The output must show the order id, not the skip path.
- Q-03: `make staging-up`, health → engine.connected; `docker compose -p makerbook ps` unchanged.
- Q-04: scripted against the API: login, logout, wrong password → 401, and create/edit/delete for dca, ema_cross_rsi and ml-invalid. Every invalid input → 400 with no row written; grep the API logs for the token → 0.
- Q-05, Q-06 and Q-07 run in parallel:
  - Q-05: paper DCA and paper EMA, 30 min. Balance identity (Decimal): initial − Σbuy quote + Σsell quote − fees = current quote.
  - Q-06: the same backtest twice → sha256(metrics JSON) equal.
  - Q-07: live DCA, quote "10", offset "5", 1m. Wait ≥1 fill, timeout 1 h; on timeout use offset "0" once. Then recon.py → 0 diffs.
- Q-08: `killswitch.py --trials 5` → all t1−t0 < 1.0 s and t2−t0 < 2.0 s. Start while halted → 409; resume → engine_status halted=false.
- Q-09: `chaos.sh engine-kill`, then `chaos.sh api-restart`. Each time: recon.py → 0 diffs within 120 s, and the duplicate-fill SQL → no rows.
- Q-10: `npm run e2e` (chromium), or the checklist. Every page, halt dialog keyboard-only (Tab, Enter, Esc), banner, chart, load more. 0 console errors.
- Q-11: soak.sh with interval 600 s for 2 h. Every line: recon_diffs=0, bad_events=0, and ERROR lines = 0 outside Q-09.

## LONG
### L1 full functional
- L-01: `killswitch.py --trials 20` → 20/20 pass (same thresholds).
- L-02: an expired JWT (sign with exp in the past, using the staging secret read from .env.staging and never printed) → 401; a token reused after logout → behaviour as C7 defines.
- L-03: cancel a running backtest → canceled; while a backtest runs, the live DCA's recon stays at 0 diffs.
- L-04: credentials add, list and delete; the list never contains key material.
- L-05: insert 5 orders, 5 fills and 5 backtests with the same ms via SQL into staging; page with limit 2 → each exactly once.
- L-06: paper EMA plus DCA, 1 h. tick_to_order p99 → results/long/baseline.json.

### L2 chaos C-01..C-08
- Setup: live DCA has ≥1 resting order (offset "300").
- Run chaos.sh, then poll recon.py every 10 s.
- PASS = 0 diffs within 120 s after recovery, and duplicate fills = 0: `SELECT client_order_id, fill_id, count(*) FROM fills GROUP BY 1,2 HAVING count(*)>1` → no rows.
- C-06:
  - halt while the engine is down → the response and the UI show no false success
  - after recovery, `makerbook_halted`=1 or the failure is reported
- C-07: remove MAKERBOOK_KEY_ENCRYPTION_KEY → api exits non-zero with a config error; restore.
- C-08: the Playwright tab stays open through C-01..C-05 → it reconnects and the state matches the API.

### L3 soak 72 h
- Start: live DCA (quote "10", offset "5"), paper EMA, `soak.sh --interval 3600` via a host loop with run_in_background.
- Schedule (hours since start):
  - h8 engine-kill, h16 api-restart, h24 engine-netcut 120
  - h32 pg-restart, h40 engine-kill, h48 api-restart
  - h56 api-engine-cut 120, h64 engine-kill, h68 api-restart
- h72: `killswitch.py --trials 1`, then stop.
- PASS:
  - every line has recon_diffs=0 and bad_events=0
  - RSS(h72)/RSS(h6) < 1.20 for engine and api
  - tick_to_order p99 ≤ 2× the L-06 baseline
  - ws_lag p99 < 2 s outside the netcut windows
  - every ERROR line is within 5 min after a scheduled disruption
- Testnet reset or host sleep → restart L3 and log the reason.

### L4 security/ops
- Feed key and secret via env (never echo them). Over every collected log from QUICK and LONG, `grep -rE "$KEY|$SECRET|eyJ[A-Za-z0-9_-]{20,}"` → no hits.
- Publishers only 127.0.0.1; `docker inspect` User ≠ root for engine/api/web; Grafana anonymous → 401.
- `pg_dump`, then restore into the fresh project `makerbook-restore`, then recon.py against it → 0 diffs.
- Migrations: never run goose down on the staging DB. Use a copy: dump → restore into a scratch DB → `goose down` one step → `goose up` → `pg_dump --schema-only` diff empty. The down migration drops the tables, so only the schema round trip is tested.

### L5 report
testing/results/long-<ts>/summary.md: per ID PASS/FAIL with evidence links, defects, the QUICK commit hash, and a go/no-go against TEST-PLAN.md §6. Commit only testing/ (results/* only summary.md), if the user allows.

## Stop
Any safety rule at risk · a mainnet host appears anywhere · an unlisted dependency is needed · a criterion fails (log the defect, then Stop that phase) · keys are missing for a phase that needs them.
