# C2 — Domain types (`makerbook-domain`, engine/crates/domain; built in step 02, crate must match this)
- No I/O, clock or randomness (except `ClientOrderId::new_random`).
- Enums: derive `Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize`, `#[serde(rename_all="snake_case")]` (Interval: `rename="1m"` etc.); `as_str(self)->&'static str`, `Display`=as_str, `FromStr<Err=DomainError>`.
- Structs: derive `Debug, Clone, PartialEq, Serialize, Deserialize` (+`Eq` where possible); pub fields.
- Stored decimals (positions) rounded `round_dp_with_strategy(18, MidpointAwayFromZero)` (= Postgres NUMERIC(38,18)).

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
    /// The C1 order-status transition table.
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
    pub fee_asset: String,     // e.g. "USDT". Paper and backtest charge like live Binance spot without
                               // BNB (approved 2026-12-20): buy → base asset (e.g. "BTC"), sell → quote
                               // asset; see FeeSchedule::spot_fee. BNB-fee mode is live-only.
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
    pub realized_pnl: Decimal,     // quote asset, net of quote- and base-asset fees
    pub fees_paid_quote: Decimal,  // quote asset
    /// Approved 2026-12-20: fees in a third asset (e.g. BNB) not converted to quote, by asset.
    /// #[serde(default)]; JSON {"BNB":"0.0012"}; proto Position.other_fees (map<string,string>);
    /// DB positions.other_fees jsonb (migration 00002).
    pub other_fees: BTreeMap<String, Decimal>,
    pub updated_ms: TsMs,
}
impl Position {
    pub fn flat(strategy_id: StrategyId, symbol: Symbol, ts_ms: TsMs) -> Self;
    pub fn is_flat(&self) -> bool;
    /// Rules (all-or-nothing: on Err the position is unchanged). Amended (approved 2026-12-20):
    /// base-asset fees are part of the cost basis, third-asset fees are recorded.
    /// - fill.symbol != self.symbol → SymbolMismatch
    /// - buy:  cost = qty*avg + fq*fp; qty += fq − base_fee (below 0 → Oversell); avg = cost / qty
    ///         (if the fee leaves qty 0: realized -= cost)
    /// - sell: fq > qty → Oversell; realized += (fp - avg) * fq; qty -= fq
    /// - fee in quote asset: realized -= fee; fees_paid_quote += fee
    /// - fee in base asset:  buy → as above; sell → qty -= fee (below 0 → Oversell),
    ///                       realized -= fee * avg; both: fees_paid_quote += fee * fp
    /// - fee in any other asset: other_fees[asset] += fee (unconverted)
    /// - qty == 0 → avg = 0; updated_ms = fill.ts_ms; round stored fields to 18 dp, half away from zero
    pub fn apply_fill(&mut self, fill: &Fill) -> Result<(), DomainError>;
    /// apply_fill, but a third-asset fee is converted at fee_asset_price (quote per 1 fee asset)
    /// when given: realized -= fee * price; fees_paid_quote += fee * price. None = apply_fill.
    pub fn apply_fill_converted(&mut self, fill: &Fill, fee_asset_price: Option<Price>) -> Result<(), DomainError>;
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
    /// Approved 2026-12-20. Binance spot default (no BNB): buy → (fee(qty), base asset),
    /// sell → (fee(price*qty), quote asset). Unrounded.
    pub fn spot_fee(&self, symbol: &Symbol, side: Side, price: Price, qty: Qty, liquidity: Liquidity) -> (Decimal, String);
}

// ---- strategy.rs
/// Serializes as the hyphenated UUID string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StrategyId(pub uuid::Uuid);
// impl Display, FromStr (Err = DomainError::InvalidValue)
pub enum StrategyKind { Dca, EmaCrossRsi, Ml, TrendVol }   // TrendVol = "trend_vol" (approved 2026-12-20)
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
/// Approved 2026-12-20. Trend filter × vol target, port of testing/research/trend/signals.py
/// w_trendvol (sig_sma × volscale, then band). Per closed candle: target = (close > SMA(sma_period)
/// ? 1 : 0) × min(1, target_vol / realized_vol), realized_vol = annualized (365.25 days) sample
/// stdev of the last vol_lookback log returns; research warm-up (expanding windows from
/// max(5, N/5) bars; no vol → 0). Held target changes only when |target − held| >= band or the
/// target hits 0/1. Exposure = fraction of strategy equity (free quote + base × close); rebalances
/// with urgent market orders (QuoteAmount buys keeping 0.5% of free quote back, BaseQty sells,
/// ClosePosition at 0) when the held target changed or |held − exposure| >= band; nothing while
/// an order is open. Research params: interval 1d, sma_period 50, target_vol 0.4, vol_lookback 30,
/// band 0.1. JSON example: {"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}
/// Optional params (approved 2026-12-22, optional, defaults keep prior behaviour):
/// `trend_margin` (Decimal string, default "0", 0 <= v <= 0.2): hysteresis on the trend gate; it
/// turns on only when close > SMA x (1 + m), off only when close < SMA x (1 - m), else keeps its
/// previous state, derived by replaying the gate over the retained closes (2 x the longest SMA
/// period; starts off; no stored state). `sma_periods` (array of 1-5 distinct ints in [20, 400]):
/// replaces `sma_period` (which must then be absent; mutually exclusive); trend weight = fraction
/// of the SMAs the close is above (each gate with the same trend_margin), target = weight x vol
/// scale. JSON examples: {"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1",
/// "trend_margin":"0.02"} and {"sma_periods":[50,100,200],"target_vol":"0.4","vol_lookback":30,
/// "band":"0.1"}
#[serde(deny_unknown_fields)]
pub struct TrendVolParams {
    #[serde(default)] // 0 = not set (only with sma_periods)
    pub sma_period: u32,
    pub target_vol: Decimal,
    pub vol_lookback: u32,
    pub band: Decimal,
    #[serde(default)] // approved 2026-12-22, optional, defaults keep prior behaviour
    pub trend_margin: Decimal,
    #[serde(default)] // approved 2026-12-22, optional, defaults keep prior behaviour
    pub sma_periods: Option<Vec<u32>>,
}
impl TrendVolParams {
    /// 20 <= sma_period <= 400; 0.05 <= target_vol <= 2; 5 <= vol_lookback <= 365; 0 < band <= 0.5;
    /// 0 <= trend_margin <= 0.2; sma_periods: 1-5 distinct entries in [20, 400], no sma_period.
    pub fn validate(&self) -> Result<(), DomainError>;
}
// `ml` params are defined by step 11 (they travel as params_json, so no contract change).

// ---- event.rs
/// What the engine emits. engine_run_id is added by the gRPC layer (C5).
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
    /// The C1 event kind string, e.g. "order_update".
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

// ---- exchange.rs  (the traits are in C3)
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
