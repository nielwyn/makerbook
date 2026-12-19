# Step 04 — Rust indicators and strategies

## Goal
Crates makerbook-indicators (incremental EMA, RSI, ATR, VWAP in Decimal) and makerbook-strategy (C3 Strategy trait, StrategyContext, build_strategy, Dca, EmaCrossRsi). Sync, deterministic, no I/O.

## Depends on
- engine workspace + makerbook-domain: `cd engine && cargo test -p makerbook-domain`
- contracts/C1-vocab.md, C2-domain.md (Candle, Fill, Position, TopOfBook, Signal, SignalSize, Urgency, StrategyId, StrategyKind, DcaParams, EmaCrossRsiParams, Symbol, Interval), C3-traits.md (Strategy section)

## Context
- 01 §3: no clock, randomness, HashMap/HashSet, I/O, tokio.
- After each update round stored state `round_dp_with_strategy(18, MidpointAwayFromZero)`. Checked arithmetic; overflow in update → keep previous state, return None; never panic.
- EMA(n): α = 2/(n+1); seed = SMA of first n inputs (first value at input n); then α·x + (1−α)·prev.
- RSI(n) Wilder: needs n+1 closes; first avg gain/loss = mean of first n changes; then avg = (prev·(n−1) + cur)/n; RSI = 100 − 100/(1 + g/l); l = 0 → 100; g = l = 0 → 50.
- ATR(n) Wilder: TR = max(h−l, |h−prev_c|, |l−prev_c|); first TR = h−l; first ATR = mean of first n TRs; then Wilder smoothing.
- VWAP: tp = (h+l+c)/3; Σ(tp·vol)/Σvol; reset when open_time_ms enters a new UTC day (Interval::D1.align); None while Σvol = 0.
- RSI(14) reference: StockCharts Wilder sample at 4-dp closes (44.3389 44.0902 …) → after 15th close ≈ 70.53, then 66.32, 66.55, 69.41, 66.36, 57.97 (±0.01). The 2-dp rounded closes give ≈0.07 lower values; don't use them for this check. (Done in step 04: see reference_rsi14 in rsi.rs.)
- Strategies ignore candles with wrong symbol/interval or open_time_ms ≤ last seen (return no signals).
- Dca (warmup 0): count closed candles from 1; buy on candles 1, 1+n, 1+2n… while buys_emitted < max_buys (if set). Skip (still count) if ctx.open_orders > 0 or ctx.quote_balance < quote_amount. Signal: buy, QuoteAmount(quote_amount), limit_price = close·(1 − limit_offset_bps/10000) unrounded, passive, reason "dca buy #<k>" (k from 1), ts_ms = candle.close_time_ms. buys_emitted counts signals.
- EmaCrossRsi (warmup max(slow, rsi_period+1)): update EMA fast/slow + RSI with close. No signal until all ready and a previous fast/slow pair exists. Up = prev_fast ≤ prev_slow && fast > slow; down = prev_fast ≥ prev_slow && fast < slow.
  - Entry: flat, open_orders == 0, up, rsi ≤ rsi_buy_max, quote_balance ≥ quote_amount → buy QuoteAmount, limit None, passive.
  - Exit: qty > 0, open_orders == 0, (down or rsi ≥ rsi_sell_min) → sell ClosePosition, limit None, urgent.
  - ≤1 signal per candle. reason: "ema <f>/<s> cross up, rsi <rsi 2dp>" | "ema <f>/<s> cross down, rsi <..>" | "rsi <..> >= <rsi_sell_min>".
- ml: build_strategy → StrategyError::Unsupported("ml") (step 11 adds it).

## Files
- engine/Cargo.toml — modify — members "crates/indicators", "crates/strategy" + new workspace deps
- engine/crates/indicators/{Cargo.toml, src/{lib,error,ema,rsi,atr,vwap}.rs, benches/indicators.rs} — new (bench: 100k EMA/RSI updates, criterion, `harness = false`)
- engine/crates/strategy/{Cargo.toml, src/{lib,error,dca,ema_cross_rsi,build}.rs, tests/determinism.rs} — new
Deps: indicators = makerbook-domain, rust_decimal, thiserror; dev rust_decimal_macros, proptest, criterion. strategy = makerbook-domain, makerbook-indicators, rust_decimal, serde_json, thiserror; dev rust_decimal_macros, proptest. No tokio, no tracing.

## Interfaces
```rust
// makerbook-indicators
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)] #[non_exhaustive]
pub enum IndicatorError { #[error("period must be >= {min}, got {got}")] InvalidPeriod { min: usize, got: usize } }
pub trait Indicator {
    type Input;
    fn update(&mut self, input: Self::Input) -> Option<Decimal>; // new value once ready
    fn value(&self) -> Option<Decimal>;
    fn is_ready(&self) -> bool;
    fn warmup(&self) -> usize;
    fn reset(&mut self);
}
pub struct Ema;  impl Ema  { pub fn new(period: usize) -> Result<Self, IndicatorError>; } // Input=Decimal, period>=1
pub struct Rsi;  impl Rsi  { pub fn new(period: usize) -> Result<Self, IndicatorError>; } // Input=Decimal, period>=2, warmup=period+1
pub struct Atr;  impl Atr  { pub fn new(period: usize) -> Result<Self, IndicatorError>; } // Input=(high, low, close): (Decimal, Decimal, Decimal)
pub struct Vwap; impl Vwap { pub fn new() -> Self; }                                       // Input=(open_time_ms, high, low, close, volume): (TsMs, Decimal, Decimal, Decimal, Decimal)
// Atr and Vwap also: pub fn update_candle(&mut self, c: &Candle) -> Option<Decimal>  (convenience wrapper over update)
// all derive Debug, Clone; Vwap also Default

// makerbook-strategy: Strategy, StrategyContext, build_strategy exactly per C3.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)] #[non_exhaustive]
pub enum StrategyError {
    #[error("invalid params: {0}")] InvalidParams(String), // JSON or validate() error
    #[error("unsupported strategy kind: {0}")] Unsupported(&'static str),
    #[error(transparent)] Indicator(#[from] makerbook_indicators::IndicatorError),
}
pub struct Dca;         impl Dca         { pub fn new(id: StrategyId, symbol: Symbol, interval: Interval, params: DcaParams) -> Result<Self, StrategyError>; }
pub struct EmaCrossRsi; impl EmaCrossRsi { pub fn new(id: StrategyId, symbol: Symbol, interval: Interval, params: EmaCrossRsiParams) -> Result<Self, StrategyError>; }
// both: impl Strategy, derive Debug
```

## Tasks
1. Register crates/deps, empty libs; `cargo check -p makerbook-indicators -p makerbook-strategy`.
2. Indicator + Ema + tests (SMA seed; 1..=10 period 3 known values; constant → constant; reset).
3. Rsi + tests (reference data; all-up → 100; flat → 50; proptest in [0,100]).
4. Atr + tests (hand-computed 3-period incl. gap-up; first-TR rule).
5. Vwap + tests (hand-computed; UTC-day reset; zero volume → None).
6. StrategyContext, Strategy, StrategyError, build_strategy (serde_json into C2 params (deny_unknown_fields) → validate()).
7. Dca + tests (schedule 1, 1+n…; max_buys; skip on open order / low balance; limit maths; wrong symbol/interval/out-of-order ignored).
8. EmaCrossRsi + tests (no signal in warmup; rise-then-fall → exactly one buy then one sell; RSI gate blocks entry; rsi_sell_min exit without cross; no entry while holding).
9. tests/determinism.rs: 2000 formula-generated candles through both strategies twice → equal signal vecs and identical serde_json bytes.
10. Bench, fmt, clippy, docs.

## Acceptance
```
cd engine && cargo fmt --check
cd engine && cargo clippy -p makerbook-indicators -p makerbook-strategy --all-targets -- -D warnings
cd engine && cargo test -p makerbook-indicators -p makerbook-strategy        # includes RSI reference test
cd engine && cargo test -p makerbook-domain
cd engine && cargo bench -p makerbook-indicators --no-run
grep -rnE '\bf(32|64)\b' engine/crates/indicators/src engine/crates/strategy/src                                              # empty
grep -rnE 'SystemTime|Instant::now|Utc::now|rand::|HashMap|HashSet|tokio' engine/crates/indicators/src engine/crates/strategy/src   # empty
```

## Out of scope
Risk/sizing/rounding to exchange rules/orders (06) · ML + ort (11) · backtest harness (05) · any makerbook-domain change (missing type → Stop).
