# RUNBOOK — running makerbook (one operator)

Plain steps for the staging bot (Binance spot **testnet** only, no real money). Commands run from
the repo root. "Staging" = docker compose project `makerbook-staging`, started by `make staging-up`.

| What | Where |
|---|---|
| UI (HALT button on every page) | http://localhost:3100 (use `localhost`, not 127.0.0.1) |
| Grafana (dashboard, alerts) | http://localhost:3101, user `admin`, password `GRAFANA_ADMIN_PASSWORD` in `.env.staging` |
| Prometheus | http://localhost:9190 |
| API health (no login) | http://localhost:8180/api/health |
| Phone alerts | ntfy app, subscribed to the topic `MAKERBOOK_NTFY_TOPIC` in `.env.staging` |

## 1. Is it healthy?
1. `docker ps --filter name=makerbook-staging` — all 6 containers `Up … (healthy)`.
2. `curl -s localhost:8180/api/health` — `"status":"ok"`, `"connected":true`, `"halted":false`.
3. UI > Strategies: the ones you expect are `running`. Grafana > makerbook dashboard: candles move.
4. Full check (about 35 s, creates and deletes a paper strategy, halts and resumes once):
   `make smoke API=http://localhost:3100/api ENV_FILE=.env.staging` → `SMOKE PASS`.
   Note: the smoke halt also cancels every open testnet order and stops running strategies.

## 2. Alerts (ntfy) — what they mean, what to do
Each notification says what happened (first sentence) and what to do. `RESOLVED:` = it cleared.

| Alert | Means | Do |
|---|---|---|
| **Engine restarted while strategies were running** | Engine crashed, the host rebooted, or you redeployed. The API marked all strategies `stopped`; they do not restart by themselves. Testnet orders may still be open. | Planned redeploy: just start the strategies again. Otherwise: UI > HALT (cancels all open orders) > RESUME > start the strategies. Find the cause: `docker logs makerbook-staging-engine-1 --since 30m`. |
| **Strategies stopped** | Fewer strategies run now than at some point in the last hour. | You stopped them: ignore (clears within 1 h or when they run again). Otherwise UI > Strategies, read the error column (risk stop, exchange error, engine restart), fix, start again. |
| **Market data stale** | No trade / book update / candle from a feed (`testnet/btcusdt` or `public/btcusdt`) for 3+ min while strategies run. New entries are blocked. | Check internet and Binance status (the testnet goes down sometimes). `docker logs makerbook-staging-engine-1 --since 15m \| grep -i "market ws"`. Not back in 10 min: HALT. |
| **Engine halted** | Kill switch is on for 1+ min. | If you pressed it: fine. To trade again: RESUME, then start strategies. |
| **Engine disconnected** | The API cannot reach the engine (or the API is down) for 1+ min. | `docker ps`; restart what is down: `make staging-up`. Logs of engine and api. |
| **Bad engine events** | The API rejected malformed engine events; the UI may miss orders/fills. | Not urgent. `docker logs makerbook-staging-api-1 --since 15m \| grep "bad event"`; compare with testnet (`testing/tools/recon.py`). |
| **Tick → order p99 > 0.5 s** | Orders are being sent slowly. | Host overloaded? `top`, `free -h`. Clears by itself usually. |
| **Market WS lag p99 > 2 s** | Market data arrives late. | Clock: `timedatectl` (NTP synchronized: yes). Network. |

Test the phone path: Grafana > Alerting > Contact points > ntfy-phone > Test (or the receiver test
API, DISPATCH.md GOTCHAS). No notifications at all: `MAKERBOOK_NTFY_TOPIC` empty, or ntfy.sh down.

## 3. Kill switch
- **HALT**: red button in the UI top bar (every page) → confirm. Cancels every open order, stops
  every strategy, refuses new starts. Takes < 1 s. The halt survives an engine restart (the API
  re-sends it on reconnect).
- **RESUME**: same place. Strategies stay stopped; start the ones you want by hand.
- Without the UI: log in and call the API (the token is a secret; do not paste it anywhere):
  `POST /api/auth/login {"email","password"}` → `token`; then
  `POST /api/halt {"reason":"manual"}` with `Authorization: Bearer <token>` (same for `/api/resume`).
- Last resort (engine unreachable): open orders on https://testnet.binance.vision and cancel them there.

## 4. Restart / redeploy staging
- Restart one service: `docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.staging.yml -p makerbook-staging --env-file .env.staging restart api`
  (restarting the **engine** stops all strategies → you get the "Engine restarted" alert).
- Redeploy from main: `git pull --rebase`, then build **one image at a time** (host memory):
  `S="docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.staging.yml -p makerbook-staging --env-file .env.staging"`;
  `nice $S build engine && nice $S build api && nice $S build web && $S up -d --wait`.
  Then `make backup` first if the DB matters, `make smoke …` after, and start strategies again.
- Stop: `make staging-down` (keeps data). `make staging-reset` **deletes** DB, Grafana and Prometheus data.
- Never stop `chronohook-db` or `llama-server` (other projects on this host).

## 5. Backup and restore
- `make backup` — dump of the staging DB into `backups/makerbook-staging-<UTC>.dump`
  (gitignored, mode 600, newest 14 kept). Run it before every redeploy and about daily.
- `make restore-drill` — restores the newest dump into a throwaway postgres container (no network,
  removed afterwards), compares row counts with live, prints `PASS`/`FAIL`. Run monthly.
- Real restore (DB lost): `make staging-up` (fresh empty DB), then
  `docker compose … stop api`,
  `docker exec -i makerbook-staging-postgres-1 pg_restore -U makerbook -d makerbook --clean --if-exists --no-owner < backups/<file>.dump`,
  `docker compose … start api`. Same `.env.staging` needed (see below), else stored keys are unreadable.

### Offline copy of `.env` / `.env.staging`
These files hold the login, JWT secret, **credential encryption key** (without it the testnet keys in
the DB and in every backup are unreadable) and the ntfy topic. Keep one offline copy:
1. Copy to a USB stick (or an encrypted archive on it): `cp -p .env .env.staging /run/media/$USER/<stick>/makerbook/`
   (optionally `gpg -c` the files first). Store the stick at home, not with the laptop.
2. After any change (new `make staging-env`, key rotation), copy again.
3. Never: git (both are gitignored, keep it so), cloud sync folders (Dropbox, Google Drive,
   iCloud, Syncthing to a phone), chat, e-mail, screenshots. Keep `chmod 600`.
4. Backups in `backups/` can go on the same stick; they are useless without the env file.

## 6. Rotate the testnet API key
1. https://testnet.binance.vision → log in → *Generate HMAC_SHA256 Key* → copy key and secret
   (shown once). Trade-only; there is nothing to withdraw on testnet, and makerbook has no withdraw code.
2. UI > Settings > add credential (new label). The API encrypts it and pushes it to the engine at once.
3. Delete the old credential in Settings, then revoke the old key on testnet.binance.vision.
4. Update the local `.env` testnet keys (used by recon/killswitch tools) and the offline copy.
   Start a live strategy for a minute and check orders appear (UI > Orders).

## 7. Logs
- `docker logs makerbook-staging-<engine|api|web|postgres|grafana|prometheus>-1 --since 30m`
  (`-f` to follow). JSON lines; grep for `"level":"ERROR"` / `"WARN"`.
- Rotated by docker: max 5 × 10 MB per container; older lines are gone. Logs never contain keys or tokens.
- Metrics history: Prometheus volume `makerbook-staging_prometheus-data` (15 days).
- Test run results: `testing/results/` (gitignored).

## 8. Common failures
| Symptom | Fix |
|---|---|
| UI loads but live data / WS fails | Open http://localhost:3100, not 127.0.0.1 (WS origin check). |
| Port already in use on start | 5432 = chronohook-db, 8080 = llama-server: leave them; staging uses 3100/8180/3101/9190. |
| Build or test killed, agents die | Host low on memory: build images one at a time with `nice`, no parallel cargo builds. |
| Grafana container exits at start | `GRAFANA_ADMIN_PASSWORD` empty in the env file (`make staging-env` writes one). |
| Testnet errors `-1021` (timestamp) | Host clock off: `timedatectl`, enable NTP. |
| Testnet errors `-2015` / `-2014` (bad key) | Key revoked or testnet reset: rotate the key (section 6). |
| Strategy start "no testnet credentials" | No key in Settings, or the engine restarted before the API pushed it: wait 10 s, retry. |
| `make up` (normal stack) fails | `.env` only holds testnet keys now; run `make env` into a fresh file or use staging. |
| No phone alerts | `MAKERBOOK_NTFY_TOPIC` empty, or phone not subscribed; send a test from Grafana. |
