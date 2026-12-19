# Step 10a — Rust live trading on Binance spot testnet: signed client, user-data stream, LiveExecutor, engine wiring

## Goal
MODE_LIVE in the engine works against testnet.binance.vision only: BinanceTestnet (MarketData + Exchange), LiveExecutor (C3 Executor) with idempotent submit and reconciliation, wired into the engine behind the live gate using credentials from SetExchangeCredentials.

## Depends on
- Step 07 merged: `cd engine && cargo test --workspace`
- contracts/C1-vocab.md, C2-domain.md, C3-traits.md (Exchange, Executor), C4-events-db.md (rules 2, 6, 8, 9), C8-env.md (BINANCE_TESTNET_*, LIVE_ENABLED)
- Test-only env vars introduced here (never committed/logged): MAKERBOOK_TESTNET_API_KEY, MAKERBOOK_TESTNET_API_SECRET.

## Context
Notes from step 07 (read engine/bin/engine/src/{runtime,server,credentials}.rs before wiring): feeds + paper executors are keyed per (symbol, interval); Credentials (binance+testnet only, redacted Debug) is already stored by SetExchangeCredentials; MODE_LIVE with gate on currently returns UNIMPLEMENTED — replace that branch; tests use serve_with_listener + FakeMarketData in tests/grpc.rs; on halt each strategy task cancels its own orders while cancel_all runs on every executor; executor submit errors surface as risk_rejected.
Safety (hard):
- Trading/stream hosts allow-list: testnet.binance.vision, stream.testnet.binance.vision, ws-api.testnet.binance.vision. BinanceTestnet::new rejects others (MarketError::Config). No mainnet trading path.
- Endpoints allowed: GET /api/v3/time, /api/v3/exchangeInfo, /api/v3/depth, /api/v3/klines; signed POST/DELETE/GET /api/v3/order, GET /api/v3/openOrders, DELETE /api/v3/openOrders, GET /api/v3/myTrades, GET /api/v3/account; user-data stream. Nothing else (no /sapi, withdraw, transfer, convert, margin, futures).
- Credentials only in memory; Debug prints "***"; never in logs/errors.
Signed REST: query + timestamp (server offset from /api/v3/time, refreshed every 10 min) + recvWindow=5000; signature = hex(HMAC-SHA256(secret, query)); header X-MBX-APIKEY. Orders: newClientOrderId = ClientOrderId; type LIMIT|LIMIT_MAKER|MARKET; timeInForce only for LIMIT; quantity/price strings as given (already rounded); newOrderRespType=FULL. Status map: NEW, PARTIALLY_FILLED, FILLED, CANCELED, REJECTED, EXPIRED, EXPIRED_IN_MATCH→expired; PENDING_CANCEL → keep previous. Error codes → ExchangeError::Rejected{code,message}; 429/418 → RateLimited (back off; never blind-retry a submit).
Idempotent submit: timeout/network error → GET /api/v3/order?origClientOrderId; found → use it; -2013 not found → resubmit once with the same id.
User-data stream: verify the current testnet mechanism (spot WS API `userDataStream.subscribe.signature` on wss://ws-api.testnet.binance.vision/ws-api/v3, or listenKey if still supported); record which in the report. executionReport → Order (+ Fill when x=TRADE: fill_id=t, price L, qty l, fee n, fee_asset N, liquidity m→maker else taker). Reconnect with Backoff, then reconcile.
LiveExecutor::reconcile at start, after each stream reconnect, every 60 s: open_orders + my_fills(since last seen fill ts or since_ms) through OrderState; emit only changes (API persistence is idempotent).
Engine wiring: MODE_LIVE + gate on → no credentials → FAILED_PRECONDITION "no testnet credentials"; else one LiveExecutor per symbol (shared), testnet MarketFeed per (symbol, interval) (testnet prices differ from mainnet), since_ms = initial_position.updated_ms or now − 24 h. Quote available for risk = min(strategy budget from StartStrategy, account free quote − reserved). Halt → DELETE /api/v3/openOrders per live symbol within the C4 1 s budget (900 ms timeout; unconfirmed still counted; reconcile continues). SetExchangeCredentials replaces credentials; running live executors pick up new keys on next request.

## Files
- engine/Cargo.toml — modify — workspace deps hmac 0.12, sha2 (existing), hex 0.4
- engine/crates/market/src/binance/{sign.rs, trade.rs, user_stream.rs} — new
- engine/crates/market/src/{lib.rs, binance/mod.rs, binance/parse.rs} — modify — exports + order/myTrades/account/executionReport parsers
- engine/crates/market/tests/fixtures/{order_full,open_orders,my_trades,account,exec_report_new,exec_report_trade,exec_report_canceled}.json — new
- engine/crates/market/tests/testnet.rs — new — #[ignore], uses MAKERBOOK_TESTNET_API_KEY/SECRET
- engine/crates/exec/src/{live.rs, lib.rs} — new/modify
- engine/crates/exec/tests/live_fake.rs — new — LiveExecutor vs scripted fake Exchange
- engine/bin/engine/src/{runtime.rs, server.rs, credentials.rs, config.rs, lib.rs} — modify — live wiring + test hook for injecting an Exchange factory
- engine/bin/engine/tests/grpc.rs — modify — live cases
Deps: hmac, sha2, hex (+ existing).

## Interfaces
```rust
// market::binance::sign
pub fn sign_query(secret: &[u8], query: &str) -> String;   // lowercase hex HMAC-SHA256
// market::binance::trade
#[derive(Clone)] pub struct TestnetCredentials { pub api_key: String, pub api_secret: String } // manual Debug "***"
#[derive(Debug, Clone)] pub struct BinanceTestnetConfig { pub rest_url: String, pub ws_url: String, pub ws_api_url: String, pub request_timeout_ms: u64 }
impl BinanceTestnetConfig { pub fn from_env() -> Result<Self, MarketError>; } // C8 defaults; ws_api default wss://ws-api.testnet.binance.vision/ws-api/v3
pub struct BinanceTestnet;
impl BinanceTestnet { pub fn new(cfg: BinanceTestnetConfig, creds: TestnetCredentials) -> Result<Self, MarketError>; } // host allow-list
// impl MarketData + Exchange for BinanceTestnet
pub fn parse_execution_report(text: &str) -> Result<Option<(Order, Option<Fill>)>, ExchangeError>;
// exec::live
pub struct LiveExecutor;
impl LiveExecutor {
    pub async fn start(ex: std::sync::Arc<dyn Exchange>, symbol: Symbol, rules: SymbolRules, kill: KillSwitch, clock: std::sync::Arc<dyn Clock>, since_ms: TsMs) -> Result<std::sync::Arc<Self>, ExecError>;
    pub async fn reconcile(&self) -> Result<usize, ExecError>;
    pub async fn shutdown(&self);
}
// impl Executor for LiveExecutor (mode() == Mode::Live)
// engine bin: document the test hook (e.g. Engine::new_with(config, md, clock, exchange_factory: Arc<dyn Fn(&TestnetCredentials) -> Result<Arc<dyn Exchange>, MarketError> + Send + Sync>)).
```

## Tasks
1. sign.rs + Binance doc test vector: secret "NhqPtmdSJYdKjVHjA7PZj4Mge3R5YNiP1e3UZjInClVN65XAbvqqM6A7H5fATj0j", query "symbol=LTCBTC&side=BUY&type=LIMIT&timeInForce=GTC&quantity=1&price=0.1&recvWindow=5000&timestamp=1499827319559" → "c8db56825ae71d6d79447849e617115f4a920fa2acdcab2b053c4b2838bd6b71" (mark it as the public doc vector).
2. Host allow-list + tests (api.binance.com rejected; testnet accepted).
3. Parsers + fixtures + tests.
4. BinanceTestnet REST + time sync + idempotent submit (tests via a local tokio TcpListener HTTP stub: timeout then found; timeout then -2013 → one resubmit; 429 → RateLimited, no resubmit).
5. User-data stream + reconnect.
6. LiveExecutor + tests/live_fake.rs (fill → events in C4 order; reconcile emits a missed fill once; halted submit → Halted; cancel_all).
7. Engine wiring + grpc tests (gate off → FAILED_PRECONDITION; gate on + no creds → FAILED_PRECONDITION; creds set + fake Exchange → live strategy places an order and events flow; testnet=false creds → INVALID_ARGUMENT; Halt cancels live orders < 1 s).
8. fmt, clippy, full tests, safety greps.

## Acceptance
```
cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
grep -rnE 'api\.binance\.com|stream\.binance\.com' engine/crates/market/src/binance/{trade,user_stream,sign}.rs engine/crates/exec/src/live.rs   # empty
grep -rniE 'withdraw|transfer|/sapi/' engine --include=*.rs                                                                                     # empty
git diff main -- engine | grep -nE '(api_?key|secret)\s*[:=]\s*"[A-Za-z0-9]{16,}' | grep -v 'NhqPtmdSJYdKjVHjA7PZj4Mge3R5YNiP1e3UZjInClVN65XAbvqqM6A7H5fATj0j'   # empty
```
Testnet (run if MAKERBOOK_TESTNET_API_KEY/SECRET set; report): `cd engine && cargo test -p makerbook-market --test testnet -- --ignored` (LIMIT_MAKER far from market → query → cancel; balances readable).

## Out of scope
Go/web credential storage + push (10b) · mainnet (never) · other exchanges · OCO/stop · futures/margin · 48 h soak (manual, after 10b).
