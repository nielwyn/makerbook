//! Dollar-cost averaging.

use makerbook_domain::{
    Candle, DcaParams, Decimal, Interval, Side, Signal, SignalSize, StrategyId, StrategyKind,
    Symbol, TsMs, Urgency,
};

use crate::{accept_candle, Strategy, StrategyContext, StrategyError};

/// Buys `quote_amount` on closed candles 1, 1+n, 1+2n… (n = `every_n_candles`) with a
/// passive limit at `close · (1 − limit_offset_bps/10_000)`, until `max_buys` signals.
/// A scheduled buy is skipped (the candle still counts) if the strategy has an open order
/// or not enough free quote.
#[derive(Debug)]
pub struct Dca {
    id: StrategyId,
    symbol: Symbol,
    interval: Interval,
    params: DcaParams,
    candles_seen: u64,
    buys_emitted: u32,
    last_open_ms: Option<TsMs>,
}

impl Dca {
    /// Validates `params` and builds the strategy.
    pub fn new(
        id: StrategyId,
        symbol: Symbol,
        interval: Interval,
        params: DcaParams,
    ) -> Result<Self, StrategyError> {
        params
            .validate()
            .map_err(|e| StrategyError::InvalidParams(e.to_string()))?;
        Ok(Self {
            id,
            symbol,
            interval,
            params,
            candles_seen: 0,
            buys_emitted: 0,
            last_open_ms: None,
        })
    }

    fn limit_price(&self, close: Decimal) -> Option<Decimal> {
        let offset = self
            .params
            .limit_offset_bps
            .checked_div(Decimal::from(10_000))?;
        close.checked_mul(Decimal::ONE.checked_sub(offset)?)
    }
}

impl Strategy for Dca {
    fn id(&self) -> StrategyId {
        self.id
    }

    fn kind(&self) -> StrategyKind {
        StrategyKind::Dca
    }

    fn symbol(&self) -> &Symbol {
        &self.symbol
    }

    fn interval(&self) -> Interval {
        self.interval
    }

    fn warmup_candles(&self) -> usize {
        0
    }

    fn on_candle(&mut self, candle: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        if !accept_candle(candle, &self.symbol, self.interval, &mut self.last_open_ms) {
            return Vec::new();
        }
        self.candles_seen += 1;
        let every = u64::from(self.params.every_n_candles);
        if !(self.candles_seen - 1).is_multiple_of(every) {
            return Vec::new();
        }
        if self.params.max_buys.is_some_and(|m| self.buys_emitted >= m) {
            return Vec::new();
        }
        if ctx.open_orders > 0 || ctx.quote_balance < self.params.quote_amount {
            return Vec::new();
        }
        let Some(limit) = self.limit_price(candle.close) else {
            return Vec::new();
        };
        self.buys_emitted += 1;
        vec![Signal {
            strategy_id: self.id,
            symbol: self.symbol.clone(),
            side: Side::Buy,
            size: SignalSize::QuoteAmount(self.params.quote_amount),
            limit_price: Some(limit),
            urgency: Urgency::Passive,
            reason: format!("dca buy #{}", self.buys_emitted),
            ts_ms: candle.close_time_ms,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{btc, candle, flat, sid};
    use rust_decimal_macros::dec;

    fn params(n: u32, max: Option<u32>) -> DcaParams {
        DcaParams {
            quote_amount: dec!(25),
            every_n_candles: n,
            max_buys: max,
            limit_offset_bps: dec!(5),
        }
    }

    fn run(s: &mut Dca, n: i64, open_orders: usize, balance: Decimal) -> Vec<Option<Signal>> {
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: balance,
            top_of_book: None,
            open_orders,
        };
        (0..n)
            .map(|i| {
                let mut v = s.on_candle(&candle(i, dec!(100)), &ctx);
                assert!(v.len() <= 1);
                v.pop()
            })
            .collect()
    }

    #[test]
    fn rejects_invalid_params() {
        let err = Dca::new(sid(), btc(), Interval::H1, params(0, None)).unwrap_err();
        assert!(matches!(err, StrategyError::InvalidParams(_)));
    }

    #[test]
    fn schedule_and_signal_shape() {
        let mut s = Dca::new(sid(), btc(), Interval::H1, params(3, None)).unwrap();
        assert_eq!(s.warmup_candles(), 0);
        assert_eq!(s.kind(), StrategyKind::Dca);
        let out = run(&mut s, 8, 0, dec!(1000));
        let fired: Vec<usize> = (0..8).filter(|&i| out[i].is_some()).collect();
        assert_eq!(fired, vec![0, 3, 6]); // candles 1, 4, 7
        let sig = out[3].clone().unwrap();
        assert_eq!(sig.side, Side::Buy);
        assert_eq!(sig.size, SignalSize::QuoteAmount(dec!(25)));
        assert_eq!(sig.limit_price, Some(dec!(99.95)));
        assert_eq!(sig.urgency, Urgency::Passive);
        assert_eq!(sig.reason, "dca buy #2");
        assert_eq!(sig.ts_ms, candle(3, dec!(100)).close_time_ms);
        assert_eq!(sig.strategy_id, sid());
    }

    #[test]
    fn limit_maths_unrounded() {
        let mut p = params(1, None);
        p.limit_offset_bps = dec!(7.5);
        let mut s = Dca::new(sid(), btc(), Interval::H1, p).unwrap();
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(100),
            top_of_book: None,
            open_orders: 0,
        };
        let sig = s.on_candle(&candle(0, dec!(43210.17)), &ctx).pop().unwrap();
        assert_eq!(sig.limit_price, Some(dec!(43210.17) * dec!(0.99925)));
    }

    #[test]
    fn max_buys_caps() {
        let mut s = Dca::new(sid(), btc(), Interval::H1, params(1, Some(2))).unwrap();
        let out = run(&mut s, 5, 0, dec!(1000));
        assert_eq!(out.iter().filter(|o| o.is_some()).count(), 2);
    }

    #[test]
    fn skips_but_counts_on_open_order_or_low_balance() {
        let mut s = Dca::new(sid(), btc(), Interval::H1, params(2, None)).unwrap();
        assert!(run(&mut s, 2, 1, dec!(1000)).iter().all(Option::is_none));
        let mut s = Dca::new(sid(), btc(), Interval::H1, params(2, None)).unwrap();
        assert!(run(&mut s, 2, 0, dec!(24.99)).iter().all(Option::is_none));
        // candle 3 is the next scheduled buy and k restarts at 1 (skips are not counted)
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(25),
            top_of_book: None,
            open_orders: 0,
        };
        let sig = s.on_candle(&candle(2, dec!(100)), &ctx).pop().unwrap();
        assert_eq!(sig.reason, "dca buy #1");
    }

    #[test]
    fn ignores_wrong_symbol_interval_unordered() {
        let mut s = Dca::new(sid(), btc(), Interval::H1, params(1, None)).unwrap();
        let pos = flat();
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: dec!(1000),
            top_of_book: None,
            open_orders: 0,
        };
        let mut c = candle(5, dec!(100));
        c.symbol = Symbol::parse("ETHUSDT").unwrap();
        assert!(s.on_candle(&c, &ctx).is_empty());
        let mut c = candle(5, dec!(100));
        c.interval = Interval::H4;
        assert!(s.on_candle(&c, &ctx).is_empty());
        let mut c = candle(5, dec!(100));
        c.closed = false;
        assert!(s.on_candle(&c, &ctx).is_empty());
        assert_eq!(s.on_candle(&candle(5, dec!(100)), &ctx).len(), 1);
        assert!(s.on_candle(&candle(5, dec!(100)), &ctx).is_empty());
        assert!(s.on_candle(&candle(4, dec!(100)), &ctx).is_empty());
        assert_eq!(s.on_candle(&candle(6, dec!(100)), &ctx).len(), 1);
    }
}
