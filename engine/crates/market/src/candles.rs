//! Aggregates closed 1m candles into closed candles of a larger interval.

use makerbook_domain::{Candle, Interval, Symbol, TsMs};

/// Closed 1m candles in → closed candles of `target` out. `Interval::M1` passes through.
#[derive(Debug, Clone)]
pub struct CandleAggregator {
    symbol: Symbol,
    target: Interval,
    last_open_ms: Option<TsMs>,
    current: Option<Candle>,
}

impl CandleAggregator {
    /// Aggregator for `symbol` producing `target` candles.
    pub fn new(symbol: Symbol, target: Interval) -> Self {
        Self {
            symbol,
            target,
            last_open_ms: None,
            current: None,
        }
    }

    /// Ignores unclosed/out-of-order. Emits on the window's last 1m, or when a later window's 1m arrives (gap → partial).
    ///
    /// Also ignores candles of another symbol or interval. The emitted candle has
    /// `open_time_ms` aligned to `target`, `close_time_ms = open + duration - 1`, and `closed`.
    pub fn push(&mut self, one_minute: &Candle) -> Option<Candle> {
        let c = one_minute;
        if !c.closed || c.interval != Interval::M1 || c.symbol != self.symbol {
            return None;
        }
        if self.last_open_ms.is_some_and(|last| c.open_time_ms <= last) {
            return None;
        }
        self.last_open_ms = Some(c.open_time_ms);
        if self.target == Interval::M1 {
            return Some(c.clone());
        }

        let window = self.target.align(c.open_time_ms);
        let duration = self.target.duration_ms();
        // A 1m from a later window closes the current (partial) one.
        let mut emitted = None;
        if self
            .current
            .as_ref()
            .is_some_and(|cur| cur.open_time_ms != window)
        {
            emitted = self.current.take();
        }
        match &mut self.current {
            Some(cur) => {
                cur.high = cur.high.max(c.high);
                cur.low = cur.low.min(c.low);
                cur.close = c.close;
                cur.volume += c.volume;
                cur.quote_volume += c.quote_volume;
                cur.trades += c.trades;
            }
            None => {
                self.current = Some(Candle {
                    symbol: self.symbol.clone(),
                    interval: self.target,
                    open_time_ms: window,
                    close_time_ms: window + duration - 1,
                    open: c.open,
                    high: c.high,
                    low: c.low,
                    close: c.close,
                    volume: c.volume,
                    quote_volume: c.quote_volume,
                    trades: c.trades,
                    closed: true,
                });
            }
        }
        let window_done = c.open_time_ms + Interval::M1.duration_ms() >= window + duration;
        if window_done {
            // Only one can be pending: a window cannot both start and finish on one 1m here.
            return emitted.or_else(|| self.current.take());
        }
        emitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::Decimal;
    use rust_decimal_macros::dec;

    const MIN: i64 = 60_000;
    // 2023-11-14T22:10:00Z, aligned to 5m.
    const T0: i64 = 1_699_999_800_000;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    fn m1(open_ms: i64, o: Decimal, h: Decimal, l: Decimal, c: Decimal) -> Candle {
        Candle {
            symbol: btc(),
            interval: Interval::M1,
            open_time_ms: open_ms,
            close_time_ms: open_ms + MIN - 1,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: dec!(1.5),
            quote_volume: dec!(100.25),
            trades: 3,
            closed: true,
        }
    }

    #[test]
    fn five_minute_from_five_one_minute() {
        assert_eq!(Interval::M5.align(T0), T0);
        let mut a = CandleAggregator::new(btc(), Interval::M5);
        let ins = [
            m1(T0, dec!(10), dec!(12), dec!(9), dec!(11)),
            m1(T0 + MIN, dec!(11), dec!(15), dec!(10), dec!(14)),
            m1(T0 + 2 * MIN, dec!(14), dec!(14), dec!(7), dec!(8)),
            m1(T0 + 3 * MIN, dec!(8), dec!(9), dec!(8), dec!(9)),
        ];
        for c in &ins {
            assert_eq!(a.push(c), None);
        }
        let out = a
            .push(&m1(T0 + 4 * MIN, dec!(9), dec!(10), dec!(8.5), dec!(9.5)))
            .unwrap();
        assert_eq!(out.interval, Interval::M5);
        assert_eq!(out.open_time_ms, T0);
        assert_eq!(out.close_time_ms, T0 + 5 * MIN - 1);
        assert_eq!(out.open, dec!(10));
        assert_eq!(out.high, dec!(15));
        assert_eq!(out.low, dec!(7));
        assert_eq!(out.close, dec!(9.5));
        assert_eq!(out.volume, dec!(7.5));
        assert_eq!(out.quote_volume, dec!(501.25));
        assert_eq!(out.trades, 15);
        assert!(out.closed);
    }

    #[test]
    fn open_is_aligned_when_starting_mid_window() {
        let mut a = CandleAggregator::new(btc(), Interval::M5);
        assert_eq!(
            a.push(&m1(T0 + 2 * MIN, dec!(1), dec!(1), dec!(1), dec!(1))),
            None
        );
        assert_eq!(
            a.push(&m1(T0 + 3 * MIN, dec!(1), dec!(1), dec!(1), dec!(1))),
            None
        );
        let out = a
            .push(&m1(T0 + 4 * MIN, dec!(1), dec!(2), dec!(1), dec!(2)))
            .unwrap();
        assert_eq!(out.open_time_ms, T0);
        assert_eq!(out.trades, 9);
    }

    #[test]
    fn gap_emits_partial() {
        let mut a = CandleAggregator::new(btc(), Interval::M5);
        a.push(&m1(T0, dec!(1), dec!(2), dec!(1), dec!(2)));
        a.push(&m1(T0 + MIN, dec!(2), dec!(3), dec!(2), dec!(3)));
        // Next 1m is in the following window.
        let out = a
            .push(&m1(T0 + 6 * MIN, dec!(5), dec!(5), dec!(5), dec!(5)))
            .unwrap();
        assert_eq!(out.open_time_ms, T0);
        assert_eq!(out.close, dec!(3));
        assert_eq!(out.trades, 6);
        // The new window keeps aggregating.
        for i in 7..9 {
            assert_eq!(
                a.push(&m1(T0 + i * MIN, dec!(5), dec!(5), dec!(5), dec!(5))),
                None
            );
        }
        let out = a
            .push(&m1(T0 + 9 * MIN, dec!(5), dec!(6), dec!(4), dec!(6)))
            .unwrap();
        assert_eq!(out.open_time_ms, T0 + 5 * MIN);
        assert_eq!(out.open, dec!(5));
        assert_eq!(out.trades, 12);
    }

    #[test]
    fn m1_passthrough_and_ignored_inputs() {
        let mut a = CandleAggregator::new(btc(), Interval::M1);
        let c = m1(T0, dec!(1), dec!(2), dec!(1), dec!(2));
        assert_eq!(a.push(&c), Some(c.clone()));
        assert_eq!(a.push(&c), None, "duplicate ignored");
        let mut unclosed = m1(T0 + MIN, dec!(1), dec!(2), dec!(1), dec!(2));
        unclosed.closed = false;
        assert_eq!(a.push(&unclosed), None);
        let mut other = m1(T0 + MIN, dec!(1), dec!(2), dec!(1), dec!(2));
        other.symbol = Symbol::parse("ETHUSDT").unwrap();
        assert_eq!(a.push(&other), None);
        let mut h1 = m1(T0 + MIN, dec!(1), dec!(2), dec!(1), dec!(2));
        h1.interval = Interval::H1;
        assert_eq!(a.push(&h1), None);

        let mut a = CandleAggregator::new(btc(), Interval::M5);
        let mut u = m1(T0 + 4 * MIN, dec!(1), dec!(1), dec!(1), dec!(1));
        u.closed = false;
        assert_eq!(a.push(&u), None);
        a.push(&m1(T0 + 3 * MIN, dec!(1), dec!(1), dec!(1), dec!(1)));
        assert_eq!(
            a.push(&m1(T0 + 2 * MIN, dec!(9), dec!(9), dec!(9), dec!(9))),
            None,
            "out of order ignored"
        );
        let out = a
            .push(&m1(T0 + 4 * MIN, dec!(1), dec!(1), dec!(1), dec!(1)))
            .unwrap();
        assert_eq!(out.high, dec!(1));
    }
}
