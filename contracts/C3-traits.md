# C3 — Traits
## In makerbook-domain (step 02). Impl: MarketData → step 03, Exchange → step 10
```rust
/// Public market data. May use mainnet public endpoints.
#[async_trait::async_trait]
pub trait MarketData: Send + Sync {
    /// Lowercase exchange name from C1, e.g. "binance".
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
/// There is deliberately no method that moves funds out of the account. Never add one.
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
## Strategy — crate makerbook-strategy (step 04; ml in step 11)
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
/// Parses and validates params_json for `kind`, then builds the strategy. TrendVol (approved
/// 2026-12-20) → TrendVolParams + makerbook_strategy::TrendVol.
pub fn build_strategy(id: StrategyId, kind: StrategyKind, symbol: Symbol, interval: Interval, params_json: &str)
    -> Result<Box<dyn Strategy>, StrategyError>;
```
## Executor — crate makerbook-exec (PaperExecutor step 06, LiveExecutor step 10)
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
`StrategyError`, `ExecError`: thiserror enums owned by those steps. Risk-manager API belongs to step 06 only (not a contract).
