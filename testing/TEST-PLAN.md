# makerbook — Test plan (for people)

Status: **draft, waiting for your review.** Nothing in this plan has been built or run yet.
Agent version: [TEST-PLAN.agent.md](TEST-PLAN.agent.md). Same plan, written as commands and pass/fail checks.

## 1. What this plan proves

The build steps (00–13) proved each part works on its own and in short smoke runs. Four things have **never** been shown:

1. The bot trades correctly against the real Binance **testnet**: orders, fills, cancels and the kill switch.
2. The database stays in step with the exchange, including across crashes and restarts.
3. The UI works in a real browser.
4. The system stays healthy over days: no memory growth, no growing delay, no silent errors.

**Live mainnet trading is not part of this plan, and nothing in it can turn mainnet trading on.**

## 2. Two kinds of test

| | **Quick test** | **Long test** |
|---|---|---|
| Purpose | "Is anything broken?" Fast confidence after any change | "Can we trust it for days?" Full proof before relying on testnet results |
| Duration | **about ½ day**: 3–4 h of running, mostly automatic | **about 1 week**: 4 days of work, plus a 72 h unattended run |
| When | After every change, and always right before a long test | Once now; again after big changes (new strategy, exchange code, database schema) |
| Covers | Every feature once, the kill switch, the two most common crashes, a 2 h mini soak | Everything in quick, but all failure scenarios, many repetitions, 72 h soak, security and backup checks |
| Needs you | Testnet keys entered once | Keys, and the machine left on for 72 h |

**Order:** the test environment is built once (½ day), then quick test, then long test. **A long test starts only after a quick test has passed on the same code.** That catches cheap bugs before spending a week on them.

## 3. The test environment (built once, used by both)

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
| `soak.sh` | Takes a health reading on a schedule: runs `recon.py`, saves the metrics and memory use, and writes a log line. The quick test runs it every 10 minutes, the long test every hour. |

**Browser test:** Playwright drives its own copy of **Chromium** (Chromium only, your choice). You don't need any browser installed. It needs your approval as a new web development dependency (see §9).

## 4. Quick test (about ½ day)

Runs top to bottom; stops at the first failure.

| # | Test | Time | Pass means |
|---|---|---|---|
| Q-01 | **Gate:** every automated test (Rust, Go, web), lint and the safety checks (no floats for money, no mainnet addresses, no withdraw code, no keys in code) | 30 min | All green |
| Q-02 | **Testnet round trip:** place a far-from-market order, look it up, cancel it, read balances, receive the updates | 5 min | Each step confirmed by the exchange |
| Q-03 | **Staging up:** all services healthy, engine connected; your normal stack unaffected | 5 min | As described |
| Q-04 | **Login and strategies:** log in and out, wrong password, create, edit and delete each strategy kind, invalid input rejected | 15 min | Clear errors, nothing half-saved, session token never in logs |
| Q-05 | **Paper trading:** DCA and EMA-cross for 30 min | 30 min* | Orders and fills appear; balances add up exactly |
| Q-06 | **Backtest:** same backtest twice | 10 min* | Every number identical |
| Q-07 | **Testnet live DCA:** an order is placed, fills, the position updates | up to 1 h* | `recon.py` finds 0 differences |
| Q-08 | **Kill switch, 5 times** | 15 min | Each halt under 1 s; testnet empty of open orders within 2 s; start refused while halted; resume works |
| Q-09 | **Crash smoke:** engine hard-killed, then the API restarted | 15 min | Back in sync within 2 min; no fill counted twice |
| Q-10 | **Browser** (Chromium): every page, HALT dialog by keyboard, halted banner, live chart, "load more" | 15 min | Works, no console errors |
| Q-11 | **Mini soak:** paper and testnet strategies run for 2 h, with a reading every 10 min | 2 h | Every reading: 0 differences, 0 bad events, no unexpected errors |

\* Q-05, Q-06 and Q-07 run at the same time, so the whole quick test takes about 3–4 hours of clock time.

**Quick test passes** when all 11 pass. The result is a one-page summary with PASS or FAIL per item.

## 5. Long test (about 1 week)

It runs only after a passing quick test. It repeats nothing that the quick test already proves once. It adds **repetition, every failure case, time and security**.

### L1 — Full functional (1 day)
| # | Test | Pass means |
|---|---|---|
| L-01 | Kill switch **20 times** in a row on testnet | 20/20 halts under 1 s; testnet empty within 2 s |
| L-02 | Expired session, session reuse after logout | Rejected correctly |
| L-03 | Backtest cancel, and backtest while live strategies run | Cancel works; live trading unaffected |
| L-04 | Settings: add, list and delete testnet keys | Keys never shown back; delete works |
| L-05 | Paging with many rows sharing one millisecond | No row missing or repeated |
| L-06 | Delay baseline: candle close to order sent (p99), over 1 h | Recorded; the soak compares against it |

### L2 — Every failure case (1 day)
Each scenario runs while a testnet strategy has open orders. After each one, `recon.py` must report **zero differences within 2 minutes**, and no fill may be counted twice.

| # | What we break | Expected |
|---|---|---|
| C-01 | Engine hard-killed, then restarted | Picks up its open orders and keeps managing them |
| C-02 | API restarted | Catches up on missed events; nothing lost or doubled |
| C-03 | Database restarted | API retries; no events lost |
| C-04 | Engine cut off from Binance for 2 min | Reconnects, fetches missed updates, no gaps |
| C-05 | API cut off from engine for 2 min | Replays from where it stopped, or refreshes state if too far behind |
| C-06 | HALT pressed while the engine is offline | The UI says so clearly; it must never claim a success it didn't get |
| C-07 | Restart with the encryption key missing | API refuses to start with a clear message |
| C-08 | Browser left open through all of the above | Reconnects by itself and shows correct state |

### L3 — Soak (72 h unattended)
- **What runs:** one testnet live DCA strategy (small size) and one paper EMA-cross strategy, side by side.
- **Every hour, automatically:** `recon.py`, plus memory, delay, error-count and reconnect readings.
- **Scheduled disruptions:** 3 engine restarts, 3 API restarts, 1 database restart, 2 network cut-offs, spread across the 3 days.
- **At the end:** press HALT and confirm everything stops.
- **Why 72 h:**
  - The daily loss limit resets at UTC midnight. 72 h crosses at least three resets, which is enough to see that reset work more than once.
  - It leaves room for the nine planned disruptions while keeping long quiet stretches in between.
  - Slow problems, like memory leaks or a growing backlog, need a long quiet run to show up.

### L4 — Security and operations (½ day)
- Search every log from the quick and long tests for keys, secrets and session tokens. **There must be zero hits.**
- Check that only 127.0.0.1 ports are open, that containers run as non-root users, and that Grafana requires a login.
- Back up the database, restore it into a fresh stack, and check that recon still shows zero differences.
- Apply database migrations down and up on a scratch copy, and confirm the schema comes back identical. Never run it on the staging data: the down step drops the tables.

### L5 — Report (1 h)
Results per test, the defects found, and a go/no-go against §6.

**If anything in the long test fails**, the fix is tested, a quick test must pass again, and the failed part of the long test is repeated. **If the soak fails, its 72 h clock starts over.**

## 6. Long test pass criteria (go / no-go)

All must hold:
- **Zero** differences between the database and testnet, at every hourly check and after every failure test.
- **Zero** duplicated fills, and **zero** "bad event" counts.
- Kill switch: **20 of 20** halts under 1 s, with testnet clear of open orders within 2 s.
- After every restart: back in sync within 2 minutes.
- **Memory:** engine and API grow less than 20 % between hour 6 and hour 72.
- **Delay:** the candle-to-order p99 never exceeds 2× the L-06 baseline; market-data lag p99 stays under 2 s outside planned cut-offs.
- No error-level log lines except those caused on purpose by L2/L3.
- L4: no secret anywhere in logs; restore works.

A failure produces a defect note: what happened, the evidence, and how to reproduce it. It is fixed in its own step.

## 7. Risks and how the plan handles them
- **Binance resets the testnet** (about monthly; data and keys can be wiped). If that happens during the soak, the soak restarts after new keys.
- **Testnet prices and order book differ from the real market:** orders may fill rarely. DCA uses a small price offset so some orders do fill. The point here is correctness, not profit.
- **The machine must stay on for 72 h.** If it sleeps or restarts, the soak restarts. A small always-on server works too (see open questions).
- **Testnet rate limits:** the tools stay well under them. Rate-limit handling is covered by unit tests and is not provoked on purpose.

## 8. What is not in this plan
- Mainnet trading, profit or strategy quality, and ML model accuracy.
- Load testing beyond one user.
- The known minor follow-ups F5–F8 and F11, which are listed in DISPATCH.md.

## 9. Decisions and open questions

**Decisions I made (change any of them):**

| Decision | Why |
|---|---|
| Two tiers; a long test needs a passing quick test first | Cheap bugs are caught in hours, not after a week |
| 72 h soak | Covers three UTC daily resets and the nine planned disruptions; long enough for slow leaks to show |
| Staging as a separate project and separate ports, live mode in an override file only | Your normal stack stays paper-only and untouched |
| Tools use only Python's standard library | No new dependencies to approve; easy to read |
| Kill switch criterion "testnet empty within 2 s" | The engine's halt is under 1 s; the extra second covers exchange confirmation |
| Browser tests in Chromium only (your choice) | Best automation support; the engine behind Chrome, Edge and Brave; Playwright downloads its own copy |

**Open questions for you:**
1. **Playwright:** OK to add it as a web development dependency? It downloads its own Chromium build, not your installed browser. The alternative is a manual checklist run through the Chrome extension, Chromium only.
2. **Testnet keys:** create them at testnet.binance.vision (an HMAC key with trade permission only) and enter them in the staging UI when the quick test starts.
3. **Where the soak runs:** this machine (must stay awake 72 h) or another server?
4. **Who presses the buttons:** should I (agents) run the tests and only stop at failures, or do you want to approve each phase?
