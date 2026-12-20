# AGENTS.md — step protocol (binding)
Precedence: contracts (contracts/*.md, proto/engine.proto, api/migrations/00001_init.sql) > 01-conventions.md > step file.

## Read only
1. AGENTS.md 2. 00-overview.md 3. 01-conventions.md 4. contract files named in your step's "Depends on" 5. your step file.
Never read other step files, README.md, DISPATCH.md. Read existing source only where your step uses it.

## Pre-flight (any fail → Stop)
- Each Depends-on artifact exists (test -f / cargo check -p / go build).
- Repo builds now; note pre-existing failures.
- Listed files are new or exist at the stated path.
- Every type in Interfaces resolves.

## Scope (hard)
- Touch only listed files + lockfiles + workspace member/dependency registration the step names.
- Deps: only those in the step or 01.
- Never edit proto/engine.proto, api/migrations/*.sql, contracts/*. Need a change → Stop. (Step 08a adds api/migrations/embed.go.)
- Names/signatures exactly as in 00 naming, contracts, step Interfaces.
- Out-of-scope items → report as follow-ups.
- Safety: money never float · live never default · no real keys anywhere · trading endpoints testnet only, except the approved mainnet venue (2026-12-20: trend_vol/BTCUSDT, compiled 25 USDT cap, double env opt-in; mainnet trading hosts only in engine/crates/market/src/binance/venue.rs) · no code path that moves funds out (withdraw/transfer).

## Loop (each task, in order)
implement → fast check (01 §11) → fix until green → next. Tests alongside code; ≥1 test per public fn in Interfaces.

## Done
- Every Acceptance command exactly as written: exit 0 + stated behaviour.
- Re-run pre-flight build: no new failures. fmt/clippy -D warnings/gofmt/vet/lint clean.
- Safety greps (01 §9).
- Max 3 honest attempts per failing criterion; never weaken a test or criterion.

## Stop & report
missing/broken dependency · contract/schema change needed · unlisted dep/file/secret needed · criterion fails after 3 tries · funds at risk.

## Report (final message; terse, no code dumps)
```
## Step NN — <title>: DONE|BLOCKED|PARTIAL
### Files changed
- path (new|modified) — purpose
### Acceptance
- [x] `cmd` → exit 0, <key line>
- [ ] `cmd` → FAILED: <summary>
### Deviations
### Blockers / contract issues
### Follow-ups
```

## Git
Commit only if the dispatch prompt allows: one commit `step NN: <title>`. Never commit .env/keys. Never push.
