//! Per-strategy pre-trade checks and loss/drawdown breach tracking.

use std::collections::VecDeque;

use makerbook_domain::{
    ClientOrderId, Decimal, FeeSchedule, Interval, Mode, OrderRequest, OrderType, Position, Price,
    Qty, RiskLimits, Side, Signal, SignalSize, SymbolRules, TimeInForce, TopOfBook, TsMs, Urgency,
};
use serde::{Deserialize, Serialize};

use crate::{KillSwitch, RiskError};

/// Why a signal was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectCode {
    /// The kill switch is engaged.
    Halted,
    /// The strategy tripped a loss/drawdown breach (buys blocked, sells allowed).
    Tripped,
    /// Too many open orders.
    MaxOpenOrders,
    /// Selling more than the position holds, or the position is flat.
    InsufficientPosition,
    /// The signal makes no sense (e.g. buy with close_position).
    InvalidSignal,
    /// A price had to come from the book and there is no book.
    NoMarketData,
    /// Quantity rounds to zero or is below the exchange minimums.
    BelowMinimum,
    /// Order notional above max_order_quote.
    MaxOrder,
    /// Resulting position notional above max_position_quote.
    MaxPosition,
    /// Not enough free quote to pay for the order plus taker fee.
    InsufficientBalance,
    /// Any other exchange-rule violation.
    RuleViolation,
    /// More orders in the last minute than [`RiskGuards::max_orders_per_minute`].
    OrderRate,
    /// Entry refused: the price moved more than [`RiskGuards::price_band_pct`] from the
    /// reference (previous candle close), or the order price is that far from the mark.
    PriceBand,
}

/// Engine-side guards that are not part of [`RiskLimits`] (C2). Same defaults in
/// backtest, paper and live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskGuards {
    /// Max orders accepted per strategy in any rolling 60 s window (0 = off).
    pub max_orders_per_minute: u32,
    /// Max % deviation for entries (buys) of the mark from the previous candle close, and
    /// of the order price from the mark (0 = off).
    pub price_band_pct: Decimal,
}

/// Default [`RiskGuards::max_orders_per_minute`].
pub const DEFAULT_MAX_ORDERS_PER_MINUTE: u32 = 10;

impl Default for RiskGuards {
    fn default() -> Self {
        Self {
            max_orders_per_minute: DEFAULT_MAX_ORDERS_PER_MINUTE,
            price_band_pct: Decimal::TEN,
        }
    }
}

/// Loss/drawdown state carried from one [`RiskManager`] to the next one of the same
/// strategy (restart), relative to the last marked equity so a new allocation still works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskCarry {
    /// UTC day start of the day the loss belongs to.
    pub day_start_ms: TsMs,
    /// Loss since the UTC day start, at the last mark (negative = gain).
    pub day_loss: Decimal,
    /// Peak equity minus the last marked equity (>= 0).
    pub below_peak: Decimal,
}

/// Absolute loss/drawdown state from the API's DB (StartStrategyRequest.day_start_equity /
/// peak_equity, approved 2026-12-20), for a start after an engine restart when no in-process
/// [`RiskCarry`] exists. Same accounting as the start equity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RiskSeed {
    /// Strategy equity at the start of the current UTC day.
    pub day_start_equity: Option<Decimal>,
    /// Peak strategy equity over its history.
    pub peak_equity: Option<Decimal>,
}

/// A rejected signal: machine code plus a short deterministic reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskRejection {
    /// Rejection category.
    pub code: RejectCode,
    /// Short reason including the numbers involved.
    pub reason: String,
}

/// Kind of risk breach that trips a strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreachKind {
    /// Loss since the start of the UTC day exceeded max_daily_loss_quote.
    DailyLoss,
    /// Drawdown from peak equity exceeded max_drawdown_pct.
    Drawdown,
}

/// A breach reported by [`RiskManager::on_mark`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskBreach {
    /// Breach kind.
    pub kind: BreachKind,
    /// Short reason including the numbers involved.
    pub reason: String,
    /// Mark time that caused the breach.
    pub ts_ms: TsMs,
}

/// Everything [`RiskManager::check`] needs to judge one signal.
#[derive(Debug, Clone, Copy)]
pub struct RiskInput<'a> {
    /// The signal to check.
    pub signal: &'a Signal,
    /// The strategy's current position in the signal's symbol.
    pub position: &'a Position,
    /// Free quote minus quote reserved by open buys.
    pub quote_available: Decimal,
    /// Number of open orders of this strategy.
    pub open_orders: usize,
    /// Latest top of book, if any.
    pub top_of_book: Option<&'a TopOfBook>,
    /// Mark price for the position notional.
    pub mark_price: Price,
    /// Exchange rules for the symbol.
    pub rules: &'a SymbolRules,
}

/// Per-strategy risk manager. Sync and deterministic.
#[derive(Debug, Clone)]
pub struct RiskManager {
    limits: RiskLimits,
    fees: FeeSchedule,
    kill: KillSwitch,
    guards: RiskGuards,
    tripped: bool,
    day_start_ms: TsMs,
    day_start_equity: Decimal,
    peak_equity: Decimal,
    last_equity: Decimal,
    /// Accept times of recent orders (rolling 60 s window).
    recent_orders: VecDeque<TsMs>,
    /// Close of the candle before the last one seen by [`RiskManager::on_close`].
    prev_close: Option<Price>,
    last_close: Option<Price>,
}

const MINUTE_MS: TsMs = 60_000;

/// |a - b| / b * 100; None when b <= 0.
fn deviation_pct(a: Decimal, b: Decimal) -> Option<Decimal> {
    if b <= Decimal::ZERO {
        return None;
    }
    (a - b)
        .abs()
        .checked_div(b)
        .and_then(|r| r.checked_mul(Decimal::ONE_HUNDRED))
}

fn reject(code: RejectCode, reason: String) -> RiskRejection {
    RiskRejection { code, reason }
}

fn mul(a: Decimal, b: Decimal) -> Result<Decimal, RiskRejection> {
    a.checked_mul(b)
        .ok_or_else(|| reject(RejectCode::RuleViolation, format!("{a} * {b} overflows")))
}

fn add(a: Decimal, b: Decimal) -> Result<Decimal, RiskRejection> {
    a.checked_add(b)
        .ok_or_else(|| reject(RejectCode::RuleViolation, format!("{a} + {b} overflows")))
}

/// qty = amount / price; price must be > 0.
fn qty_for_amount(amount: Decimal, price: Price) -> Result<Qty, RiskRejection> {
    if price <= Decimal::ZERO {
        return Err(reject(
            RejectCode::RuleViolation,
            format!("price {price} must be > 0"),
        ));
    }
    amount.checked_div(price).ok_or_else(|| {
        reject(
            RejectCode::RuleViolation,
            format!("{amount} / {price} overflows"),
        )
    })
}

impl RiskManager {
    /// Builds a manager after `limits.validate()`. `initial_equity` seeds the day baseline
    /// and the equity peak; it must be >= 0.
    pub fn new(
        limits: RiskLimits,
        fees: FeeSchedule,
        kill: KillSwitch,
        initial_equity: Decimal,
        ts_ms: TsMs,
    ) -> Result<Self, RiskError> {
        limits
            .validate()
            .map_err(|e| RiskError::InvalidLimits(e.to_string()))?;
        if initial_equity < Decimal::ZERO {
            return Err(RiskError::InvalidLimits(format!(
                "initial equity {initial_equity} must be >= 0"
            )));
        }
        if fees.maker_bps < Decimal::ZERO || fees.taker_bps < Decimal::ZERO {
            return Err(RiskError::InvalidLimits(format!(
                "fees must be >= 0, got maker {} taker {}",
                fees.maker_bps, fees.taker_bps
            )));
        }
        Ok(Self {
            limits,
            fees,
            kill,
            guards: RiskGuards::default(),
            tripped: false,
            day_start_ms: Interval::D1.align(ts_ms),
            day_start_equity: initial_equity,
            peak_equity: initial_equity,
            last_equity: initial_equity,
            recent_orders: VecDeque::new(),
            prev_close: None,
            last_close: None,
        })
    }

    /// Replaces the default [`RiskGuards`].
    pub fn with_guards(mut self, guards: RiskGuards) -> Self {
        self.guards = guards;
        self
    }

    /// Continues the loss/drawdown state of an earlier manager of the same strategy. Called
    /// right after [`RiskManager::new`] (whose `initial_equity` is the restart equity): a loss
    /// from the same UTC day (by `ts_ms`) still counts, and the peak stays above the current
    /// equity by the same amount. A carry from an earlier UTC day only keeps the peak.
    pub fn restore(&mut self, carry: &RiskCarry, ts_ms: TsMs) {
        let equity = self.last_equity;
        if Interval::D1.align(ts_ms) == carry.day_start_ms {
            self.day_start_ms = carry.day_start_ms;
            self.day_start_equity = equity + carry.day_loss;
        }
        if carry.below_peak > Decimal::ZERO {
            self.peak_equity = self.peak_equity.max(equity + carry.below_peak);
        }
    }

    /// Seeds the baseline of the current UTC day (the one of `new`'s `ts_ms`) and the equity
    /// peak from absolute values (engine restart). Called right after [`RiskManager::new`];
    /// a peak below the current equity is ignored, negative values are ignored.
    pub fn seed(&mut self, seed: &RiskSeed) {
        if let Some(d) = seed.day_start_equity.filter(|d| *d >= Decimal::ZERO) {
            self.day_start_equity = d;
        }
        if let Some(p) = seed.peak_equity.filter(|p| *p >= Decimal::ZERO) {
            self.peak_equity = self.peak_equity.max(p);
        }
    }

    /// State to hand to the next manager of this strategy (see [`RiskManager::restore`]).
    pub fn carry(&self) -> RiskCarry {
        RiskCarry {
            day_start_ms: self.day_start_ms,
            day_loss: self.day_start_equity - self.last_equity,
            below_peak: (self.peak_equity - self.last_equity).max(Decimal::ZERO),
        }
    }

    /// Records a closed candle's close: the previous one becomes the price-band reference.
    pub fn on_close(&mut self, close: Price) {
        self.prev_close = self.last_close.replace(close);
    }

    /// Checks a signal and, if it passes, returns the sized and rounded order request and
    /// counts it against the order-rate cap. The first failing rule decides the rejection.
    pub fn check(
        &mut self,
        input: &RiskInput<'_>,
        client_order_id: ClientOrderId,
        mode: Mode,
        ts_ms: TsMs,
    ) -> Result<OrderRequest, RiskRejection> {
        let signal = input.signal;
        let side = signal.side;
        let rules = input.rules;
        let position = input.position;

        // 1. Kill switch, trip (risk-reducing sells always allowed).
        if self.kill.is_halted() {
            return Err(reject(RejectCode::Halted, "kill switch halted".to_string()));
        }
        if self.tripped && side == Side::Buy {
            return Err(reject(
                RejectCode::Tripped,
                "strategy tripped by risk breach".to_string(),
            ));
        }
        if signal.symbol != rules.symbol || signal.symbol != position.symbol {
            return Err(reject(
                RejectCode::InvalidSignal,
                format!(
                    "signal symbol {} does not match rules {} / position {}",
                    signal.symbol, rules.symbol, position.symbol
                ),
            ));
        }

        // 1b. Order rate (every side: a runaway loop of exits is as bad as entries).
        let max_rate = usize::try_from(self.guards.max_orders_per_minute).unwrap_or(usize::MAX);
        while self
            .recent_orders
            .front()
            .is_some_and(|t| *t <= ts_ms.saturating_sub(MINUTE_MS))
        {
            self.recent_orders.pop_front();
        }
        if max_rate > 0 && self.recent_orders.len() >= max_rate {
            return Err(reject(
                RejectCode::OrderRate,
                format!(
                    "{} orders in the last 60 s >= max_orders_per_minute {max_rate}",
                    self.recent_orders.len()
                ),
            ));
        }

        // 2. Open orders.
        let max_open = usize::try_from(self.limits.max_open_orders).unwrap_or(usize::MAX);
        if input.open_orders >= max_open {
            return Err(reject(
                RejectCode::MaxOpenOrders,
                format!(
                    "open orders {} >= max_open_orders {max_open}",
                    input.open_orders
                ),
            ));
        }

        // 3. Sell sizing (spot, long-only); buy with close_position is invalid.
        match (side, signal.size) {
            (Side::Buy, SignalSize::ClosePosition) => {
                return Err(reject(
                    RejectCode::InvalidSignal,
                    "buy with close_position".to_string(),
                ));
            }
            (Side::Sell, _) if position.qty <= Decimal::ZERO => {
                return Err(reject(
                    RejectCode::InsufficientPosition,
                    "position is flat".to_string(),
                ));
            }
            (Side::Sell, SignalSize::BaseQty(q)) if q > position.qty => {
                return Err(reject(
                    RejectCode::InsufficientPosition,
                    format!("sell qty {q} > position qty {}", position.qty),
                ));
            }
            _ => {}
        }

        // 4. Order type and price.
        let book_price = |side: Side| -> Result<Price, RiskRejection> {
            let tob = input
                .top_of_book
                .ok_or_else(|| reject(RejectCode::NoMarketData, "no top of book".to_string()))?;
            Ok(match side {
                Side::Buy => tob.bid.price,
                Side::Sell => tob.ask.price,
            })
        };
        let (order_type, time_in_force, raw_price) = match (signal.urgency, signal.limit_price) {
            (Urgency::Passive, Some(p)) => (OrderType::LimitMaker, TimeInForce::Gtc, p),
            (Urgency::Passive, None) => {
                (OrderType::LimitMaker, TimeInForce::Gtc, book_price(side)?)
            }
            (Urgency::Urgent, Some(p)) => (OrderType::Limit, TimeInForce::Ioc, p),
            // Market: reference price is the side we would take.
            (Urgency::Urgent, None) => (
                OrderType::Market,
                TimeInForce::Gtc,
                book_price(side.opposite())?,
            ),
        };

        // 5. Quantity.
        let raw_qty = match signal.size {
            SignalSize::BaseQty(q) => q,
            SignalSize::QuoteAmount(a) => qty_for_amount(a, raw_price)?,
            SignalSize::ClosePosition => position.qty,
        };

        // 6. Round to the exchange grid.
        let reference = if order_type == OrderType::Market {
            raw_price
        } else {
            rules.round_price(raw_price, side)
        };
        let price = (order_type != OrderType::Market).then_some(reference);
        let qty = rules.round_qty(raw_qty);
        if qty.is_zero() {
            return Err(reject(
                RejectCode::BelowMinimum,
                format!("qty {raw_qty} rounds to 0 at step {}", rules.step_size),
            ));
        }
        if side == Side::Sell && qty > position.qty {
            return Err(reject(
                RejectCode::InsufficientPosition,
                format!("sell qty {qty} > position qty {}", position.qty),
            ));
        }

        // 7. Buy limits.
        if side == Side::Buy {
            self.price_band(reference, input.mark_price)?;
            let notional = mul(qty, reference)?;
            if notional > self.limits.max_order_quote {
                return Err(reject(
                    RejectCode::MaxOrder,
                    format!(
                        "notional {notional} > max_order_quote {}",
                        self.limits.max_order_quote
                    ),
                ));
            }
            let position_notional = add(mul(position.qty, input.mark_price)?, notional)?;
            if position_notional > self.limits.max_position_quote {
                return Err(reject(
                    RejectCode::MaxPosition,
                    format!(
                        "position notional {position_notional} > max_position_quote {}",
                        self.limits.max_position_quote
                    ),
                ));
            }
            let fee_factor = Decimal::ONE + self.fees.taker_bps / Decimal::from(10_000);
            let cost = mul(notional, fee_factor)?;
            if cost > input.quote_available {
                return Err(reject(
                    RejectCode::InsufficientBalance,
                    format!("cost {cost} > quote available {}", input.quote_available),
                ));
            }
        }

        // 8. Exchange rules.
        if let Err(e) = rules.validate(reference, qty) {
            let below_min = reference > Decimal::ZERO
                && (qty < rules.min_qty
                    || reference
                        .checked_mul(qty)
                        .is_some_and(|n| n < rules.min_notional));
            let code = if below_min {
                RejectCode::BelowMinimum
            } else {
                RejectCode::RuleViolation
            };
            return Err(reject(code, e.to_string()));
        }

        self.recent_orders.push_back(ts_ms);
        Ok(OrderRequest {
            client_order_id,
            strategy_id: Some(signal.strategy_id),
            symbol: signal.symbol.clone(),
            side,
            order_type,
            time_in_force,
            qty,
            price,
            mode,
            ts_ms,
        })
    }

    /// Entry sanity band: the mark vs the previous close, and the order price vs the mark.
    fn price_band(&self, order_price: Price, mark: Price) -> Result<(), RiskRejection> {
        let band = self.guards.price_band_pct;
        if band <= Decimal::ZERO {
            return Ok(());
        }
        if let Some(prev) = self.prev_close {
            if let Some(d) = deviation_pct(mark, prev).filter(|d| *d > band) {
                return Err(reject(
                    RejectCode::PriceBand,
                    format!(
                        "price {mark} is {}% from previous close {prev} > band {band}%",
                        d.round_dp(2).normalize()
                    ),
                ));
            }
        }
        // A price <= 0 is left to the exchange-rule check.
        if order_price <= Decimal::ZERO {
            return Ok(());
        }
        if let Some(d) = deviation_pct(order_price, mark).filter(|d| *d > band) {
            return Err(reject(
                RejectCode::PriceBand,
                format!(
                    "order price {order_price} is {}% from mark {mark} > band {band}%",
                    d.round_dp(2).normalize()
                ),
            ));
        }
        Ok(())
    }

    /// Feeds a new equity mark. Returns a breach the first time a limit is exceeded; the
    /// manager then stays tripped until [`RiskManager::reset_trip`].
    pub fn on_mark(&mut self, equity: Decimal, ts_ms: TsMs) -> Option<RiskBreach> {
        let day = Interval::D1.align(ts_ms);
        if day != self.day_start_ms {
            self.day_start_ms = day;
            self.day_start_equity = equity;
        }
        if equity > self.peak_equity {
            self.peak_equity = equity;
        }
        self.last_equity = equity;
        if self.tripped {
            return None;
        }
        let loss = self.day_start_equity - equity;
        if loss > self.limits.max_daily_loss_quote {
            self.tripped = true;
            return Some(RiskBreach {
                kind: BreachKind::DailyLoss,
                reason: format!(
                    "daily loss {loss} > max_daily_loss_quote {}",
                    self.limits.max_daily_loss_quote
                ),
                ts_ms,
            });
        }
        if self.peak_equity > Decimal::ZERO {
            let drawdown = (self.peak_equity - equity) / self.peak_equity * Decimal::ONE_HUNDRED;
            if drawdown > self.limits.max_drawdown_pct {
                self.tripped = true;
                return Some(RiskBreach {
                    kind: BreachKind::Drawdown,
                    reason: format!(
                        "drawdown {}% > max_drawdown_pct {}",
                        drawdown.round_dp(4).normalize(),
                        self.limits.max_drawdown_pct
                    ),
                    ts_ms,
                });
            }
        }
        None
    }

    /// Whether a breach has tripped this strategy.
    pub fn is_tripped(&self) -> bool {
        self.tripped
    }

    /// Clears the trip flag (operator action).
    pub fn reset_trip(&mut self) {
        self.tripped = false;
    }

    /// The configured limits.
    pub fn limits(&self) -> &RiskLimits {
        &self.limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{BookLevel, StrategyId, Symbol};
    use rust_decimal_macros::dec;

    const DAY: i64 = 86_400_000;

    fn sym() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }
    fn sid() -> StrategyId {
        "00000000-0000-0000-0000-000000000001".parse().unwrap()
    }
    fn coid() -> ClientOrderId {
        ClientOrderId::parse("t1").unwrap()
    }
    fn limits() -> RiskLimits {
        RiskLimits {
            max_order_quote: dec!(100),
            max_position_quote: dec!(1000),
            max_daily_loss_quote: dec!(50),
            max_drawdown_pct: dec!(20),
            max_open_orders: 3,
        }
    }
    fn fees() -> FeeSchedule {
        FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(10),
        }
    }
    fn rules() -> SymbolRules {
        SymbolRules::new(sym(), dec!(0.01), dec!(0.00001), dec!(0.00001), dec!(5)).unwrap()
    }
    fn tob() -> TopOfBook {
        TopOfBook {
            symbol: sym(),
            bid: BookLevel {
                price: dec!(30000.00),
                qty: dec!(1),
            },
            ask: BookLevel {
                price: dec!(30000.01),
                qty: dec!(1),
            },
            ts_ms: 0,
        }
    }
    fn mgr() -> RiskManager {
        RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(1000), 0).unwrap()
    }
    fn signal(side: Side, size: SignalSize, urgency: Urgency, limit: Option<Price>) -> Signal {
        Signal {
            strategy_id: sid(),
            symbol: sym(),
            side,
            size,
            limit_price: limit,
            urgency,
            reason: "test".to_string(),
            ts_ms: 0,
        }
    }
    fn position(qty: Qty) -> Position {
        let mut p = Position::flat(sid(), sym(), 0);
        p.qty = qty;
        if qty > Decimal::ZERO {
            p.avg_entry_price = dec!(30000);
        }
        p
    }

    struct Case {
        signal: Signal,
        position: Position,
        quote_available: Decimal,
        open_orders: usize,
        tob: Option<TopOfBook>,
    }
    impl Case {
        fn new(signal: Signal) -> Self {
            Case {
                signal,
                position: position(Decimal::ZERO),
                quote_available: dec!(10000),
                open_orders: 0,
                tob: Some(tob()),
            }
        }
        fn run(&self, m: &RiskManager) -> Result<OrderRequest, RiskRejection> {
            let r = rules();
            let input = RiskInput {
                signal: &self.signal,
                position: &self.position,
                quote_available: self.quote_available,
                open_orders: self.open_orders,
                top_of_book: self.tob.as_ref(),
                mark_price: dec!(30000),
                rules: &r,
            };
            m.clone().check(&input, coid(), Mode::Paper, 42)
        }
        fn code(&self, m: &RiskManager) -> RejectCode {
            self.run(m).unwrap_err().code
        }
    }

    fn buy_quote(a: Decimal) -> Signal {
        signal(
            Side::Buy,
            SignalSize::QuoteAmount(a),
            Urgency::Passive,
            None,
        )
    }

    #[test]
    fn new_validates_limits() {
        let mut l = limits();
        l.max_open_orders = 0;
        assert!(matches!(
            RiskManager::new(l, fees(), KillSwitch::new(), dec!(1000), 0),
            Err(RiskError::InvalidLimits(_))
        ));
        assert!(RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(-1), 0).is_err());
        assert_eq!(mgr().limits(), &limits());
    }

    #[test]
    fn passive_buy_quote_amount_rounds_qty() {
        let req = Case::new(buy_quote(dec!(50))).run(&mgr()).unwrap();
        assert_eq!(req.order_type, OrderType::LimitMaker);
        assert_eq!(req.time_in_force, TimeInForce::Gtc);
        assert_eq!(req.price, Some(dec!(30000.00)));
        // 50 / 30000 = 0.0016666.. floored to step 0.00001
        assert_eq!(req.qty, dec!(0.00166));
        assert_eq!(req.client_order_id, coid());
        assert_eq!(req.strategy_id, Some(sid()));
        assert_eq!(req.mode, Mode::Paper);
        assert_eq!(req.ts_ms, 42);
    }

    #[test]
    fn passive_limit_price_rounded_down_for_buy() {
        let s = signal(
            Side::Buy,
            SignalSize::BaseQty(dec!(0.001)),
            Urgency::Passive,
            Some(dec!(29999.999)),
        );
        let req = Case::new(s).run(&mgr()).unwrap();
        assert_eq!(req.price, Some(dec!(29999.99)));
    }

    #[test]
    fn urgent_market_buy_sized_from_ask() {
        let s = signal(
            Side::Buy,
            SignalSize::QuoteAmount(dec!(50)),
            Urgency::Urgent,
            None,
        );
        let req = Case::new(s).run(&mgr()).unwrap();
        assert_eq!(req.order_type, OrderType::Market);
        assert_eq!(req.price, None);
        // 50 / 30000.01 = 0.00166666611.. → 0.00166
        assert_eq!(req.qty, dec!(0.00166));
    }

    #[test]
    fn urgent_with_limit_is_ioc() {
        let s = signal(
            Side::Buy,
            SignalSize::BaseQty(dec!(0.001)),
            Urgency::Urgent,
            Some(dec!(30001)),
        );
        let req = Case::new(s).run(&mgr()).unwrap();
        assert_eq!(req.order_type, OrderType::Limit);
        assert_eq!(req.time_in_force, TimeInForce::Ioc);
        assert_eq!(req.price, Some(dec!(30001)));
    }

    #[test]
    fn close_position_sell() {
        let mut c = Case::new(signal(
            Side::Sell,
            SignalSize::ClosePosition,
            Urgency::Passive,
            None,
        ));
        c.position = position(dec!(0.5));
        let req = c.run(&mgr()).unwrap();
        assert_eq!(req.side, Side::Sell);
        assert_eq!(req.qty, dec!(0.5));
        assert_eq!(req.price, Some(dec!(30000.01)));
        assert_eq!(req.order_type, OrderType::LimitMaker);
    }

    #[test]
    fn reject_halted() {
        let kill = KillSwitch::new();
        let m = RiskManager::new(limits(), fees(), kill.clone(), dec!(1000), 0).unwrap();
        kill.halt();
        let c = Case::new(buy_quote(dec!(50)));
        assert_eq!(c.code(&m), RejectCode::Halted);
        kill.resume();
        assert!(c.run(&m).is_ok());
    }

    #[test]
    fn reject_tripped_but_sell_allowed() {
        let mut m = mgr();
        assert!(m.on_mark(dec!(900), 1).is_some());
        assert_eq!(Case::new(buy_quote(dec!(50))).code(&m), RejectCode::Tripped);
        let mut c = Case::new(signal(
            Side::Sell,
            SignalSize::ClosePosition,
            Urgency::Urgent,
            None,
        ));
        c.position = position(dec!(0.001));
        let req = c.run(&m).unwrap();
        assert_eq!(req.qty, dec!(0.001));
        assert_eq!(req.order_type, OrderType::Market);
    }

    #[test]
    fn reject_max_open_orders() {
        let mut c = Case::new(buy_quote(dec!(50)));
        c.open_orders = 3;
        let r = c.run(&mgr()).unwrap_err();
        assert_eq!(r.code, RejectCode::MaxOpenOrders);
        assert_eq!(r.reason, "open orders 3 >= max_open_orders 3");
    }

    #[test]
    fn reject_insufficient_position() {
        let mut c = Case::new(signal(
            Side::Sell,
            SignalSize::BaseQty(dec!(1)),
            Urgency::Passive,
            None,
        ));
        c.position = position(dec!(0.5));
        assert_eq!(c.code(&mgr()), RejectCode::InsufficientPosition);
        let flat = Case::new(signal(
            Side::Sell,
            SignalSize::ClosePosition,
            Urgency::Passive,
            None,
        ));
        assert_eq!(flat.code(&mgr()), RejectCode::InsufficientPosition);
    }

    #[test]
    fn reject_invalid_signal() {
        let c = Case::new(signal(
            Side::Buy,
            SignalSize::ClosePosition,
            Urgency::Passive,
            None,
        ));
        assert_eq!(c.code(&mgr()), RejectCode::InvalidSignal);
    }

    #[test]
    fn reject_no_market_data() {
        let mut c = Case::new(buy_quote(dec!(50)));
        c.tob = None;
        assert_eq!(c.code(&mgr()), RejectCode::NoMarketData);
        let mut u = Case::new(signal(
            Side::Buy,
            SignalSize::QuoteAmount(dec!(50)),
            Urgency::Urgent,
            None,
        ));
        u.tob = None;
        assert_eq!(u.code(&mgr()), RejectCode::NoMarketData);
    }

    #[test]
    fn reject_below_minimum() {
        // rounds to zero
        let r = Case::new(buy_quote(dec!(0.0001))).run(&mgr()).unwrap_err();
        assert_eq!(r.code, RejectCode::BelowMinimum);
        // notional below min_notional 5
        assert_eq!(
            Case::new(buy_quote(dec!(4))).code(&mgr()),
            RejectCode::BelowMinimum
        );
    }

    #[test]
    fn reject_max_order() {
        let r = Case::new(signal(
            Side::Buy,
            SignalSize::BaseQty(dec!(0.005)),
            Urgency::Passive,
            None,
        ))
        .run(&mgr())
        .unwrap_err();
        assert_eq!(r.code, RejectCode::MaxOrder);
        assert_eq!(r.reason, "notional 150.00000 > max_order_quote 100");
    }

    #[test]
    fn reject_max_position() {
        let mut c = Case::new(buy_quote(dec!(100)));
        c.position = position(dec!(0.031)); // 930 at mark 30000
        assert_eq!(c.code(&mgr()), RejectCode::MaxPosition);
    }

    #[test]
    fn reject_insufficient_balance() {
        let mut c = Case::new(signal(
            Side::Buy,
            SignalSize::BaseQty(dec!(0.001)),
            Urgency::Passive,
            Some(dec!(30000)),
        ));
        // notional 30 * 1.001 = 30.03 > 30
        c.quote_available = dec!(30);
        assert_eq!(c.code(&mgr()), RejectCode::InsufficientBalance);
        c.quote_available = dec!(30.03);
        assert!(c.run(&mgr()).is_ok());
    }

    #[test]
    fn reject_rule_violation() {
        let c = Case::new(signal(
            Side::Buy,
            SignalSize::BaseQty(dec!(0.001)),
            Urgency::Passive,
            Some(dec!(0)),
        ));
        assert_eq!(c.code(&mgr()), RejectCode::RuleViolation);
    }

    #[test]
    fn daily_loss_breach_once() {
        let mut m = mgr();
        assert_eq!(m.on_mark(dec!(960), 10), None);
        let b = m.on_mark(dec!(949), 20).unwrap();
        assert_eq!(b.kind, BreachKind::DailyLoss);
        assert_eq!(b.ts_ms, 20);
        assert_eq!(b.reason, "daily loss 51 > max_daily_loss_quote 50");
        assert!(m.is_tripped());
        assert_eq!(m.on_mark(dec!(900), 30), None);
        assert!(m.is_tripped());
    }

    #[test]
    fn day_rollover_resets_baseline() {
        let mut m = mgr();
        assert_eq!(m.on_mark(dec!(960), 10), None);
        // next UTC day: baseline becomes 960
        assert_eq!(m.on_mark(dec!(960), DAY + 5), None);
        assert_eq!(m.on_mark(dec!(915), DAY + 10), None); // loss 45
        assert_eq!(
            m.on_mark(dec!(909), DAY + 20).map(|b| b.kind),
            Some(BreachKind::DailyLoss)
        );
    }

    #[test]
    fn drawdown_from_peak() {
        let mut m = mgr();
        assert_eq!(m.on_mark(dec!(2000), 1), None);
        // new day each mark so daily loss never triggers
        assert_eq!(m.on_mark(dec!(1960), DAY), None);
        assert_eq!(m.on_mark(dec!(1920), 2 * DAY), None);
        assert_eq!(m.on_mark(dec!(1880), 3 * DAY), None);
        assert_eq!(m.on_mark(dec!(1840), 4 * DAY), None);
        assert_eq!(m.on_mark(dec!(1800), 5 * DAY), None);
        assert_eq!(m.on_mark(dec!(1760), 6 * DAY), None);
        assert_eq!(m.on_mark(dec!(1720), 7 * DAY), None);
        assert_eq!(m.on_mark(dec!(1680), 8 * DAY), None);
        assert_eq!(m.on_mark(dec!(1640), 9 * DAY), None);
        assert_eq!(m.on_mark(dec!(1600), 10 * DAY), None); // exactly 20%
        let b = m.on_mark(dec!(1598), 11 * DAY).unwrap();
        assert_eq!(b.kind, BreachKind::Drawdown);
        assert_eq!(b.reason, "drawdown 20.1% > max_drawdown_pct 20");
    }

    #[test]
    fn reset_trip_clears_flag() {
        let mut m = mgr();
        m.on_mark(dec!(900), 1).unwrap();
        assert!(m.is_tripped());
        m.reset_trip();
        assert!(!m.is_tripped());
        assert!(Case::new(buy_quote(dec!(50))).run(&m).is_ok());
    }

    fn input<'a>(
        s: &'a Signal,
        p: &'a Position,
        tob: &'a TopOfBook,
        r: &'a SymbolRules,
        mark: Price,
    ) -> RiskInput<'a> {
        RiskInput {
            signal: s,
            position: p,
            quote_available: dec!(10000),
            open_orders: 0,
            top_of_book: Some(tob),
            mark_price: mark,
            rules: r,
        }
    }

    #[test]
    fn order_rate_cap_rolls_over_60s() {
        let mut m = mgr().with_guards(RiskGuards {
            max_orders_per_minute: 3,
            price_band_pct: Decimal::ZERO,
        });
        let (r, t) = (rules(), tob());
        let p = position(Decimal::ZERO);
        let s = buy_quote(dec!(50));
        for i in 0..3 {
            assert!(m
                .check(&input(&s, &p, &t, &r, dec!(30000)), coid(), Mode::Paper, i)
                .is_ok());
        }
        let e = m
            .check(
                &input(&s, &p, &t, &r, dec!(30000)),
                coid(),
                Mode::Paper,
                59_999,
            )
            .unwrap_err();
        assert_eq!(e.code, RejectCode::OrderRate);
        assert_eq!(
            e.reason,
            "3 orders in the last 60 s >= max_orders_per_minute 3"
        );
        // A rejected signal does not count; the first order leaves the window at 60 s.
        assert!(m
            .check(
                &input(&s, &p, &t, &r, dec!(30000)),
                coid(),
                Mode::Paper,
                60_000
            )
            .is_ok());
        // 0 = off.
        let mut off = mgr().with_guards(RiskGuards {
            max_orders_per_minute: 0,
            price_band_pct: Decimal::ZERO,
        });
        for _ in 0..100 {
            assert!(off
                .check(&input(&s, &p, &t, &r, dec!(30000)), coid(), Mode::Paper, 0)
                .is_ok());
        }
    }

    #[test]
    fn price_band_blocks_entries_not_exits() {
        let mut m = mgr();
        assert_eq!(m.guards.price_band_pct, dec!(10));
        let (r, t) = (rules(), tob());
        let flat = position(Decimal::ZERO);
        let held = position(dec!(0.001));
        let buy = buy_quote(dec!(50));
        let sell = signal(Side::Sell, SignalSize::ClosePosition, Urgency::Urgent, None);
        // Previous close 26000, mark 30000: +15.38% > 10%.
        m.on_close(dec!(26000));
        m.on_close(dec!(30000));
        let e = m
            .check(
                &input(&buy, &flat, &t, &r, dec!(30000)),
                coid(),
                Mode::Paper,
                0,
            )
            .unwrap_err();
        assert_eq!(e.code, RejectCode::PriceBand);
        assert_eq!(
            e.reason,
            "price 30000 is 15.38% from previous close 26000 > band 10%"
        );
        assert!(m
            .check(
                &input(&sell, &held, &t, &r, dec!(30000)),
                coid(),
                Mode::Paper,
                0
            )
            .is_ok());
        // Next candle within the band: entries allowed again.
        m.on_close(dec!(30100));
        assert!(m
            .check(
                &input(&buy, &flat, &t, &r, dec!(30100)),
                coid(),
                Mode::Paper,
                0
            )
            .is_ok());
        // Order price (book at 30000) far from the mark (34000): 11.76% > 10%.
        m.on_close(dec!(31000));
        let e = m
            .check(
                &input(&buy, &flat, &t, &r, dec!(34000)),
                coid(),
                Mode::Paper,
                0,
            )
            .unwrap_err();
        assert_eq!(e.code, RejectCode::PriceBand);
    }

    #[test]
    fn carry_restores_day_loss_and_peak() {
        let mut m = mgr();
        assert_eq!(m.on_mark(dec!(1200), 1), None); // peak 1200, day gain 200
        assert_eq!(m.on_mark(dec!(980), 2), None); // day loss 20
        let c = m.carry();
        assert_eq!(
            c,
            RiskCarry {
                day_start_ms: 0,
                day_loss: dec!(20),
                below_peak: dec!(220)
            }
        );
        // Restart same day with a different allocation: 500 equity.
        let mut m2 = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(500), 10).unwrap();
        m2.restore(&c, 10);
        assert_eq!(
            m2.carry(),
            RiskCarry {
                day_start_ms: 0,
                ..c
            }
        );
        // 31 more lost: 51 today > 50.
        assert_eq!(
            m2.on_mark(dec!(469), 20).map(|b| b.kind),
            Some(BreachKind::DailyLoss)
        );
        // Restart on a later UTC day: only the peak gap remains.
        let mut m3 = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(500), DAY).unwrap();
        m3.restore(&c, DAY);
        assert_eq!(m3.carry().day_loss, dec!(0));
        assert_eq!(m3.carry().day_start_ms, DAY);
        assert_eq!(m3.carry().below_peak, dec!(220));
    }

    #[test]
    fn seed_sets_day_baseline_and_peak() {
        // Engine restart: current equity 1000, the DB says 1040 at day start, peak 1300.
        let mut m = mgr();
        m.seed(&RiskSeed {
            day_start_equity: Some(dec!(1040)),
            peak_equity: Some(dec!(1200)),
        });
        let c = m.carry();
        assert_eq!(c.day_loss, dec!(40));
        assert_eq!(c.below_peak, dec!(200));
        // 11 more lost today: 51 > 50.
        assert_eq!(
            m.on_mark(dec!(989), 1).map(|b| b.kind),
            Some(BreachKind::DailyLoss)
        );
        // Peak alone: 1300 → 1000 is a 23% drawdown > 20%.
        let mut m = mgr();
        m.seed(&RiskSeed {
            day_start_equity: None,
            peak_equity: Some(dec!(1300)),
        });
        assert_eq!(
            m.on_mark(dec!(1000), 1).map(|b| b.kind),
            Some(BreachKind::Drawdown)
        );
        // A peak below the current equity and negative values are ignored.
        let mut m = mgr();
        m.seed(&RiskSeed {
            day_start_equity: Some(dec!(-1)),
            peak_equity: Some(dec!(900)),
        });
        assert_eq!(m.carry(), mgr().carry());
        m.seed(&RiskSeed::default());
        assert_eq!(m.carry(), mgr().carry());
    }
}
