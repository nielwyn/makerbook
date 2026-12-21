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
| **Engine restarted while strategies were running** | Engine crashed, the host rebooted, or you redeployed. Strategies that were running are **auto-resumed** within a few minutes (not ones you stopped, not errored ones, never while halted); trend_vol then applies the latest missed daily close. Check each strategy's message: "auto-resumed after engine restart" = fine. If it says "not auto-resumed" or "auto-resume failed" (separate alert), read the reason and start it by hand. Unexpected restart: also check the cause. Find the cause: `docker logs makerbook-staging-engine-1 --since 30m`. |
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
  (restarting the **engine** briefly stops strategies → you get the "Engine restarted" alert; they auto-resume).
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

## 9. Prod (real money)
Approved 2026-12-20 ("yes, approve real money with $25 cap"). Binance spot **mainnet**, compose
project `makerbook-prod`: UI http://localhost:3200, API http://localhost:8280/api/health
(`"venue":"mainnet"`), Grafana http://localhost:3201, Prometheus http://localhost:9290. Own DB
volume (`makerbook-prod_pgdata`). Staging/testnet are untouched. Every page shows a red
**MAINNET — REAL MONEY** banner.

Compiled limits (the engine enforces them; the API repeats them with friendly errors):
- Live only `trend_vol` on `BTCUSDT`, one live strategy at a time, `initial_quote_balance` ≤ 25.
- At most **25 USDT at risk** across all strategies: position value at the last close + open buy
  orders + the new buy. A buy above that is refused (`risk_rejected`, "mainnet cap"). Sells
  (exits) are always allowed. `MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE` in `.env.prod` can only lower it.
- The bot never uses more than its own allocation, even if the account holds more. Still: keep only
  about 30 USDT on the account.
- Paper strategies work as usual on this stack.

### 1. Create the Binance API key (on www.binance.com, logged in, 2FA on)
1. Profile → API Management → Create API → "System generated" (HMAC). Label e.g. `makerbook`.
2. Edit restrictions: **Enable Reading** + **Enable Spot & Margin Trading** only. Withdrawals OFF,
   Margin OFF, Futures OFF, Universal Transfer OFF, Options OFF.
3. **Restrict access to trusted IPs only**: add this machine's public IP (`curl -s ifconfig.me`).
   Without it the engine refuses the key. If your home IP changes, the key stops working: the
   hourly check fails → engine halts + `[PROD]` alert; add the new IP on Binance, then save the key
   again in Settings.
4. Profile → Settings / Dashboard: **turn OFF "Using BNB to pay for fees"** (fees then come out of
   BTC/USDT, which the bot accounts for).
5. Copy key + secret straight into the prod UI (step 3 below). Never into a file, chat or terminal.

### 2. Start prod
1. `make prod-env` (once): writes `.env.prod` with fresh secrets, `MAKERBOOK_VENUE=mainnet`,
   `MAKERBOOK_ALLOW_MAINNET=1`, the ntfy topic from `.env.staging` (alerts titled `[PROD] …`).
   No exchange keys. Back it up offline like `.env.staging` (section 5).
2. `make prod-up` (builds `:prod` images; one at a time with `nice` if memory is tight).
3. Check http://localhost:8280/api/health shows `"venue":"mainnet"` and the UI shows the banner.
   Log in with `MAKERBOOK_BOOTSTRAP_EMAIL` / `_PASSWORD` from `.env.prod`.

### 3. Enter the key
Settings → Exchange credentials → label + key + secret → Save. The engine calls Binance's
read-only key-permission endpoint and refuses (key not saved, reason shown) unless: withdrawals off,
internal/universal transfer off, margin off, futures off, spot trading on, IP-restricted. It re-checks
every hour; a failure halts trading and sends an "Engine halted" `[PROD]` alert.

### 4. Start trend_vol with ≤ 25 USDT
Strategies → New: kind `trend_vol`, symbol `BTCUSDT`, interval `1d`, mode `live`, params as the paper
trial (sma 50, target_vol 0.4, vol_lookback 30, band 0.10), initial quote balance **≤ 25**, risk
limits small (e.g. max order 25, max position 25). Save → Start. Watch Orders/Fills.
It trades at most once a day (daily close, UTC). Expect long periods with no order.

### 5. Kill switch
HALT (top bar) cancels open orders and stops the strategy, exactly as in section 3. Last resort
(UI/engine down): on www.binance.com → Orders → Open orders → cancel; and delete the API key.

### 6. Stop and take the money out (manually, on www.binance.com)
The bot cannot move funds and never will. To stop for good:
1. UI: stop the strategy (cancel open orders) or HALT.
2. Optional: on www.binance.com Spot → BTC/USDT, sell the BTC yourself.
3. API Management → delete the `makerbook` key.
4. `make prod-backup` (keeps the trade history), then `make prod-down`.
5. Withdraw from Wallet → Spot → Withdraw (with 2FA) as you normally would.

### Prod files
- Backups: `make prod-backup` → `backups/makerbook-prod-*.dump` (needs `.env.prod`'s
  `MAKERBOOK_KEY_ENCRYPTION_KEY` to read the stored key; deleting the key on Binance makes it useless).
- Logs: `docker logs makerbook-prod-engine-1 --since 30m` (keys never logged).
- Anything beyond this approval (more money, other strategies/symbols) needs a new approval.

## 10. Lab (paper forward test)
**What:** UI > **Lab** (`/lab`) lists every strategy (live and paper) with its return since the
day it was created, the coin's buy-and-hold return over the **same** days, max drawdown, trades,
current coin exposure, a daily equity chart (each strategy vs dashed B&H) and a "live vs paper
twin" row. A health strip on top shows engine connected, venue, halted, live market-data age,
latest stored candle and (mainnet) the key check, so you don't need Grafana for a quick look.
Data: `GET /api/lab/summary` (computed from fills + stored candles; nothing new is stored).

**How to read it:** forward test = honest out-of-sample evidence. Judge after **months, not
days**; daily strategies trade rarely. A variant that holds USDT while the coin falls should show
a smaller drawdown than B&H; that is the expected benefit (see docs/research/SUMMARY.md), not
extra profit. "Key check: ok" means no failure was reported (the engine re-checks hourly).

**Set up the variants** (paper, 1000 USDT each; never touches live strategies, refuses if a lab
name is live):
`python3 testing/tools/lab_setup.py --api http://localhost:8280/api --env-file .env.prod --dry-run`
then the same without `--dry-run`. Re-running is safe (starts stopped variants, changes nothing
else). Variants: `lab-tv-20d`, `lab-tv-50d-twin` (copies the live params), `lab-tv-100d`,
`lab-tv-200d`, `lab-tv-50d-eth` (ETHUSDT).

**Add a variant:** add a line to `LAB` in `testing/tools/lab_setup.py` and run it with
`--only <name>` (or create a paper strategy in the UI). **Remove one:** UI > Strategies > stop it >
delete it (it disappears from the lab; its order history stays in Orders). Paper strategies never count toward the mainnet
25 USDT cap.
