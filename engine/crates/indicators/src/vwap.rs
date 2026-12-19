//! Volume-weighted average price, reset every UTC day.

use makerbook_domain::{Candle, Interval, TsMs};
use rust_decimal::Decimal;

use crate::{round18, Indicator};

/// VWAP: tp = (h+l+c)/3; Σ(tp·vol)/Σvol. Resets when `open_time_ms` enters a new UTC day.
/// `None` while Σvol = 0.
#[derive(Debug, Clone, Default)]
pub struct Vwap {
    day_start: Option<TsMs>,
    sum_pv: Decimal,
    sum_vol: Decimal,
    value: Option<Decimal>,
}

impl Vwap {
    /// New, empty VWAP.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a candle's open time, high, low, close and base volume.
    pub fn update_candle(&mut self, c: &Candle) -> Option<Decimal> {
        self.update((c.open_time_ms, c.high, c.low, c.close, c.volume))
    }
}

type VwapInput = (TsMs, Decimal, Decimal, Decimal, Decimal);

impl Indicator for Vwap {
    type Input = VwapInput;

    fn update(&mut self, (t, h, l, c, vol): VwapInput) -> Option<Decimal> {
        let day = Interval::D1.align(t);
        let (pv0, vol0) = if self.day_start == Some(day) {
            (self.sum_pv, self.sum_vol)
        } else {
            (Decimal::ZERO, Decimal::ZERO)
        };
        let step = || -> Option<(Decimal, Decimal, Option<Decimal>)> {
            let tp = h
                .checked_add(l)?
                .checked_add(c)?
                .checked_div(Decimal::from(3))?;
            let pv = round18(pv0.checked_add(tp.checked_mul(vol)?)?);
            let sv = round18(vol0.checked_add(vol)?);
            let value = if sv.is_zero() {
                None
            } else {
                Some(round18(pv.checked_div(sv)?))
            };
            Some((pv, sv, value))
        };
        let (pv, sv, value) = step()?;
        self.day_start = Some(day);
        self.sum_pv = pv;
        self.sum_vol = sv;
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
        1
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::Symbol;
    use rust_decimal_macros::dec;

    const DAY: i64 = 86_400_000;

    #[test]
    fn hand_computed() {
        let mut v = Vwap::new();
        assert_eq!(v.warmup(), 1);
        // tp = 10, vol 2 → 10
        assert_eq!(
            v.update((0, dec!(11), dec!(9), dec!(10), dec!(2))),
            Some(dec!(10))
        );
        // tp = 13, vol 1 → (20 + 13) / 3 = 11
        assert_eq!(
            v.update((3_600_000, dec!(14), dec!(12), dec!(13), dec!(1))),
            Some(dec!(11))
        );
        assert!(v.is_ready());
    }

    #[test]
    fn resets_on_new_utc_day() {
        let mut v = Vwap::new();
        v.update((DAY - 3_600_000, dec!(11), dec!(9), dec!(10), dec!(5)));
        assert_eq!(
            v.update((DAY, dec!(21), dec!(19), dec!(20), dec!(1))),
            Some(dec!(20))
        );
    }

    #[test]
    fn zero_volume_is_none() {
        let mut v = Vwap::new();
        assert_eq!(v.update((0, dec!(11), dec!(9), dec!(10), dec!(0))), None);
        assert!(!v.is_ready());
        // new day with zero volume after a valued day → None
        v.update((1, dec!(11), dec!(9), dec!(10), dec!(1)));
        assert!(v.is_ready());
        assert_eq!(v.update((DAY, dec!(11), dec!(9), dec!(10), dec!(0))), None);
        assert_eq!(v.value(), None);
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
            close: dec!(12),
            volume: dec!(4),
            quote_volume: dec!(44),
            trades: 1,
            closed: true,
        };
        let mut v = Vwap::default();
        assert_eq!(v.update_candle(&c), Some(dec!(11)));
        v.reset();
        assert_eq!(v.value(), None);
    }
}
