# Step 14 — Follow-ups: candle backfill (F6), live-feed metrics (F8), Grafana health row + alerts, clean engine shutdown (D-004)

## Goal
The dashboard chart shows history immediately (F6). The live testnet market feed reports ws lag and reconnects like the public feed (F8). Grafana has a "Health" row and provisioned alert rules for the signals that matter.

## Depends on
- Steps 00–13 merged: `cd engine && cargo test --workspace` · `cd api && go test ./...` (dev DB) · `cd web && npm run check`
- No contract, proto or schema change. If one is needed → Stop.

## Hard constraints for this step
- A QUICK test runs overnight on the staging stack (project makerbook-staging; ports 3100/8180/3101/9190). Never touch it: no `docker compose -p makerbook-staging …`, no `make staging-*`, no `make smoke`, no image builds tagged `:staging`, and never stop or restart its containers.
- Also never touch chronohook-db (host 5432) or llama-server (host 8080).
- Dev DB for Go tests: `make dev-db` (127.0.0.1:55432); `make dev-db-stop` at the end.
- For the throwaway Grafana check, use container name `mb14-grafana` on 127.0.0.1:3201 and remove it afterwards.

## Context
- **F6 engine:** when a StreamMarket stream starts for (symbol, interval), first send the last `MAKERBOOK_BACKFILL_CANDLES` closed candles (default 500, max 1000, 0 = off) as `MarketUpdate.candle` (closed=true), oldest first, then live updates.
  - Use the existing klines fetch that warmup uses: public market data, not a trading endpoint.
  - Fetch failure → log a warning and continue live-only; never fail the stream.
  - Document the env var in main.rs `--help` and in .env.example as a commented default.
- **F6 API** (grpcclient/market.go handle):
  - Store every closed candle (UpsertCandle is idempotent).
  - Publish a candle to the WS hub only if its open_time ≥ the last published open_time for that (symbol, interval). Backfill and replays are stored, not broadcast. This keeps the chart's `update()` from ever receiving an older bar.
- **F6 web:** in the dashboard chart, when a live `candle` frame's open_time is more than one interval past the chart's last bar (a gap), refetch `/api/candles` for the visible range and `setData`. Also refetch once about 3 s after mount if the first load returned 0 items, because a backfill may still be arriving.
- **F8 engine:** wire the testnet (live) MarketFeed's WS to the same `EngineMetrics` WsObserver as the public feed. Labels are bounded (stream names), as in step 11.
- **Grafana:**
  - Add a "Health" row at the top of deploy/grafana/dashboards/makerbook.json with stat panels:
    - halted
    - engine connected
    - bad events total (`makerbook_api_bad_events_total`)
    - event stream reconnects (1 h increase)
    - ws reconnects (1 h increase)
    - tick→order p99 (15 m)
  - Add Grafana file-provisioned alert rules in deploy/grafana/provisioning/alerting/rules.yml (Grafana 13 format; datasource uid from provisioning/datasources):
    1. halted == 1 for 1 m
    2. engine connected == 0 for 1 m
    3. increase(bad_events[10m]) > 0
    4. tick→order p99 > 0.5 s for 10 m
    5. ws lag p99 > 2 s for 5 m
  - No contact point with real addresses. Rules only; notifications are the user's later choice.
  - Mount that folder in deploy/docker-compose.yml only if the existing provisioning mount doesn't already cover it.
- **D-004 engine shutdown:** on SIGTERM the engine logs "shutdown signal received" but never exits: tonic's graceful shutdown waits for the open server-streaming RPCs (the API's StreamEvents/StreamMarket never end), so Docker SIGKILLs it after the grace period (exit 137, seen twice in staging).
  - Fix: on the shutdown signal, end every open server stream: complete them with an `UNAVAILABLE` "engine shutting down" status, or drop their senders. Then run `Engine::shutdown()` and serve returns.
  - Bound it: if anything still hangs after 5 s, exit anyway and log what was pending.
  - Test: integration test with an open StreamEvents and StreamMarket client; trigger shutdown → the server future completes within 2 s, and the client stream ends with UNAVAILABLE.
  - Live orders are still never cancelled on shutdown (F4).
- Web is TypeScript only (01 §7).

## Files
- engine/bin/engine/src/{runtime.rs, main.rs, config.rs if env is parsed there}, engine/bin/engine/tests/grpc.rs — modified
- api/internal/grpcclient/market.go + grpcclient_test.go — modified
- web/src/lib/components/CandleChart.svelte and/or web/src/routes/dashboard/+page.svelte, plus a unit test for the gap rule as a pure function in web/src/lib/ — modified/new
- deploy/grafana/dashboards/makerbook.json, deploy/grafana/provisioning/alerting/rules.yml (new), deploy/docker-compose.yml (only if needed), .env.example (commented line) — modified/new
- Out of scope: the soak/test tools and the staging override.

## Tasks
1. Engine backfill + test: a fake MarketData with N historical klines → the stream yields N closed candles oldest first, then live. A fetch error → live only.
2. Live-feed observer wiring + test: the observer is called for testnet feed lag.
3. API publish rule + tests: older or equal candles are stored but not published; newer ones are both.
4. Web gap refetch + unit test of the pure gap function.
5. Grafana row + alert rules, then a throwaway Grafana check:
   - `docker run -d --name mb14-grafana -p 127.0.0.1:3201:3000 -v $PWD/deploy/grafana/provisioning:/etc/grafana/provisioning:ro -v $PWD/deploy/grafana/dashboards:/var/lib/grafana/dashboards:ro -e GF_SECURITY_ADMIN_PASSWORD=<random> grafana/grafana:13.4.0`
   - Then the provisioning API lists 5 rules, the dashboard loads, and the Grafana log has no provisioning errors. Then `docker rm -f mb14-grafana`.
   - Prometheus won't be reachable from it; that's fine.
6. D-004 shutdown fix + test.
7. Full checks.

## Acceptance
```
cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
make dev-db && export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
cd api && test -z "$(gofmt -l .)" && go vet ./... && go test ./... && go test -race ./internal/grpcclient/...
make dev-db-stop
cd web && npm run lint && npm run check && npm test && npm run build
python3 -m json.tool deploy/grafana/dashboards/makerbook.json >/dev/null
# the step 11 dashboard-metric python check (in 11-observability-ml.md Acceptance) → prints nothing
docker compose -f deploy/docker-compose.yml -p makerbook --env-file .env.example config -q
find web -name '*.js' -o -name '*.mjs' -o -name '*.cjs' | grep -vE 'node_modules|\.svelte-kit|/build/'   # empty
```
Also: the 01 §9 safety greps on `git diff main` → all empty; the Grafana throwaway check above passes; `docker ps` shows the makerbook-staging containers still up and unchanged (same "Up …" age as before you started).
