# DISPATCH.md — for the dispatcher only (step agents don't read this)

Order: 02 → A(03‖04) → 06 → 05 → 07 → 08a → 08b → C(09‖10a‖11) → 10b → 12. (08 = 08a+08b, 10 = 10a+10b; split to keep each agent's context small.) (05 reuses 06's RiskManager/OrderState so backtest ≡ live; no group B.)
Parallel groups: each agent in its own git worktree (`git worktree add ../mb-NN -b step-NN`), merged in listed order:
- A: 03, 04 — conflict: engine/Cargo.toml members/deps → merge 03 first
- C: 09, 10a, 11 — 10a and 11 both touch engine/bin/engine/src/{runtime,server,main}.rs → merge 10a first; 10b runs after C is merged (touches api/internal/grpcclient + web like 11/09)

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
