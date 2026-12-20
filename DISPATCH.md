# DISPATCH.md — for the dispatcher only (step agents don't read this)

Order: 02 → A(03‖04) → 06 → 05 → 07 → D(08a‖10a) → 08b → C(09‖11) → 10b → 12. (08 = 08a+08b, 10 = 10a+10b; split to keep each agent's context small. 05 reuses 06's RiskManager/OrderState.)
Parallel groups: each agent in its own git worktree (`git worktree add ../mb-NN -b step-NN`), merged in listed order:
- A: 03, 04 — conflict: engine/Cargo.toml members/deps → merge 03 first
- D: 08a (Go only), 10a (Rust only) — no shared files; merge either order
- C: 09 (web), 11 (engine bin + api metrics) — no shared files; 10b runs after C (touches api/internal/grpcclient, web)

Per step:
1. Write the step file if missing (template below), commit it.
2. Dispatch one fresh agent (prompt below).
3. Re-run every acceptance command yourself; don't trust the report.
4. Commit/merge `step NN: <title>`, tick README, push, dispatch next.

Repo: SHA-256 object format (remote github.com:nielwyn/makerbook requires it). Clone/worktree normally.

Dispatch prompt:
```
You are executing makerbook step NN in <repo or worktree path>.
Read, in order: AGENTS.md, 00-overview.md, 01-conventions.md, the contract files named in the step's Depends on, then NN-<step>.md. Follow AGENTS.md exactly.
Commits: <allowed | not allowed>. Finish with the AGENTS.md report.
<environment notes: toolchains, docker, ports>
```

Step file template (terse; agents are the only readers):
```
# Step NN — title
## Goal
## Depends on   (step artifacts + check command; contract files)
## Context      (only what this step needs that isn't in contracts/01)
## Files        (path — new|modify — purpose; deps)
## Interfaces   (exact signatures)
## Tasks        (ordered; each with its tests)
## Acceptance   (commands + observable behaviour)
## Out of scope
```

Dispatcher gotchas: the remote uses SHA-256 objects · jq is not installed (use python3) · prepend ~/go/bin to PATH · parallel agents need separate ports and DB containers · host port 5432 is held by an unrelated chronohook-db container and 8080 may be held by the user's llama-server (never stop either) · the frontend is TypeScript only.

Follow-up status (2026-12-19, user approved the F1 and F3 contract changes): F1, F3, F4 and F9 done in step 13 (merged). F2 declined (per-order cancel meets the 1 s budget). F10 done by the dispatcher (images pinned, Grafana refuses an empty password, README says localhost). F5–F8 open.
Remaining user action: testnet keys → run the `#[ignore]` testnet tests, then the 48 h soak (procedure in the step 10b report: live DCA, 6-hourly DB vs exchange diff, ≥3 restarts each, kill switch < 1 s).

Open follow-ups:
- F1 (10a): after engine restart, reconciled live orders have no strategy owner → their events aren't emitted. Fix options: (a) contract change — add `repeated string owned_client_order_ids` to StartStrategyRequest (API sends DB open orders of that strategy); (b) derive owner by encoding a strategy prefix in ClientOrderId::new_random (domain change). Recommend (a).
- F2 (10a): Exchange trait has no bulk cancel; halt uses concurrent per-order DELETE. Optional contract add: cancel_open_orders(symbol).
- F3 (08a): before_ms cursor is strict; rows sharing the boundary ms can be skipped across pages. Fix = compound cursor (C7 change).
- F4 (10a): user-stream task + live executors not shut down on engine drop; --help lacks testnet env vars.
- F5 (09): npm audit flags SvelteKit 2 / cookie (1 high, 2 low); fixes need Kit 3. Static SPA, mostly server-side advisories. Revisit when moving to Kit 3.
- F6 (09): dashboard chart starts empty — GET /api/candles only returns DB-stored candles; nothing backfills history. Needs an API/engine backfill (e.g. API persists `candle` events, or fetches klines on first subscribe).
- F7 (09): no real-browser click-through yet (modal focus trap, banner, chart render); smoke was API-level via Node through the Vite proxy.
- F8 (11): the testnet (live) market feed isn't wired to WsObserver (no lag or reconnect metrics for live). ml/train.py has never been run (no numpy, sklearn or skl2onnx here). There is no Rust↔Python feature-parity test. MlStrategy can stack buys while a passive buy is still open; only max_open_orders limits it.
- F9 (10b): rotating the encryption key leaves old credential rows unreadable; there's no re-encryption tool. testengine.Fake lacks SetExchangeCredentials.
- F10 (12): compose secrets use ${VAR:-}, so an empty GRAFANA_ADMIN_PASSWORD falls back to Grafana's default admin login (Grafana is bound to 127.0.0.1, and `make env` always fills the password). CORS/WS origin is http://localhost:3000, so opening the UI at 127.0.0.1:3000 likely fails the WS origin check. prom/prometheus and grafana/grafana use :latest; pin them. The API host port is now MAKERBOOK_API_HOST_PORT (default 8080).
- F11 (13): no index on fills (ts, id), so cursor pages slow down as fills grow; needs a new migration (schema change, needs approval). On SIGTERM, paper strategies cancel their open orders (they die with the process) while live orders stay open. After a restart, each live strategy start re-reconciles the symbol (one extra round of exchange calls).
- D-001 (testing, FIXED): HALT button stayed disabled after signing in until the page was reloaded. KillSwitch.svelte `$derived(token() !== null && status !== null)` reads non-reactive localStorage. Fix: keep the token in reactive state. Evidence: e2e "HALT is enabled right after signing in (no reload)" fails.
- D-002 (testing, FIXED): nginx's default access log recorded `/api/ws?token=<JWT>`, so session tokens leaked into the web container logs. Fixed with a no-query log_format; smoke S-07 now scans every service. Before the fix S-07 failed with 18 token hits; after it passed with 0.
- Staging and normal stack share image tags (makerbook-*:local); building one replaces the other's images.
  D-001 fix: api.ts onTokenChange listeners plus reactive state/auth.svelte.ts; KillSwitch reads auth.loggedIn. Before: e2e 1 failed / 9 passed on the old UI; after: 10/10, smoke 8/8.
- D-004 (testing, FIXED in step 14, VERIFIED on staging 2026-12-20): engine ignored SIGTERM while API streams were open; Docker SIGKILLed it after 30 s (exit 137 twice). Now: docker stop with the API's event stream open → exit 0 in 0.15 s.
- QUICK run 2026-12-19/20 (testing/results/quick-20261219T181438Z, commit 43d462b): Q-01..04, 06..10 PASS; Q-05, Q-11 FAIL → D-005, D-007 below. Soak 39/39 samples: RSS engine 20.7→25.6 MB, api 27.1→30.9 MB (flat-ish), tick→order p99 ≤ 0.50 s, 15 live fills, 0 secret hits, 0 mainnet trading hosts.
- D-005 (testing, FIXED b5993c9): an order left resting by an engine restart (Q-09 engine-kill) was owned by no one: the API marks strategies stopped on restart (C4 §4 warns only), and halt cancelled only executor-tracked orders, so the q09 halt cancelled 0 and the order filled on testnet 4.5 h later, unrecorded (recon 3 diffs from 00:09Z = soak bad samples 28–37). Fix: halt also lists testnet open orders (BTCUSDT + every live symbol) and cancels untracked `mb`-prefixed ids, emitting order_update. Verified: Q-09 rerun → "halt sweep: canceled untracked live order", canceled=1, recon 0. The missed fill was recovered via F1 (restart q09-rest → owned id adopted → recon 0 diffs, 17/17 fills). Halt latency now includes one testnet round trip (smoke S-04: 476 ms, was 8–50 ms; limit 1 s).
  Option B (C4 §4, approved 2026-12-20, FIXED 69e7271): engine watches the BTCUSDT live executor from credential push (no strategy needed) and forwards unowned `mb` order/fill events; API files fills under the order's strategy; live start claims open + unsettled orders; claimed fills with ts <= restored position.updated_ms are not re-applied. Verified on testnet: live DCA order rested through engine-kill (strategy stopped), filled 3.8 min later → DB fill under its strategy, recon 18/18, 0 diffs.
- D-006 (testing, FIXED c7ee670): first live start after an engine restart takes ~5 s (venue + user stream + 24 h reconcile); the API's 5 s deadline cancelled it (503). StartStrategy now has a 30 s deadline (measured 5.37 s → 200).
- D-007 (testing, FIXED c7ee670): a StartStrategy cancelled mid-launch left the strategy `starting` in the engine forever (start and stop both 409 until engine restart). Guard marks it `error` with a message; test start_canceled_mid_launch_becomes_error_and_can_start_again.
- Q-05 (test bug, FIXED b5993c9): "paper DCA: no fill in 30 min" was correct behaviour — limit 46662.93, window low 46686.28 (paper fills need a trade strictly through the limit). Q-05 now fails only if the market traded through an unfilled limit. quick.py strategy names now carry a run suffix (rerun hit "name already exists").
- F6 candle backfill VERIFIED on staging 2026-12-20: after the 03:30Z restart, /api/candles 10 h = 599 closed 1m candles, 0 gaps across restarts; dashboard shows 499 candles (~2 h 15 min), 0 console errors.
