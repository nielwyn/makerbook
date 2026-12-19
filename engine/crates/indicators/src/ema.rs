//! Exponential moving average.

use rust_decimal::Decimal;

use crate::error::check_period;
use crate::{dec_usize, round18, Indicator, IndicatorError};

/// EMA(n): α = 2/(n+1), seeded with the SMA of the first n inputs, then
/// `α·x + (1−α)·prev`.
#[derive(Debug, Clone)]
pub struct Ema {
    period: usize,
    alpha: Decimal,
    count: usize,
    sum: Decimal,
    value: Option<Decimal>,
}

impl Ema {
    /// New EMA; `period >= 1`.
    pub fn new(period: usize) -> Result<Self, IndicatorError> {
        check_period(period, 1)?;
        let alpha = dec_usize(period)
            .and_then(|n| n.checked_add(Decimal::ONE))
            .and_then(|d| Decimal::TWO.checked_div(d))
            .ok_or(IndicatorError::InvalidPeriod {
                min: 1,
                got: period,
            })?;
        Ok(Self {
            period,
            alpha,
            count: 0,
            sum: Decimal::ZERO,
            value: None,
        })
    }

    fn step(&self, x: Decimal) -> Option<(usize, Decimal, Option<Decimal>)> {
        match self.value {
            Some(prev) => {
                let one_minus = Decimal::ONE.checked_sub(self.alpha)?;
                let v = self
                    .alpha
                    .checked_mul(x)?
                    .checked_add(one_minus.checked_mul(prev)?)?;
                Some((self.count, self.sum, Some(round18(v))))
            }
            None => {
                let sum = self.sum.checked_add(x)?;
                let count = self.count + 1;
                if count == self.period {
                    let v = sum.checked_div(dec_usize(self.period)?)?;
                    Some((count, round18(sum), Some(round18(v))))
                } else {
                    Some((count, round18(sum), None))
                }
            }
        }
    }
}

impl Indicator for Ema {
    type Input = Decimal;

    fn update(&mut self, input: Decimal) -> Option<Decimal> {
        let (count, sum, value) = self.step(input)?;
        self.count = count;
        self.sum = sum;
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
        self.count = 0;
        self.sum = Decimal::ZERO;
        self.value = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn rejects_zero_period() {
        assert_eq!(
            Ema::new(0).unwrap_err(),
            IndicatorError::InvalidPeriod { min: 1, got: 0 }
        );
    }

    #[test]
    fn sma_seed_and_known_values() {
        let mut e = Ema::new(3).unwrap();
        assert_eq!(e.warmup(), 3);
        assert_eq!(e.update(dec!(1)), None);
        assert_eq!(e.update(dec!(2)), None);
        assert!(!e.is_ready());
        assert_eq!(e.update(dec!(3)), Some(dec!(2)));
        let rest: Vec<_> = (4..=10)
            .map(|i| e.update(Decimal::from(i)).unwrap())
            .collect();
        let want: Vec<Decimal> = (3..=9).map(Decimal::from).collect();
        assert_eq!(rest, want);
        assert_eq!(e.value(), Some(dec!(9)));
        assert!(e.is_ready());
    }

    #[test]
    fn constant_input_is_constant() {
        let mut e = Ema::new(7).unwrap();
        for _ in 0..50 {
            e.update(dec!(42.5));
        }
        assert_eq!(e.value(), Some(dec!(42.5)));
    }

    #[test]
    fn period_one_tracks_input() {
        let mut e = Ema::new(1).unwrap();
        assert_eq!(e.update(dec!(5)), Some(dec!(5)));
        assert_eq!(e.update(dec!(7)), Some(dec!(7)));
    }

    #[test]
    fn reset_clears_state() {
        let mut e = Ema::new(2).unwrap();
        e.update(dec!(1));
        e.update(dec!(3));
        assert!(e.is_ready());
        e.reset();
        assert!(!e.is_ready());
        assert_eq!(e.value(), None);
        assert_eq!(e.update(dec!(10)), None);
        assert_eq!(e.update(dec!(20)), Some(dec!(15)));
    }

    #[test]
    fn overflow_keeps_state() {
        let mut e = Ema::new(2).unwrap();
        e.update(Decimal::MAX);
        assert_eq!(e.update(Decimal::MAX), None);
        assert!(!e.is_ready());
        assert_eq!(e.update(dec!(0)), Some(Decimal::MAX / dec!(2)));
        assert!(e.is_ready());
    }
}
