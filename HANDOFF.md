# HANDOFF — 2026-12-19

## State
- main @ 7932d5e (pushed). Steps done and ticked in README.md: 00–09, 10a, 11.
- **Running when the session ended:** step 10b in worktree ../mb-10b (branch step-10b), run by a background agent. It may have committed "step 10b: Go + web testnet credentials" on step-10b, or it may be unfinished.
- Remaining: 10b (verify/merge), then 12 (deploy).

## Next session (dispatcher)
1. `cd ../mb-10b && git log --oneline -1`. If there's no step-10b commit, check `git status`, then re-dispatch 10b in the same worktree (prompt template in DISPATCH.md; tell it to continue from the existing files).
2. Verify 10b yourself; never trust the agent's report.
   - Run every Acceptance command in 10b-go-web-credentials.md, with the test DB `docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17` and `MAKERBOOK_TEST_DATABASE_URL=postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable`.
   - Then run the 01 §9 safety greps and the web TS checks:
     - `find web -name '*.js' -o -name '*.mjs' -o -name '*.cjs' | grep -vE 'node_modules|\.svelte-kit|/build/'` → empty
     - every .svelte file has lang="ts"
3. Merge: `git merge --no-ff step-10b`. Tick 10b in README.md. Push. Then `git worktree remove ../mb-10b && git branch -d step-10b`.
4. Dispatch 12: `git worktree add ../mb-12 -b step-12`, one general-purpose agent. Verify, merge, tick, push.

## Gotchas
- The remote uses SHA-256 objects.
- jq is not installed (use python3). Prepend ~/go/bin to PATH.
- Agents use separate ports and DB containers when running in parallel.
- The frontend is TypeScript only (01 §7).

## Open follow-ups (details in DISPATCH.md)
- **F1, needs the user's decision before the 48 h testnet soak:** live orders lose their strategy owner after an engine restart. The recommended fix is a proto change: StartStrategyRequest gets `owned_client_order_ids`.
- **F2–F8, minor:**
  - F2: no bulk cancel.
  - F3: strict pagination cursor.
  - F4: engine shutdown and `--help` text.
  - F5: SvelteKit 2 audit advisories.
  - F6: no candle backfill.
  - F7: no real-browser click-through.
  - F8: no live-feed metrics; train.py never run.
- **Never verified:** the real Binance testnet run. No keys are set; it needs MAKERBOOK_TESTNET_API_KEY/SECRET from the user.
