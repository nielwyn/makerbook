//! ML feature vector of a candle window. Pure and deterministic; compiled without `ort`.
//!
//! Floats here are ML inputs (allowed by 01 §2), never money. `ml/train.py` builds the
//! identical vector; keep both in sync.
//!
//! For `n` candles (oldest first, `n >= MIN_WINDOW`), in this exact order (`n + 3` values):
//! 1. `n - 1` log returns `ln(close[i] / close[i-1])`, oldest first;
//! 2. RSI(14) / 100 — Wilder: seed = mean of the first 14 gains/losses, then
//!    `avg = (avg * 13 + x) / 14`; avg loss 0 → 100 (50 if avg gain is 0 too);
//! 3. EMA(9) / EMA(21) − 1 — EMA seeded with the first close, `alpha = 2 / (p + 1)`;
//! 4. ATR(14) / last close — true range `max(h − l, |h − prev c|, |l − prev c|)` for candles
//!    2..n, Wilder-smoothed like RSI;
//! 5. last volume / mean volume of the window (0 if the mean is 0).
//!
//! All arithmetic is f64; values are cast to f32 at the end.

use makerbook_domain::{Candle, Decimal};
use rust_decimal::prelude::ToPrimitive;

/// Smallest window `features` accepts (RSI/ATR need 14 changes; MlParams.window >= 20).
pub const MIN_WINDOW: usize = 20;
/// RSI and ATR period.
const PERIOD: usize = 14;

/// Number of features produced for a window of `window` candles.
pub fn feature_count(window: usize) -> usize {
    window.saturating_sub(1) + 4
}

fn f(d: Decimal) -> Option<f64> {
    d.to_f64().filter(|x| x.is_finite())
}

/// Wilder smoothing: seed with the mean of the first `PERIOD` values, then
/// `avg = (avg * (PERIOD - 1) + x) / PERIOD`. None if fewer than `PERIOD` values.
fn wilder(xs: &[f64]) -> Option<f64> {
    let seed = xs.get(..PERIOD)?;
    let p = PERIOD as f64;
    let mut avg = seed.iter().sum::<f64>() / p;
    for x in xs.get(PERIOD..).unwrap_or_default() {
        avg = (avg * (p - 1.0) + x) / p;
    }
    Some(avg)
}

fn ema(closes: &[f64], period: usize) -> Option<f64> {
    let (first, rest) = closes.split_first()?;
    let alpha = 2.0 / (period as f64 + 1.0);
    Some(
        rest.iter()
            .fold(*first, |e, x| alpha * x + (1.0 - alpha) * e),
    )
}

/// The feature vector of `candles` (the whole slice is the window, oldest first).
/// None if there are fewer than [`MIN_WINDOW`] candles, a close is not positive, or a value
/// is not finite.
pub fn features(candles: &[Candle]) -> Option<Vec<f32>> {
    if candles.len() < MIN_WINDOW {
        return None;
    }
    let mut close = Vec::with_capacity(candles.len());
    let mut high = Vec::with_capacity(candles.len());
    let mut low = Vec::with_capacity(candles.len());
    let mut volume = Vec::with_capacity(candles.len());
    for c in candles {
        let cl = f(c.close)?;
        if cl <= 0.0 {
            return None;
        }
        close.push(cl);
        high.push(f(c.high)?);
        low.push(f(c.low)?);
        volume.push(f(c.volume)?);
    }
    let mut out: Vec<f64> = Vec::with_capacity(feature_count(candles.len()));
    let mut gains = Vec::with_capacity(close.len());
    let mut losses = Vec::with_capacity(close.len());
    let mut tr = Vec::with_capacity(close.len());
    for i in 1..close.len() {
        let (prev, cur) = (*close.get(i - 1)?, *close.get(i)?);
        out.push((cur / prev).ln());
        let d = cur - prev;
        gains.push(d.max(0.0));
        losses.push((-d).max(0.0));
        let (h, l) = (*high.get(i)?, *low.get(i)?);
        tr.push((h - l).max((h - prev).abs()).max((l - prev).abs()));
    }
    let (g, l) = (wilder(&gains)?, wilder(&losses)?);
    let rsi = if l == 0.0 {
        if g == 0.0 {
            50.0
        } else {
            100.0
        }
    } else {
        100.0 - 100.0 / (1.0 + g / l)
    };
    out.push(rsi / 100.0);
    out.push(ema(&close, 9)? / ema(&close, 21)? - 1.0);
    let last_close = *close.last()?;
    out.push(wilder(&tr)? / last_close);
    let mean_vol = volume.iter().sum::<f64>() / volume.len() as f64;
    let last_vol = *volume.last()?;
    out.push(if mean_vol == 0.0 {
        0.0
    } else {
        last_vol / mean_vol
    });
    if out.iter().any(|x| !x.is_finite()) {
        return None;
    }
    Some(out.into_iter().map(|x| x as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::candle;
    use rust_decimal_macros::dec;

    fn window(n: i64, last_close: Decimal, last_volume: Decimal) -> Vec<Candle> {
        let mut v: Vec<Candle> = (0..n - 1).map(|i| candle(i, dec!(100))).collect();
        let mut last = candle(n - 1, last_close);
        last.volume = last_volume;
        v.push(last);
        v
    }

    fn close(a: f32, b: f64) -> bool {
        (f64::from(a) - b).abs() < 1e-6
    }

    #[test]
    fn too_few_candles_is_none() {
        assert_eq!(features(&[]), None);
        assert_eq!(features(&window(19, dec!(100), dec!(1))), None);
        assert!(features(&window(20, dec!(100), dec!(1))).is_some());
    }

    #[test]
    fn flat_window() {
        let x = features(&window(20, dec!(100), dec!(1))).unwrap();
        assert_eq!(x.len(), feature_count(20));
        assert_eq!(x.len(), 23);
        assert!(x[..19].iter().all(|r| *r == 0.0));
        assert_eq!(x[19], 0.5); // no gains, no losses
        assert_eq!(x[20], 0.0);
        assert_eq!(x[21], 0.0);
        assert_eq!(x[22], 1.0);
    }

    /// 19 closes of 100 (h = l = c, volume 1), then close 110 with volume 2.
    #[test]
    fn hand_computed_jump() {
        let x = features(&window(20, dec!(110), dec!(2))).unwrap();
        assert!(x[..18].iter().all(|r| *r == 0.0));
        assert!(close(x[18], 1.1f64.ln()), "{}", x[18]);
        // Wilder seed 0 over the first 14 changes, then 4 zeros and +10: (0*13 + 10)/14 > 0,
        // avg loss 0 → RSI 100.
        assert_eq!(x[19], 1.0);
        // EMA9 = 0.2*110 + 0.8*100 = 102; EMA21 = 100 + 10/11; 102 / (1110/11) - 1.
        assert!(close(x[20], 1122.0 / 1110.0 - 1.0), "{}", x[20]);
        // Last TR = 10, others 0 → ATR = 10/14; / 110.
        assert!(close(x[21], 10.0 / 14.0 / 110.0), "{}", x[21]);
        // Mean volume (19 + 2)/20 = 1.05 → 2 / 1.05.
        assert!(close(x[22], 2.0 / 1.05), "{}", x[22]);
    }

    #[test]
    fn longer_window_and_determinism() {
        let v: Vec<Candle> = (0..40)
            .map(|i| {
                let mut c = candle(i, Decimal::from(100 + (i * 7) % 13));
                c.high = c.close + dec!(1.5);
                c.low = c.close - dec!(2);
                c.volume = Decimal::from(1 + i % 5);
                c
            })
            .collect();
        let a = features(&v).unwrap();
        let b = features(&v).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), feature_count(40));
        assert!(a.iter().all(|x| x.is_finite()));
        assert!((0.0..=1.0).contains(&a[39]));
    }

    #[test]
    fn non_positive_close_is_none() {
        assert_eq!(features(&window(20, dec!(0), dec!(1))), None);
    }
}
