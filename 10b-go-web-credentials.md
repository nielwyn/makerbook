# Step 10b — Credentials: AES-256-GCM key storage in the API, push to engine, UI settings page

## Goal
/api/credentials routes (C7) storing testnet API keys encrypted (AES-256-GCM) in exchange_credentials; the API pushes the newest credential to the engine via SetExchangeCredentials on create and after every engine (re)connect; a /settings page in the UI.

## Depends on
- Steps 08b and 09 merged: `cd api && go test ./...` (test DB) · `cd web && npm run check`
- contracts/C7-http-ws.md (Credential, CredentialIn, credentials routes), C8-env.md (MAKERBOOK_KEY_ENCRYPTION_KEY), C4-events-db.md (rule 9); schema table exchange_credentials (api/migrations/00001_init.sql).
- Engine RPC SetExchangeCredentials exists since step 07 (testnet must be true).

## Context
Notes from 08b/09/11:
- Register /api/credentials routes through the router's `protect` helper in httpapi/router.go, so auth and metrics wrapping apply automatically.
- Web (09): TypeScript only (01 §7). Use the existing lib/api.ts `api` client, lib/types.ts, ConfirmModal and fmt helpers; links use `resolve()` from $app/paths; decimals are sent as JSON strings. The checks from 09 apply: find *.js/*.mjs/*.cjs → empty; every .svelte has lang="ts".
- Test DB for this step: container makerbook-pg on port 55432 (no other agent runs in parallel).
- crypto.Box: key = base64-decode(MAKERBOOK_KEY_ENCRYPTION_KEY), must be exactly 32 bytes; required at API startup from this step (config.Load error otherwise). Seal(plaintext, aad) = nonce(12, crypto/rand) || AES-GCM ciphertext||tag; Open reverses; aad = credential id (16 UUID bytes). api_key and api_secret sealed separately.
- POST /api/credentials: CredentialIn validated (exchange "binance", label 1..100, api_key/api_secret 16..256 chars, [A-Za-z0-9]); insert with testnet=true, key_version 1; then push. Response Credential (no key material). Unique (user, exchange, label) → 409.
- GET lists Credential DTOs; DELETE /{id} removes the row → 204 (engine keeps keys until restart or next push; say so in the API response docs/comment).
- Push: newest binance credential of the user (bootstrap/single user) → decrypt → SetExchangeCredentials{exchange "binance", testnet true, api_key, api_secret} (3 s deadline). Triggered: after POST, on EventConsumer/StatusTracker transition to connected, and at startup. Failures logged without key material; not fatal.
- Logging: request bodies of credential routes are never logged (already true for all bodies); errors never include key bytes. Zero plaintext byte slices after use where practical.
- UI /settings: list (label, exchange, created, "testnet"), add form (label, API key, secret as type=password, autocomplete=off, cleared after submit), delete with ConfirmModal; banner "Testnet keys only — trade permission, no withdrawals". Nav link. api.ts: credentials.list/create/remove; types Credential, CredentialIn.

## Files
- api/internal/crypto/box.go (+_test) — new
- api/internal/config/config.go (+_test) — modify — KeyEncryptionKey (required)
- api/internal/store/queries/credentials.sql + api/internal/store/db/* (sqlc regen) + api/internal/store/credentials.go (+_test) — new/modify
- api/internal/httpapi/credentials.go (+_test), router.go — new/modify
- api/internal/grpcclient/credentials.go (+_test), status.go or events.go (connect hook) — new/modify
- api/cmd/api/main.go — modify — Box + startup push
- web/src/routes/settings/+page.svelte, web/src/lib/api.ts, web/src/lib/types.ts, web/src/routes/+layout.svelte (nav) — new/modify
Deps: Go stdlib crypto only. Web: none new.

## Interfaces
```go
// crypto
type Box struct{}; func NewBox(keyB64 string) (*Box, error)
func (b *Box) Seal(plaintext, aad []byte) ([]byte, error); func (b *Box) Open(sealed, aad []byte) ([]byte, error)
// grpcclient
func PushCredentials(ctx context.Context, e Engine, s *store.Store, box *crypto.Box, userID uuid.UUID) error
```
```ts
export interface Credential { id: string; exchange: 'binance'; label: string; testnet: true; created_ms: number }
export interface CredentialIn { exchange: 'binance'; label: string; api_key: string; api_secret: string }
```

## Tasks
1. Box + tests (round-trip; wrong aad fails; tampered byte fails; key ≠ 32 bytes rejected; nonce differs per Seal).
2. config KeyEncryptionKey + tests.
3. store credentials (insert/list/delete/newest) + DB tests (ciphertext ≠ plaintext in DB; testnet always true).
4. httpapi routes + tests (201/400/409/404/204; response never contains key material; captured logs contain neither key nor secret).
5. PushCredentials + connect hook + tests with testengine fake (push after create; push on reconnect; decrypt failure logged without secrets).
6. Web settings page + api.ts + types + tests for api.ts credentials calls.
7. Full checks.

## Acceptance
```
docker run --rm -d --name makerbook-pg -p 55432:5432 -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
cd api && test -z "$(gofmt -l .)" && go vet ./... && go test ./... && go test -race ./internal/crypto/... ./internal/grpcclient/...
cd api && sqlc diff
docker stop makerbook-pg
cd web && npm run lint && npm run check && npm test && npm run build
grep -rniE 'withdraw|transfer' api/internal web/src --include=*.go --include=*.ts --include=*.svelte | grep -v 'no withdrawals'   # empty
git diff main | grep -nE '(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}'                                                          # empty
```
Full-stack testnet smoke (run if testnet keys available; report): engine `--live` + MAKERBOOK_LIVE_ENABLED=true, API, web; add credentials in /settings; start a live DCA BTCUSDT 1m quote_amount "10"; a testnet order appears; restart engine → API reconciles, no duplicate fills. Document the 48 h soak procedure in the report.

## Out of scope
Key rotation/re-encryption tooling · multi-user credential selection · mainnet keys (DB CHECK forbids) · Rust changes (10a).
