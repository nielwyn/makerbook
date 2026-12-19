# Testing: staging and smoke

The test plan is in `TEST-PLAN.md` (for people) and `TEST-PLAN.agent.md` (for agents). This page covers
the staging stack and the 5-minute smoke test.

## Staging stack

Staging runs next to the normal stack and does not touch it: it uses its own compose project
(`makerbook-staging`), its own volumes and its own ports, all on 127.0.0.1.

| What | URL |
|---|---|
| Web UI | http://localhost:3100 (use `localhost`, not 127.0.0.1) |
| API (debug) | http://localhost:8180 |
| Grafana | http://localhost:3101 |
| Prometheus | http://localhost:9190 |

The engine runs with `--live` and `MAKERBOOK_LIVE_ENABLED=true`, but only in
`deploy/docker-compose.staging.yml`. Trading goes to testnet.binance.vision only. No keys are stored in
any file. To trade live on testnet, enter testnet keys on the staging Settings page.

```sh
make staging-env     # once: writes .env.staging with generated secrets (gitignored)
make staging-up      # build, start and wait until every service is healthy
make staging-down    # stop (keeps data)
make staging-reset   # stop and delete the staging volumes
```

Sign in with `MAKERBOOK_BOOTSTRAP_EMAIL` / `MAKERBOOK_BOOTSTRAP_PASSWORD` from `.env.staging`.

## Smoke test (about 1–2 minutes)

```sh
make smoke                                              # normal stack, http://localhost:3000, .env
make smoke API=http://localhost:3100/api ENV_FILE=.env.staging   # staging
```

The smoke test uses paper mode only and reads no exchange keys. It creates its own `smoke-<ts>`
strategy and deletes it at the end. Halt is global, so the test refuses to run (exit 2) while any
other strategy is running. Use `--allow-halt` (run `python3 testing/tools/smoke.py --help`) only if halting
them is fine.

It prints one line per check, S-01 to S-08, and then the total time. Exit codes: 0 all pass, 1 a
check failed, 2 refused.

S-06 uses Playwright with headless Chromium. Install it once:

```sh
cd web && npm ci && npx playwright install chromium
```

If Playwright is not installed, S-06 prints SKIP.

## Browser tests (Playwright, Chromium only)

```sh
E2E_EMAIL=... E2E_PASSWORD=... make e2e     # against http://localhost:3100 (E2E_BASE_URL to change)
```

The halt test halts the engine and then resumes it. It skips itself while strategies are running,
unless you set `E2E_ALLOW_HALT=1`.

## Tools (testing/tools/)

Each tool has `--help` and an offline `--self-test` that uses local stubs.

- `recon.py`: compares the testnet account with the staging database, using read-only, signed GET
  requests to testnet.binance.vision only. It needs `MAKERBOOK_TESTNET_API_KEY` and
  `MAKERBOOK_TESTNET_API_SECRET` in the environment.
- `killswitch.py --trials N`: times live halts on testnet. It needs the same keys.
- `chaos.sh <scenario>`: runs one of `engine-kill`, `api-restart`, `pg-restart`, `engine-netcut S` or
  `api-engine-cut S`. It works on staging only.
- `soak.sh --interval S`: appends one JSON line per interval to `testing/results/soak-*/soak.jsonl`.

Results go to `testing/results/`. Only `summary.md` there is tracked by git.

## Quick test runner

`testing/tools/quick.py` runs QUICK checks Q-03..Q-11 against staging (Q-01 gate and Q-02 testnet
round trip are run first, separately). It needs the testnet keys in the environment and an end time for
the Q-11 soak:

    set -a; . ./.env; set +a     # MAKERBOOK_TESTNET_API_KEY / _SECRET (never printed)
    python3 -I testing/tools/quick.py --results testing/results/quick-$(date -u +%Y%m%dT%H%M%SZ) --until 2026-12-20T09:00

Progress: `<results>/status.txt`; log: `<results>/quick.log`; result: `<results>/summary.md`.
Failures are recorded and the run continues; a secret/token in the logs stops it at once.
