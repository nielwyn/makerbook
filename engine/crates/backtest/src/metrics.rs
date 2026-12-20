//! Backtest metrics (C2 `BacktestMetrics`; formulas defined by step 05). Every decimal
//! metric is rounded to 8 dp, half away from zero.

use makerbook_domain::{BacktestMetrics, Candle, Decimal, EquityPoint, Fill, Interval};
use rust_decimal::{MathematicalOps, RoundingStrategy};

const MS_PER_YEAR: i64 = 365 * 86_400_000;

fn r8(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(8, RoundingStrategy::MidpointAwayFromZero)
}

/// (a / b − 1) · 100, or 0 when b is 0.
fn pct_change(a: Decimal, b: Decimal) -> Decimal {
    if b.is_zero() {
        return Decimal::ZERO;
    }
    a.checked_div(b)
        .and_then(|q| (q - Decimal::ONE).checked_mul(Decimal::ONE_HUNDRED))
        .unwrap_or(Decimal::ZERO)
}

/// part / whole · 100, or 0 when whole is 0.
fn share_pct(part: u64, whole: u64) -> Decimal {
    if whole == 0 {
        return Decimal::ZERO;
    }
    Decimal::from(part) * Decimal::ONE_HUNDRED / Decimal::from(whole)
}

fn max_drawdown_pct(equity: &[EquityPoint]) -> Decimal {
    let mut peak: Option<Decimal> = None;
    let mut max_dd = Decimal::ZERO;
    for p in equity {
        let pk = peak.map_or(p.equity, |pk| pk.max(p.equity));
        peak = Some(pk);
        if pk > Decimal::ZERO {
            let dd = (pk - p.equity) / pk * Decimal::ONE_HUNDRED;
            max_dd = max_dd.max(dd);
        }
    }
    max_dd
}

/// mean(r) / sample_std(r) · sqrt(periods_per_year); 0 if fewer than 2 returns or std = 0.
fn sharpe(equity: &[EquityPoint], interval: Interval) -> Decimal {
    let returns: Vec<Decimal> = equity
        .windows(2)
        .filter_map(|w| {
            if w[0].equity.is_zero() {
                None
            } else {
                w[1].equity
                    .checked_div(w[0].equity)
                    .map(|q| q - Decimal::ONE)
            }
        })
        .collect();
    if returns.len() < 2 {
        return Decimal::ZERO;
    }
    let n = Decimal::from(returns.len());
    let mean = returns.iter().copied().sum::<Decimal>() / n;
    let var = returns
        .iter()
        .map(|r| (*r - mean) * (*r - mean))
        .sum::<Decimal>()
        / (n - Decimal::ONE);
    let Some(std) = var.sqrt() else {
        return Decimal::ZERO;
    };
    if std.is_zero() {
        return Decimal::ZERO;
    }
    let periods = Decimal::from(MS_PER_YEAR) / Decimal::from(interval.duration_ms());
    let Some(annual) = periods.sqrt() else {
        return Decimal::ZERO;
    };
    mean.checked_div(std)
        .and_then(|s| s.checked_mul(annual))
        .unwrap_or(Decimal::ZERO)
}

/// Computes the C2 metrics of a finished run. `target_candles` are the closed candles of the
/// strategy interval (one per equity point), `sell_pnl_deltas` the realized-P&L change of
/// each sell fill, `exposed_candles` the number of target candles closing with a position.
pub fn compute_metrics(
    initial_quote: Decimal,
    equity: &[EquityPoint],
    target_candles: &[Candle],
    fills: &[Fill],
    sell_pnl_deltas: &[Decimal],
    exposed_candles: u32,
    interval: Interval,
) -> BacktestMetrics {
    let final_equity = equity.last().map_or(initial_quote, |p| p.equity);
    let buy_hold = match (target_candles.first(), target_candles.last()) {
        (Some(first), Some(last)) => pct_change(last.close, first.open),
        _ => Decimal::ZERO,
    };
    let wins = sell_pnl_deltas
        .iter()
        .filter(|d| **d > Decimal::ZERO)
        .count();
    BacktestMetrics {
        initial_equity: r8(initial_quote),
        final_equity: r8(final_equity),
        total_return_pct: r8(pct_change(final_equity, initial_quote)),
        buy_hold_return_pct: r8(buy_hold),
        max_drawdown_pct: r8(max_drawdown_pct(equity)),
        sharpe_ratio: r8(sharpe(equity, interval)),
        num_trades: u32::try_from(fills.len()).unwrap_or(u32::MAX),
        win_rate_pct: r8(share_pct(wins as u64, sell_pnl_deltas.len() as u64)),
        // Valued in quote: a base-asset fee at its fill price.
        fees_paid: r8(fills
            .iter()
            .map(|f| {
                if f.fee_asset == f.symbol.base() {
                    f.fee * f.price
                } else {
                    f.fee
                }
            })
            .sum()),
        exposure_pct: r8(share_pct(
            u64::from(exposed_candles),
            target_candles.len() as u64,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{ClientOrderId, Liquidity, Mode, Side, Symbol};
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").expect("valid")
    }

    fn curve(v: &[Decimal]) -> Vec<EquityPoint> {
        v.iter()
            .enumerate()
            .map(|(i, e)| EquityPoint {
                ts_ms: i as i64,
                equity: *e,
            })
            .collect()
    }

    fn candle(open: Decimal, close: Decimal) -> Candle {
        Candle {
            symbol: btc(),
            interval: Interval::D1,
            open_time_ms: 0,
            close_time_ms: 86_399_999,
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: dec!(1),
            quote_volume: dec!(1),
            trades: 1,
            closed: true,
        }
    }

    fn fill(fee: Decimal) -> Fill {
        Fill {
            fill_id: "1".into(),
            client_order_id: ClientOrderId::parse("x").expect("id"),
            strategy_id: None,
            symbol: btc(),
            side: Side::Buy,
            price: dec!(1),
            qty: dec!(1),
            fee,
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Backtest,
            ts_ms: 0,
        }
    }

    #[test]
    fn four_point_curve() {
        let eq = curve(&[dec!(100), dec!(110), dec!(99), dec!(108.9)]);
        let candles = vec![
            candle(dec!(50), dec!(55)),
            candle(dec!(55), dec!(50)),
            candle(dec!(50), dec!(52)),
            candle(dec!(52), dec!(60)),
        ];
        let fills = vec![fill(dec!(0.1)), fill(dec!(0.25)), fill(dec!(0.05))];
        let m = compute_metrics(
            dec!(100),
            &eq,
            &candles,
            &fills,
            &[dec!(1), dec!(-2), dec!(0), dec!(3)],
            3,
            Interval::D1,
        );
        assert_eq!(m.initial_equity, dec!(100));
        assert_eq!(m.final_equity, dec!(108.9));
        assert_eq!(m.total_return_pct, dec!(8.9));
        assert_eq!(m.buy_hold_return_pct, dec!(20)); // 60 / 50 - 1
        assert_eq!(m.max_drawdown_pct, dec!(10)); // (110 - 99) / 110
        assert_eq!(m.num_trades, 3);
        assert_eq!(m.win_rate_pct, dec!(50));
        assert_eq!(m.fees_paid, dec!(0.4));
        assert_eq!(m.exposure_pct, dec!(75));
        // r = [0.1, -0.1, 0.1]: mean 1/30, sample std sqrt(1/75)
        // sharpe = sqrt(75)/30 · sqrt(365) = sqrt(27375)/30 = 5.515130...
        assert!(
            (m.sharpe_ratio - dec!(5.51513070)).abs() <= dec!(0.00000002),
            "{}",
            m.sharpe_ratio
        );
    }

    #[test]
    fn rounding_to_8dp() {
        let eq = curve(&[dec!(3), dec!(4)]);
        let m = compute_metrics(dec!(3), &eq, &[], &[], &[], 0, Interval::H1);
        assert_eq!(m.total_return_pct, dec!(33.33333333));
        assert_eq!(m.sharpe_ratio, dec!(0)); // a single return
    }

    #[test]
    fn zero_std_and_empty() {
        let eq = curve(&[dec!(100), dec!(100), dec!(100)]);
        let m = compute_metrics(dec!(100), &eq, &[], &[], &[], 0, Interval::H1);
        assert_eq!(m.sharpe_ratio, dec!(0));
        assert_eq!(m.max_drawdown_pct, dec!(0));

        let m = compute_metrics(dec!(250), &[], &[], &[], &[], 0, Interval::H1);
        assert_eq!(m.final_equity, dec!(250));
        assert_eq!(m.total_return_pct, dec!(0));
        assert_eq!(m.buy_hold_return_pct, dec!(0));
        assert_eq!(m.win_rate_pct, dec!(0));
        assert_eq!(m.exposure_pct, dec!(0));
        assert_eq!(m.num_trades, 0);
    }

    #[test]
    fn periods_per_year() {
        // Same curve, 1h vs 1d: ratio sqrt(24).
        let eq = curve(&[dec!(100), dec!(110), dec!(99), dec!(108.9)]);
        let d = compute_metrics(dec!(100), &eq, &[], &[], &[], 0, Interval::D1).sharpe_ratio;
        let h = compute_metrics(dec!(100), &eq, &[], &[], &[], 0, Interval::H1).sharpe_ratio;
        assert!((h / d - dec!(4.89897949)).abs() < dec!(0.000001));
    }
}
