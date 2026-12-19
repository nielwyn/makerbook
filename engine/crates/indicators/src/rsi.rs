//! Wilder's relative strength index.

use rust_decimal::Decimal;

use crate::error::check_period;
use crate::{dec_usize, round18, Indicator, IndicatorError};

/// RSI(n), Wilder smoothing. Needs n+1 closes; the first average gain/loss is the mean of
/// the first n changes, then `avg = (prev·(n−1) + cur) / n`.
/// RSI = 100 − 100/(1 + g/l); l = 0 → 100; g = l = 0 → 50.
#[derive(Debug, Clone)]
pub struct Rsi {
    period: usize,
    prev_close: Option<Decimal>,
    changes: usize,
    sum_gain: Decimal,
    sum_loss: Decimal,
    avg: Option<(Decimal, Decimal)>,
    value: Option<Decimal>,
}

#[derive(Clone, Copy)]
struct State {
    changes: usize,
    sum_gain: Decimal,
    sum_loss: Decimal,
    avg: Option<(Decimal, Decimal)>,
    value: Option<Decimal>,
}

fn rsi_from(g: Decimal, l: Decimal) -> Option<Decimal> {
    let hundred = Decimal::ONE_HUNDRED;
    if l.is_zero() {
        return Some(if g.is_zero() { dec_half() } else { hundred });
    }
    let rs = g.checked_div(l)?;
    let v = hundred.checked_sub(hundred.checked_div(Decimal::ONE.checked_add(rs)?)?)?;
    Some(round18(v))
}

fn dec_half() -> Decimal {
    Decimal::from(50)
}

impl Rsi {
    /// New RSI; `period >= 2`.
    pub fn new(period: usize) -> Result<Self, IndicatorError> {
        check_period(period, 2)?;
        Ok(Self {
            period,
            prev_close: None,
            changes: 0,
            sum_gain: Decimal::ZERO,
            sum_loss: Decimal::ZERO,
            avg: None,
            value: None,
        })
    }

    fn step(&self, prev: Decimal, close: Decimal) -> Option<State> {
        let change = close.checked_sub(prev)?;
        let (gain, loss) = if change.is_sign_positive() {
            (change, Decimal::ZERO)
        } else {
            (Decimal::ZERO, -change)
        };
        let n = dec_usize(self.period)?;
        match self.avg {
            Some((g, l)) => {
                let n1 = n.checked_sub(Decimal::ONE)?;
                let g = round18(g.checked_mul(n1)?.checked_add(gain)?.checked_div(n)?);
                let l = round18(l.checked_mul(n1)?.checked_add(loss)?.checked_div(n)?);
                Some(State {
                    changes: self.changes,
                    sum_gain: self.sum_gain,
                    sum_loss: self.sum_loss,
                    avg: Some((g, l)),
                    value: Some(rsi_from(g, l)?),
                })
            }
            None => {
                let sum_gain = self.sum_gain.checked_add(gain)?;
                let sum_loss = self.sum_loss.checked_add(loss)?;
                let changes = self.changes + 1;
                let (avg, value) = if changes == self.period {
                    let g = round18(sum_gain.checked_div(n)?);
                    let l = round18(sum_loss.checked_div(n)?);
                    (Some((g, l)), Some(rsi_from(g, l)?))
                } else {
                    (None, None)
                };
                Some(State {
                    changes,
                    sum_gain: round18(sum_gain),
                    sum_loss: round18(sum_loss),
                    avg,
                    value,
                })
            }
        }
    }
}

impl Indicator for Rsi {
    type Input = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let Some(prev) = self.prev_close else {
            self.prev_close = Some(close);
            return None;
        };
        let s = self.step(prev, close)?;
        self.prev_close = Some(close);
        self.changes = s.changes;
        self.sum_gain = s.sum_gain;
        self.sum_loss = s.sum_loss;
        self.avg = s.avg;
        self.value = s.value;
        s.value
    }

    fn value(&self) -> Option<Decimal> {
        self.value
    }

    fn is_ready(&self) -> bool {
        self.value.is_some()
    }

    fn warmup(&self) -> usize {
        self.period + 1
    }

    fn reset(&mut self) {
        *self = Self {
            period: self.period,
            prev_close: None,
            changes: 0,
            sum_gain: Decimal::ZERO,
            sum_loss: Decimal::ZERO,
            avg: None,
            value: None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rust_decimal_macros::dec;
    use std::str::FromStr;

    /// Closes as printed in the step file (2 dp).
    const REF_2DP: &str = "44.34 44.09 44.15 43.61 44.33 44.83 45.10 45.42 45.84 46.08 45.89 46.03 45.61 46.28 46.28 46.00 46.03 46.41 46.22 45.64";
    /// The same StockCharts/Wilder sample at full (4 dp) precision; this is the data the
    /// published 70.53 / 66.32 / … values come from.
    const REF_4DP: &str = "44.3389 44.0902 44.1497 43.6124 44.3278 44.8264 45.0955 45.4245 45.8433 46.0826 45.8931 46.0328 45.6140 46.2820 46.2820 46.0028 46.0328 46.4116 46.2222 45.6439";

    fn check_reference(closes: &str, want: [&str; 6]) {
        let mut r = Rsi::new(14).unwrap();
        assert_eq!(r.warmup(), 15);
        let closes: Vec<Decimal> = closes
            .split_whitespace()
            .map(|s| Decimal::from_str_exact(s).unwrap())
            .collect();
        let out: Vec<Option<Decimal>> = closes.iter().map(|c| r.update(*c)).collect();
        assert!(out[..14].iter().all(Option::is_none));
        assert_eq!(out.len(), 20);
        for (got, want) in out[14..].iter().zip(want) {
            let got = got.unwrap();
            let want = Decimal::from_str(want).unwrap();
            assert!((got - want).abs() <= dec!(0.01), "got {got}, want {want}");
        }
        assert!(r.is_ready());
    }

    #[test]
    fn reference_rsi14() {
        check_reference(
            REF_4DP,
            ["70.53", "66.32", "66.55", "69.41", "66.36", "57.97"],
        );
    }

    #[test]
    fn reference_rsi14_rounded_closes() {
        // Hand-computed from the 2 dp closes: first avg gain 3.34/14, avg loss 1.40/14.
        check_reference(
            REF_2DP,
            ["70.46", "66.25", "66.48", "69.35", "66.29", "57.92"],
        );
    }

    #[test]
    fn rejects_small_period() {
        assert_eq!(
            Rsi::new(1).unwrap_err(),
            IndicatorError::InvalidPeriod { min: 2, got: 1 }
        );
    }

    #[test]
    fn all_up_is_100_and_flat_is_50() {
        let mut up = Rsi::new(3).unwrap();
        let mut flat = Rsi::new(3).unwrap();
        for i in 0..10 {
            up.update(Decimal::from(i));
            flat.update(dec!(7));
        }
        assert_eq!(up.value(), Some(dec!(100)));
        assert_eq!(flat.value(), Some(dec!(50)));
    }

    #[test]
    fn reset_clears_state() {
        let mut r = Rsi::new(2).unwrap();
        for i in 0..5 {
            r.update(Decimal::from(i));
        }
        assert!(r.is_ready());
        r.reset();
        assert!(!r.is_ready());
        assert_eq!(r.update(dec!(1)), None);
        assert_eq!(r.update(dec!(0)), None);
        assert_eq!(r.update(dec!(0)), Some(dec!(0)));
    }

    proptest! {
        #[test]
        fn bounded_0_100(closes in prop::collection::vec(1i64..10_000_000, 3..200), period in 2usize..20) {
            let mut r = Rsi::new(period).unwrap();
            for c in closes {
                if let Some(v) = r.update(Decimal::new(c, 2)) {
                    prop_assert!(v >= Decimal::ZERO && v <= Decimal::ONE_HUNDRED);
                }
            }
        }
    }
}
