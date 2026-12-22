//! Trend filter × volatility target (`trend_vol`, approved 2026-12-20).
//!
//! Port of the researched rule `w_trendvol` (testing/research/trend/signals.py: `sig_sma`,
//! `realized_vol`, `volscale`, `band`), evaluated on each closed candle of the strategy's
//! interval. The research ran it on daily bars (1h data resampled to UTC days, signal taken at
//! the daily close); a `1d` candle stream is the same thing, so the strategy simply runs on
//! `interval = 1d` candles. All math is Decimal (`rust_decimal` maths for ln/sqrt).
//!
//! Per candle j (closes c):
//! - trend = 1 if SMA exists and c[j] > SMA(sma_period) else 0. SMA uses the last
//!   min(n, j+1) closes once at least max(5, n/5) exist (research warm-up rule).
//! - realized_vol = sqrt(var × per_year) of the log returns ln(c[i]/c[i-1]) for
//!   i in max(1, j−vlb+1)..=j (sample variance, divisor max(1, len−1)); None while fewer than
//!   max(5, vlb/5) returns exist. per_year = 365.25 days / interval.
//! - volscale = 0 if no vol yet, 1 if vol <= 0, else min(1, target_vol / vol).
//! - target = trend × volscale; held (banded) target changes only when
//!   |target − held| >= band or the target hits 0 or 1 (and differs from held).
//!
//! Optional params (approved 2026-12-22; the defaults reproduce the rules above exactly):
//! - `trend_margin` m (default 0): hysteresis on the trend gate of every SMA. The gate turns
//!   on only when close > SMA × (1 + m), off only when close < SMA × (1 − m), and keeps its
//!   previous state in between. The previous state is not stored anywhere: it is derived by
//!   replaying the gate over the retained closes (the last `2 × max SMA period` candles; the
//!   warm-up fetches exactly that many), starting OFF at the first candle where the SMA
//!   exists (research warm-up rule). So a restarted engine and one that never stopped see the
//!   same closes and get the same gate; with too little history the gate stays off until the
//!   close clears the upper band. With m = 0 nothing is replayed (gate = close > SMA).
//! - `sma_periods` (1 to 5 lengths, replaces `sma_period`): the trend weight is the fraction
//!   of the SMAs the close is above (each with the same hysteresis): 0, 1/3, 2/3, 1 for
//!   three lengths. Required history is the longest length.
//!
//! Execution: the held target is a fraction of strategy equity (free quote + base × close).
//! The strategy rebalances with urgent market orders (filled at the next price, like the
//! research's next-open execution) when the held target changed this candle, or when the
//! actual exposure is at least `band` away from it (a rejected/expired order or price drift).
//! Long-only spot; nothing is emitted while an order of this strategy is open.
//!
//! Catch-up at start: the engine evaluates the latest closed candle of the warm-up like a
//! live close (runtime.rs), so a daily close missed while the engine was off still trades
//! once. That evaluation is idempotent: a held-target change does not trade when the actual
//! exposure is already nearer the new target than the old one (it was acted on before the
//! restart), and the drift rule only trades a gap of at least `band`.

use std::collections::VecDeque;

use makerbook_domain::{
    Candle, Decimal, Interval, Side, Signal, SignalSize, StrategyId, StrategyKind, Symbol,
    TrendVolParams, TsMs, Urgency,
};
use rust_decimal::{MathematicalOps, RoundingStrategy};

use crate::{accept_candle, Strategy, StrategyContext, StrategyError};

/// Share of the free quote kept back on buys so the taker fee and slippage of a full-size
/// market buy still fit the balance (not a fee rate: fees come from config).
pub const QUOTE_RESERVE: Decimal = Decimal::from_parts(5, 0, 0, false, 3); // 0.005

const DAY_MS: i64 = 86_400_000;

/// Research warm-up: an N-bar indicator needs at least max(5, N/5) bars.
fn min_bars(n: usize) -> usize {
    (n / 5).max(5)
}

/// The exposure computation alone (no orders): feed closes, read targets.
#[derive(Debug, Clone)]
pub struct TrendVolSignal {
    periods: Vec<usize>,
    trend_margin: Decimal,
    closes_cap: usize,
    vol_lookback: usize,
    target_vol: Decimal,
    band: Decimal,
    per_year: Decimal,
    closes: VecDeque<Decimal>,
    returns: VecDeque<Decimal>,
    count: usize,
    raw: Decimal,
    held: Decimal,
}

impl TrendVolSignal {
    /// Validates `params`; `interval` sets the annualization (365.25 days per year).
    pub fn new(params: &TrendVolParams, interval: Interval) -> Result<Self, StrategyError> {
        params
            .validate()
            .map_err(|e| StrategyError::InvalidParams(e.to_string()))?;
        let to_usize = |p: u32| {
            usize::try_from(p).map_err(|_| StrategyError::InvalidParams(format!("period {p}")))
        };
        // 365.25 × day / interval, exact in Decimal for every C1 interval.
        let per_year =
            Decimal::new(36525, 2) * Decimal::from(DAY_MS) / Decimal::from(interval.duration_ms());
        let periods = params
            .periods()
            .into_iter()
            .map(to_usize)
            .collect::<Result<Vec<_>, _>>()?;
        let max_period = periods.iter().copied().max().unwrap_or(0);
        // Hysteresis replays the gate over a second window of the same length.
        let closes_cap = if params.trend_margin.is_zero() {
            max_period
        } else {
            max_period * 2
        };
        Ok(Self {
            periods,
            trend_margin: params.trend_margin,
            closes_cap,
            vol_lookback: to_usize(params.vol_lookback)?,
            target_vol: params.target_vol,
            band: params.band,
            per_year,
            closes: VecDeque::new(),
            returns: VecDeque::new(),
            count: 0,
            raw: Decimal::ZERO,
            held: Decimal::ZERO,
        })
    }

    /// Candles after which both the SMA and the vol window are full.
    pub fn warmup(&self) -> usize {
        self.closes_cap.max(self.vol_lookback + 1)
    }

    /// Feeds one close; returns (raw target, held target). A close <= 0 is ignored.
    pub fn update(&mut self, close: Decimal) -> (Decimal, Decimal) {
        if close <= Decimal::ZERO {
            return (self.raw, self.held);
        }
        if let Some(prev) = self.closes.back() {
            // close and prev are > 0, so the ratio is > 0 and ln is defined.
            let r = (close / *prev).checked_ln().unwrap_or(Decimal::ZERO);
            self.returns.push_back(r);
            if self.returns.len() > self.vol_lookback {
                self.returns.pop_front();
            }
        }
        self.closes.push_back(close);
        if self.closes.len() > self.closes_cap {
            self.closes.pop_front();
        }
        self.count += 1;

        let trend = self.trend_weight();
        let scale = match self.realized_vol() {
            None => Decimal::ZERO,
            Some(v) if v <= Decimal::ZERO => Decimal::ONE,
            Some(v) => Decimal::ONE.min(self.target_vol / v),
        };
        let target = trend * scale;
        self.raw = target;
        let hits_edge = target != self.held && (target.is_zero() || target == Decimal::ONE);
        if (target - self.held).abs() >= self.band || hits_edge {
            self.held = target;
        }
        (self.raw, self.held)
    }

    /// Unbanded target of the last close.
    pub fn raw_target(&self) -> Decimal {
        self.raw
    }

    /// Banded (held) target exposure in [0, 1].
    pub fn held_target(&self) -> Decimal {
        self.held
    }

    /// Fraction of the SMAs whose gate is on at the last close (1 or 0 for a single SMA).
    fn trend_weight(&self) -> Decimal {
        let on = self.periods.iter().filter(|p| self.gate(**p)).count();
        if self.periods.len() == 1 {
            return if on == 1 { Decimal::ONE } else { Decimal::ZERO };
        }
        Decimal::from(on) / Decimal::from(self.periods.len())
    }

    /// Gate of one SMA length at the last close.
    fn gate(&self, period: usize) -> bool {
        let n = self.closes.len();
        let Some(&close) = self.closes.back() else {
            return false;
        };
        if self.trend_margin.is_zero() {
            // SMA over the last min(period, n) closes, once max(5, period/5) exist.
            return match self.sma_ending(period, n - 1) {
                Some(m) => close > m,
                None => false,
            };
        }
        // Replay from OFF over the retained closes; the SMA must exist to decide.
        let up = Decimal::ONE + self.trend_margin;
        let down = Decimal::ONE - self.trend_margin;
        let mut on = false;
        let mut sum = Decimal::ZERO; // exact: closes carry at most 8 decimals
        for i in 0..n {
            let c = self.closes[i];
            sum += c;
            if i >= period {
                sum -= self.closes[i - period];
            }
            let m = (i + 1).min(period);
            if m < min_bars(period) {
                continue;
            }
            let sma = sum / Decimal::from(m);
            if c > sma * up {
                on = true;
            } else if c < sma * down {
                on = false;
            }
        }
        on
    }

    /// SMA of the `period` closes ending at index `i` (fewer at the start of the history,
    /// at least max(5, period/5)); None while too few exist.
    fn sma_ending(&self, period: usize, i: usize) -> Option<Decimal> {
        let m = (i + 1).min(period);
        if m < min_bars(period) {
            return None;
        }
        let sum: Decimal = self.closes.range(i + 1 - m..=i).copied().sum();
        Some(sum / Decimal::from(m))
    }

    fn realized_vol(&self) -> Option<Decimal> {
        let k = self.returns.len();
        if k < min_bars(self.vol_lookback) {
            return None;
        }
        let n = Decimal::from(k);
        let mu = self.returns.iter().copied().sum::<Decimal>() / n;
        let ss: Decimal = self.returns.iter().map(|r| (*r - mu) * (*r - mu)).sum();
        let var = ss / Decimal::from(k.saturating_sub(1).max(1));
        (var * self.per_year).sqrt()
    }
}

/// The `trend_vol` strategy (see the module docs).
#[derive(Debug)]
pub struct TrendVol {
    id: StrategyId,
    symbol: Symbol,
    interval: Interval,
    params: TrendVolParams,
    signal: TrendVolSignal,
    last_open_ms: Option<TsMs>,
}

impl TrendVol {
    /// Validates `params` and builds the strategy.
    pub fn new(
        id: StrategyId,
        symbol: Symbol,
        interval: Interval,
        params: TrendVolParams,
    ) -> Result<Self, StrategyError> {
        let signal = TrendVolSignal::new(&params, interval)?;
        Ok(Self {
            id,
            symbol,
            interval,
            params,
            signal,
            last_open_ms: None,
        })
    }

    /// Current held target exposure.
    pub fn held_target(&self) -> Decimal {
        self.signal.held_target()
    }

    fn signal(&self, candle: &Candle, side: Side, size: SignalSize, reason: String) -> Signal {
        Signal {
            strategy_id: self.id,
            symbol: self.symbol.clone(),
            side,
            size,
            limit_price: None,
            urgency: Urgency::Urgent,
            reason,
            ts_ms: candle.close_time_ms,
        }
    }
}

/// Safety margin on the venue's min notional (rounding, fee, slippage).
pub const MIN_NOTIONAL_MARGIN: Decimal = Decimal::from_parts(11, 0, 0, false, 1); // 1.1

/// True when a `trend_vol` rebalance is too small to be accepted by the venue: its notional
/// (base qty x `mark`, or the quote amount) is below `min_notional` x 1.1. Full exits
/// (`ClosePosition`) are never too small: they sell the whole tradable position and any
/// remainder is dust. `min_notional <= 0` disables the check.
///
/// The strategy cannot see the symbol rules (`StrategyContext` is a C3 contract), so the
/// runtime applies this to the signals of `trend_vol` before they reach risk.
pub fn below_min_notional(signal: &Signal, mark: Decimal, min_notional: Decimal) -> bool {
    if min_notional <= Decimal::ZERO {
        return false;
    }
    let notional = match signal.size {
        SignalSize::ClosePosition => return false,
        SignalSize::QuoteAmount(a) => a,
        SignalSize::BaseQty(q) => q.checked_mul(mark).unwrap_or(Decimal::MAX),
    };
    notional < min_notional * MIN_NOTIONAL_MARGIN
}

fn floor8(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(8, RoundingStrategy::ToZero)
}

impl Strategy for TrendVol {
    fn id(&self) -> StrategyId {
        self.id
    }

    fn kind(&self) -> StrategyKind {
        StrategyKind::TrendVol
    }

    fn symbol(&self) -> &Symbol {
        &self.symbol
    }

    fn interval(&self) -> Interval {
        self.interval
    }

    fn warmup_candles(&self) -> usize {
        self.signal.warmup()
    }

    fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        if !accept_candle(candle, &self.symbol, self.interval, &mut self.last_open_ms) {
            return Vec::new();
        }
        let before = self.signal.held_target();
        let (raw, held) = self.signal.update(candle.close);
        if ctx.open_orders > 0 || candle.close <= Decimal::ZERO {
            return Vec::new();
        }
        let close = candle.close;
        let qty = ctx.position.qty.max(Decimal::ZERO);
        let quote = ctx.quote_balance.max(Decimal::ZERO);
        let value = qty * close;
        let equity = quote + value;
        if equity <= Decimal::ZERO {
            return Vec::new();
        }
        let current = value / equity;
        let diff = held - current;
        // A held-target change only trades while the exposure is not already nearer the new
        // target than the old one: after an engine restart the latest close is evaluated
        // again (catch-up at start), and an exposure that already followed it must not be
        // traded twice. Live, the exposure sits at the old target, so this is the plain rule.
        let changed = held != before && diff.abs() >= (before - current).abs();
        if diff.is_zero() || !(changed || diff.abs() >= self.params.band) {
            return Vec::new();
        }
        let r2 = |d: Decimal| d.round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero);
        let reason = format!(
            "trend_vol target {} (raw {}, exposure {}, sma {})",
            r2(held).normalize(),
            r2(raw).normalize(),
            r2(current).normalize(),
            self.params
                .periods()
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("/")
        );
        if held.is_zero() {
            if qty.is_zero() {
                return Vec::new();
            }
            return vec![self.signal(candle, Side::Sell, SignalSize::ClosePosition, reason)];
        }
        if diff > Decimal::ZERO {
            let spendable = quote * (Decimal::ONE - QUOTE_RESERVE);
            let amount = floor8((diff * equity).min(spendable));
            if amount <= Decimal::ZERO {
                return Vec::new();
            }
            vec![self.signal(candle, Side::Buy, SignalSize::QuoteAmount(amount), reason)]
        } else {
            let sell = floor8(((-diff) * equity / close).min(qty));
            if sell <= Decimal::ZERO {
                return Vec::new();
            }
            vec![self.signal(candle, Side::Sell, SignalSize::BaseQty(sell), reason)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{btc, flat, sid};
    use makerbook_domain::Position;
    use rust_decimal_macros::dec;

    fn params() -> TrendVolParams {
        TrendVolParams {
            sma_period: 20,
            target_vol: dec!(0.4),
            vol_lookback: 10,
            band: dec!(0.1),
            trend_margin: Decimal::ZERO,
            sma_periods: None,
        }
    }

    fn day(i: i64, close: Decimal) -> Candle {
        let d = Interval::D1.duration_ms();
        Candle {
            symbol: btc(),
            interval: Interval::D1,
            open_time_ms: i * d,
            close_time_ms: i * d + d - 1,
            open: close,
            high: close,
            low: close,
            close,
            volume: Decimal::ONE,
            quote_volume: close,
            trades: 1,
            closed: true,
        }
    }

    fn strat() -> TrendVol {
        TrendVol::new(sid(), btc(), Interval::D1, params()).unwrap()
    }

    fn ctx<'a>(pos: &'a Position, quote: Decimal, open: usize) -> StrategyContext<'a> {
        StrategyContext {
            position: pos,
            quote_balance: quote,
            top_of_book: None,
            open_orders: open,
        }
    }

    #[test]
    fn new_validates_and_reports_metadata() {
        let s = strat();
        assert_eq!(s.kind(), StrategyKind::TrendVol);
        assert_eq!(s.id(), sid());
        assert_eq!(s.symbol(), &btc());
        assert_eq!(s.interval(), Interval::D1);
        assert_eq!(s.warmup_candles(), 20);
        let bad = TrendVolParams {
            sma_period: 5,
            ..params()
        };
        assert!(matches!(
            TrendVol::new(sid(), btc(), Interval::D1, bad),
            Err(StrategyError::InvalidParams(_))
        ));
    }

    #[test]
    fn signal_warmup_and_flat_series() {
        let mut s = TrendVolSignal::new(&params(), Interval::D1).unwrap();
        assert_eq!(s.warmup(), 20);
        // Constant price: close == sma → trend 0 → target 0.
        for _ in 0..30 {
            assert_eq!(s.update(dec!(100)), (dec!(0), dec!(0)));
        }
        assert_eq!(s.raw_target(), dec!(0));
        assert_eq!(s.held_target(), dec!(0));
    }

    #[test]
    fn steady_uptrend_low_vol_is_fully_invested() {
        let mut s = TrendVolSignal::new(&params(), Interval::D1).unwrap();
        let mut p = dec!(100);
        for _ in 0..40 {
            p *= dec!(1.001);
            s.update(p);
        }
        // Constant log return → vol 0 → scale 1; close > SMA → target 1.
        assert_eq!(s.held_target(), dec!(1));
    }

    #[test]
    fn rebalances_buy_then_closes() {
        let mut s = strat();
        let pos = flat();
        let mut p = dec!(100);
        let mut first = None;
        for i in 0..40 {
            p *= dec!(1.01);
            let sigs = s.on_candle(&day(i, p), &ctx(&pos, dec!(1000), 0));
            if first.is_none() && !sigs.is_empty() {
                first = Some(sigs);
            }
        }
        let sigs = first.expect("a buy");
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].side, Side::Buy);
        assert_eq!(sigs[0].urgency, Urgency::Urgent);
        assert_eq!(sigs[0].limit_price, None);
        // Full target: all quote minus the reserve.
        assert_eq!(sigs[0].size, SignalSize::QuoteAmount(dec!(995)));

        // Holding, price collapses below the SMA → close.
        let mut held = flat();
        held.qty = dec!(5);
        held.avg_entry_price = p;
        let mut sell = None;
        for i in 40..60 {
            p *= dec!(0.97);
            let sigs = s.on_candle(&day(i, p), &ctx(&held, dec!(5), 0));
            if !sigs.is_empty() {
                sell = Some(sigs);
                break;
            }
        }
        let sigs = sell.expect("a close");
        assert_eq!(sigs[0].side, Side::Sell);
        assert_eq!(sigs[0].size, SignalSize::ClosePosition);
    }

    /// Strategy with a high-vol/low-target path is awkward; build signals directly instead.
    fn sig(side: Side, size: SignalSize) -> Signal {
        let s = strat();
        s.signal(&day(0, dec!(100)), side, size, "t".into())
    }

    #[test]
    fn small_account_small_step_is_skipped_big_step_trades() {
        let min = dec!(5);
        // 20 USDT equity: a 0.10 step is 2 USDT (< 5.5) -> skipped, 0.4 step is 8 -> trades.
        assert!(below_min_notional(
            &sig(Side::Buy, SignalSize::QuoteAmount(dec!(2))),
            dec!(100),
            min
        ));
        assert!(!below_min_notional(
            &sig(Side::Buy, SignalSize::QuoteAmount(dec!(8))),
            dec!(100),
            min
        ));
        // Partial sell of 0.02 base at 100 = 2 USDT skipped; 0.08 = 8 USDT trades.
        assert!(below_min_notional(
            &sig(Side::Sell, SignalSize::BaseQty(dec!(0.02))),
            dec!(100),
            min
        ));
        assert!(!below_min_notional(
            &sig(Side::Sell, SignalSize::BaseQty(dec!(0.08))),
            dec!(100),
            min
        ));
        // Margin: exactly the minimum is not enough, 1.1x is.
        assert!(below_min_notional(
            &sig(Side::Buy, SignalSize::QuoteAmount(dec!(5))),
            dec!(100),
            min
        ));
        assert!(!below_min_notional(
            &sig(Side::Buy, SignalSize::QuoteAmount(dec!(5.5))),
            dec!(100),
            min
        ));
    }

    #[test]
    fn full_exit_of_small_position_is_never_skipped() {
        let close = sig(Side::Sell, SignalSize::ClosePosition);
        assert!(!below_min_notional(&close, dec!(100), dec!(5)));
        // And the strategy itself emits ClosePosition for a tiny position at target 0.
        let mut s = strat();
        let pos = flat();
        let mut p = dec!(100);
        for i in 0..40 {
            p *= dec!(1.01);
            s.on_candle(&day(i, p), &ctx(&pos, dec!(1000), 1));
        }
        let mut tiny = flat();
        tiny.qty = dec!(0.03); // ~4.5 USDT, below min notional
        let mut sell = None;
        for i in 40..70 {
            p *= dec!(0.95);
            let sigs = s.on_candle(&day(i, p), &ctx(&tiny, dec!(15), 0));
            if sigs.iter().any(|g| g.size == SignalSize::ClosePosition) {
                sell = Some(sigs);
                break;
            }
        }
        let sigs = sell.expect("a close");
        assert_eq!(sigs[0].size, SignalSize::ClosePosition);
        assert!(!below_min_notional(&sigs[0], p, dec!(5)));
    }

    #[test]
    fn small_entry_below_min_notional_is_skipped() {
        // 0 -> full target with 4 USDT of quote: the buy is below the minimum.
        let mut s = strat();
        let pos = flat();
        let mut p = dec!(100);
        let mut buy = None;
        for i in 0..40 {
            p *= dec!(1.01);
            let sigs = s.on_candle(&day(i, p), &ctx(&pos, dec!(4), 0));
            if buy.is_none() && !sigs.is_empty() {
                buy = Some(sigs);
            }
        }
        let sigs = buy.expect("a buy signal");
        assert!(below_min_notional(&sigs[0], p, dec!(5)));
    }

    #[test]
    fn no_signal_with_open_orders_or_inside_band() {
        let mut s = strat();
        let pos = flat();
        let mut p = dec!(100);
        for i in 0..40 {
            p *= dec!(1.01);
            assert!(s
                .on_candle(&day(i, p), &ctx(&pos, dec!(1000), 1))
                .is_empty());
        }
        assert_eq!(s.held_target(), dec!(1));
        // Already ~fully invested: no order.
        let mut full = flat();
        full.qty = dec!(9.9);
        p *= dec!(1.01);
        let sigs = s.on_candle(&day(40, p), &ctx(&full, dec!(1), 0));
        assert!(sigs.is_empty(), "{sigs:?}");
        // Exposure far below the held target (e.g. a rejected buy): buy again.
        p *= dec!(1.01);
        let sigs = s.on_candle(&day(41, p), &ctx(&pos, dec!(1000), 0));
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].side, Side::Buy);
    }

    #[test]
    fn latest_close_evaluated_at_start_is_idempotent() {
        // 25 flat days (target 0), then a close above the SMA: held 0 → 1 on the last day.
        let mut days: Vec<Candle> = (0..25).map(|i| day(i, dec!(100))).collect();
        days.push(day(25, dec!(101)));
        let (last, warm) = days.split_last().unwrap();
        let start = |pos: &Position, quote: Decimal| {
            let mut s = strat();
            for c in warm {
                let _ = s.on_candle(c, &ctx(pos, quote, 0));
            }
            s.on_candle(last, &ctx(pos, quote, 0))
        };
        // Missed close, still flat: one buy.
        let sigs = start(&flat(), dec!(1000));
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].side, Side::Buy);
        assert_eq!(sigs[0].size, SignalSize::QuoteAmount(dec!(995)));
        // Already acted on that close before the restart (~99.5% invested): nothing.
        let mut full = flat();
        full.qty = dec!(9.8);
        assert!(start(&full, dec!(5)).is_empty());
        // Half-done (e.g. a partial fill): the gap is >= band, so it buys the rest.
        let mut part = flat();
        part.qty = dec!(3);
        let sigs = start(&part, dec!(700));
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].side, Side::Buy);
    }

    #[test]
    fn partial_sell_is_base_qty() {
        let mut s = strat();
        // Drive held to a fraction: alternate big moves on an uptrend → high vol.
        let mut p = dec!(100);
        let flat_pos = flat();
        for i in 0..60 {
            p *= if i % 2 == 0 { dec!(1.08) } else { dec!(0.95) };
            s.on_candle(&day(i, p), &ctx(&flat_pos, dec!(1000), 1));
        }
        let held = s.held_target();
        assert!(held > dec!(0) && held < dec!(1), "held {held}");
        // Fully invested → sell down to the target.
        let mut full = flat();
        full.qty = dec!(10);
        p *= dec!(1.08);
        let sigs = s.on_candle(&day(60, p), &ctx(&full, dec!(0), 0));
        if s.held_target() > dec!(0) && s.held_target() < dec!(1) {
            assert_eq!(sigs.len(), 1);
            assert_eq!(sigs[0].side, Side::Sell);
            assert!(matches!(sigs[0].size, SignalSize::BaseQty(q) if q > dec!(0) && q < dec!(10)));
        }
    }

    /// Verbatim copy of the pre-2026-12-22 single-SMA rule (the golden reference).
    struct Legacy {
        sma_period: usize,
        vol_lookback: usize,
        target_vol: Decimal,
        band: Decimal,
        per_year: Decimal,
        closes: VecDeque<Decimal>,
        returns: VecDeque<Decimal>,
        held: Decimal,
    }

    impl Legacy {
        fn update(&mut self, close: Decimal) -> (Decimal, Decimal) {
            if let Some(prev) = self.closes.back() {
                let r = (close / *prev).checked_ln().unwrap_or(Decimal::ZERO);
                self.returns.push_back(r);
                if self.returns.len() > self.vol_lookback {
                    self.returns.pop_front();
                }
            }
            self.closes.push_back(close);
            if self.closes.len() > self.sma_period {
                self.closes.pop_front();
            }
            let m = self.closes.len();
            let trend = if m >= min_bars(self.sma_period)
                && close > self.closes.iter().copied().sum::<Decimal>() / Decimal::from(m)
            {
                Decimal::ONE
            } else {
                Decimal::ZERO
            };
            let k = self.returns.len();
            let scale = if k < min_bars(self.vol_lookback) {
                Decimal::ZERO
            } else {
                let n = Decimal::from(k);
                let mu = self.returns.iter().copied().sum::<Decimal>() / n;
                let ss: Decimal = self.returns.iter().map(|r| (*r - mu) * (*r - mu)).sum();
                let var = ss / Decimal::from(k.saturating_sub(1).max(1));
                match (var * self.per_year).sqrt() {
                    Some(v) if v <= Decimal::ZERO => Decimal::ONE,
                    Some(v) => Decimal::ONE.min(self.target_vol / v),
                    None => Decimal::ZERO,
                }
            };
            let target = trend * scale;
            let edge = target != self.held && (target.is_zero() || target == Decimal::ONE);
            if (target - self.held).abs() >= self.band || edge {
                self.held = target;
            }
            (target, self.held)
        }
    }

    /// Deterministic wiggly series around a slow trend (LCG noise, 2 decimals).
    fn series(n: usize, seed: u64) -> Vec<Decimal> {
        let mut x = seed;
        let mut out = Vec::new();
        for i in 0..n {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = i64::try_from((x >> 33) % 1000).unwrap() - 500; // -500..499
            let wave = (i64::try_from(i).unwrap() % 90 - 45) * 400; // sawtooth
            out.push(Decimal::new(100_000 + noise * 3 + wave, 2));
        }
        out
    }

    #[test]
    fn defaults_reproduce_the_old_rule_exactly() {
        for (sma, vlb) in [(20u32, 10u32), (50, 30), (35, 7)] {
            let p = TrendVolParams {
                sma_period: sma,
                vol_lookback: vlb,
                ..params()
            };
            let mut new = TrendVolSignal::new(&p, Interval::D1).unwrap();
            let mut old = Legacy {
                sma_period: sma as usize,
                vol_lookback: vlb as usize,
                target_vol: p.target_vol,
                band: p.band,
                per_year: new.per_year,
                closes: VecDeque::new(),
                returns: VecDeque::new(),
                held: Decimal::ZERO,
            };
            assert_eq!(new.warmup(), (sma as usize).max(vlb as usize + 1));
            let mut changes = 0;
            for c in series(400, 7) {
                let got = new.update(c);
                assert_eq!(got, old.update(c), "sma {sma} close {c}");
                if got.1 != Decimal::ZERO {
                    changes += 1;
                }
            }
            assert!(changes > 20, "series must exercise both states");
        }
    }

    fn gate_after(p: &TrendVolParams, closes: &[Decimal]) -> Decimal {
        let mut s = TrendVolSignal::new(p, Interval::D1).unwrap();
        for c in closes {
            s.update(*c);
        }
        s.trend_weight()
    }

    #[test]
    fn hysteresis_on_off_hold() {
        let p = TrendVolParams {
            trend_margin: dec!(0.05),
            ..params()
        };
        let mut closes = vec![dec!(100); 25];
        assert_eq!(gate_after(&p, &closes), dec!(0));
        // Above the SMA but inside the margin: stays off (a margin-0 gate would be on).
        closes.push(dec!(103));
        assert_eq!(gate_after(&p, &closes), dec!(0));
        assert_eq!(gate_after(&params(), &closes), dec!(1));
        // Clears SMA x 1.05: on.
        closes.push(dec!(112));
        assert_eq!(gate_after(&p, &closes), dec!(1));
        // Back inside the band: holds on.
        closes.push(dec!(101));
        assert_eq!(gate_after(&p, &closes), dec!(1));
        // Below SMA x 0.95: off.
        closes.push(dec!(80));
        assert_eq!(gate_after(&p, &closes), dec!(0));
        // Inside the band again: holds off.
        closes.push(dec!(101));
        assert_eq!(gate_after(&p, &closes), dec!(0));
    }

    #[test]
    fn hysteresis_starts_off_with_short_history() {
        let p = TrendVolParams {
            trend_margin: dec!(0.05),
            ..params()
        };
        // Fewer closes than max(5, 20/5) = 5: no SMA, gate off.
        assert_eq!(gate_after(&p, &[dec!(100), dec!(200), dec!(300)]), dec!(0));
    }

    #[test]
    fn hysteresis_restart_replay_is_deterministic() {
        for periods in [None, Some(vec![20u32, 30])] {
            let p = TrendVolParams {
                sma_period: if periods.is_some() { 0 } else { 20 },
                sma_periods: periods,
                trend_margin: dec!(0.03),
                ..params()
            };
            let all = series(500, 11);
            let mut live = TrendVolSignal::new(&p, Interval::D1).unwrap();
            let warm = live.warmup();
            assert_eq!(warm, 2 * p.periods().into_iter().max().unwrap() as usize);
            let split = 300;
            for c in &all[..split] {
                live.update(*c);
            }
            // Restart: a new signal sees only the warm-up window (+1 like the runtime).
            let mut fresh = TrendVolSignal::new(&p, Interval::D1).unwrap();
            for c in &all[split - warm - 1..split] {
                fresh.update(*c);
            }
            let mut flips = 0;
            let mut last = live.trend_weight();
            for c in &all[split..] {
                live.update(*c);
                fresh.update(*c);
                assert_eq!(live.trend_weight(), fresh.trend_weight());
                assert_eq!(live.raw_target(), fresh.raw_target());
                if live.trend_weight() != last {
                    flips += 1;
                    last = live.trend_weight();
                }
            }
            assert!(flips >= 2, "series must flip the gate ({flips})");
        }
    }

    #[test]
    fn ensemble_weights() {
        let p = TrendVolParams {
            sma_period: 0,
            sma_periods: Some(vec![20, 40, 80]),
            ..params()
        };
        let base = |last: Decimal| {
            let mut v = vec![dec!(100); 80];
            v.extend(vec![dec!(200); 20]);
            v.push(last);
            v
        };
        assert_eq!(gate_after(&p, &base(dec!(90))), dec!(0));
        assert_eq!(
            gate_after(&p, &base(dec!(130))),
            Decimal::ONE / Decimal::from(3)
        );
        assert_eq!(
            gate_after(&p, &base(dec!(155))),
            Decimal::from(2) / Decimal::from(3)
        );
        assert_eq!(gate_after(&p, &base(dec!(250))), dec!(1));
        let s = TrendVolSignal::new(&p, Interval::D1).unwrap();
        assert_eq!(s.warmup(), 80);
        // A one-element ensemble equals the plain single-SMA rule.
        let one = TrendVolParams {
            sma_period: 0,
            sma_periods: Some(vec![20]),
            ..params()
        };
        let mut a = TrendVolSignal::new(&one, Interval::D1).unwrap();
        let mut b = TrendVolSignal::new(&params(), Interval::D1).unwrap();
        for c in series(200, 3) {
            assert_eq!(a.update(c), b.update(c));
        }
    }

    #[test]
    fn invalid_option_params_are_rejected() {
        for bad in [
            TrendVolParams {
                trend_margin: dec!(0.25),
                ..params()
            },
            TrendVolParams {
                sma_periods: Some(vec![30, 60]),
                ..params()
            },
            TrendVolParams {
                sma_period: 0,
                sma_periods: Some(vec![]),
                ..params()
            },
        ] {
            assert!(matches!(
                TrendVolSignal::new(&bad, Interval::D1),
                Err(StrategyError::InvalidParams(_))
            ));
        }
    }
}
