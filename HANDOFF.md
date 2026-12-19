# HANDOFF — 2026-12-19

## State
- main @ dc1e024 (pushed). Steps done and ticked in README.md: 00–11 (10b merged after verification).
- Remaining: 12 (deploy) only. 10b notes are already in 12-deploy.md.

## Next session (dispatcher)
1. Dispatch 12: `git worktree add ../mb-12 -b step-12`, one general-purpose agent. Verify, merge, tick, push.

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
