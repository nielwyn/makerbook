# Step 06 — Rust risk, kill switch, order state machine, paper executor

## Goal
Crates makerbook-risk (KillSwitch, RiskManager: Signal → sized/rounded OrderRequest or rejection; daily-loss/drawdown breaches) and makerbook-exec (Clock, OrderState state machine, C3 Executor trait, PaperExecutor filling against the live book). Risk + OrderState are sync/deterministic so the backtester (step 05) reuses them.

## Depends on
- Steps 02–04 merged: `cd engine && cargo test -p makerbook-domain -p makerbook-market -p makerbook-indicators -p makerbook-strategy`
- contracts/C1-vocab.md, C2-domain.md, C3-traits.md (Executor section), C4-events-db.md (rules 2, 6)

## Context
RiskManager::check order of rules (first failure → RiskRejection with that code):
1. kill switch halted → Halted. Strategy tripped (breach) → Tripped, unless signal is sell (risk-reducing sells always allowed).
2. input.open_orders ≥ max_open_orders → MaxOpenOrders.
3. Sell sizing: spot long-only. ClosePosition → qty = position.qty; BaseQty(q) with q > position.qty → InsufficientPosition; position flat → InsufficientPosition. Buy with ClosePosition → InvalidSignal.
4. Order type + price:
   - passive → LimitMaker GTC; price = limit_price or (buy: best bid, sell: best ask).
   - urgent with limit_price → Limit IOC at limit_price; urgent without → Market (price None; reference price for sizing = ask for buy, bid for sell).
   - needs top_of_book and none → NoMarketData.
5. Buy qty: BaseQty(q) → q; QuoteAmount(a) → a / price_or_reference.
6. Round: price = rules.round_price(price, side); qty = rules.round_qty(qty); qty == 0 → BelowMinimum.
7. Buy limits (notional = qty·price_or_reference): notional > max_order_quote → MaxOrder; (position.qty·mark + notional) > max_position_quote → MaxPosition; notional·(1 + taker_bps/10000) > quote_available → InsufficientBalance.
8. rules.validate(price_or_reference, qty) → Err → BelowMinimum (min_qty/min_notional) or RuleViolation (other).
No clamping: reject with a reason. reason strings are short, deterministic, include numbers (e.g. "notional 150 > max_order_quote 100").

RiskManager::on_mark(equity, ts_ms): day = Interval::D1.align(ts); new day → day_start_equity = equity. daily loss = day_start_equity − equity > max_daily_loss_quote → DailyLoss breach. peak = max(peak, equity); (peak − equity)/peak·100 > max_drawdown_pct → Drawdown breach. Returns Some(breach) only the first time; tripped stays until reset_trip().

OrderState (one per executor; BTreeMap keyed by ClientOrderId):
- insert(req) → status PendingNew, filled_qty 0, created_ms = updated_ms = req.ts_ms. Same client_order_id again → return existing order unchanged (idempotent).
- transition(id, next, ts, reason) → must satisfy OrderStatus::can_transition_to else InvalidTransition.
- apply_fill(fill): duplicate (client_order_id, fill_id) → Ok(None). fill.qty > remaining → Overfill. filled_qty += qty; avg_fill_price = qty-weighted (round 18 dp half-away); status Filled if remaining == 0 else PartiallyFilled; updated_ms = fill.ts_ms.

PaperExecutor (one per symbol; fills always full remaining qty, fee_asset = symbol quote, fee = FeeSchedule on notional, fill_id "1","2",… per order):
- submit: halted → Err(Halted). rules.validate fails → order Rejected (Ok, with reject_reason). Otherwise PendingNew → New, then:
  - Market: no tob → Rejected "no market data"; else taker fill at ask (buy) / bid (sell).
  - LimitMaker: crosses (buy price ≥ ask / sell price ≤ bid) → Rejected "would immediately match"; else rests.
  - Limit GTC marketable → taker fill at ask/bid (price improvement); else rests. Limit IOC/FOK not marketable → Expired.
- Resting order (maker, fill at its own limit price) fills when a trade prints strictly through it (buy: trade.price < limit; sell: trade.price > limit) or the opposite best price moves strictly through it (buy: ask < limit; sell: bid > limit).
- Event order per C4 rule 2: OrderUpdate(New) before any Fill; after each fill: Fill then OrderUpdate. Rejected/Expired/Canceled also emit OrderUpdate.
- cancel: open → Canceled; unknown → UnknownOrder; terminal → NotOpen. cancel_all cancels every open order (used by Halt; must finish < 100 ms for 1000 orders).
- Time from injected Clock (SystemClock in prod, ManualClock in tests).
- A background tokio task consumes tob watch + trades broadcast; shutdown() stops it.

## Files
- engine/Cargo.toml — modify — members "crates/risk", "crates/exec" + workspace deps
- engine/crates/risk/{Cargo.toml, src/{lib,error,kill_switch,manager}.rs} — new
- engine/crates/exec/{Cargo.toml, src/{lib,error,clock,order_state,executor,paper}.rs, tests/paper.rs} — new
Deps: risk = makerbook-domain, rust_decimal, serde, thiserror (sync; no tokio). exec = makerbook-domain, makerbook-risk, rust_decimal, thiserror, tokio [sync,rt,macros,time], async-trait, tracing; dev tokio [test-util,rt-multi-thread], rust_decimal_macros.

## Interfaces
```rust
// ---- makerbook-risk
#[derive(Debug, Clone, Default)]
pub struct KillSwitch; // Arc<AtomicBool> inside
impl KillSwitch { pub fn new() -> Self; pub fn halt(&self); pub fn resume(&self); pub fn is_halted(&self) -> bool; }

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)] #[serde(rename_all = "snake_case")]
pub enum RejectCode { Halted, Tripped, MaxOpenOrders, InsufficientPosition, InvalidSignal, NoMarketData, BelowMinimum, MaxOrder, MaxPosition, InsufficientBalance, RuleViolation }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct RiskRejection { pub code: RejectCode, pub reason: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum BreachKind { DailyLoss, Drawdown }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct RiskBreach { pub kind: BreachKind, pub reason: String, pub ts_ms: TsMs }
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)] #[non_exhaustive]
pub enum RiskError { #[error("invalid risk limits: {0}")] InvalidLimits(String) }

pub struct RiskInput<'a> {
    pub signal: &'a Signal,
    pub position: &'a Position,
    pub quote_available: Decimal,          // free quote minus quote reserved by open buys
    pub open_orders: usize,
    pub top_of_book: Option<&'a TopOfBook>,
    pub mark_price: Price,                 // for position notional
    pub rules: &'a SymbolRules,
}
#[derive(Debug, Clone)]
pub struct RiskManager;
impl RiskManager {
    pub fn new(limits: RiskLimits, fees: FeeSchedule, kill: KillSwitch, initial_equity: Decimal, ts_ms: TsMs) -> Result<Self, RiskError>; // limits.validate()
    pub fn check(&self, input: &RiskInput<'_>, client_order_id: ClientOrderId, mode: Mode, ts_ms: TsMs) -> Result<OrderRequest, RiskRejection>;
    pub fn on_mark(&mut self, equity: Decimal, ts_ms: TsMs) -> Option<RiskBreach>;
    pub fn is_tripped(&self) -> bool;
    pub fn reset_trip(&mut self);
    pub fn limits(&self) -> &RiskLimits;
}

// ---- makerbook-exec
pub trait Clock: Send + Sync + std::fmt::Debug { fn now_ms(&self) -> TsMs; }
#[derive(Debug, Default)] pub struct SystemClock;
#[derive(Debug, Default)] pub struct ManualClock; // AtomicI64
impl ManualClock { pub fn new(ts_ms: TsMs) -> Self; pub fn set(&self, ts_ms: TsMs); pub fn advance(&self, ms: i64); }

#[derive(Debug, Clone, PartialEq, thiserror::Error)] #[non_exhaustive]
pub enum ExecError {
    #[error("unknown order {0}")] UnknownOrder(String),
    #[error("order {0} is not open")] NotOpen(String),
    #[error("invalid transition {from} -> {to}")] InvalidTransition { from: OrderStatus, to: OrderStatus },
    #[error("fill qty {qty} exceeds remaining {remaining}")] Overfill { qty: Qty, remaining: Qty },
    #[error("trading halted")] Halted,
    #[error(transparent)] Exchange(#[from] ExchangeError),
    #[error(transparent)] Domain(#[from] DomainError),
}

#[derive(Debug, Clone, Default)]
pub struct OrderState;
impl OrderState {
    pub fn new() -> Self;
    pub fn insert(&mut self, req: &OrderRequest) -> Order;
    pub fn transition(&mut self, id: &ClientOrderId, next: OrderStatus, ts_ms: TsMs, reason: Option<String>) -> Result<Order, ExecError>;
    pub fn set_exchange_order_id(&mut self, id: &ClientOrderId, exchange_order_id: String) -> Result<(), ExecError>;
    pub fn apply_fill(&mut self, fill: &Fill) -> Result<Option<Order>, ExecError>;
    pub fn get(&self, id: &ClientOrderId) -> Option<&Order>;
    pub fn open_orders(&self) -> Vec<Order>; // sorted (created_ms, client_order_id)
    pub fn open_buy_reserved_quote(&self) -> Decimal; // Σ remaining·price over open buys with a price
}

// Executor + ExecEvent exactly per C3 (in executor.rs).

pub struct PaperExecutor;
impl PaperExecutor {
    pub fn start(
        rules: SymbolRules,
        fees: FeeSchedule,
        top_of_book: tokio::sync::watch::Receiver<Option<TopOfBook>>,
        trades: tokio::sync::broadcast::Receiver<Trade>,
        kill: KillSwitch,
        clock: std::sync::Arc<dyn Clock>,
    ) -> std::sync::Arc<Self>;
    pub async fn shutdown(&self);
}
// impl Executor for PaperExecutor (mode() == Mode::Paper)
```

## Tasks
1. Register crates/deps; `cargo check -p makerbook-risk -p makerbook-exec`.
2. KillSwitch + tests (clone shares state).
3. RiskManager::check + one test per RejectCode + happy paths (passive buy quote→qty rounding; urgent market buy sizing from ask; ClosePosition sell; tripped still allows sell).
4. RiskManager::on_mark + tests (daily-loss breach once; day rollover resets baseline; drawdown from peak; reset_trip).
5. Clock types + OrderState + tests (insert idempotent; full transition table spot-check; fills: partial→filled, duplicate ignored, overfill, weighted avg; open_buy_reserved_quote).
6. Executor trait + ExecEvent (C3).
7. PaperExecutor + tests/paper.rs (tokio, ManualClock, channel-driven tob/trades): market fill at ask/bid with taker fee; limit_maker reject on cross; resting buy fills on trade strictly below; not on trade at equal price; IOC expires; cancel/cancel_all; halted submit → Err(Halted); event order per C4 rule 2; cancel_all of 1000 orders < 100 ms.
8. fmt, clippy, docs.

## Acceptance
```
cd engine && cargo fmt --check
cd engine && cargo clippy --workspace --all-targets -- -D warnings
cd engine && cargo test -p makerbook-risk -p makerbook-exec
cd engine && cargo test --workspace
grep -rnE '\bf(32|64)\b' engine/crates/risk/src engine/crates/exec/src                                         # empty
grep -rnE 'SystemTime|Instant::now|Utc::now|HashMap|HashSet|tokio' engine/crates/risk/src                      # empty
grep -rnE 'SystemTime|Instant::now|Utc::now' engine/crates/exec/src | grep -v 'clock.rs'                        # empty
```

## Out of scope
LiveExecutor/exchange trading (10) · gRPC/event seq/engine_run_id (07) · persistence (08) · backtest fill model (05) · partial-fill/queue-position modelling.
