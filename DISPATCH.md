# DISPATCH.md — single source of truth for the dispatcher (step agents don't read this)
Read this first after any context loss. Everything durable lives here or is linked from §MAP. Update it whenever state changes (dated, terse).


## STATE (2026-12-20)
- Steps 00–14 done + merged (README table). Post-14 fixes on main: halt sweep (b5993c9), start-cancel guard + 30 s start deadline (c7ee670), option B untracked-order recording (69e7271), ntfy alerts (5e7b6b4).
- Verified on staging: smoke 8/8, e2e 10/10, D-004 clean SIGTERM (exit 0, 0.15 s), F6 backfill (599 candles/10 h, 0 gaps), option B on real testnet (orphan fill recorded, recon 18/18, 0 diffs), 5 ntfy test alerts received.
- Live = Binance spot TESTNET only, staging only. No mainnet path exists (host allow-list). Real money: NOT approved; needs S2 edge + S3 fixes + explicit user approval (first run ≤ $40, trade-only key, IP whitelist, sub-account).
- Verdict of 2026-12-20 review: plumbing sound/safe; profitability unproven (EMA×RSI 1m likely negative after fees; DCA never sells).

## PLAN
- S1 safety fixes — DONE 2026-12-20 (62a0db8..477ae9e, subagent). (1) New Grafana alerts (rules.yml, ntfy-phone): "Strategies stopped" (max_over_time(strategies_running[1h]) − now > 0, for 2m), "Engine restarted while strategies were running" (resets(makerbook_event_seq[15m]) > 0 and strategies ran in last 1h), "Market data stale" (time() − new engine gauge makerbook_market_last_event_timestamp_seconds{feed=public|testnet/<sym>} > 180 s while strategies run); all 8 alerts reworded: summary = what happened, description = what to do. (2) make backup (deploy/backup.sh → backups/makerbook-staging-<UTC>.dump, gitignored, 600, keep 14) + make restore-drill (deploy/restore-drill.sh, throwaway postgres:17 --network none, row counts vs live + goose version): first run 2026-12-20T11:48Z 248K, 13 tables equal, PASS. Offline .env copy procedure in RUNBOOK §5. (3) json-file log rotation 5×10 MB on all services (base compose); Prometheus named volume makerbook-staging_prometheus-data (old anonymous volume ed1d5c36… copied in, left orphaned, 4.7 MB, safe to delete). (4) halt re-send after restart was already done in fix/exec-safety. (5) RUNBOOK.md (root, linked README). Staging redeployed from main 11:50Z: all 6 healthy; real alerts fired on redeploy (3 leftover QUICK q11-* strategies stopped by restart → Strategies stopped + Engine restarted, delivered); smoke 8/8 PASS (halt canceled 2 leftover orders), e2e 10/10; receiver test sent for the 3 new alerts (status success). No strategies running on staging now.
- S2 profit study — DONE 2026-12-20 (907cd37, docs/review/2026-12-21-backtest.md; runner testing/analysis/harness (own cargo workspace, reads engine crates) + backtest_study.py; data in gitignored data/, 83 months 1m BTCUSDT). VERDICT: nothing beats buy-and-hold after fees out-of-sample (B&H 2024-01..2026-11 +40.8%). EMA×RSI 462 settings 1h/4h/1d: best in-sample (1d 12/26, +662.9%) → −32.9% OOS; top-3 per interval avg +9.8% OOS; RSI never helped; 1m −35..−83% (Q1 2024). Only 1h 50/200 and 4h 12/100 ≈ B&H return with lower drawdown (31–41% vs 53%) — candidate for a drawdown-reduction idea, not profit. DCA: offsets freeze on unexpired orders (B1); 0 bps ~70% post-only rejects. Results distorted by B1 (no order expiry) and few trades (5–16 in 4 y). Recommendation: don't build real-money path for these strategies; no paper trading as-is.
- 2026-12-21 late morning: merged+deployed to prod: fix/trendvol-min-notional (engine; auto-resume re-verified 6/6 in 10 s), fix/lab-live-data-flicker, ui/plain-language (plain labels, skeletons, lazy charts; screenshots scratchpad/ui), fix/ui-real-cap (API reads MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE, /api/health mainnet_cap_quote=20, C7 noted; API create check uses cap). All 6 strategies running.
- 2026-12-22 18:30 +07: feat/trendvol-options deployed (engine+api+web restart; optional trend_margin hysteresis + sma_periods ensemble; golden test = old rule bit-for-bit; C2 doc updated, approved by owner "yes do all that"). ui/simple-dashboard deployed (real-money card from /api/lab/summary). Lab paper strategies added (1000 USDT, BTCUSDT 1d): lab-tv-50d-calm {target_vol 0.25, vol_lookback 90}, lab-tv-50d-margin {trend_margin 0.02}, lab-tv-mix-50-100-200 {sma_periods [50,100,200]}. Lab BTC/ETH B&H lines distinct colours. 9 strategies running.
- 2026-12-22 12:18 +07: fix/lab-bh-prices deployed (engine+api+web restart, user approved). API keeps 1m candles for every active-strategy symbol (+engine backfill via x-backfill-from-ms, max 30 d); B&H start = 1m candle covering created_at, now = freshest 1m close/live mid (≤60 s) used for equity AND B&H; B&H after 0.1% buy fee; bh_approx "≈". Verified vs Binance: all 6 rows exact (BTC −1.56/−1.41 %, ETH −1.96 %). All 6 strategies resumed.
- 2026-12-21 19:00 +07: QUICK #3 DONE. Q-03/04/06-10 PASS; Q-05 PASS (runner used pre-fix fee formula); Q-11 soak 140/140, 0 errors/halts, p99 0.98 s; 31 samples with recon diffs = recon-tool artefact (allOrders filters by order creation time, myTrades by trade time → fills of orders created >24 h earlier unmapped). Fixed in fix/recon-diffs (GET /api/v3/order fallback, soak saves recon-<ts>.txt). Live recon after fix: 107/107 fills, 0 diffs. Staging stopped (make staging-down). Also deployed today: ui/remove-lazy-load, ui/remove-skeletons, fix/web-nav-requests (LabChart teardown threw → next page never loaded).
- 2026-12-21 ~09:30 +07: LAB LIVE on prod (feat/lab merged; web+api deployed with --no-deps, engine untouched). Paper strategies running: lab-tv-20d, lab-tv-50d-twin, lab-tv-100d, lab-tv-200d (BTCUSDT) + lab-tv-50d-eth (ETHUSDT), 1000 paper USDT each, start 2026-12-21. GET /api/lab/summary OK (live: 0% vs B&H −0.69% since start). Follow-up: /api/lab/summary not in contracts/C7 (needs contract note); /lab layout not yet viewed in browser. trend_vol literature review docs/research/trendvol-review.md (keep; min-notional band fix on branch fix/trendvol-min-notional; hysteresis/ensemble/lower vol target = lab candidates).
- 2026-12-21: USER APPROVED paper LAB (keep Grafana as hidden alert engine; FE is the one place to look). Agent on branch feat/lab: /lab page (all strategies vs B&H, equity chart, live-vs-twin, health strip) + testing/tools/lab_setup.py (paper lab-tv-20d/50d-twin/100d/200d BTC, 50d ETH if supported). Dispatcher creates lab strategies on prod after merge. Other open suggestions (not yet approved): external heartbeat (healthchecks.io, owner creates account), prod hourly recon vs Binance + alert, daily auto backup + off-laptop copy, monthly docker prune (15 GB build cache), daily 07:05 ntfy briefing + USDT depeg alert.
- 2026-12-21 ~08:20 +07: MERGED trendvol-catchup (b9bd547), auto-resume (fix/auto-resume), resume-and-wake (df9799e); deployed to PROD. REAL TESTS on prod PASS: docker restart engine → "auto-resumed strategy after engine restart" in ~10 s, catch-up no order; docker pause engine 3 min on a 1m paper trend_vol → "missed closes (feed gap, e.g. host suspend)" missed=3, latest decided once; test strategy deleted. Host facts: owner only uses systemctl suspend or poweroff (no hibernate); docker enabled at boot, prod containers unless-stopped. Live strategy running, 0 live orders.
- 2026-12-21: USER APPROVED trend_vol "catch up on start" (apply latest missed daily close at startup, idempotent, normal risk path). Branch feat/trendvol-catchup. Owner can't be around at 07:00 daily: plan = leave prod up (restart unless-stopped, docker at boot), stop staging after QUICK #3; free 24/7 option = Oracle Always Free (Singapore/Tokyo, reserved IP; not US — Binance blocks US IPs). 07:00 2026-12-21 decision: BTC 46,443 < SMA50d 59,672 → hold USDT, no order (correct).
- PROD LIVE 2026-12-20 21:47 +07: strategy "trend vol 1d" (id 4b4cd2a4-f120-434a-a1c8-a6cbedf93f6d) trend_vol 1d BTCUSDT LIVE MAINNET, 20 USDT; cap lowered to 20 via .env.prod MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE=20 (user has only $20). Key verified (spot only, IP-restricted). BTC 46.2k < SMA50d 60.3k → expected to hold USDT until trend turns. Risk limits still defaults (dd 20%, order 100, pos 1000, daily 50) — user asked to set 50/20/20/5. Watcher script scratchpad/watch_prod.sh (bg) wakes dispatcher on orders/fills/halt/disconnect/warnings/daily close. UI label fixes for mainnet pushed.
- USER APPROVED REAL MONEY 2026-12-20 ("yes, approve real money with $25 cap"): mainnet allowed ONLY for trend_vol on BTCUSDT, hard cap $25 total at risk (compiled-in), key must have withdrawals disabled (engine checks at startup and refuses otherwise), separate prod stack (makerbook-prod), keys entered via UI only (never in files/chat), double opt-in MAKERBOOK_ALLOW_MAINNET=1. Staging/testnet unchanged. feat/mainnet MERGED (verified: 379 Rust, Go+DB, no withdraw/transfer code, mainnet trading hosts only in market/binance/venue.rs; cap enforced pre-submit in runtime.rs on every live buy). Prod stack makerbook-prod: web 3200, api 8280, grafana 3201, prometheus 9290; make prod-env / prod-up / prod-down / prod-backup; RUNBOOK §9. NOT started — owner starts it and enters the key in the UI. Anything beyond this scope (more money, other strategies/symbols) needs a new approval.
- 2026-12-20 ~19:00 +07: MERGED feat/trendvol (7860753) + fix/reopen-writeoff (23e7f70); main 23e7f70 verified (Go+DB, 360 Rust, web check, 103 web tests). Staging redeployed (migration 2). PAPER trend_vol running on staging: id acd08157-5e86-4c7c-ac1c-b74666ddba15, name trend-vol-paper, 1d BTCUSDT, sma 50, tv 0.4, vlb 30, band 0.10, 1000 USDT paper, DD limit 50% — the multi-week paper trial (compare vs B&H from 2026-12-20). QUICK #3 RUNNING (task bihdbp9v5, results dir in scratchpad quick_dir3) until 2026-12-21T19:00 +07.
- QUICK #2 ENDED 2026-12-20: Q-03..Q-10 all PASS; Q-11 soak 24/128 samples (~4 h) all clean, runner killed by host low-memory reaper (not a failure); not restarted — build superseded. Re-soak after deploying fixes. Staging free now.
- fix/exec-safety MERGED 5afd6d1 (verified: 342 Rust tests, Go incl. DB store tests vs dev-db, clippy, safety grep). New config: max_tob_age_ms (30 s), order_ttl_candles (5). API re-sends Halt on engine reconnect (LatestHaltEvent query). USER APPROVED 2026-12-20 (branch fix/reopen-writeoff): C1/C4 allow rejected/expired → new/partially_filled/filled when a written-off order reappears (now the row stays rejected; fills/position correct). Follow-ups: user-stream reconnect signs with time.current().unwrap_or(0); public REST not rate-gated; paper rules never refreshed; refresh_live_rules untested.
- USER APPROVED A+B+C 2026-12-20 ("approve all"): (A) new strategy kind for trend×vol-target (proto enum value, NEW migration extending strategies/backtest_runs kind CHECK, C1/C2 entries); (B) C2 fee accounting amendment; (C) proto StartStrategyRequest day_start_equity/peak_equity + API computes from DB. Additive only. Agent on branch feat/trendvol-contracts.
- fix/risk-accounting MERGED aca8b0e (verified: 314 Rust tests, clippy, go test, safety grep, no protected files). Behaviour change: breach → stays Running, buys canceled, entries blocked, exits allowed (same in backtest). Backtest default slippage 5 bps. Guards: order-rate 10/60 s, price band 10%. SKIPPED pending user approval: (B) C2 fee accounting (BTC/BNB fees in PnL; paper/backtest fee asset like live); (C) proto StartStrategyRequest day_start_equity/peak_equity for engine-restart-safe risk. (A) new strategy kind trendvol (proto enum + migration CHECK + C1/C2). Not deployed (after QUICK).
- BUGFIX RUNNING 2026-12-20 (user: "fix the bugs in subagent"): 2 worktree agents, code+tests only, no staging until QUICK ends. fix/exec-safety → checklist #4 dup orders, #6 write-off/vanished, #7 rate limits, #9 -1021, #12 halt robustness/persist, #5/#10 serverShutdown/stale price/symbol status, #2/#3 order TTL/post-only retry, #1 filters. fix/risk-accounting → #8 fee dust/fee asset, #12/#23 UTC daily loss across restarts + order-rate cap + breach behaviour, #15 sim fill rule = paper, #16 slippage default 5 bps, #22 price-band guard. Dispatcher reviews, merges --no-ff, deploys after 09:00. Skipped parts needing proto/migration/contract → reported back.
- S2b RESULT 2026-12-20: ALL 3 FAMILIES NO FINALIST (trend 6c893f4, meanrev cd8de84, external 831462f). Summary docs/research/SUMMARY.md. Best: trend filter × vol target OOS CAGR +27.3% / Sharpe 0.91 / maxDD 38.5% vs B&H +26.8% / 0.71 / 67.4% (p=0.47; misses +0.25 Sharpe bar by 0.05; robust 100%, holds at 2× costs) = risk reducer, not profit. HOLDOUT USED ONCE for trendvol (docs/research/holdout-2026-12-20.md): +7.6% / maxDD 25.8% vs B&H −44.6% / 55.7%, p=0.075 — crash protection confirmed on one bear period. User approved building it as an extra strategy (2026-12-20); needs approval of additive proto enum + migration CHECK + C1/C2 entry (asked).
- S2b strategy research — USER GOAL 2026-12-20: "main point is profit; prove it can make profit; research other strategies". RUNNING: pre-registered protocol testing/research/PROTOCOL.md (ff9495b), shared lib testing/research/lib.py (+test_lib.py), dev data data/research/BTCUSDT-1h-dev.csv (2020-01..2025-06; B&H +1391%, Sharpe 1.09, maxDD 77%). HIDDEN holdout 2025-07..2026-11 at scratchpad/holdout/BTCUSDT-1h-holdout.csv (rebuild: make_bars.py, then move out of repo) — dispatcher evaluates finalists ONCE, no re-tuning. 3 agents: trend → docs/research/trend.md; meanrev → docs/research/meanrev.md (DONE cd8de84: NO finalist; 214 configs; OOS 2022-01..2025-06 B&H CAGR 26.8% Sharpe 0.71 maxDD 67.4%; closest VOL_TARGET 29.2%/0.80/54.5% p=0.39 — small risk reducer, fails +0.25 Sharpe & 0.7× DD; calendar rules killed by costs); external → docs/research/external.md (DONE 831462f: NO finalist; 125 configs/9 grids; OOS B&H CAGR 26.0% Sharpe 0.70; best funding crowd-exit 19.5%/0.60, trend+funding 13.7%/0.54 (funding adds nothing over trend), BTC/ETH rotation 8.5%/0.41; taker imbalance negative; robustness 0–33%; ext data in data/research/ext/); external (funding/taker volume/ETH rotation) → docs/research/external.md. Pass = walk-forward OOS beats B&H (return p≤0.10, or Sharpe +0.25 with CAGR ≥0.8× and maxDD ≤0.7×), ≥40 trades, survives 1.5× costs, ≥70% robust neighbours.
- (superseded) NEXT DECISION (user): direction after S2 — options: (a) keep as testnet hobby/learning, stop here; (b) fix B1 (order expiry) + taker/trend-following variant and re-run study (trend filter for drawdown cut); (c) new strategy idea; (d) simple scheduled DCA with market orders (no edge claim, just automation). S3 deferred until a strategy shows an edge.
- S3 real-money blockers — only if S2 finds an edge: duplicate submit after timeout (trade.rs place_order), unknown-status orders written off early + fills dropped (live.rs reconcile/order_state.rs), vanished orders stay open, halt in-flight/retry gaps, rate limiting (weight/Retry-After), fee asset BTC/BNB + dust, filters (maxQty/maxNotional/PERCENT_PRICE_BY_SIDE/MAX_NUM_ORDERS, rule refresh), withdraw-disabled key check, Ed25519, order expiry/re-pricing, account-wide daily loss cap (daily limit resets on start today), spread/flash-crash breaker, USDT depeg stop, symbol status/maintenance.
- Checklist with verified per-item status: docs/review/checklist.md (2026-12-20).

## RUNNING (update when done)
- QUICK run #2: results testing/results/quick-20261220T0357*Z (path in scratchpad quick_dir2), until 2026-12-21 09:00 +07. At 04:33Z: Q-03..Q-10 all PASS; Q-11 soak 128 samples running. On finish: read summary.md/status.txt/quick.log, scan logs, fix, report.
- Backtest study: DONE (see PLAN S2).
- Checklist verification agents (read-only, worktrees in scratchpad, no commits) → scratchpad verify-exec.md / verify-ops.md / verify-quant.md → merge verdicts into docs/review/checklist.md, commit.
  - exec DONE (docs/review/2026-12-20-verify-exec.md): items 1,2,3,5,6 PARTLY, 4 NOT SATISFIED; bugs proven by tests (dup MARKET POST after timeout+-2013; -1006/-1007 4xx = rejected; unknown-outcome written off + fill dropped; vanished New stays open; in-flight order survives halt; partial buy blocks exit; EMA reject not retried; serverShutdown ignored; no TOB staleness check). checklist item 3 ✅→⚠️.
  - ops DONE (docs/review/2026-12-20-verify-ops.md; test patch -verify-ops-tests.patch, `git apply`): 7 rate limits NOT (no backoff after 429; 429'd halt cancel dropped + skipped by sweep), 8 fees/dust NOT (BTC fee dust → EMA/ML stop after 1st round trip; BNB ignored), 9 clock PARTLY (checklist said ✅; -1021 on halt cancel treated as gone), 10 API/maintenance PARTLY (symbol status, serverShutdown), 11 uptime PARTLY (strategies stopped after restart, no alert; no backups; key perms unchecked; root .env plaintext keys), 12 kill switch PARTLY (cancel gaps, halt lost on restart, daily loss resets per start, no order-rate/account cap). S1 covers: restart alert, halt persistence, backups.
  - quant DONE (docs/review/2026-12-20-verify-quant.md, scripts docs/review/verify-quant/): look-ahead ✅ (crashed-future test); overfitting, fee drag (EMA 1m −1.4%/month), regime, alpha decay, adverse selection (−3.3 bps 15 min after fill), tail risk ❌; fills/slippage/sizing ⚠️; leverage n/a. Backtest sim drops 18–23% of passive entries vs paper (sim.rs:101-105); slippage default 0.
  - checklist.md REWRITTEN with verified verdicts: ✅1 ⚠️11 ❌9 n/a1. Verification complete.
- Do NOT touch staging (containers, ports 3100/8180/3101/9190, testnet) until QUICK ends.

## DECISIONS (dated, user-made unless noted)
- 2026-12-19 Go DB = pgxpool + sqlc. Frontend = TypeScript only (justify any .js). One subagent per step; dispatcher re-verifies.
- 2026-12-19 F1 (API sends owned ids) + F3 (opaque cursor) contract changes approved. F2 declined (dispatcher choice). F11 index migration NOT approved yet.
- 2026-12-19 Test plan tiers SMOKE/QUICK/LONG; Playwright Chromium only; QUICK approved (ran overnight).
- 2026-12-20 Personal single-user bot: size work for one operator, no team process.
- 2026-12-20 C4 §4 change approved → option B (engine records fills of untracked `mb` orders).
- 2026-12-20 Alerts via ntfy (not Telegram). Topic in .env.staging MAKERBOOK_NTFY_TOPIC (never commit/print in tracked files).
- 2026-12-20 Overview diagram = static SVG (docs/overview.svg, generator docs/overview_gen.py); Mermaid rejected (bad UX).
- 2026-12-20 S1 approved (after QUICK, in subagent); S2 backtests approved to run now offline; checklist verification per item approved.
- Use subagents for multi-step work so the main chat stays free.

## OPEN QUESTIONS (need user)
- Normal (non-staging) stack: wanted? `.env` now holds only testnet keys → `make up` broken until restored.
- F11 fills index migration; F5 SvelteKit 3 (deferred); LONG test (user leaning: just keep staging running).
- Real money: after S2/S3 only.

## DEFECTS (all FIXED + verified)
- D-001 HALT disabled after login until reload → reactive auth state (43d462b); e2e 10/10.
- D-002 nginx logged ws JWT in query → noquery log_format; smoke S-07 scans all services.
- D-003 testnet rejected 28-decimal qty (-1100) → normalize wire decimals (5c8ef4a).
- D-004 engine ignored SIGTERM with open streams (exit 137) → close streams + 5 s grace (step 14); staging exit 0 in 0.15 s.
- D-005 orphan order survived engine kill + halt, filled unrecorded → halt sweep (b5993c9) + option B (69e7271).
- D-006 cold live start ~5 s hit API 5 s deadline → StartStrategy 30 s (c7ee670).
- D-007 canceled start left strategy `starting` forever → StartGuard marks `error` (c7ee670).
- Q-05 test bug (no paper fill was correct) → check only flags fills owed (b5993c9).

## FOLLOW-UPS
- Done: F1, F3, F4, F9-fake (step 13); F6, F8-live-feed metrics (step 14); F7 (Playwright e2e); F10 (pins, Grafana empty-pw guard, API host port var). F2 declined.
- Open: F5 SvelteKit 3 / npm audit (deferred). F8-ml: ml/train.py never run, no Rust↔Python feature parity test, MlStrategy can stack buys. F9-rotate: no re-encryption tool for credential key rotation. F11: fills (ts,id) index (migration, needs approval); after restart each live start re-reconciles.

## QUICK RESULTS
- Run #1 2026-12-19/20 (quick-20261219T181438Z, 43d462b): Q-01..04, 06..10 PASS; Q-05, Q-11 FAIL → D-005..D-007. Soak 39 samples: RSS engine 20.7→25.6 MB, api 27.1→30.9 MB; tick→order p99 ≤ 0.50 s; 15 live fills; 0 secret hits.
- Run #2: see RUNNING.

## ENV FACTS / GOTCHAS
- Remote uses SHA-256 objects. jq missing (python3). Prepend ~/go/bin to PATH (sqlc there). Parallel agents need separate ports/DB containers.
- Never stop chronohook-db (holds host 5432) or llama-server (holds host 8080). Stop only what you start.
- Dev DB: `make dev-db` (makerbook-pg, 127.0.0.1:55432, runs --rm: re-run make, not docker start); MAKERBOOK_TEST_DATABASE_URL printed by make.
- Staging: `make staging-up` (images :staging), web 3100, api 8180, grafana 3101 (admin pw in .env.staging), prometheus 9190. Open UI at localhost, not 127.0.0.1 (WS origin). Normal stack: 3000/3001/8080→MAKERBOOK_API_HOST_PORT/9090, images :local.
- Secrets: .env = testnet keys only (export lines; chmod 600); .env.staging = bootstrap login, JWT secret, credential encryption key, Grafana pw, ntfy topic (chmod 600). Both gitignored. Load keys: `( set -a; . ./.env; set +a; ... )`. Never print them.
- Testnet key is registered in staging DB via POST /api/credentials; API pushes it to the engine on connect.
- Tools: testing/tools/{smoke.py, recon.py, killswitch.py, chaos.sh, soak.sh, quick.py}; e2e needs E2E_EMAIL/E2E_PASSWORD from .env.staging BOOTSTRAP vars. quick.py strategy names carry a run suffix.
- Grafana 13.4 receiver test API: POST /apis/notifications.alerting.grafana.app/v1beta1/namespaces/default/receivers/<name>/test (old endpoint 410). Receiver name for ntfy-phone: ag7t4cuxfrta8f.
- Usage limits (HTTP 429) can kill agents: resume with SendMessage.

## MAP (where details live)
- Plan/rules: AGENTS.md, 00-overview.md, 01-conventions.md, contracts/C1–C8, proto/engine.proto, step files NN-*.md, README.md (step table + overview image).
- Operations: RUNBOOK.md (health, alerts, kill switch, redeploy, backup/restore, key rotation, logs, common failures); backups in backups/ (gitignored).
- Testing: testing/TEST-PLAN.md (human), testing/TEST-PLAN.agent.md, testing/README.md, results in testing/results/ (gitignored).
- Reviews: docs/review/2026-12-20-{summary,trading,binance,tech}.md, docs/review/checklist.md, docs/review/2026-12-21-backtest.md (pending).
- Memory (Claude): ~/.claude/projects/-home-nielwyn-Documents-makerbook/memory/ (pgxpool, TypeScript, personal-use, hub pointer).

## DISPATCH PROTOCOL (steps)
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
