//! Wilder's average true range.

use makerbook_domain::Candle;
use rust_decimal::Decimal;

use crate::error::check_period;
use crate::{dec_usize, round18, Indicator, IndicatorError};

/// ATR(n), Wilder smoothing. TR = max(h−l, |h−prev_c|, |l−prev_c|); the first TR is h−l;
/// the first ATR is the mean of the first n TRs.
#[derive(Debug, Clone)]
pub struct Atr {
    period: usize,
    prev_close: Option<Decimal>,
    count: usize,
    sum_tr: Decimal,
    value: Option<Decimal>,
}

impl Atr {
    /// New ATR; `period >= 1`.
    pub fn new(period: usize) -> Result<Self, IndicatorError> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            prev_close: None,
            count: 0,
            sum_tr: Decimal::ZERO,
            value: None,
        })
    }

    /// Feeds a candle's high, low and close.
    pub fn update_candle(&mut self, c: &Candle) -> Option<Decimal> {
        self.update((c.high, c.low, c.close))
    }

    fn step(&self, h: Decimal, l: Decimal) -> Option<(usize, Decimal, Option<Decimal>)> {
        let hl = h.checked_sub(l)?;
        let tr = match self.prev_close {
            None => hl,
            Some(pc) => hl
                .max(h.checked_sub(pc)?.abs())
                .max(l.checked_sub(pc)?.abs()),
        };
        let n = dec_usize(self.period)?;
        match self.value {
            Some(prev) => {
                let v = prev
                    .checked_mul(n.checked_sub(Decimal::ONE)?)?
                    .checked_add(tr)?
                    .checked_div(n)?;
                Some((self.count, self.sum_tr, Some(round18(v))))
            }
            None => {
                let sum = self.sum_tr.checked_add(tr)?;
                let count = self.count + 1;
                let value = if count == self.period {
                    Some(round18(sum.checked_div(n)?))
                } else {
                    None
                };
                Some((count, round18(sum), value))
            }
        }
    }
}

impl Indicator for Atr {
    type Input = (Decimal, Decimal, Decimal);

    fn update(&mut self, (high, low, close): Self::Input) -> Option<Decimal> {
        let (count, sum_tr, value) = self.step(high, low)?;
        self.prev_close = Some(close);
        self.count = count;
        self.sum_tr = sum_tr;
        self.value = value;
        value
    }

    fn value(&self) -> Option<Decimal> {
        self.value
    }

    fn is_ready(&self) -> bool {
        self.value.is_some()
    }

    fn warmup(&self) -> usize {
        self.period
    }

    fn reset(&mut self) {
        self.prev_close = None;
        self.count = 0;
        self.sum_tr = Decimal::ZERO;
        self.value = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{Interval, Symbol};
    use rust_decimal_macros::dec;

    #[test]
    fn rejects_zero_period() {
        assert!(Atr::new(0).is_err());
    }

    #[test]
    fn hand_computed_with_gap_up() {
        let mut a = Atr::new(3).unwrap();
        assert_eq!(a.warmup(), 3);
        // TR1 = h-l = 2 (first-TR rule ignores no prev close)
        assert_eq!(a.update((dec!(11), dec!(9), dec!(10))), None);
        // TR2 = max(1, |12-10|, |11-10|) = 2
        assert_eq!(a.update((dec!(12), dec!(11), dec!(11.5))), None);
        // gap up: TR3 = max(1, |16-11.5|, |15-11.5|) = 4.5 → ATR = (2+2+4.5)/3
        let v = a.update((dec!(16), dec!(15), dec!(15.5))).unwrap();
        assert_eq!(v, round18(dec!(8.5) / dec!(3)));
        // TR4 = max(2, |16-15.5|, |14-15.5|) = 2 → (v*2 + 2)/3
        let v2 = a.update((dec!(16), dec!(14), dec!(15))).unwrap();
        assert_eq!(v2, round18((v * dec!(2) + dec!(2)) / dec!(3)));
        assert!(a.is_ready());
    }

    #[test]
    fn first_tr_is_high_minus_low() {
        let mut a = Atr::new(1).unwrap();
        assert_eq!(a.update((dec!(105), dec!(100), dec!(50))), Some(dec!(5)));
    }

    #[test]
    fn candle_wrapper_and_reset() {
        let c = Candle {
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            interval: Interval::H1,
            open_time_ms: 0,
            close_time_ms: 3_599_999,
            open: dec!(10),
            high: dec!(12),
            low: dec!(9),
            close: dec!(11),
            volume: dec!(1),
            quote_volume: dec!(11),
            trades: 1,
            closed: true,
        };
        let mut a = Atr::new(1).unwrap();
        assert_eq!(a.update_candle(&c), Some(dec!(3)));
        a.reset();
        assert!(!a.is_ready());
        assert_eq!(a.value(), None);
    }
}
