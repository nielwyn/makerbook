# AGENTS.md — How to execute a makerbook step

Follow this protocol exactly. It applies to **every** step file (`02`–`12`). If a step file and this protocol disagree, this protocol wins. If a step file and `02-contracts.md` disagree, `02-contracts.md` wins.

---

## 1. Read order (and nothing else)

1. `AGENTS.md` (this file)
2. `00-overview.md`: what makerbook is, the architecture, and the naming table
3. `01-conventions.md`: coding rules
4. `02-contracts.md`: only the sections your step file names under **Depends on**
5. `NN-<step>.md`: the **one** step you were assigned

Do **not** read other step files. They describe work that isn't yours, and reading them invites scope creep.

## 2. Pre-flight (before writing any code)

Run all of these checks. If any one fails, **stop** and report (see §6).

- [ ] Every artifact listed under **Depends on** exists. Check each one with a command (`test -f`, `cargo check -p <crate>`, `go build ./...`).
- [ ] The repo builds right now (`cargo check --workspace`, `go build ./...`, `npm run check`, whichever applies). Record any failures that existed before you started, so they don't count against your step.
- [ ] Every file under **Files to create/modify** is either new or already exists where the step says it should.
- [ ] You understand every interface under **Interfaces**. If a signature refers to a type you cannot find, stop.

## 3. Scope rules (hard limits)

- Only create or modify the files listed in the step. You may also update `Cargo.lock`, `go.sum` and `package-lock.json`, and do the workspace-member registration the step tells you to do.
- Add **no dependencies** other than those named in the step or in `01-conventions.md`.
- **Never change** `proto/engine.proto` or `api/migrations/*.sql` unless you are doing step 02. If you need a contract change, stop and report it.
- Use the exact names from the **Naming** table in `00-overview.md` and the exact signatures from **Interfaces**. Don't rename or "improve" them.
- **Money is `rust_decimal::Decimal` / `NUMERIC` / string in JSON**, never `f64` or `float64`.
- **Safety:**
  - Never enable `live` mode by default.
  - Never write, log or commit real API keys.
  - Never call a non-testnet trading endpoint. Market-data endpoints are fine.
  - Never add a code path that can withdraw funds.
- Do nothing listed under the step's **Out of scope**, even if it looks like a quick win. Write it down as a follow-up instead.

## 4. Execution loop

For each item in **Tasks**, in order:

1. Implement only that task.
2. Run the fast check for the area you touched:
   - Rust: `cargo check -p <crate>`, then `cargo test -p <crate>`
   - Go: `go build ./... && go vet ./...`, then `go test ./internal/<pkg>/...`
   - Web: `npm run check`
3. If it fails, fix it before moving on. Don't pile new tasks on top of a red build.
4. Tick the task off in your working notes.

Write tests together with the code, not at the end. Every public function in **Interfaces** needs at least one test, unless the step says otherwise.

## 5. Verification (definition of done)

- Run **every** command in **Acceptance criteria**, exactly as written, from the repo root unless it says otherwise.
- Every command must exit 0 and show the behaviour described.
- Re-run the pre-flight build check. You must not have added any new failures.
- `cargo fmt --check`, `cargo clippy -- -D warnings`, `gofmt -l .` (empty output) and `npm run lint` must pass for the files you touched.
- Grep your diff for the safety violations in §3 (`f64` in money paths, hard-coded keys, mainnet order URLs).

If an acceptance command still fails after **3 honest fix attempts**, stop and report it. Do not weaken a test or the criterion to make it pass.

## 6. Stop conditions (stop and report, do not improvise)

- A **Depends on** artifact is missing or broken.
- The step contradicts `02-contracts.md`, or needs a contract or schema change.
- A task needs a dependency, file or secret the step doesn't list.
- An acceptance criterion still fails after 3 attempts.
- Something would put real funds at risk.

## 7. Final report (always, in this format)

```
## Step NN — <title>: DONE | BLOCKED | PARTIAL

### Files changed
- path/to/file (new|modified) — one-line purpose

### Acceptance criteria
- [x] `<command>` → exit 0, <key output line>
- [ ] `<command>` → FAILED: <error summary>

### Deviations from the step file
- none | <what + why>

### Blockers / contract issues
- none | <exact problem + proposed fix>

### Follow-ups (out of scope, noticed)
- <item>
```

## 8. Git

- If the repo is a git repository, make **one commit per step** with the message `step NN: <title>`, and only when the person running you allows commits.
- Never commit `.env` files or files containing keys.
- Don't push unless you are told to.

---

## 9. Orchestration (for the human or the main agent dispatching steps)

**One fresh agent per step file.** Each step is written to be done in a clean context. A fresh agent reads only `AGENTS.md`, 00, 01, the parts of 02 it needs, and its step. That keeps it accurate and stops ideas from neighbouring steps leaking in.

**Run in order, except for these parallel groups** (each in its own git worktree to avoid conflicts, merged in the order listed):

| Group | Steps | Merge-conflict hotspot |
|---|---|---|
| A | 03 ‖ 04 | `engine/Cargo.toml` workspace members: merge 03 first |
| B | 05 ‖ 06 | `engine/Cargo.toml`: merge 05 first |
| C | 09 ‖ 10 ‖ 11 | 10 and 11 both touch `bin/engine/main.rs`: merge 10 first |

Everything else runs one at a time: 01 → 02 → (A) → (B) → 07 → 08 → (C) → 12.

**After each step, the dispatcher:**
1. Reads the agent's final report.
2. **Re-runs the acceptance commands itself.** Don't trust the report alone.
3. Merges, ticks the step off in `README.md`, and only then dispatches the next step.

**Dispatch prompt template:**

```
You are executing makerbook step NN.
Repo: <absolute path to makerbook/>
Plan: <absolute path to makerbook-plan/>
Read, in order: AGENTS.md, 00-overview.md, 01-conventions.md, the
sections of 02-contracts.md named in the step, then NN-<step>.md.
Follow AGENTS.md exactly. Do not read other step files.
Commits: <allowed | not allowed>.
Finish with the §7 report.
```
