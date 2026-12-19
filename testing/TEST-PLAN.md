# makerbook — Test plan (for people)

Status: **draft, waiting for your review.** Nothing in this plan has been built or run yet.
Agent version: [TEST-PLAN.agent.md](TEST-PLAN.agent.md). Same plan, written as commands and pass/fail checks.

## 1. What this plan proves

The build steps (00–13) proved each part works on its own and in short smoke runs. Four things have **never** been shown:

1. The bot trades correctly against the real Binance **testnet**: orders, fills, cancels and the kill switch.
2. The database stays in step with the exchange over days, including across crashes and restarts.
3. The UI works in a real browser.
4. The system stays healthy over a long run: no memory growth, no growing delay, no silent errors.

When this plan passes, you can trust testnet results enough to decide about the next stage. **Live mainnet trading is not part of this plan, and nothing in it can turn mainnet trading on.**

## 2. How long it takes

| Phase | What happens | Effort | Clock time |
|---|---|---|---|
| T0 Gate | Every automated test and safety check on `main` | 30 min, automated | 30 min |
| T1 Build the test environment | A separate "staging" copy of the stack, plus four small checking tools | ½ day | ½ day |
| T2 Functional tests | Each feature end to end: paper, backtest, testnet, UI in a browser | 1 day | 1 day |
| T3 Failure tests | Crash and cut off each part on purpose, then check recovery | 1 day | 1 day |
| T4 Soak | Runs unattended for **72 hours** with automatic checks every hour | about 1 h of attention | 3 days |
| T5 Security and operations | Secrets, ports, backup and restore, upgrades | ½ day | ½ day |
| T6 Report | Results, defects found, go/no-go | 1 h | — |

**Total: about 4 working days of work, about 1 week on the calendar** (most of it is the 72 h soak). If a phase fails, the fix is tested and that phase is repeated. **If the soak fails, its 72 h clock starts over.**

**Why 72 h and not the 48 h the build plan said:**
- The daily loss limit resets at UTC midnight. 72 h crosses at least three resets, which is enough to see that reset work more than once.
- It leaves room for the nine planned restarts while keeping long quiet stretches in between.
- Slow problems, like memory leaks or a growing backlog, need a long quiet run to show up.

## 3. The test environment

A **staging stack**, separate from the normal one, so testing never touches your everyday setup.

- **Same images, its own copy:** it uses the same Docker images as `make up`, under its own project name (`makerbook-staging`) and its own data volumes. Wiping it never affects your normal stack.
- **Its own ports, all bound to 127.0.0.1:**

  | Service | Port |
  |---|---|
  | UI | 3100 |
  | API | 8180 |
  | Grafana | 3101 |
  | Prometheus | 9190 |

  These avoid the ports already taken on this machine: 5432 (chronohook-db) and 8080 (your llama-server).
- **Testnet live mode, staging only:** it is switched on through a separate override file. The normal stack keeps live mode off, and so does the staging stack's own default config. Every trading address in the code is a testnet address, and the code rejects any other.
- **Keys entered only in the UI:** your testnet keys go only into the staging UI's Settings page. They are stored encrypted and are never written to a file, log or commit.

**Four small tools,** written in plain Python with no new libraries:

| Tool | What it does |
|---|---|
| `recon.py` | Compares the database with the testnet account: open orders, trades and quantities. It must find **zero** differences. It only reads, and it can only call the testnet. |
| `killswitch.py` | Repeatedly places resting orders, presses HALT, and times how long until the exchange shows no open orders. |
| `chaos.sh` | Kills, restarts or cuts off one container at a time, the same way each run. |
| `soak.sh` | Runs during the soak: every hour it runs `recon.py`, saves the metrics and memory use, and writes a log line. |

**The browser test** is either a small Playwright script (needs your approval, see §8) or a written click-through checklist run through the Chrome extension.

## 4. Phases in detail

### T0 — Gate (must pass first)
- Every existing automated test (Rust, Go, web), formatting, lint and the safety checks (no floats for money, no mainnet trading addresses, no withdraw code, no keys in code).
- The offline testnet tests, then the **real testnet round trip** that is currently skipped. It runs once you supply keys: place a far-from-market order, look it up, cancel it, read balances, receive updates.

### T2 — Functional tests (feature by feature)
| # | Test | Pass means |
|---|---|---|
| F-01 | Log in, log out, wrong password, expired session | Correct pages and errors; the session token never appears in logs |
| F-02 | Create, edit and delete each strategy kind, including invalid inputs | Bad input is rejected with a clear message; nothing half-saved |
| F-03 | Paper DCA and paper EMA-cross for 2 hours | Orders and fills appear; balances add up exactly |
| F-04 | Same backtest run twice | Identical results, every number the same |
| F-05 | Backtest cancel, and backtest while live strategies run | Cancel works; live trading unaffected |
| F-06 | Testnet live DCA: an order is placed, fills, and the position updates | Database matches testnet exactly (recon = 0 differences) |
| F-07 | Kill switch, 20 times in a row on testnet | Every halt confirmed in under 1 s; testnet shows no open orders within 2 s |
| F-08 | Resume after halt; start is refused while halted | As described |
| F-09 | Settings: add, list and delete testnet keys | Keys are never shown back; delete works |
| F-10 | Browser: every page, the HALT dialog (keyboard only too), the halted banner, live chart, "load more" paging | Works in a real browser; no console errors |
| F-11 | Paging with many rows sharing one millisecond | No row missing or repeated (the step 13 fix) |
| F-12 | Delay baseline | Record how long from a candle closing to the order being sent (p99). T4 compares against this. |

### T3 — Failure tests (break things on purpose)
Each scenario runs while a testnet strategy has open orders. After each one, `recon.py` must report **zero differences within 2 minutes**, and no fill may be counted twice.

| # | What we break | Expected |
|---|---|---|
| C-01 | Engine hard-killed, then restarted | Picks up its open orders and keeps managing them (the step 13 fix) |
| C-02 | API restarted | Catches up on missed events; nothing lost or doubled |
| C-03 | Database restarted | API retries; no events lost |
| C-04 | Engine cut off from Binance for 2 min | Reconnects, fetches missed updates, no gaps |
| C-05 | API cut off from engine for 2 min | Replays from where it stopped, or refreshes state if too far behind |
| C-06 | HALT pressed while the engine is offline | The UI says so clearly; once the engine is back, the halt takes effect or is reported as failed. It must never claim success it didn't get. |
| C-07 | Restart with the encryption key missing | API refuses to start with a clear message |
| C-08 | Browser left open through all of the above | Reconnects by itself and shows correct state |

### T4 — Soak (72 h unattended)
- **What runs:** one testnet live DCA strategy (small size) and one paper EMA-cross strategy, side by side.
- **Every hour, automatically:** `recon.py`, plus memory, delay, error-count and reconnect readings.
- **Scheduled disruptions:** 3 engine restarts, 3 API restarts, 1 database restart, 2 network cut-offs, spread across the 3 days.
- **At the end:** press HALT and confirm everything stops.

### T5 — Security and operations
- Search every log from T2–T4 for keys, secrets and session tokens. **There must be zero hits.**
- Check that only 127.0.0.1 ports are open, that containers run as non-root users, and that Grafana requires a login.
- Back up the database, restore it into a fresh stack, and check that recon still shows zero differences.
- Apply database migrations down and up on a scratch copy, and confirm the schema comes back identical. Never run it on the staging data: the down step drops the tables.

## 5. Pass criteria (go / no-go)

All must hold:
- **Zero** differences between the database and testnet, at every hourly check and after every failure test.
- **Zero** duplicated fills, and **zero** "bad event" counts.
- Kill switch: **20 of 20** halts under 1 s, with testnet clear of open orders within 2 s.
- After every restart: back in sync within 2 minutes.
- **Memory:** engine and API grow less than 20 % between hour 6 and hour 72.
- **Delay:** the candle-to-order p99 never exceeds 2× the T2 baseline; market-data lag p99 stays under 2 s outside planned cut-offs.
- No error-level log lines except those caused on purpose by T3/T4.
- Every browser check passes.
- T5: no secret anywhere in logs; restore works.

A failure produces a defect note: what happened, the evidence, and how to reproduce it. It is fixed in its own step, and the failed phase is repeated.

## 6. Risks and how the plan handles them
- **Binance resets the testnet** (about monthly; data and keys can be wiped). If that happens during the soak, the soak restarts after new keys.
- **Testnet prices and order book differ from the real market:** orders may fill rarely. DCA uses a small price offset so some orders do fill. The point here is correctness, not profit.
- **The machine must stay on for 72 h.** If it sleeps or restarts, the soak restarts. A small always-on server works too (see open questions).
- **Testnet rate limits:** the tools stay well under them. Rate-limit handling is covered by unit tests and is not provoked on purpose.

## 7. What is not in this plan
- Mainnet trading, profit or strategy quality, and ML model accuracy.
- Load testing beyond one user.
- The known minor follow-ups F5–F8, which are listed in DISPATCH.md.

## 8. Decisions I made (change any of them)
| Decision | Why |
|---|---|
| 72 h soak | Covers three UTC daily resets and the nine planned restarts; long enough for slow leaks to show |
| Staging as a separate project and separate ports, live mode in an override file only | Your normal stack stays paper-only and untouched |
| Tools use only Python's standard library | No new dependencies to approve; easy to read |
| Kill switch criterion "testnet empty within 2 s" | The engine's halt is under 1 s; the extra second covers exchange confirmation |

## 9. Open questions for you
1. **Browser test:** add Playwright as a web development dependency (it downloads about 400 MB of browsers), or use a written checklist run through the Chrome extension? My recommendation is Playwright: it can be re-run any time.
2. **Testnet keys:** create them at testnet.binance.vision (an HMAC key with trade permission only) and enter them in the staging UI when T0 starts.
3. **Where the soak runs:** this machine (must stay awake 72 h) or another server?
4. **Who presses the buttons:** should I (agents) run T0–T6 and only stop at failures, or do you want to approve each phase?
