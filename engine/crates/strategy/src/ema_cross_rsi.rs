//! EMA crossover gated by RSI.

use makerbook_domain::{
    Candle, Decimal, EmaCrossRsiParams, Fill, Interval, Side, Signal, SignalSize, StrategyId,
    StrategyKind, Symbol, TsMs, Urgency,
};
use makerbook_indicators::{Ema, Indicator, Rsi};
use rust_decimal::RoundingStrategy;

use crate::{accept_candle, Strategy, StrategyContext, StrategyError};

/// Buys `quote_amount` (passive) when EMA(fast) crosses above EMA(slow) and
/// RSI ≤ `rsi_buy_max`; closes the position (urgent) when EMA(fast) crosses below EMA(slow)
/// or RSI ≥ `rsi_sell_min`. At most one signal per candle.
///
/// An entry stays armed after the cross-up until a buy fills or EMA(fast) crosses back down:
/// if the buy is rejected (e.g. post-only would cross) or canceled unfilled, the entry is
/// tried again on the next candle while EMA(fast) > EMA(slow) and the RSI gate holds.
#[derive(Debug)]
pub struct EmaCrossRsi {
    id: StrategyId,
    symbol: Symbol,
    interval: Interval,
    params: EmaCrossRsiParams,
    fast: Ema,
    slow: Ema,
    rsi: Rsi,
    prev: Option<(Decimal, Decimal)>,
    last_open_ms: Option<TsMs>,
    /// Cross-up seen and no buy filled since (cleared by a buy fill or a cross-down).
    entry_armed: bool,
}

impl EmaCrossRsi {
    /// Validates `params` and builds the strategy.
    pub fn new(
        id: StrategyId,
        symbol: Symbol,
        interval: Interval,
        params: EmaCrossRsiParams,
    ) -> Result<Self, StrategyError> {
        params
            .validate()
            .map_err(|e| StrategyError::InvalidParams(e.to_string()))?;
        let period = |p: u32| {
            usize::try_from(p).map_err(|_| StrategyError::InvalidParams(format!("period {p}")))
        };
        Ok(Self {
            fast: Ema::new(period(params.fast_period)?)?,
            slow: Ema::new(period(params.slow_period)?)?,
            rsi: Rsi::new(period(params.rsi_period)?)?,
            id,
            symbol,
            interval,
            params,
            prev: None,
            last_open_ms: None,
            entry_armed: false,
        })
    }

    fn signal(&self, candle: &Candle, side: Side, reason: String) -> Signal {
        let (size, urgency) = match side {
            Side::Buy => (
                SignalSize::QuoteAmount(self.params.quote_amount),
                Urgency::Passive,
            ),
            Side::Sell => (SignalSize::ClosePosition, Urgency::Urgent),
        };
        Signal {
            strategy_id: self.id,
            symbol: self.symbol.clone(),
            side,
            size,
            limit_price: None,
            urgency,
            reason,
            ts_ms: candle.close_time_ms,
        }
    }
}

impl Strategy for EmaCrossRsi {
    fn id(&self) -> StrategyId {
        self.id
    }

    fn kind(&self) -> StrategyKind {
        StrategyKind::EmaCrossRsi
    }

    fn symbol(&self) -> &Symbol {
        &self.symbol
    }

    fn interval(&self) -> Interval {
        self.interval
    }

    fn warmup_candles(&self) -> usize {
        self.slow.warmup().max(self.rsi.warmup())
    }

    fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        if !accept_candle(candle, &self.symbol, self.interval, &mut self.last_open_ms) {
            return Vec::new();
        }
        let fast = self.fast.update(candle.close);
        let slow = self.slow.update(candle.close);
        let rsi = self.rsi.update(candle.close);
        let (Some(f), Some(s)) = (fast, slow) else {
            return Vec::new();
        };
        let prev = self.prev.replace((f, s));
        let (Some((pf, ps)), Some(r)) = (prev, rsi) else {
            return Vec::new();
        };
        let up = pf <= ps && f > s;
        let down = pf >= ps && f < s;
        if up {
            self.entry_armed = true;
        }
        if down {
            self.entry_armed = false;
        }
        let enter = up || (self.entry_armed && f > s);
        let p = &self.params;
        let r2 = r.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        let (fp, sp) = (p.fast_period, p.slow_period);

        if ctx.open_orders > 0 {
            return Vec::new();
        }
        if ctx.position.is_flat() {
            if enter && r <= p.rsi_buy_max && ctx.quote_balance >= p.quote_amount {
                let reason = if up {
                    format!("ema {fp}/{sp} cross up, rsi {r2:.2}")
                } else {
                    format!("ema {fp}/{sp} above (entry retry), rsi {r2:.2}")
                };
                return vec![self.signal(candle, Side::Buy, reason)];
            }
        } else if ctx.position.qty > Decimal::ZERO {
            if down {
                let reason = format!("ema {fp}/{sp} cross down, rsi {r2:.2}");
                return vec![self.signal(candle, Side::Sell, reason)];
            }
            if r >= p.rsi_sell_min {
                let reason = format!("rsi {r2:.2} >= {}", p.rsi_sell_min);
                return vec![self.signal(candle, Side::Sell, reason)];
            }
        }
        Vec::new()
    }

    fn on_fill(&mut self, fill: &Fill) {
        if fill.side == Side::Buy {
            self.entry_armed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{btc, buy_fill, candle, flat, sid};
    use makerbook_domain::Position;
    use rust_decimal_macros::dec;

    fn params(buy_max: Decimal, sell_min: Decimal) -> EmaCrossRsiParams {
        EmaCrossRsiParams {
            fast_period: 3,
            slow_period: 6,
            rsi_period: 4,
            rsi_buy_max: buy_max,
            rsi_sell_min: sell_min,
            quote_amount: dec!(100),
        }
    }

    /// 30 candles down, 20 up, 20 down.
    fn rise_then_fall() -> Vec<Decimal> {
        let mut p = dec!(1000);
        let mut out = Vec::new();
        for i in 0..70 {
            p += if (30..50).contains(&i) {
                dec!(10)
            } else {
                dec!(-5)
            };
            out.push(p);
        }
        out
    }

    fn holding() -> Position {
        let mut pos = flat();
        pos.qty = dec!(0.1);
        pos.avg_entry_price = dec!(1000);
        pos
    }

    /// Runs the closes, simulating an instant fill: buy → holding, sell → flat.
    fn simulate(s: &mut EmaCrossRsi, closes: &[Decimal], start_holding: bool) -> Vec<Signal> {
        let mut pos = if start_holding { holding() } else { flat() };
        let mut all = Vec::new();
        for (i, c) in closes.iter().enumerate() {
            let ctx = StrategyContext {
                position: &pos,
                quote_balance: dec!(1000),
                top_of_book: None,
                open_orders: 0,
            };
            let sigs = s.on_candle(&candle(i as i64, *c), &ctx);
            assert!(sigs.len() <= 1);
            for sig in &sigs {
                pos = match sig.side {
                    Side::Buy => {
                        s.on_fill(&buy_fill(u32::try_from(i).unwrap()));
                        holding()
                    }
                    Side::Sell => flat(),
                };
            }
            all.extend(sigs);
        }
        all
    }

    #[test]
    fn rejects_invalid_params() {
        let err = EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(80), dec!(70)));
        assert!(matches!(err, Err(StrategyError::InvalidParams(_))));
    }

    #[test]
    fn warmup_is_max_of_slow_and_rsi() {
        let s = EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(70), dec!(80))).unwrap();
        assert_eq!(s.warmup_candles(), 6);
        let mut p = params(dec!(70), dec!(80));
        p.rsi_period = 14;
        let s = EmaCrossRsi::new(sid(), btc(), Interval::H1, p).unwrap();
        assert_eq!(s.warmup_candles(), 15);
        assert_eq!(s.kind(), StrategyKind::EmaCrossRsi);
    }

    #[test]
    fn no_signal_during_warmup() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        // Alternating closes would cross constantly once ready.
        let closes: Vec<Decimal> = (0..6)
            .map(|i| if i % 2 == 0 { dec!(100) } else { dec!(110) })
            .collect();
        assert!(simulate(&mut s, &closes, false).is_empty());
        assert!(simulate(&mut s, &[], true).is_empty());
    }

    #[test]
    fn rise_then_fall_one_buy_one_sell() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        let sigs = simulate(&mut s, &rise_then_fall(), false);
        assert_eq!(sigs.len(), 2, "{sigs:?}");
        let (buy, sell) = (&sigs[0], &sigs[1]);
        assert_eq!(buy.side, Side::Buy);
        assert_eq!(buy.size, SignalSize::QuoteAmount(dec!(100)));
        assert_eq!(buy.urgency, Urgency::Passive);
        assert_eq!(buy.limit_price, None);
        assert!(
            buy.reason.starts_with("ema 3/6 cross up, rsi "),
            "{}",
            buy.reason
        );
        assert_eq!(sell.side, Side::Sell);
        assert_eq!(sell.size, SignalSize::ClosePosition);
        assert_eq!(sell.urgency, Urgency::Urgent);
        assert!(
            sell.reason.starts_with("ema 3/6 cross down, rsi "),
            "{}",
            sell.reason
        );
        assert!(buy.ts_ms < sell.ts_ms);
    }

    #[test]
    fn rsi_gate_blocks_entry() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(1), dec!(100))).unwrap();
        assert!(simulate(&mut s, &rise_then_fall(), false).is_empty());
    }

    #[test]
    fn rsi_sell_min_exits_without_cross() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(70), dec!(80))).unwrap();
        let closes: Vec<Decimal> = (0..10).map(|i| Decimal::from(100 + i)).collect();
        let sigs = simulate(&mut s, &closes, true);
        assert_eq!(sigs.len(), 1, "{sigs:?}");
        assert_eq!(sigs[0].side, Side::Sell);
        assert_eq!(sigs[0].reason, "rsi 100.00 >= 80");
        assert_eq!(sigs[0].ts_ms, candle(6, dec!(0)).close_time_ms);
    }

    #[test]
    fn no_entry_while_holding() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        let mut pos = holding();
        let mut buys = 0;
        for (i, c) in rise_then_fall().iter().enumerate() {
            let ctx = StrategyContext {
                position: &pos,
                quote_balance: dec!(1000),
                top_of_book: None,
                open_orders: 0,
            };
            for sig in s.on_candle(&candle(i as i64, *c), &ctx) {
                if sig.side == Side::Buy {
                    buys += 1;
                }
            }
            pos = holding(); // stays holding regardless of sells
        }
        assert_eq!(buys, 0);
    }

    /// Was `rejected_entry_is_not_retried_next_candle` (checklist #3): a rejected entry was
    /// dropped (buys only on the cross-up candle). Now it is retried on the next candles while
    /// fast > slow, until a buy fills.
    #[test]
    fn rejected_entry_is_retried_next_candle() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(1000),
            top_of_book: None,
            open_orders: 0,
        };
        let closes = rise_then_fall();
        let mut buys = Vec::new();
        for (i, c) in closes.iter().enumerate() {
            for sig in s.on_candle(&candle(i as i64, *c), &ctx) {
                assert_eq!(sig.side, Side::Buy);
                buys.push((i, sig.reason));
                if buys.len() == 3 {
                    // The third try fills: no more entries until the next cross-up.
                    s.on_fill(&buy_fill(1));
                }
            }
        }
        assert_eq!(buys.len(), 3, "{buys:?}");
        assert_eq!(buys[1].0, buys[0].0 + 1, "retried on the next candle");
        assert_eq!(buys[2].0, buys[0].0 + 2);
        assert!(buys[0].1.contains("cross up"), "{}", buys[0].1);
        assert!(buys[1].1.contains("entry retry"), "{}", buys[1].1);
    }

    /// A cross-down disarms a pending entry.
    #[test]
    fn cross_down_disarms_entry() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(1000),
            top_of_book: None,
            open_orders: 0,
        };
        let mut buys = 0;
        let mut first_buy = None;
        for (i, c) in rise_then_fall().iter().enumerate() {
            let n = s.on_candle(&candle(i as i64, *c), &ctx).len();
            if n > 0 && first_buy.is_none() {
                first_buy = Some(i);
            }
            buys += n;
        }
        // Retried every candle of the up-leg, never after the cross-down.
        assert!(buys > 1);
        assert!(!s.entry_armed);
    }

    #[test]
    fn no_signal_with_open_orders() {
        let mut s =
            EmaCrossRsi::new(sid(), btc(), Interval::H1, params(dec!(99), dec!(100))).unwrap();
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(1000),
            top_of_book: None,
            open_orders: 1,
        };
        for (i, c) in rise_then_fall().iter().enumerate() {
            assert!(s.on_candle(&candle(i as i64, *c), &ctx).is_empty());
        }
    }
}
