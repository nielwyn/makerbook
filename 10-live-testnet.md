# Step 10 — Live trading on Binance spot testnet: signed client, LiveExecutor, key encryption, reconciliation

## Goal
MODE_LIVE works end-to-end against testnet.binance.vision only: Binance testnet Exchange impl (signed REST + user-data stream), LiveExecutor (C3 Executor), engine wiring behind the live gate, API credential storage (AES-256-GCM) and push to the engine, UI settings page. Restart-safe: reconciliation emits any missed order/fill.

## Depends on
- Steps 02–09 merged: `cd engine && cargo test --workspace` · `cd api && go test ./...` · `cd web && npm run check`
- contracts/C1-vocab.md, C2-domain.md, C3-traits.md (Exchange, Executor), C4-events-db.md (rules 2, 4, 5, 6, 8), C7-http-ws.md (credentials routes), C8-env.md (BINANCE_TESTNET_*, KEY_ENCRYPTION_KEY, LIVE_ENABLED)
- Test-only env vars introduced here (never committed, never logged): MAKERBOOK_TESTNET_API_KEY, MAKERBOOK_TESTNET_API_SECRET (from testnet.binance.vision, "Generate HMAC_SHA256 Key").

## Context
Safety (hard):
- Trading base URLs must have host testnet.binance.vision / stream.testnet.binance.vision / ws-api.testnet.binance.vision. BinanceTestnet::new rejects anything else with MarketError::Config. No mainnet trading code path exists.
- No withdraw/transfer/convert/margin/futures endpoints. Only: GET /api/v3/time, /api/v3/exchangeInfo, /api/v3/depth, /api/v3/klines; signed POST/DELETE/GET /api/v3/order, GET /api/v3/openOrders, DELETE /api/v3/openOrders, GET /api/v3/myTrades, GET /api/v3/account; user-data stream.
- Credentials live only in engine memory (SetExchangeCredentials) and encrypted in DB. Debug impls print "***".

Signed REST: query string + `timestamp` (server-time offset from /api/v3/time, refreshed every 10 min) + `recvWindow=5000`; signature = hex(HMAC-SHA256(secret, query)); header X-MBX-APIKEY. Orders: newClientOrderId = ClientOrderId, type LIMIT|LIMIT_MAKER|MARKET, timeInForce for LIMIT, quantity/price as decimal strings already rounded by RiskManager, newOrderRespType=FULL. Map Binance status strings (NEW, PARTIALLY_FILLED, FILLED, CANCELED, REJECTED, EXPIRED, EXPIRED_IN_MATCH → expired, PENDING_CANCEL → keep previous status). Error -2010/-1013 etc. → ExchangeError::Rejected{code,message}; 429/418 → RateLimited (back off; never retry an order submit blindly).
Idempotent submit: on timeout/network error, GET /api/v3/order?origClientOrderId=… before deciding; found → use it; not found (code -2013) → resubmit once with the same client_order_id.
User-data stream: verify the current testnet mechanism at implementation time (spot WebSocket API `userDataStream.subscribe.signature` on wss://ws-api.testnet.binance.vision/ws-api/v3, or listenKey if still supported) and record which in the report. executionReport → Order update (+ Fill when x = TRADE: fill_id = t, price L, qty l, fee n, fee_asset N, liquidity m ? maker : taker). Reconnect with Backoff; after reconnect run reconciliation.
Reconciliation (LiveExecutor::reconcile, run at start and after each stream reconnect, plus every 60 s): open_orders(symbol) + my_fills(symbol, since = last seen fill ts or initial_position.updated_ms) → feed through OrderState; emit only changes (C4 persistence is idempotent, so duplicates are harmless).
Live market data: live strategies use BinanceMarketData configured with testnet URLs (testnet book/prices differ from mainnet).
Engine wiring: MODE_LIVE + gate on → credentials missing → FAILED_PRECONDITION "no testnet credentials"; else one LiveExecutor per symbol (shared by strategies on that symbol), testnet MarketFeed per (symbol, interval). Halt → DELETE /api/v3/openOrders per live symbol (counts reported), within the C4 1 s budget (timeout 900 ms; report unconfirmed as canceled_orders anyway and keep reconciling). Quote balance for live = min(strategy budget from API, account free quote).
API: crypto.Box with MAKERBOOK_KEY_ENCRYPTION_KEY (base64, exactly 32 bytes after decoding, required at startup from this step): Seal(plaintext, aad=credential id bytes) → nonce(12, crypto/rand) || ciphertext||tag; Open reverses. Routes per C7 (/api/credentials). After create, and after every engine (re)connect, decrypt the newest binance credential of the bootstrap user and call SetExchangeCredentials(testnet=true). DELETE removes the row (engine keeps keys until restart; document).
UI: /settings page: list credentials (label, created), add form (label, api key, api secret as password inputs, cleared after submit), delete with confirm modal; note "testnet only". Strategy form enables live only when engine_status.live_enabled.

## Files
Rust
- engine/Cargo.toml — modify — workspace deps hmac 0.12, sha2 0.10, hex 0.4
- engine/crates/market/src/binance/{sign.rs,trade.rs,user_stream.rs} — new — signing, BinanceTestnet (impl MarketData + Exchange), user-data stream
- engine/crates/market/src/{lib.rs,binance/mod.rs,binance/parse.rs} — modify — exports, executionReport/order/myTrades/account parsers
- engine/crates/market/tests/testnet.rs — new — #[ignore], needs MAKERBOOK_TESTNET_API_KEY/SECRET
- engine/crates/exec/src/live.rs + lib.rs — new/modify — LiveExecutor
- engine/crates/exec/tests/live_fake.rs — new — LiveExecutor against a fake Exchange (scripted)
- engine/bin/engine/src/{runtime.rs,server.rs,credentials.rs,config.rs} — modify — live wiring
- engine/bin/engine/tests/grpc.rs — modify — live gate/credential cases with fake Exchange
Go
- api/internal/crypto/box.go (+_test) — new
- api/internal/store/queries/credentials.sql, api/internal/store/db/* (regen), store credential methods — new/modify
- api/internal/httpapi/credentials.go (+_test), router.go — new/modify
- api/internal/grpcclient/credentials.go (+_test), events.go (call push on reconnect) — new/modify
- api/internal/config/config.go — modify — KeyEncryptionKey
Web
- web/src/routes/settings/+page.svelte, web/src/lib/api.ts (credentials), web/src/lib/types.ts, nav link — new/modify
Deps: Rust hmac, sha2, hex (+ existing). Go: stdlib crypto/aes, crypto/cipher, crypto/rand only. Web: none new.

## Interfaces
```rust
// market::binance::sign
pub fn sign_query(secret: &[u8], query: &str) -> String;                       // lowercase hex HMAC-SHA256
// market::binance::trade
#[derive(Clone)] pub struct TestnetCredentials { pub api_key: String, pub api_secret: String } // manual Debug "***"
pub struct BinanceTestnetConfig { pub rest_url: String, pub ws_url: String, pub ws_api_url: String, pub request_timeout_ms: u64 }
impl BinanceTestnetConfig { pub fn from_env() -> Result<Self, MarketError>; }   // C8 defaults; ws_api default wss://ws-api.testnet.binance.vision/ws-api/v3
pub struct BinanceTestnet;
impl BinanceTestnet { pub fn new(cfg: BinanceTestnetConfig, creds: TestnetCredentials) -> Result<Self, MarketError>; } // host allow-list
// impl MarketData + Exchange for BinanceTestnet
pub fn parse_execution_report(text: &str) -> Result<Option<(Order, Option<Fill>)>, ExchangeError>;
// exec::live
pub struct LiveExecutor;
impl LiveExecutor {
    pub async fn start(ex: std::sync::Arc<dyn Exchange>, symbol: Symbol, rules: SymbolRules, kill: KillSwitch, clock: std::sync::Arc<dyn Clock>, since_ms: TsMs) -> Result<std::sync::Arc<Self>, ExecError>;
    pub async fn reconcile(&self) -> Result<usize, ExecError>;   // number of changes emitted
    pub async fn shutdown(&self);
}
// impl Executor for LiveExecutor (mode() == Mode::Live)
```
```go
// crypto
type Box struct{}; func NewBox(keyB64 string) (*Box, error)
func (b *Box) Seal(plaintext, aad []byte) ([]byte, error); func (b *Box) Open(sealed, aad []byte) ([]byte, error)
```

## Tasks
1. sign.rs + test vector (Binance docs example: secret "NhqPtmdSJYdKjVHjA7PZj4Mge3R5YNiP1e3UZjInClVN65XAbvqqM6A7H5fATj0j", query "symbol=LTCBTC&side=BUY&type=LIMIT&timeInForce=GTC&quantity=1&price=0.1&recvWindow=5000&timestamp=1499827319559" → "c8db56825ae71d6d79447849e617115f4a920fa2acdcab2b053c4b2838bd6b71").
2. Host allow-list + tests (api.binance.com rejected, testnet accepted).
3. Parsers + fixtures (order FULL response, openOrders, myTrades, account, executionReport NEW/TRADE/CANCELED) + tests.
4. BinanceTestnet REST (Exchange impl) + time sync + idempotent submit logic (unit-tested with a mocked HTTP layer: a small trait over reqwest or a local test server via tokio TcpListener).
5. User-data stream + reconnect.
6. LiveExecutor + tests/live_fake.rs (submit idempotency after timeout, fill → events in C4 order, reconcile emits missed fill once, halted submit → Halted, cancel_all).
7. Engine wiring + grpc tests (gate off/on, missing credentials, credentials set → live strategy uses LiveExecutor with fake Exchange injected via Engine::new_with_exchange_factory or equivalent test hook; document the hook).
8. Go crypto Box + tests (round-trip, wrong AAD fails, tampered fails, bad key length); credentials store/routes/push + tests (API never returns keys; body not logged).
9. Web settings page + api.ts + check/lint/test.
10. Full checks + safety greps.

## Acceptance
```
cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd api && test -z "$(gofmt -l .)" && go vet ./... && go test ./...          # with MAKERBOOK_TEST_DATABASE_URL set (01 §10)
cd web && npm run lint && npm run check && npm test && npm run build
grep -rnE 'api\.binance\.com|stream\.binance\.com' engine/crates/market/src/binance/{trade,user_stream,sign}.rs engine/crates/exec/src/live.rs   # empty
grep -rniE 'withdraw|transfer|/sapi/' engine api/internal web/src --include=*.rs --include=*.go --include=*.ts --include=*.svelte                # empty
git diff main | grep -nE '(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}'                                                                         # empty (test vector from Binance docs is allowed; mark it)
```
Testnet (run if MAKERBOOK_TESTNET_API_KEY/SECRET are set; report result): `cd engine && cargo test -p makerbook-market --test testnet -- --ignored` (place LIMIT_MAKER far from market, query, cancel; account balances readable). Then full stack: engine with `--live` + MAKERBOOK_LIVE_ENABLED=true, API, add credentials in UI, start a live DCA BTCUSDT 1m with quote_amount "10", see a testnet order; restart engine; API reconciles, no duplicate fills, order states match testnet.
48 h soak (manual, after merge; not part of this step's pass/fail): document the procedure in the report.

## Out of scope
Mainnet trading (never in this plan) · other exchanges · key rotation tooling · OCO/stop orders · futures/margin.
