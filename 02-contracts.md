# Step 02 — Contracts: proto, domain types, Postgres schema

This file has two jobs:

1. **Step 02 instructions** (Goal → Out of scope): the work the step-02 agent does.
2. **The contracts** (§C1–§C8): the shared definitions every later step depends on. Later step files name the sections they need under **Depends on** (e.g. "02 §C2, §C5"). Read only those.

If any other step file disagrees with a §C section, the §C section wins (AGENTS.md). Changing a contract after step 02 is done requires stopping and reporting.

---

## Goal

Create the three single sources of truth: `proto/engine.proto`, the `makerbook-domain` Rust crate, and the first goose migration `api/migrations/00001_init.sql`. They must match §C1–§C6 exactly, and the repo must build and test green.

## Depends on

- Step 00: `00-overview.md` (naming table, layout).
- Step 01: `01-conventions.md` (all of it).
- Tools on `PATH`: `cargo` with a stable toolchain ≥ 1.88 (`rustup` reads `engine/rust-toolchain.toml`), `protoc` ≥ 25, `goose` v3, `psql`, `docker` (for the throwaway Postgres).

## Inputs / context

- Everything you need is in §C1–§C6 below. §C7 and §C8 are for later steps; don't implement them here, but don't contradict them either.
- The proto in §C5 and the SQL in §C6 are **final text**: copy them byte-for-byte. Acceptance checks this with `diff`.
- The Rust in §C2/§C3 gives the **exact public API** of `makerbook-domain`. You write the bodies, the private helpers, the trait impls (`Display`, `FromStr`, serde) and the tests.

## Files to create/modify

| Path | New/modify | Purpose |
|---|---|---|
| `proto/engine.proto` | new | §C5, verbatim |
| `api/migrations/00001_init.sql` | new | §C6, verbatim |
| `engine/rust-toolchain.toml` | new | `[toolchain] channel = "stable"`, `components = ["rustfmt", "clippy"]` |
| `engine/Cargo.toml` | new | virtual workspace, `members = ["crates/domain"]`, `resolver = "2"`, `[workspace.package]` (`edition = "2021"`, `rust-version = "1.88"`, `license = "MIT"`), `[workspace.dependencies]` for the crates below |
| `engine/crates/domain/Cargo.toml` | new | package `makerbook-domain` |
| `engine/crates/domain/src/lib.rs` | new | module declarations + flat re-exports |
| `engine/crates/domain/src/{error,symbol,time,market,order,position,rules,strategy,event,backtest,exchange}.rs` | new | one module per §C2 block |

`makerbook-domain` dependencies (and nothing else):
- normal: `rust_decimal` (`features = ["serde"]`), `serde` (`derive`), `thiserror` 2, `uuid` 1 (`v4`, `v7`, `serde`), `async-trait` 0.1, `futures-core` 0.3
- dev: `rust_decimal_macros` 1, `serde_json` 1

The root `.gitignore` already exists. Don't touch it.

## Interfaces

All of §C2 and the trait definitions `MarketData` and `Exchange` in §C3. `Strategy` and `Executor` in §C3 are implemented in steps 04 and 06, **not** here.

## Tasks

1. Create `proto/engine.proto` from §C5. Run `protoc --proto_path=proto --descriptor_set_out=/dev/null proto/engine.proto`.
2. Create `api/migrations/00001_init.sql` from §C6. Start the dev Postgres (01 §10) and run goose `up` → `down-to 0` → `up`.
3. Create `engine/rust-toolchain.toml`, `engine/Cargo.toml` and an empty `makerbook-domain` crate. `cargo check -p makerbook-domain`.
4. `error.rs`, `symbol.rs`, `time.rs` + tests.
5. `order.rs` (enums, `ClientOrderId`, `OrderStatus::can_transition_to`, `OrderRequest`, `Order`, `Fill`) + tests.
6. `market.rs`, `rules.rs` + tests.
7. `strategy.rs`, `position.rs` + tests.
8. `event.rs`, `backtest.rs`, `exchange.rs` + tests (serde round-trips; a compile-time check that `dyn MarketData` and `dyn Exchange` are object-safe).
9. `lib.rs` re-exports, doc comments on every public item, `cargo fmt`, `cargo clippy`.

### Behaviour that must be covered by tests

| Area | Must test |
|---|---|
| Vocabulary | For **every** enum in §C1: `as_str()` == serde JSON string == `FromStr` input, for every variant; an unknown string → `DomainError::InvalidEnum` |
| `Symbol` | `parse("BTCUSDT")` → base `BTC`, quote `USDT`; `ETHBTC`, `USDCUSDT` split correctly; lower case, `BTC-USDT`, `USDT` (no base), `XYZ` (no known quote) are errors; serde is the plain string `"BTCUSDT"` |
| `Interval` | `duration_ms` for all six; `align` floors (incl. a negative ts and an already-aligned ts); `1d` aligns to 00:00 UTC |
| `ClientOrderId` | `new_random()` and `deterministic(..)` both match `^[A-Za-z0-9_-]{1,36}$`; `deterministic` is stable for the same input and differs by seq; `parse` rejects 37 chars and `"a b"` |
| `OrderStatus` | the full transition table in §C1 (every allowed pair → true, a sample of forbidden pairs → false, terminal states allow nothing) |
| `StrategyState` | the transition table in §C1 |
| `SymbolRules` | buy price rounds down, sell rounds up, qty rounds down; `validate` rejects off-tick price, off-step qty, qty < min_qty, notional < min_notional; `new` rejects a zero tick/step |
| `FeeSchedule` | `fee(dec!(1000), Maker)` with 10 bps = `1`; 7.5 bps works; taker uses taker bps |
| `TopOfBook::mid` | exact decimal mid |
| `Position::apply_fill` | buy-buy weighted average; partial sell realizes P&L and keeps avg; full sell → qty 0 and avg 0; oversell → `Oversell` and the position is unchanged; quote-asset fee lowers `realized_pnl` and raises `fees_paid_quote`; base-asset fee lowers qty; other-asset fee changes nothing; wrong symbol → `SymbolMismatch`; results rounded to 18 dp half away from zero |
| `RiskLimits` / params | `validate()` accepts the examples in §C2 and rejects each bad field; params JSON with an unknown field fails to deserialize |
| serde | round-trip `Order`, `Fill`, `Signal` (all three `SignalSize` variants), `EngineEvent` (every `EventPayload` variant), `BacktestMetrics`; decimals serialize as JSON strings; `EventPayload::kind()` matches the serialized `"kind"` |
| `ExchangeError::is_retryable` | true for `Network`, `Timeout`, `RateLimited`, `Disconnected`; false for the rest |

## Acceptance criteria

Run from the repo root.

```
# 1. proto is valid and verbatim
protoc --proto_path=proto --descriptor_set_out=/dev/null proto/engine.proto
diff <(awk '/^```proto$/{f=1;next} /^```$/{f=0} f' 02-contracts.md) proto/engine.proto

# 2. migration is verbatim, applies, rolls back, re-applies; 12 tables
diff <(awk '/^```sql$/{f=1;next} /^```$/{f=0} f' 02-contracts.md) api/migrations/00001_init.sql
docker run --rm -d --name makerbook-pg -p 55432:5432 \
  -e POSTGRES_USER=makerbook -e POSTGRES_PASSWORD=makerbook -e POSTGRES_DB=makerbook postgres:17
export MAKERBOOK_TEST_DATABASE_URL='postgres://makerbook:makerbook@127.0.0.1:55432/makerbook?sslmode=disable'
goose -dir api/migrations postgres "$MAKERBOOK_TEST_DATABASE_URL" up
goose -dir api/migrations postgres "$MAKERBOOK_TEST_DATABASE_URL" down-to 0
goose -dir api/migrations postgres "$MAKERBOOK_TEST_DATABASE_URL" up
psql "$MAKERBOOK_TEST_DATABASE_URL" -Atc "select count(*) from information_schema.tables where table_schema='public' and table_name <> 'goose_db_version'"   # → 12
docker stop makerbook-pg

# 3. domain crate is green
cd engine && cargo fmt --check
cd engine && cargo clippy -p makerbook-domain --all-targets -- -D warnings
cd engine && cargo test -p makerbook-domain          # every row of the test table above is covered
cd engine && cargo tree -p makerbook-domain -e normal --depth 1   # only the six normal deps listed above

# 4. safety greps: all must print nothing
grep -rnE '\bf(32|64)\b' engine/crates/domain/src
grep -rniE 'withdraw|transfer' engine/crates/domain/src proto api/migrations
```

Observable behaviour: `cargo doc -p makerbook-domain --no-deps` builds without warnings, and every type in §C2 is importable as `makerbook_domain::<Name>`.

## Out of scope

- Generating Rust or Go code from the proto (steps 07 and 08).
- The Go module, `sqlc.yaml`, queries, and any Go code (step 08).
- Implementing `Strategy`, `Executor`, risk checks, indicators or Binance adapters (steps 03–06, 10).
- `docker-compose.yml`, `.env.example`, the Makefile (step 12).
- TimescaleDB. `candles` is a plain table; turning it into a hypertable is a manual ops choice and needs no code.
- Any new table, column or RPC not written below. Write it down as a follow-up.

---

# Contracts

## §C1. Vocabulary

These strings are identical in Rust serde, JSON, SQL `CHECK`s, URLs and logs. Proto enums map by the rule in §C5.

| Concept | Values |
|---|---|
| `side` | `buy`, `sell` |
| `mode` | `backtest`, `paper`, `live` (default `paper`; DB rows for orders/fills/strategies only ever hold `paper` or `live`) |
| `order_type` | `limit`, `limit_maker`, `market` |
| `time_in_force` | `gtc`, `ioc`, `fok` |
| `order_status` | `pending_new`, `new`, `partially_filled`, `filled`, `canceled`, `rejected`, `expired` |
| `liquidity` | `maker`, `taker` |
| `interval` | `1m`, `5m`, `15m`, `1h`, `4h`, `1d` |
| `strategy_kind` | `dca`, `ema_cross_rsi`, `ml` |
| `strategy_state` | `stopped`, `starting`, `running`, `stopping`, `error` |
| `urgency` | `passive` (maker, `limit_maker`), `urgent` (taker allowed) |
| `backtest_status` | `queued`, `running`, `done`, `failed`, `canceled` |
| event `kind` | `order_update`, `fill`, `position`, `strategy_status`, `signal`, `risk_rejected`, `halted`, `resumed` |
| `exchange` | `binance` |

**Order status transitions** (`OrderStatus::can_transition_to`). Anything not listed is forbidden.

| From | Allowed to |
|---|---|
| `pending_new` | `new`, `partially_filled`, `filled`, `canceled`, `rejected`, `expired` |
| `new` | `partially_filled`, `filled`, `canceled`, `expired` |
| `partially_filled` | `partially_filled`, `filled`, `canceled`, `expired` |
| `filled`, `canceled`, `rejected`, `expired` | — (terminal) |

Open statuses: `pending_new`, `new`, `partially_filled`.

**Strategy state transitions** (`StrategyState::can_transition_to`): `stopped → starting`, `starting → running`, `starting → stopped`, `running → stopping`, `stopping → stopped`, `error → starting`, `error → stopped`, and any state except `error` itself `→ error`.

## §C2. Domain types (`makerbook-domain`)

Rules for this crate:
- No I/O, no clock, no randomness except `ClientOrderId::new_random`.
- Every enum below derives `Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize` with `#[serde(rename_all = "snake_case")]` (exception: `Interval` uses `#[serde(rename = "1m")]` etc.) and has `pub fn as_str(self) -> &'static str`, `Display` (= `as_str`) and `FromStr<Err = DomainError>`.
- Every struct derives `Debug, Clone, PartialEq, Serialize, Deserialize` (`Eq` too where all fields allow it). Fields are `pub`.
- Decimal results that are stored (positions) are rounded with `round_dp_with_strategy(18, RoundingStrategy::MidpointAwayFromZero)`, which matches Postgres `NUMERIC(38,18)`.

```rust
// ---- lib.rs
pub use rust_decimal::Decimal;
pub type Price = Decimal;
pub type Qty = Decimal;
// + `pub use` of every public type below, so callers write `makerbook_domain::Order`.

// ---- error.rs
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DomainError {
    #[error("invalid symbol: {0}")]
    InvalidSymbol(String),
    #[error("invalid {kind}: {value}")]
    InvalidEnum { kind: &'static str, value: String },
    #[error("invalid client order id: {0}")]
    InvalidClientOrderId(String),
    #[error("sell qty {sell} exceeds position qty {held}")]
    Oversell { held: Qty, sell: Qty },
    #[error("fill symbol {fill} does not match position symbol {position}")]
    SymbolMismatch { position: String, fill: String },
    #[error("order violates exchange rules: {0}")]
    RuleViolation(String),
    #[error("invalid value: {0}")]
    InvalidValue(String),
}
// `Interval::from_str("2m")` → InvalidEnum { kind: "interval", value: "2m" }.

// ---- symbol.rs
/// Uppercase spot symbol, e.g. BTCUSDT. Serializes as the plain string "BTCUSDT".
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol { /* private: base, quote */ }
/// Quote assets recognised by `Symbol::parse`, checked as suffixes in this order.
pub const KNOWN_QUOTES: &[&str] = &["USDT", "USDC", "FDUSD", "BTC", "ETH", "BNB"];
impl Symbol {
    /// base and quote must each match ^[A-Z0-9]{2,10}$.
    pub fn new(base: &str, quote: &str) -> Result<Self, DomainError>;
    /// Splits on the first KNOWN_QUOTES suffix that leaves a valid base.
    pub fn parse(s: &str) -> Result<Self, DomainError>;
    pub fn base(&self) -> &str;
    pub fn quote(&self) -> &str;
}
// impl Display ("BTCUSDT"), FromStr (= parse), Serialize/Deserialize (as that string)

// ---- time.rs
/// Milliseconds since the Unix epoch, UTC.
pub type TsMs = i64;
pub enum Interval { M1, M5, M15, H1, H4, D1 }   // "1m" "5m" "15m" "1h" "4h" "1d"
impl Interval {
    pub const ALL: [Interval; 6];
    pub fn as_str(self) -> &'static str;
    pub fn duration_ms(self) -> i64;
    /// Start of the interval containing ts_ms (floor, using rem_euclid).
    pub fn align(self, ts_ms: TsMs) -> TsMs;
}

// ---- market.rs
pub struct Candle {
    pub symbol: Symbol,
    pub interval: Interval,
    pub open_time_ms: TsMs,
    pub close_time_ms: TsMs,   // open_time_ms + duration_ms - 1 (Binance convention)
    pub open: Price,
    pub high: Price,
    pub low: Price,
    pub close: Price,
    pub volume: Qty,           // base asset
    pub quote_volume: Decimal, // quote asset
    pub trades: u64,
    pub closed: bool,          // false = still forming; strategies only see closed candles
}
pub struct Trade {
    pub symbol: Symbol,
    pub trade_id: u64,
    pub price: Price,
    pub qty: Qty,
    pub ts_ms: TsMs,
    pub buyer_is_maker: bool,
}
pub struct BookLevel { pub price: Price, pub qty: Qty }
/// REST depth snapshot.
pub struct BookSnapshot {
    pub symbol: Symbol,
    pub last_update_id: u64,
    pub bids: Vec<BookLevel>, // best first
    pub asks: Vec<BookLevel>, // best first
}
/// WS depth diff. qty == 0 removes the level.
pub struct DepthUpdate {
    pub symbol: Symbol,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub bids: Vec<BookLevel>,
    pub asks: Vec<BookLevel>,
    pub ts_ms: TsMs,
}
pub struct TopOfBook {
    pub symbol: Symbol,
    pub bid: BookLevel,
    pub ask: BookLevel,
    pub ts_ms: TsMs,
}
impl TopOfBook {
    /// (bid.price + ask.price) / 2
    pub fn mid(&self) -> Price;
}
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum MarketEvent { Trade(Trade), Depth(DepthUpdate), Candle(Candle) }

// ---- order.rs
pub enum Side { Buy, Sell }
impl Side { pub fn opposite(self) -> Side; }
pub enum Mode { Backtest, Paper, Live }
impl Default for Mode { /* Paper */ }
pub enum OrderType { Limit, LimitMaker, Market }
pub enum TimeInForce { Gtc, Ioc, Fok }
pub enum OrderStatus { PendingNew, New, PartiallyFilled, Filled, Canceled, Rejected, Expired }
impl OrderStatus {
    pub fn is_open(self) -> bool;
    pub fn is_terminal(self) -> bool;
    /// The §C1 order-status transition table.
    pub fn can_transition_to(self, next: OrderStatus) -> bool;
}
pub enum Liquidity { Maker, Taker }

/// Matches ^[A-Za-z0-9_-]{1,36}$. Serializes as a plain string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientOrderId(/* private String */);
impl ClientOrderId {
    pub fn parse(s: &str) -> Result<Self, DomainError>;
    /// "mb" + UUIDv7 in simple (32 hex) form = 34 chars. Paper and live.
    pub fn new_random() -> Self;
    /// "bt-" + first 16 hex chars of strategy_id (simple form) + "-" + seq as 16 lowercase hex digits
    /// = 36 chars. Backtests only (reproducible output).
    pub fn deterministic(strategy_id: StrategyId, seq: u64) -> Self;
    pub fn as_str(&self) -> &str;
}

pub struct OrderRequest {
    pub client_order_id: ClientOrderId,
    pub strategy_id: Option<StrategyId>,
    pub symbol: Symbol,
    pub side: Side,
    pub order_type: OrderType,
    pub time_in_force: TimeInForce,
    pub qty: Qty,
    pub price: Option<Price>,  // None only for Market
    pub mode: Mode,
    pub ts_ms: TsMs,
}
pub struct Order {
    pub client_order_id: ClientOrderId,
    pub exchange_order_id: Option<String>,
    pub strategy_id: Option<StrategyId>,
    pub symbol: Symbol,
    pub side: Side,
    pub order_type: OrderType,
    pub time_in_force: TimeInForce,
    pub price: Option<Price>,
    pub qty: Qty,
    pub filled_qty: Qty,
    pub avg_fill_price: Option<Price>,
    pub status: OrderStatus,
    pub mode: Mode,
    pub reject_reason: Option<String>,
    pub created_ms: TsMs,
    pub updated_ms: TsMs,
}
pub struct Fill {
    pub fill_id: String,       // unique per client_order_id: exchange trade id (live) or "<n>" (paper/backtest)
    pub client_order_id: ClientOrderId,
    pub strategy_id: Option<StrategyId>,
    pub symbol: Symbol,
    pub side: Side,
    pub price: Price,
    pub qty: Qty,
    pub fee: Decimal,
    pub fee_asset: String,     // e.g. "USDT"; paper and backtest always charge in the quote asset
    pub liquidity: Liquidity,
    pub mode: Mode,
    pub ts_ms: TsMs,
}

// ---- position.rs
/// Spot, long-only position of one strategy in one symbol.
pub struct Position {
    pub strategy_id: StrategyId,
    pub symbol: Symbol,
    pub qty: Qty,                  // >= 0
    pub avg_entry_price: Price,    // 0 when flat
    pub realized_pnl: Decimal,     // quote asset, net of quote-asset fees
    pub fees_paid_quote: Decimal,  // quote asset
    pub updated_ms: TsMs,
}
impl Position {
    pub fn flat(strategy_id: StrategyId, symbol: Symbol, ts_ms: TsMs) -> Self;
    pub fn is_flat(&self) -> bool;
    /// Rules (all-or-nothing: on Err the position is unchanged):
    /// - fill.symbol != self.symbol → SymbolMismatch
    /// - buy:  avg = (qty*avg + fq*fp) / (qty + fq); qty += fq
    /// - sell: fq > qty → Oversell; realized += (fp - avg) * fq; qty -= fq; if qty == 0 { avg = 0 }
    /// - fee in quote asset: realized -= fee; fees_paid_quote += fee
    /// - fee in base asset:  qty -= fee (below 0 → Oversell); fees_paid_quote += fee * fp
    /// - fee in any other asset: no change
    /// - updated_ms = fill.ts_ms; round stored fields to 18 dp, half away from zero
    pub fn apply_fill(&mut self, fill: &Fill) -> Result<(), DomainError>;
    /// (mark - avg_entry_price) * qty
    pub fn unrealized_pnl(&self, mark: Price) -> Decimal;
    /// qty * mark
    pub fn market_value(&self, mark: Price) -> Decimal;
}

// ---- rules.rs
/// Exchange trading rules for one symbol (Binance PRICE_FILTER / LOT_SIZE / NOTIONAL).
pub struct SymbolRules {
    pub symbol: Symbol,
    pub tick_size: Price,
    pub step_size: Qty,
    pub min_qty: Qty,
    pub min_notional: Decimal,
}
impl SymbolRules {
    /// tick_size and step_size > 0; min_qty, min_notional >= 0.
    pub fn new(symbol: Symbol, tick_size: Price, step_size: Qty, min_qty: Qty, min_notional: Decimal)
        -> Result<Self, DomainError>;
    /// Buy → floor to tick; sell → ceil to tick.
    pub fn round_price(&self, price: Price, side: Side) -> Price;
    /// Floor to step.
    pub fn round_qty(&self, qty: Qty) -> Qty;
    /// price > 0, qty > 0, both on grid, qty >= min_qty, price*qty >= min_notional → else RuleViolation.
    pub fn validate(&self, price: Price, qty: Qty) -> Result<(), DomainError>;
}
pub struct FeeSchedule { pub maker_bps: Decimal, pub taker_bps: Decimal }
impl FeeSchedule {
    pub fn bps(&self, liquidity: Liquidity) -> Decimal;
    /// notional * bps / 10_000, unrounded.
    pub fn fee(&self, notional: Decimal, liquidity: Liquidity) -> Decimal;
}

// ---- strategy.rs
/// Serializes as the hyphenated UUID string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StrategyId(pub uuid::Uuid);
// impl Display, FromStr (Err = DomainError::InvalidValue)
pub enum StrategyKind { Dca, EmaCrossRsi, Ml }
pub enum StrategyState { Stopped, Starting, Running, Stopping, Error }
impl StrategyState { pub fn can_transition_to(self, next: StrategyState) -> bool; }
pub enum Urgency { Passive, Urgent }

/// JSON: {"base_qty":"0.01"} | {"quote_amount":"100"} | "close_position"
#[serde(rename_all = "snake_case")]
pub enum SignalSize { BaseQty(Qty), QuoteAmount(Decimal), ClosePosition }
pub struct Signal {
    pub strategy_id: StrategyId,
    pub symbol: Symbol,
    pub side: Side,
    pub size: SignalSize,
    pub limit_price: Option<Price>, // None = risk/exec picks from the book
    pub urgency: Urgency,
    pub reason: String,             // short, human-readable, e.g. "ema 9/21 cross up, rsi 54"
    pub ts_ms: TsMs,                // close time of the candle that caused it
}

/// Per-strategy limits. JSON example:
/// {"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50",
///  "max_drawdown_pct":"20","max_open_orders":3}
#[serde(deny_unknown_fields)]
pub struct RiskLimits {
    pub max_order_quote: Decimal,
    pub max_position_quote: Decimal,
    pub max_daily_loss_quote: Decimal,
    pub max_drawdown_pct: Decimal,
    pub max_open_orders: u32,
}
impl RiskLimits {
    /// All amounts > 0; 0 < max_drawdown_pct <= 100; max_open_orders >= 1;
    /// max_order_quote <= max_position_quote.
    pub fn validate(&self) -> Result<(), DomainError>;
}

/// DCA: every `every_n_candles` closed candles, buy `quote_amount` with a passive limit at
/// close * (1 - limit_offset_bps / 10_000). Stops buying after `max_buys` (None = no cap).
/// JSON example: {"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}
#[serde(deny_unknown_fields)]
pub struct DcaParams {
    pub quote_amount: Decimal,
    pub every_n_candles: u32,
    pub max_buys: Option<u32>,
    pub limit_offset_bps: Decimal,
}
impl DcaParams {
    /// quote_amount > 0; every_n_candles >= 1; max_buys != Some(0); 0 <= limit_offset_bps < 10_000.
    pub fn validate(&self) -> Result<(), DomainError>;
}

/// Buy `quote_amount` when EMA(fast) crosses above EMA(slow) and RSI <= rsi_buy_max.
/// Close the position when EMA(fast) crosses below EMA(slow) or RSI >= rsi_sell_min.
/// JSON example: {"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70",
///                "rsi_sell_min":"80","quote_amount":"100"}
#[serde(deny_unknown_fields)]
pub struct EmaCrossRsiParams {
    pub fast_period: u32,
    pub slow_period: u32,
    pub rsi_period: u32,
    pub rsi_buy_max: Decimal,
    pub rsi_sell_min: Decimal,
    pub quote_amount: Decimal,
}
impl EmaCrossRsiParams {
    /// 1 <= fast_period < slow_period; rsi_period >= 2; 0 < rsi_buy_max < rsi_sell_min <= 100;
    /// quote_amount > 0.
    pub fn validate(&self) -> Result<(), DomainError>;
}
// `ml` params are defined by step 11 (they travel as params_json, so no contract change).

// ---- event.rs
/// What the engine emits. engine_run_id is added by the gRPC layer (§C5).
pub struct EngineEvent {
    pub seq: u64,
    pub ts_ms: TsMs,
    pub payload: EventPayload,
}
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum EventPayload {
    OrderUpdate(Order),
    Fill(Fill),
    Position(Position),
    StrategyStatus { strategy_id: StrategyId, state: StrategyState, message: Option<String> },
    Signal(Signal),
    RiskRejected { strategy_id: StrategyId, signal: Signal, reason: String },
    Halted { reason: String, canceled_orders: u32 },
    Resumed { reason: String },
}
impl EventPayload {
    /// The §C1 event kind string, e.g. "order_update".
    pub fn kind(&self) -> &'static str;
}

// ---- backtest.rs
pub enum BacktestStatus { Queued, Running, Done, Failed, Canceled }
pub struct EquityPoint { pub ts_ms: TsMs, pub equity: Decimal }
/// Percentages are in percent ("12.5" = 12.5%). Exact formulas are defined in step 05.
pub struct BacktestMetrics {
    pub initial_equity: Decimal,
    pub final_equity: Decimal,
    pub total_return_pct: Decimal,
    pub buy_hold_return_pct: Decimal,
    pub max_drawdown_pct: Decimal,
    pub sharpe_ratio: Decimal,
    pub num_trades: u32,
    pub win_rate_pct: Decimal,
    pub fees_paid: Decimal,
    pub exposure_pct: Decimal,
}

// ---- exchange.rs  (the traits are in §C3)
pub enum StreamKind { Trades, Depth, Candles(Interval) }   // derives Copy etc.; no serde needed
pub type MarketStream =
    std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<MarketEvent, ExchangeError>> + Send>>;
pub struct Balance { pub asset: String, pub free: Decimal, pub locked: Decimal }
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExchangeError {
    #[error("network: {0}")]             Network(String),
    #[error("timeout")]                  Timeout,
    #[error("rate limited")]             RateLimited { retry_after_ms: Option<u64> },
    #[error("rejected ({code}): {message}")] Rejected { code: i64, message: String },
    #[error("auth: {0}")]                Auth(String),
    #[error("not found: {0}")]           NotFound(String),
    #[error("decode: {0}")]              Decode(String),
    #[error("unsupported: {0}")]         Unsupported(&'static str),
    #[error("disconnected")]             Disconnected,
}
impl ExchangeError {
    /// Network | Timeout | RateLimited | Disconnected.
    pub fn is_retryable(&self) -> bool;
}
```

## §C3. Traits

### Defined in `makerbook-domain` (step 02), implemented by step 03 (`MarketData`) and step 10 (`Exchange`)

```rust
/// Public market data. May use mainnet public endpoints.
#[async_trait::async_trait]
pub trait MarketData: Send + Sync {
    /// Lowercase exchange name from §C1, e.g. "binance".
    fn exchange(&self) -> &'static str;
    /// Live stream for one symbol. The implementation reconnects with backoff internally and
    /// yields Err(ExchangeError::Disconnected) once per gap so consumers can resync the book.
    async fn subscribe(&self, symbol: &Symbol, streams: &[StreamKind]) -> Result<MarketStream, ExchangeError>;
    async fn depth_snapshot(&self, symbol: &Symbol, limit: u16) -> Result<BookSnapshot, ExchangeError>;
    /// Closed candles with open_time in [start_ms, end_ms), oldest first, at most `limit`.
    async fn klines(&self, symbol: &Symbol, interval: Interval, start_ms: TsMs, end_ms: TsMs, limit: u16)
        -> Result<Vec<Candle>, ExchangeError>;
    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError>;
}

/// Trading. Implementations must only talk to testnet hosts (01 §9).
/// There is deliberately no withdraw or transfer method. Never add one.
#[async_trait::async_trait]
pub trait Exchange: MarketData {
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError>;
    async fn cancel_order(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError>;
    async fn get_order(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError>;
    async fn open_orders(&self, symbol: &Symbol) -> Result<Vec<Order>, ExchangeError>;
    /// Own fills with ts_ms >= since_ms, oldest first.
    async fn my_fills(&self, symbol: &Symbol, since_ms: TsMs) -> Result<Vec<Fill>, ExchangeError>;
    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError>;
}
```

### Defined and implemented in later steps (signatures fixed here)

`Strategy` lives in `makerbook-strategy` (step 04; `ml` added in step 11):

```rust
pub struct StrategyContext<'a> {
    pub position: &'a Position,
    pub quote_balance: Decimal,          // free quote available to this strategy
    pub top_of_book: Option<&'a TopOfBook>,
    pub open_orders: usize,
}
/// Synchronous and deterministic: no I/O, no clock, no randomness.
pub trait Strategy: Send {
    fn id(&self) -> StrategyId;
    fn kind(&self) -> StrategyKind;
    fn symbol(&self) -> &Symbol;
    fn interval(&self) -> Interval;
    /// Closed candles needed before the first signal can be emitted.
    fn warmup_candles(&self) -> usize;
    /// Called once per closed candle of `interval()`, in time order.
    fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal>;
    /// Called for each fill of an order this strategy caused.
    fn on_fill(&mut self, fill: &Fill) { let _ = fill; }
}
/// Parses and validates params_json for `kind`, then builds the strategy.
pub fn build_strategy(id: StrategyId, kind: StrategyKind, symbol: Symbol, interval: Interval, params_json: &str)
    -> Result<Box<dyn Strategy>, StrategyError>;
```

`Executor` lives in `makerbook-exec` (step 06 `PaperExecutor`; step 10 `LiveExecutor`):

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum ExecEvent { OrderUpdate(Order), Fill(Fill) }

#[async_trait::async_trait]
pub trait Executor: Send + Sync {
    fn mode(&self) -> Mode;
    /// Validates against SymbolRules, assigns no new id (uses req.client_order_id), and returns
    /// the order in its first status. Submitting the same client_order_id twice is idempotent.
    async fn submit(&self, req: OrderRequest) -> Result<Order, ExecError>;
    async fn cancel(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExecError>;
    async fn cancel_all(&self) -> Result<Vec<Order>, ExecError>;
    async fn open_orders(&self) -> Result<Vec<Order>, ExecError>;
    /// Every status change and fill, in the order they happened.
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ExecEvent>;
}
```

`StrategyError` and `ExecError` are `thiserror` enums owned by those steps. Risk-manager signatures belong to step 06 alone and are not a contract.

## §C4. Engine event and control semantics

These rules bind the engine (steps 06, 07, 10) and the API (step 08).

1. **Sequence.** At startup the engine generates `engine_run_id` (UUIDv4). Every `EngineEvent` gets `seq` = 1, 2, 3, … with no gaps within a run. `ts_ms` is the engine's wall clock when the event was produced (backtests don't emit `EngineEvent`s).
2. **Ordering.** For any order: an `order_update` is emitted before any `fill` of it. After each fill the engine emits, in this order: `fill`, `order_update` (new `filled_qty`/`status`), `position`.
3. **Buffer and resume.** The engine keeps the last `MAKERBOOK_EVENT_BUFFER` events (default 10 000). `StreamEvents(engine_run_id, after_seq)` replays buffered events with `seq > after_seq`, then streams live ones. A different `engine_run_id`, or an `after_seq` that has already left the buffer, fails with `FAILED_PRECONDITION`. `engine_run_id = ""` and `after_seq = 0` means "from the oldest buffered event".
4. **Reconcile.** On `FAILED_PRECONDITION` the API calls `GetStatus`, upserts every `StrategyRuntime.position` and `open_orders` entry, marks any order that is open in the DB but missing from `GetStatus` for that strategy as needing review (logs a warning; it does not invent a status), then calls `StreamEvents(new_run_id, last_seq)`.
5. **Idempotent persistence (API).** `engine_events`: insert `ON CONFLICT (engine_run_id, seq) DO NOTHING`. `orders`: upsert by `client_order_id`, applying an update only if `stored.status.can_transition_to(new.status)` or (same status and `new.updated_ms >= stored.updated_ms`). `fills`: `ON CONFLICT (client_order_id, fill_id) DO NOTHING`. `positions`: upsert by `(strategy_id, symbol)` only when `new.updated_ms >= stored.updated_ms`.
6. **Halt (kill switch).** `Halt` sets the engine's halted flag, cancels every open order, stops every strategy (each gets a `strategy_status` → `stopped` event), emits one `halted` event, and returns. The whole thing finishes within **1 second** of the call (cancel requests that the exchange hasn't confirmed by then are still reported in `canceled_orders`). While halted: `StartStrategy` fails with `FAILED_PRECONDITION`, and executors reject new orders. `Halt` while already halted succeeds and does nothing.
7. **Resume.** Clears the halted flag and emits `resumed`. It does **not** restart strategies; the user starts them again.
8. **Live gate.** `StartStrategy` with `MODE_LIVE` fails with `FAILED_PRECONDITION` unless the engine was started with `--live` **and** `MAKERBOOK_LIVE_ENABLED=true`. `GetStatus.live_enabled` reports the result.
9. **gRPC status codes.** `INVALID_ARGUMENT`: bad input (unspecified enum, bad decimal, bad params JSON, invalid `RiskLimits`). `NOT_FOUND`: unknown strategy or run. `ALREADY_EXISTS`: strategy already running. `FAILED_PRECONDITION`: halted, live not enabled, resume point lost. `UNAVAILABLE`: exchange unreachable. `INTERNAL`: everything else. Messages are safe to show to users and never contain secrets.

## §C5. Protocol (`proto/engine.proto`)

**Enum mapping rule** (proto ↔ §C1 string): drop the enum-name prefix and lowercase what's left. `SIDE_BUY` → `buy`, `ORDER_TYPE_LIMIT_MAKER` → `limit_maker`, `INTERVAL_1M` → `1m`, `STRATEGY_KIND_EMA_CROSS_RSI` → `ema_cross_rsi`. `*_UNSPECIFIED` (0) has no string and is always rejected.

Codegen: Rust in step 07 (`tonic-prost-build`; `SetExchangeCredentialsRequest` must not get a derived `Debug` that prints secrets: hand-write a redacting `Debug` or skip it). Go in step 08 (01 §1).

```proto
// makerbook engine API. Single source of truth for Rust (tonic) <-> Go (grpc-go).
//
// Rules for every message:
// - Decimal values (prices, quantities, money, fees, bps, percentages) are `string`
//   in plain decimal form, e.g. "64250.5", "0.00100000", "-12.3". Never float/double.
// - Timestamps are `int64` milliseconds since the Unix epoch, UTC, named `*_ms`.
// - IDs are strings: strategy/run IDs are UUIDs; client_order_id matches ^[A-Za-z0-9_-]{1,36}$.
// - Symbols are exchange-style, uppercase, no separator: "BTCUSDT".
// - Enum value 0 (*_UNSPECIFIED) is always invalid; the receiver rejects it with INVALID_ARGUMENT.
//
// There is no go_package option on purpose. The Go side maps the import path at codegen time
// with --go_opt=Mengine.proto=... and --go-grpc_opt=Mengine.proto=... (see 01-conventions.md).
syntax = "proto3";

package makerbook.engine.v1;

// ---------------------------------------------------------------- enums

enum Side {
  SIDE_UNSPECIFIED = 0;
  SIDE_BUY = 1;
  SIDE_SELL = 2;
}

enum Mode {
  MODE_UNSPECIFIED = 0;
  MODE_BACKTEST = 1;
  MODE_PAPER = 2;
  MODE_LIVE = 3;
}

enum OrderType {
  ORDER_TYPE_UNSPECIFIED = 0;
  ORDER_TYPE_LIMIT = 1;
  ORDER_TYPE_LIMIT_MAKER = 2;
  ORDER_TYPE_MARKET = 3;
}

enum TimeInForce {
  TIME_IN_FORCE_UNSPECIFIED = 0;
  TIME_IN_FORCE_GTC = 1;
  TIME_IN_FORCE_IOC = 2;
  TIME_IN_FORCE_FOK = 3;
}

enum OrderStatus {
  ORDER_STATUS_UNSPECIFIED = 0;
  ORDER_STATUS_PENDING_NEW = 1;
  ORDER_STATUS_NEW = 2;
  ORDER_STATUS_PARTIALLY_FILLED = 3;
  ORDER_STATUS_FILLED = 4;
  ORDER_STATUS_CANCELED = 5;
  ORDER_STATUS_REJECTED = 6;
  ORDER_STATUS_EXPIRED = 7;
}

enum Liquidity {
  LIQUIDITY_UNSPECIFIED = 0;
  LIQUIDITY_MAKER = 1;
  LIQUIDITY_TAKER = 2;
}

enum Interval {
  INTERVAL_UNSPECIFIED = 0;
  INTERVAL_1M = 1;
  INTERVAL_5M = 2;
  INTERVAL_15M = 3;
  INTERVAL_1H = 4;
  INTERVAL_4H = 5;
  INTERVAL_1D = 6;
}

enum StrategyKind {
  STRATEGY_KIND_UNSPECIFIED = 0;
  STRATEGY_KIND_DCA = 1;
  STRATEGY_KIND_EMA_CROSS_RSI = 2;
  STRATEGY_KIND_ML = 3;
}

enum StrategyState {
  STRATEGY_STATE_UNSPECIFIED = 0;
  STRATEGY_STATE_STOPPED = 1;
  STRATEGY_STATE_STARTING = 2;
  STRATEGY_STATE_RUNNING = 3;
  STRATEGY_STATE_STOPPING = 4;
  STRATEGY_STATE_ERROR = 5;
}

enum Urgency {
  URGENCY_UNSPECIFIED = 0;
  URGENCY_PASSIVE = 1;
  URGENCY_URGENT = 2;
}

// ---------------------------------------------------------------- shared messages

message Candle {
  string symbol = 1;
  Interval interval = 2;
  int64 open_time_ms = 3;
  int64 close_time_ms = 4;
  string open = 5;
  string high = 6;
  string low = 7;
  string close = 8;
  string volume = 9;
  string quote_volume = 10;
  uint64 trades = 11;
  bool closed = 12;
}

message Trade {
  string symbol = 1;
  uint64 trade_id = 2;
  string price = 3;
  string qty = 4;
  int64 ts_ms = 5;
  bool buyer_is_maker = 6;
}

message TopOfBook {
  string symbol = 1;
  string bid_price = 2;
  string bid_qty = 3;
  string ask_price = 4;
  string ask_qty = 5;
  int64 ts_ms = 6;
}

message Order {
  string client_order_id = 1;
  optional string exchange_order_id = 2;
  optional string strategy_id = 3;
  string symbol = 4;
  Side side = 5;
  OrderType order_type = 6;
  TimeInForce time_in_force = 7;
  optional string price = 8; // absent only for ORDER_TYPE_MARKET
  string qty = 9;
  string filled_qty = 10;
  optional string avg_fill_price = 11;
  OrderStatus status = 12;
  Mode mode = 13;
  optional string reject_reason = 14;
  int64 created_ms = 15;
  int64 updated_ms = 16;
}

message Fill {
  string fill_id = 1; // unique per client_order_id
  string client_order_id = 2;
  optional string strategy_id = 3;
  string symbol = 4;
  Side side = 5;
  string price = 6;
  string qty = 7;
  string fee = 8;
  string fee_asset = 9;
  Liquidity liquidity = 10;
  Mode mode = 11;
  int64 ts_ms = 12;
}

message Position {
  string strategy_id = 1;
  string symbol = 2;
  string qty = 3; // spot, long-only: always >= 0
  string avg_entry_price = 4;
  string realized_pnl = 5;
  string fees_paid_quote = 6;
  int64 updated_ms = 7;
}

message RiskLimits {
  string max_order_quote = 1;       // max notional of one order, in quote asset
  string max_position_quote = 2;    // max notional of the position after a fill, in quote asset
  string max_daily_loss_quote = 3;  // positive number; halts the strategy when realized+unrealized loss for the UTC day exceeds it
  string max_drawdown_pct = 4;      // e.g. "20" means 20% from peak equity; halts the strategy when exceeded
  uint32 max_open_orders = 5;
}

message Signal {
  string strategy_id = 1;
  string symbol = 2;
  Side side = 3;
  oneof size {
    string base_qty = 4;
    string quote_amount = 5;
    bool close_position = 6; // always true when set
  }
  optional string limit_price = 7;
  Urgency urgency = 8;
  string reason = 9;
  int64 ts_ms = 10;
}

// ---------------------------------------------------------------- StreamMarket

message StreamMarketRequest {
  string symbol = 1;
  Interval interval = 2; // candle interval to stream
}

// TopOfBook is throttled by the engine to at most 10 updates per second per symbol.
message MarketUpdate {
  oneof update {
    TopOfBook top_of_book = 1;
    Trade trade = 2;
    Candle candle = 3;
  }
}

// ---------------------------------------------------------------- StreamEvents

message StreamEventsRequest {
  // Resume point. 0 = start from the oldest event still buffered.
  // Otherwise the engine sends events with seq > after_seq.
  // If engine_run_id differs from the engine's current run, or after_seq is older than the buffer,
  // the engine fails the call with FAILED_PRECONDITION and the API must reconcile via GetStatus.
  string engine_run_id = 1;
  uint64 after_seq = 2;
}

message StrategyStatus {
  string strategy_id = 1;
  StrategyState state = 2;
  optional string message = 3;
}

message RiskRejected {
  string strategy_id = 1;
  Signal signal = 2;
  string reason = 3;
}

message Halted {
  string reason = 1;
  uint32 canceled_orders = 2;
}

message Resumed {
  string reason = 1;
}

message EngineEvent {
  string engine_run_id = 1; // UUID generated at engine start
  uint64 seq = 2;           // starts at 1, +1 per event, per engine run
  int64 ts_ms = 3;
  oneof event {
    Order order_update = 10;
    Fill fill = 11;
    Position position = 12;
    StrategyStatus strategy_status = 13;
    Signal signal = 14;
    RiskRejected risk_rejected = 15;
    Halted halted = 16;
    Resumed resumed = 17;
  }
}

// ---------------------------------------------------------------- strategies

message StartStrategyRequest {
  string strategy_id = 1;
  StrategyKind kind = 2;
  string symbol = 3;
  Interval interval = 4;
  Mode mode = 5;           // MODE_PAPER or MODE_LIVE; MODE_LIVE needs the engine started with --live
  string params_json = 6;  // JSON matching the params struct for `kind` (§C2)
  RiskLimits risk_limits = 7;
  string initial_quote_balance = 8;
  optional Position initial_position = 9; // restored state from the DB; absent = flat
}

message StartStrategyResponse {
  StrategyState state = 1;
}

message StopStrategyRequest {
  string strategy_id = 1;
  bool cancel_open_orders = 2;
}

message StopStrategyResponse {
  StrategyState state = 1;
  uint32 canceled_orders = 2;
}

// ---------------------------------------------------------------- backtests

message RunBacktestRequest {
  string run_id = 1;
  StrategyKind kind = 2;
  string symbol = 3;
  Interval interval = 4;
  string params_json = 5;
  RiskLimits risk_limits = 6;
  int64 start_ms = 7;      // inclusive candle open time
  int64 end_ms = 8;        // exclusive candle open time
  string initial_quote = 9;
  string fee_maker_bps = 10;
  string fee_taker_bps = 11;
  string slippage_bps = 12;
}

message BacktestProgress {
  uint64 processed_candles = 1;
  uint64 total_candles = 2;
}

message EquityPoint {
  int64 ts_ms = 1;
  string equity = 2; // quote asset
}

message EquityChunk {
  repeated EquityPoint points = 1; // at most 1000 per chunk, in ts order
}

message BacktestFill {
  uint32 seq = 1;
  Fill fill = 2;
}

message BacktestMetrics {
  string initial_equity = 1;
  string final_equity = 2;
  string total_return_pct = 3;
  string buy_hold_return_pct = 4;
  string max_drawdown_pct = 5;
  string sharpe_ratio = 6;
  uint32 num_trades = 7;
  string win_rate_pct = 8;
  string fees_paid = 9;
  string exposure_pct = 10;
}

// Stream order: any number of progress / equity / fill messages, then exactly one result, then
// the stream ends OK. Failure = the stream ends with a gRPC error status. The API cancels a run
// by canceling the call's context.
message BacktestUpdate {
  oneof update {
    BacktestProgress progress = 1;
    EquityChunk equity = 2;
    BacktestFill fill = 3;
    BacktestMetrics result = 4;
  }
}

// ---------------------------------------------------------------- kill switch, status, credentials

message HaltRequest {
  string reason = 1;
}

message HaltResponse {
  uint32 canceled_orders = 1;
  uint32 stopped_strategies = 2;
}

message ResumeRequest {
  string reason = 1;
}

message ResumeResponse {}

message GetStatusRequest {}

message StrategyRuntime {
  string strategy_id = 1;
  StrategyKind kind = 2;
  string symbol = 3;
  Mode mode = 4;
  StrategyState state = 5;
  Position position = 6;
  repeated Order open_orders = 7;
}

message GetStatusResponse {
  string engine_run_id = 1;
  uint64 last_seq = 2;
  bool halted = 3;
  bool live_enabled = 4;
  string version = 5;
  int64 started_ms = 6;
  repeated StrategyRuntime strategies = 7;
}

// SECRET-BEARING. Implementations must not derive or print Debug for this message, and must
// never log api_key or api_secret. Only testnet credentials are accepted (testnet must be true).
message SetExchangeCredentialsRequest {
  string exchange = 1; // "binance"
  bool testnet = 2;
  string api_key = 3;
  string api_secret = 4;
}

message SetExchangeCredentialsResponse {}

// ---------------------------------------------------------------- service

service EngineService {
  rpc StreamMarket(StreamMarketRequest) returns (stream MarketUpdate);
  rpc StreamEvents(StreamEventsRequest) returns (stream EngineEvent);
  rpc StartStrategy(StartStrategyRequest) returns (StartStrategyResponse);
  rpc StopStrategy(StopStrategyRequest) returns (StopStrategyResponse);
  rpc RunBacktest(RunBacktestRequest) returns (stream BacktestUpdate);
  rpc Halt(HaltRequest) returns (HaltResponse);
  rpc Resume(ResumeRequest) returns (ResumeResponse);
  rpc GetStatus(GetStatusRequest) returns (GetStatusResponse);
  rpc SetExchangeCredentials(SetExchangeCredentialsRequest) returns (SetExchangeCredentialsResponse);
}
```

## §C6. Postgres schema (`api/migrations/00001_init.sql`)

Natural keys used for idempotent writes (§C4 rule 5): `orders.client_order_id`, `fills (client_order_id, fill_id)`, `positions (strategy_id, symbol)`, `candles (symbol, interval, open_time)`, `engine_events (engine_run_id, seq)`, `backtest_equity (run_id, ts)`, `backtest_fills (run_id, seq)`.

`jsonb` contents: `strategies.params` and `backtest_runs.params` = the params struct for `kind` (§C2); `risk_limits` = `RiskLimits`; `backtest_runs.metrics` = `BacktestMetrics`; `engine_events.payload` = the event's `data` object as defined in §C7. Decimals inside JSON are strings.

```sql
-- +goose Up

-- Money, prices, quantities and fees are NUMERIC(38,18). Never float.
-- Every timestamp is TIMESTAMPTZ stored in UTC.
-- Enumerations are text + CHECK; the allowed values are the §C1 vocabulary.

CREATE TABLE users (
    id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    email         text        NOT NULL CHECK (length(email) BETWEEN 3 AND 320),
    password_hash text        NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_email_lower_key ON users (lower(email));

CREATE TABLE strategies (
    id                    uuid          PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id               uuid          NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name                  text          NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    kind                  text          NOT NULL CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml')),
    symbol                text          NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval              text          NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    mode                  text          NOT NULL DEFAULT 'paper' CHECK (mode IN ('paper', 'live')),
    params                jsonb         NOT NULL DEFAULT '{}'::jsonb,
    risk_limits           jsonb         NOT NULL,
    initial_quote_balance numeric(38,18) NOT NULL CHECK (initial_quote_balance > 0),
    state                 text          NOT NULL DEFAULT 'stopped'
                                        CHECK (state IN ('stopped', 'starting', 'running', 'stopping', 'error')),
    state_message         text,
    created_at            timestamptz   NOT NULL DEFAULT now(),
    updated_at            timestamptz   NOT NULL DEFAULT now(),
    UNIQUE (user_id, name)
);

CREATE TABLE orders (
    client_order_id   text           PRIMARY KEY CHECK (client_order_id ~ '^[A-Za-z0-9_-]{1,36}$'),
    exchange_order_id text,
    strategy_id       uuid           REFERENCES strategies (id) ON DELETE SET NULL,
    symbol            text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    side              text           NOT NULL CHECK (side IN ('buy', 'sell')),
    order_type        text           NOT NULL CHECK (order_type IN ('limit', 'limit_maker', 'market')),
    time_in_force     text           NOT NULL CHECK (time_in_force IN ('gtc', 'ioc', 'fok')),
    price             numeric(38,18) CHECK (price IS NULL OR price > 0),
    qty               numeric(38,18) NOT NULL CHECK (qty > 0),
    filled_qty        numeric(38,18) NOT NULL DEFAULT 0 CHECK (filled_qty >= 0),
    avg_fill_price    numeric(38,18) CHECK (avg_fill_price IS NULL OR avg_fill_price > 0),
    status            text           NOT NULL CHECK (status IN ('pending_new', 'new', 'partially_filled',
                                                                'filled', 'canceled', 'rejected', 'expired')),
    mode              text           NOT NULL CHECK (mode IN ('paper', 'live')),
    reject_reason     text,
    created_at        timestamptz    NOT NULL,
    updated_at        timestamptz    NOT NULL,
    CHECK (filled_qty <= qty),
    CHECK (order_type = 'market' OR price IS NOT NULL)
);
CREATE INDEX orders_strategy_created_idx ON orders (strategy_id, created_at DESC);
CREATE INDEX orders_open_idx ON orders (status)
    WHERE status IN ('pending_new', 'new', 'partially_filled');

CREATE TABLE fills (
    id              bigint         GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    client_order_id text           NOT NULL REFERENCES orders (client_order_id) ON DELETE RESTRICT,
    fill_id         text           NOT NULL,
    strategy_id     uuid           REFERENCES strategies (id) ON DELETE SET NULL,
    symbol          text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    side            text           NOT NULL CHECK (side IN ('buy', 'sell')),
    price           numeric(38,18) NOT NULL CHECK (price > 0),
    qty             numeric(38,18) NOT NULL CHECK (qty > 0),
    fee             numeric(38,18) NOT NULL CHECK (fee >= 0),
    fee_asset       text           NOT NULL CHECK (fee_asset ~ '^[A-Z0-9]{2,10}$'),
    liquidity       text           NOT NULL CHECK (liquidity IN ('maker', 'taker')),
    mode            text           NOT NULL CHECK (mode IN ('paper', 'live')),
    ts              timestamptz    NOT NULL,
    created_at      timestamptz    NOT NULL DEFAULT now(),
    UNIQUE (client_order_id, fill_id)
);
CREATE INDEX fills_strategy_ts_idx ON fills (strategy_id, ts DESC);

CREATE TABLE positions (
    strategy_id     uuid           NOT NULL REFERENCES strategies (id) ON DELETE CASCADE,
    symbol          text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    qty             numeric(38,18) NOT NULL CHECK (qty >= 0),
    avg_entry_price numeric(38,18) NOT NULL CHECK (avg_entry_price >= 0),
    realized_pnl    numeric(38,18) NOT NULL DEFAULT 0,
    fees_paid_quote numeric(38,18) NOT NULL DEFAULT 0 CHECK (fees_paid_quote >= 0),
    updated_at      timestamptz    NOT NULL,
    PRIMARY KEY (strategy_id, symbol)
);

-- Closed candles only.
CREATE TABLE candles (
    symbol       text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval     text           NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    open_time    timestamptz    NOT NULL,
    close_time   timestamptz    NOT NULL,
    open         numeric(38,18) NOT NULL,
    high         numeric(38,18) NOT NULL,
    low          numeric(38,18) NOT NULL,
    close        numeric(38,18) NOT NULL,
    volume       numeric(38,18) NOT NULL,
    quote_volume numeric(38,18) NOT NULL,
    trades       bigint         NOT NULL CHECK (trades >= 0),
    PRIMARY KEY (symbol, interval, open_time),
    CHECK (close_time > open_time),
    CHECK (low <= high)
);

CREATE TABLE backtest_runs (
    id                uuid           PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id           uuid           NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind              text           NOT NULL CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml')),
    symbol            text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval          text           NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    params            jsonb          NOT NULL DEFAULT '{}'::jsonb,
    risk_limits       jsonb          NOT NULL,
    start_time        timestamptz    NOT NULL,
    end_time          timestamptz    NOT NULL,
    initial_quote     numeric(38,18) NOT NULL CHECK (initial_quote > 0),
    fee_maker_bps     numeric(38,18) NOT NULL CHECK (fee_maker_bps >= 0),
    fee_taker_bps     numeric(38,18) NOT NULL CHECK (fee_taker_bps >= 0),
    slippage_bps      numeric(38,18) NOT NULL CHECK (slippage_bps >= 0),
    status            text           NOT NULL DEFAULT 'queued'
                                     CHECK (status IN ('queued', 'running', 'done', 'failed', 'canceled')),
    processed_candles bigint         NOT NULL DEFAULT 0 CHECK (processed_candles >= 0),
    total_candles     bigint         NOT NULL DEFAULT 0 CHECK (total_candles >= 0),
    metrics           jsonb,
    error             text,
    created_at        timestamptz    NOT NULL DEFAULT now(),
    started_at        timestamptz,
    finished_at       timestamptz,
    CHECK (end_time > start_time)
);
CREATE INDEX backtest_runs_user_created_idx ON backtest_runs (user_id, created_at DESC);
CREATE INDEX backtest_runs_queued_idx ON backtest_runs (created_at) WHERE status = 'queued';

CREATE TABLE backtest_equity (
    run_id uuid           NOT NULL REFERENCES backtest_runs (id) ON DELETE CASCADE,
    ts     timestamptz    NOT NULL,
    equity numeric(38,18) NOT NULL,
    PRIMARY KEY (run_id, ts)
);

CREATE TABLE backtest_fills (
    run_id          uuid           NOT NULL REFERENCES backtest_runs (id) ON DELETE CASCADE,
    seq             integer        NOT NULL CHECK (seq >= 0),
    client_order_id text           NOT NULL,
    side            text           NOT NULL CHECK (side IN ('buy', 'sell')),
    price           numeric(38,18) NOT NULL CHECK (price > 0),
    qty             numeric(38,18) NOT NULL CHECK (qty > 0),
    fee             numeric(38,18) NOT NULL CHECK (fee >= 0),
    fee_asset       text           NOT NULL,
    liquidity       text           NOT NULL CHECK (liquidity IN ('maker', 'taker')),
    ts              timestamptz    NOT NULL,
    PRIMARY KEY (run_id, seq)
);

-- Audit log of every EngineEvent the API received (§C4). (engine_run_id, seq) makes inserts idempotent.
CREATE TABLE engine_events (
    id            bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    engine_run_id text        NOT NULL,
    seq           bigint      NOT NULL CHECK (seq > 0),
    kind          text        NOT NULL CHECK (kind IN ('order_update', 'fill', 'position', 'strategy_status',
                                                       'signal', 'risk_rejected', 'halted', 'resumed')),
    payload       jsonb       NOT NULL,
    ts            timestamptz NOT NULL,
    received_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (engine_run_id, seq)
);
CREATE INDEX engine_events_ts_idx ON engine_events (ts DESC);

CREATE TABLE halt_events (
    id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    action     text        NOT NULL CHECK (action IN ('halt', 'resume')),
    reason     text        NOT NULL,
    user_id    uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Trade-only exchange API keys, AES-256-GCM encrypted by the API (step 10).
-- Each *_enc column holds nonce (12 bytes) || ciphertext || tag (16 bytes).
-- CHECK (testnet) is deliberate: this plan never stores mainnet keys.
CREATE TABLE exchange_credentials (
    id             uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id        uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    exchange       text        NOT NULL CHECK (exchange IN ('binance')),
    label          text        NOT NULL CHECK (length(label) BETWEEN 1 AND 100),
    testnet        boolean     NOT NULL DEFAULT true CHECK (testnet),
    api_key_enc    bytea       NOT NULL CHECK (length(api_key_enc) > 28),
    api_secret_enc bytea       NOT NULL CHECK (length(api_secret_enc) > 28),
    key_version    integer     NOT NULL DEFAULT 1 CHECK (key_version > 0),
    created_at     timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, exchange, label)
);

-- +goose Down
DROP TABLE exchange_credentials;
DROP TABLE halt_events;
DROP TABLE engine_events;
DROP TABLE backtest_fills;
DROP TABLE backtest_equity;
DROP TABLE backtest_runs;
DROP TABLE candles;
DROP TABLE positions;
DROP TABLE fills;
DROP TABLE orders;
DROP TABLE strategies;
DROP TABLE users;
```

## §C7. HTTP and WebSocket API (implemented by step 08, consumed by step 09)

**General**
- Base path `/api`. JSON in and out (`Content-Type: application/json`). Field names are `snake_case`. Decimals are strings, times are `*_ms` integers, enum values are §C1 strings.
- Auth: `Authorization: Bearer <JWT>` (HS256, `MAKERBOOK_JWT_SECRET`, claims `sub` = user id, `exp` = 12 h). Every route except `POST /api/auth/login` and `GET /api/health` requires it.
- Errors: HTTP status + `{"error": {"code": "<code>", "message": "<safe text>"}}`. Codes: `bad_request` (400), `unauthorized` (401), `forbidden` (403), `not_found` (404), `conflict` (409), `engine_unavailable` (503), `internal` (500).
- Lists: `?limit=` (default 100, max 500) and `?before_ms=` (cursor on the list's time field), newest first. Response: `{"items": [...], "next_before_ms": <int|null>}`.

**DTOs.** `Order`, `Fill`, `Position`, `Candle`, `TopOfBook`, `Trade`, `Signal`, `RiskLimits`, `BacktestMetrics`, `EquityPoint` are exactly the serde JSON of the §C2 types (same field names, decimals as strings, `symbol` as `"BTCUSDT"`). Additionally:

```
Strategy     { id, name, kind, symbol, interval, mode, params, risk_limits, initial_quote_balance,
               state, state_message|null, created_ms, updated_ms }
StrategyIn   { name, kind, symbol, interval, mode, params, risk_limits, initial_quote_balance }
BacktestRun  { id, kind, symbol, interval, params, risk_limits, start_ms, end_ms, initial_quote,
               fee_maker_bps, fee_taker_bps, slippage_bps, status, processed_candles, total_candles,
               metrics: BacktestMetrics|null, error|null, created_ms, started_ms|null, finished_ms|null }
BacktestIn   { kind, symbol, interval, params, risk_limits, start_ms, end_ms, initial_quote,
               fee_maker_bps?, fee_taker_bps?, slippage_bps? }   // fees default to the engine config
EngineStatus { connected, engine_run_id|null, halted, live_enabled, version|null, started_ms|null }
Credential   { id, exchange, label, testnet, created_ms }       // keys are never returned
CredentialIn { exchange, label, api_key, api_secret }           // testnet is always true
```

**Routes**

| Method + path | Body → response | Notes |
|---|---|---|
| `POST /api/auth/login` | `{email, password}` → `{token, expires_ms}` | 401 on bad credentials (same message for unknown user and wrong password) |
| `GET /api/health` | → `{status: "ok", engine: EngineStatus}` | no auth |
| `GET /api/status` | → `EngineStatus` | |
| `GET /api/strategies` | → `{items: [Strategy]}` | no pagination |
| `POST /api/strategies` | `StrategyIn` → `Strategy` (201) | validates params + risk limits (400) |
| `GET /api/strategies/{id}` | → `Strategy` | |
| `PUT /api/strategies/{id}` | `StrategyIn` → `Strategy` | 409 unless `state = stopped` |
| `DELETE /api/strategies/{id}` | → 204 | 409 unless `state = stopped` |
| `POST /api/strategies/{id}/start` | → `Strategy` | 409 if halted or already running; 503 if engine down |
| `POST /api/strategies/{id}/stop` | `{cancel_open_orders: bool}` → `Strategy` | |
| `GET /api/orders` | `?strategy_id&status&limit&before_ms` → list of `Order` | time field `created_ms` |
| `GET /api/fills` | `?strategy_id&limit&before_ms` → list of `Fill` | time field `ts_ms` |
| `GET /api/positions` | → `{items: [Position]}` | |
| `GET /api/candles` | `?symbol&interval&start_ms&end_ms` → `{items: [Candle]}` | oldest first, max 1000 |
| `POST /api/backtests` | `BacktestIn` → `BacktestRun` (202) | status `queued` |
| `GET /api/backtests` | `?limit&before_ms` → list of `BacktestRun` | |
| `GET /api/backtests/{id}` | → `BacktestRun` | |
| `GET /api/backtests/{id}/equity` | → `{items: [EquityPoint]}` | oldest first |
| `GET /api/backtests/{id}/fills` | → `{items: [Fill]}` | oldest first |
| `POST /api/backtests/{id}/cancel` | → `BacktestRun` | 409 if already finished |
| `POST /api/halt` | `{reason}` → `{canceled_orders, stopped_strategies}` | writes `halt_events` |
| `POST /api/resume` | `{reason}` → `EngineStatus` | writes `halt_events` |
| `GET /api/credentials` | → `{items: [Credential]}` | step 10 |
| `POST /api/credentials` | `CredentialIn` → `Credential` (201) | step 10; body never logged |
| `DELETE /api/credentials/{id}` | → 204 | step 10 |
| `GET /api/ws?token=<jwt>` | WebSocket upgrade | token in query because browsers can't set headers; never logged |

**WebSocket messages.** Every frame is a JSON text message `{"type": "<type>", "data": {...}}`.

| Direction | `type` | `data` |
|---|---|---|
| server → client | each §C1 event kind (`order_update`, `fill`, `position`, `strategy_status`, `signal`, `risk_rejected`, `halted`, `resumed`) | the `data` of that `EventPayload` variant (§C2 serde), e.g. an `Order` |
| server → client | `top_of_book`, `trade`, `candle` | `TopOfBook`, `Trade`, `Candle` (only for subscribed markets) |
| server → client | `backtest_progress` | `{run_id, processed_candles, total_candles}` |
| server → client | `backtest_finished` | `{run_id, status}` |
| server → client | `engine_status` | `EngineStatus` (sent on connect and on every change) |
| client → server | `subscribe_market` / `unsubscribe_market` | `{symbol, interval}` |

Engine events go to every authenticated connection. A slow client whose send buffer fills up is disconnected (the UI reconnects and refetches).

## §C8. Environment variables

| Variable | Used by | Default | Notes |
|---|---|---|---|
| `MAKERBOOK_MODE` | api | `paper` | default `mode` for new strategies: `paper` or `live` |
| `MAKERBOOK_LIVE_ENABLED` | engine | `false` | live gate part 2 (part 1 is the `--live` flag) |
| `MAKERBOOK_ENGINE_LISTEN` | engine | `127.0.0.1:50051` | gRPC listen address |
| `MAKERBOOK_ENGINE_ADDR` | api | `127.0.0.1:50051` | gRPC dial target |
| `MAKERBOOK_API_LISTEN` | api | `127.0.0.1:8080` | HTTP listen address |
| `MAKERBOOK_DATABASE_URL` | api | — (required) | `postgres://…` |
| `MAKERBOOK_TEST_DATABASE_URL` | tests | unset → DB tests skip | 01 §10 |
| `MAKERBOOK_JWT_SECRET` | api | — (required, ≥ 32 bytes) | |
| `MAKERBOOK_KEY_ENCRYPTION_KEY` | api | — (required from step 10) | base64 of 32 random bytes, AES-256-GCM |
| `MAKERBOOK_CORS_ORIGIN` | api | `http://localhost:5173` | single allowed origin |
| `MAKERBOOK_BOOTSTRAP_EMAIL` / `MAKERBOOK_BOOTSTRAP_PASSWORD` | api | unset | if both set and no user exists, create that user at startup |
| `MAKERBOOK_FEE_MAKER_BPS` / `MAKERBOOK_FEE_TAKER_BPS` | engine | `10` / `10` | decimal strings |
| `MAKERBOOK_BINANCE_WS_URL` | engine | `wss://stream.binance.com:9443` | public market data |
| `MAKERBOOK_BINANCE_REST_URL` | engine | `https://api.binance.com` | public market-data endpoints only |
| `MAKERBOOK_BINANCE_TESTNET_REST_URL` | engine | `https://testnet.binance.vision` | trading; host must be `testnet.binance.vision` |
| `MAKERBOOK_BINANCE_TESTNET_WS_URL` | engine | `wss://stream.testnet.binance.vision` | user-data stream (step 10 verifies the exact path) |
| `MAKERBOOK_DATA_DIR` | engine | `./data` | historical dumps for backtests (step 05); gitignored |
| `MAKERBOOK_EVENT_BUFFER` | engine | `10000` | §C4 rule 3 |
| `MAKERBOOK_LOG` | engine, api | `info` | tracing filter / slog level |
| `MAKERBOOK_LOG_FORMAT` | engine, api | `json` | `json` or `text` |
| `MAKERBOOK_METRICS_LISTEN` | engine, api | unset = off | Prometheus `/metrics` listen address (step 11) |

The engine never connects to Postgres. The API is the only database client (00 §4).
