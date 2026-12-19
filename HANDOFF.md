# HANDOFF — 2026-12-19

## State
- ALL STEPS DONE (00–12), each verified by the dispatcher and merged to main.
- Run: `make env && make up` → UI at http://localhost:3000 (bootstrap user/password in .env). Stop: `make down`.

## Next (needs user)
1. F1 decision (contract change for live-order ownership after an engine restart).
2. Testnet keys → run the `#[ignore]` testnet tests, then the 48 h soak (procedure in the step 10b report: live DCA, 6-hourly DB vs exchange diff, ≥3 restarts each, kill switch < 1 s).
3. Optional follow-ups F2–F10 in DISPATCH.md.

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
