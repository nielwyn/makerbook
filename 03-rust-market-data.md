# Step 03 — Rust market data: Binance WS/REST, order book, candles

## Goal
Crate makerbook-market: Binance `MarketData` impl (WS trades/depth/1m klines with reconnect+backoff; REST depth/klines/exchangeInfo), synced local order book, `MarketFeed` → top-of-book + closed candles at any interval.

## Depends on
- engine workspace + makerbook-domain: `cd engine && cargo test -p makerbook-domain`
- contracts/C1-vocab.md, C2-domain.md, C3-traits.md (MarketData only), C8-env.md (BINANCE_WS_URL, BINANCE_REST_URL)

## Context
Endpoints (public market data; mainnet ok). Never call signed endpoints, /api/v3/order, /api/v3/account.
- WS combined: `{ws_url}/stream?streams=btcusdt@trade/btcusdt@depth@100ms/btcusdt@kline_1m` (lowercase symbol); frames `{"stream":..,"data":..}`
- GET {rest_url}/api/v3/depth?symbol=BTCUSDT&limit=1000
- GET {rest_url}/api/v3/klines?symbol&interval&startTime&endTime&limit (≤1000); rows `[openTime,"o","h","l","c","vol",closeTime,"quoteVol",trades,"tbBase","tbQuote","ignore"]`
- GET {rest_url}/api/v3/exchangeInfo?symbol= → PRICE_FILTER.tickSize, LOT_SIZE.stepSize/minQty, NOTIONAL.minNotional (fallback MIN_NOTIONAL.minNotional)

Fixtures (use verbatim):
```json
{"e":"trade","E":1700000000123,"s":"BTCUSDT","t":3245123,"p":"37000.10","q":"0.00150","T":1700000000120,"m":true,"M":true}
{"e":"depthUpdate","E":1700000000200,"s":"BTCUSDT","U":1001,"u":1005,"b":[["36999.90","1.200"],["36999.00","0"]],"a":[["37000.20","0.500"]]}
{"e":"kline","E":1700000060000,"s":"BTCUSDT","k":{"t":1700000000000,"T":1700000059999,"s":"BTCUSDT","i":"1m","f":100,"L":200,"o":"37000.00","c":"37010.00","h":"37020.00","l":"36990.00","v":"12.5","n":101,"x":true,"q":"462600.0","V":"6.1","Q":"225700.0","B":"0"}}
{"lastUpdateId":1000,"bids":[["36999.90","1.000"]],"asks":[["37000.20","0.400"]]}
```
Parse numbers from strings with Decimal::from_str_exact. m = buyer_is_maker; x = closed; interval via Interval::from_str.

Book sync (L = local update id):
1. open stream, buffer diffs 2. fetch snapshot; if snapshot.last_update_id + 1 < first buffered U → refetch 3. drop diffs with u ≤ last_update_id 4. first remaining must have U ≤ last_update_id+1 ≤ u else resync 5. L = last_update_id; per diff: u ≤ L ignore; U > L+1 gap → resync; else apply (qty 0 removes), L = u 6. on Err(Disconnected) → resync from 1.

Reconnect: backoff 250 ms ×2 → max 30 s; reset after 60 s connected. 24 h server disconnect = normal reconnect. Keep reading so pongs flush. Exactly one Err(Disconnected) per outage, before the new connection's first event.

## Files
- engine/Cargo.toml — modify — add member "crates/market" + new workspace deps
- engine/crates/market/Cargo.toml — new — package makerbook-market
- engine/crates/market/src/{lib,error,backoff,book,candles,feed}.rs — new
- engine/crates/market/src/binance/{mod,parse,ws}.rs — new
- engine/crates/market/tests/fixtures/*.json — new (above + exchangeInfo sample)
- engine/crates/market/tests/feed.rs — new — MarketFeed vs scripted fake MarketData
- engine/crates/market/tests/live.rs — new — #[ignore] live smoke
- engine/crates/market/examples/tail.rs — new — `tail <SYMBOL> <interval> <secs>`
Deps: makerbook-domain (path), tokio [rt-multi-thread,macros,sync,time,net], tokio-tungstenite (rustls webpki), tokio-stream, futures-util, reqwest (no default features; json + rustls), serde, serde_json, rust_decimal, thiserror, tracing, async-trait. Dev: tokio [test-util], rust_decimal_macros, tracing-subscriber (example).

## Interfaces
```rust
// error.rs
#[derive(Debug, thiserror::Error)] #[non_exhaustive]
pub enum MarketError { #[error("config: {0}")] Config(String), #[error(transparent)] Exchange(#[from] ExchangeError) }

// backoff.rs — deterministic, no jitter
pub struct Backoff;
impl Backoff { pub fn new(initial_ms: u64, max_ms: u64) -> Self; pub fn next_delay_ms(&mut self) -> u64; pub fn reset(&mut self); } // 250,500,1000…cap

// binance/mod.rs
#[derive(Debug, Clone)] pub struct BinanceConfig { pub ws_url: String, pub rest_url: String, pub request_timeout_ms: u64 }
impl BinanceConfig { pub fn from_env() -> Result<Self, MarketError>; } // C8 defaults, timeout 10_000
pub struct BinanceMarketData;
impl BinanceMarketData { pub fn new(cfg: BinanceConfig) -> Result<Self, MarketError>; }
#[async_trait::async_trait] impl MarketData for BinanceMarketData {} // exchange() == "binance"

// binance/parse.rs — pure
pub fn parse_stream_message(text: &str) -> Result<Option<MarketEvent>, ExchangeError>; // None = ignorable (acks)
pub fn parse_depth_snapshot(symbol: &Symbol, body: &str) -> Result<BookSnapshot, ExchangeError>;
pub fn parse_klines(symbol: &Symbol, interval: Interval, body: &str, now_ms: TsMs) -> Result<Vec<Candle>, ExchangeError>; // drops close_time_ms >= now_ms
pub fn parse_symbol_rules(symbol: &Symbol, body: &str) -> Result<SymbolRules, ExchangeError>;
pub fn map_http_error(status: u16, retry_after_s: Option<u64>, body: &str) -> ExchangeError; // 429/418 RateLimited, 5xx Network, 4xx Rejected

// book.rs
pub struct OrderBook; // symbol, last_update_id, BTreeMap<Price,Qty> per side
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum ApplyOutcome { Applied, Ignored }
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BookError { #[error("gap: expected first_update_id <= {expected}, got {got}")] Gap { expected: u64, got: u64 }, #[error("book not synced")] NotSynced }
impl OrderBook {
    pub fn new(symbol: Symbol) -> Self;
    pub fn apply_snapshot(&mut self, snap: &BookSnapshot);
    pub fn apply_diff(&mut self, diff: &DepthUpdate) -> Result<ApplyOutcome, BookError>; // rule 5
    pub fn last_update_id(&self) -> u64;
    pub fn best_bid(&self) -> Option<BookLevel>;
    pub fn best_ask(&self) -> Option<BookLevel>;
    pub fn top_of_book(&self, ts_ms: TsMs) -> Option<TopOfBook>;
    pub fn depth(&self, levels: usize) -> (Vec<BookLevel>, Vec<BookLevel>); // best first
}
pub struct BookSync; // rules 1–6, pure
#[derive(Debug, Clone, PartialEq, Eq)] pub enum SyncAction { None, FetchSnapshot }
impl BookSync {
    pub fn new(symbol: Symbol) -> Self;
    pub fn on_diff(&mut self, diff: DepthUpdate) -> SyncAction;
    pub fn on_snapshot(&mut self, snap: BookSnapshot) -> SyncAction;
    pub fn on_disconnect(&mut self) -> SyncAction;
    pub fn is_synced(&self) -> bool;
    pub fn book(&self) -> Option<&OrderBook>; // Some only when synced
}

// candles.rs — closed 1m → closed target; M1 passthrough
pub struct CandleAggregator;
impl CandleAggregator {
    pub fn new(symbol: Symbol, target: Interval) -> Self;
    /// Ignores unclosed/out-of-order. Emits on the window's last 1m, or when a later window's 1m arrives (gap → partial).
    pub fn push(&mut self, one_minute: &Candle) -> Option<Candle>;
}

// feed.rs
pub struct MarketFeed;
impl MarketFeed {
    pub async fn start(md: std::sync::Arc<dyn MarketData>, symbol: Symbol, interval: Interval) -> Result<MarketFeedHandle, MarketError>;
}
pub struct MarketFeedHandle;
impl MarketFeedHandle {
    pub fn top_of_book(&self) -> tokio::sync::watch::Receiver<Option<TopOfBook>>; // None while unsynced
    pub fn subscribe_candles(&self) -> tokio::sync::broadcast::Receiver<Candle>;  // closed, feed interval
    pub fn subscribe_trades(&self) -> tokio::sync::broadcast::Receiver<Trade>;
    pub fn depth(&self, levels: usize) -> (Vec<BookLevel>, Vec<BookLevel>);
    pub async fn shutdown(self);
}
```

## Tasks
1. Register crate/deps, empty lib; `cargo check -p makerbook-market`.
2. Backoff + tests.
3. parse.rs + fixtures + tests per fn (malformed → Decode; unclosed kline).
4. OrderBook + tests (snapshot, apply, qty 0 removes, ignored old diff, gap).
5. BookSync + tests (buffer pre-snapshot, stale snapshot → FetchSnapshot, bridging rule, gap → FetchSnapshot, disconnect → resync).
6. CandleAggregator + tests (5m from five 1m: O first, H max, L min, C last, volumes/trades summed, open aligned, close = open+5m−1; gap partial; M1 passthrough; unclosed ignored).
7. ws.rs + BinanceMarketData; unit-test URL/query building offline.
8. MarketFeed + tests/feed.rs with fake MarketData: tob after sync; gap → 2nd snapshot; Disconnected → resync; candles at requested interval.
9. tests/live.rs (#[ignore]), examples/tail.rs.
10. fmt, clippy, docs.

## Acceptance
```
cd engine && cargo fmt --check
cd engine && cargo clippy -p makerbook-market --all-targets -- -D warnings
cd engine && cargo test -p makerbook-market
cd engine && cargo test -p makerbook-domain
grep -rnE '\bf(32|64)\b' engine/crates/market/src                                                    # empty
grep -rnE '/api/v3/(order|account|myTrades)|X-MBX-APIKEY|signature=' engine/crates/market            # empty
```
Network (run, report result; not required to pass): `cd engine && cargo test -p makerbook-market --test live -- --ignored` and `cd engine && cargo run -p makerbook-market --example tail -- BTCUSDT 1m 20` → synced tob (bid < ask) ≥1/s for 20 s, exit 0.

## Out of scope
Trading/signed/user-data/keys (10) · other exchanges · persisting candles (08) · dump import (05) · gRPC, metrics, tob throttling (07, 11).
