# TEST-PLAN.agent.md — binding for test agents (human copy: TEST-PLAN.md)
Status: DRAFT — do not execute until the user approves TEST-PLAN.md. Precedence: AGENTS.md > 01-conventions.md > this file.

## Rules
- Testnet only. Never set mainnet hosts. Live mode only in staging, via deploy/docker-compose.staging.yml. Never touch the default compose or the default config's MAKERBOOK_LIVE_ENABLED=false.
- Keys: the user enters them in the staging UI. Tools read MAKERBOOK_TESTNET_API_KEY/SECRET from the environment, never print them, and never write them to disk.
- Don't touch chronohook-db (host port 5432) or llama-server (host port 8080). Stop only what you start.
- Python stdlib only for tools. Any new dependency → Stop (exception: Playwright, if the user approved it).
- Every check prints PASS/FAIL plus evidence. A failure → write a defect to testing/results/defects.md (id, phase, repro, evidence) and Stop the phase. Never weaken a criterion.
- Results go to testing/results/<phase>/ (gitignored except summary.md).

## Env (T1 builds it)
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
  - `soak.sh`, hourly:
    - recon.py
    - `docker stats --no-stream` RSS of engine and api
    - Prometheus instant queries:
      - `histogram_quantile(0.99, rate(makerbook_tick_to_order_seconds_bucket[1h]))`
      - `histogram_quantile(0.99, rate(makerbook_ws_lag_seconds_bucket[1h]))`
      - `makerbook_api_bad_events_total`, `makerbook_api_engine_connected`, `makerbook_api_event_stream_reconnects_total`, `makerbook_ws_reconnects_total`, `makerbook_halted`
    - Count of ERROR log lines.
    - Appends one JSON line to testing/results/T4/soak.jsonl. It never stops the stack.
  - Browser:
    - If Playwright is approved: web/e2e/*.spec.ts, `npm run e2e` against :3100.
    - Otherwise: testing/browser-checklist.md, run via Claude in Chrome with screenshots.

## Phases
### T0 gate (main after step 13 is merged)
```
make dev-db && export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
make lint && make test ; make dev-db-stop
# 01 §9 safety greps → empty
cd engine && cargo test -p makerbook-market --test testnet -- --ignored   # needs keys in env; must actually run, not hit the skip path (check output for the order id)
```
### T1 env — build the files above; `make staging-up`. Acceptance:
- all services healthy
- `curl -fsS localhost:3100/api/health` → engine.connected
- `docker compose -p makerbook ps` unaffected
- recon.py on an empty account → exit 0
- each tool has `--help` and a dry-run self-test against local stubs (no network)

### T2 functional (IDs from TEST-PLAN.md §4; each writes results/T2/<id>.md)
- F-01..F-05, F-08, F-09, F-11: paper/API-level checks, scripted.
- F-04: identical metrics JSON (sha256) over 2 runs.
- F-11: insert 5 rows with the same ms via SQL into staging, page with limit 2.
- F-06: live DCA, quote_amount "10", limit_offset_bps "5", 1m. Wait ≥1 fill (timeout 2 h, else record "no fill: testnet liquidity" and use limit_offset_bps "0" once). Then recon.py → 0 diffs.
- F-07: `killswitch.py --trials 20` → all t1−t0 < 1.0 s and t2−t0 < 2.0 s.
- F-10: browser suite. No console errors. Halt dialog keyboard-only (Tab, Enter, Esc).
- F-12: paper EMA plus DCA for 1 h; record the tick_to_order p99 baseline in results/T2/baseline.json.

### T3 chaos — per C-01..C-08:
- Live DCA has ≥1 resting order (limit_offset_bps "300").
- Run chaos.sh, then poll recon.py every 10 s.
- PASS = 0 diffs within 120 s after recovery, and duplicate fills = 0, checked with SQL: `SELECT client_order_id, fill_id, count(*) FROM fills GROUP BY 1,2 HAVING count(*)>1` → no rows.
- C-06:
  - UI/API halt while the engine is down → no false success, judged by the response body and the UI text.
  - After recovery, `makerbook_halted` = 1, or the failure is reported.
- C-07: remove MAKERBOOK_KEY_ENCRYPTION_KEY → api exits non-zero with a config error; restore.

### T4 soak (72 h)
- Start: live DCA (quote "10", offset "5"), paper EMA-cross, soak.sh via a host loop (`while sleep 3600`), run with run_in_background.
- Disruption schedule (hours since start):
  - h8 engine-kill, h16 api-restart, h24 engine-netcut 120
  - h32 pg-restart, h40 engine-kill, h48 api-restart
  - h56 api-engine-cut 120, h64 engine-kill, h68 api-restart
- h72: killswitch.py --trials 1, then stop.
- PASS:
  - every soak.jsonl line has recon_diffs=0 and bad_events=0
  - RSS(h72)/RSS(h6) < 1.20 for engine and api
  - tick_to_order p99 ≤ 2× baseline
  - ws_lag p99 < 2 s outside the netcut windows
  - every ERROR line is within 5 min after a scheduled disruption
- If the testnet resets or the host sleeps → restart T4 and log the reason.

### T5 security/ops
- `grep -rE "$KEY|$SECRET|eyJ[A-Za-z0-9_-]{20,}"` over all collected logs → no hits; feed key and secret via env, never echo them.
- Publishers only 127.0.0.1; `docker inspect` User ≠ root for engine/api/web.
- Grafana anonymous → 401.
- `pg_dump`, then restore into a fresh project `makerbook-restore`, then recon.py against it → 0 diffs.
- Migrations: never run goose down on the staging DB. Use a copy: dump → restore into a scratch DB → `goose down` one step → `goose up` → schema matches again (`pg_dump --schema-only` diff empty). The down migration drops the tables, so row counts are NOT expected to survive; only the schema round trip is tested.

### T6 report — testing/results/summary.md: per ID PASS/FAIL with evidence links, defects, and a go/no-go against TEST-PLAN.md §5. Commit only testing/ (not results/* except summary.md) if the user allows.

## Stop
Any safety rule at risk · a mainnet host appears anywhere · an unlisted dependency is needed · a criterion fails (log the defect, then Stop that phase) · keys are missing for a phase that needs them.
