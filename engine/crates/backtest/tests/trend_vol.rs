//! trend_vol through the backtest runner: a few hundred 1h candles (from synthetic 1m data)
//! with an uptrend, a crash and a recovery. Checks rebalancing, fee assets (buy fee in base,
//! sell fee in quote), accounting and determinism.

use makerbook_backtest::{default_rules, run_backtest, BacktestReport, BacktestRequest};
use makerbook_domain::{
    Candle, Decimal, FeeSchedule, Interval, Position, RiskLimits, Side, StrategyKind, Symbol,
};
use rust_decimal_macros::dec;

const T0: i64 = 1_704_067_200_000; // 2024-01-01 UTC
const HOURS: i64 = 400;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

/// Hourly drift: +0.4% for 150 h, −1% for 80 h, then +0.3%; a deterministic ±0.6% wiggle on
/// alternate hours gives fractional vol scaling. Each hour = 60 flat 1m candles at its close.
fn candles() -> Vec<Candle> {
    let mut out = Vec::new();
    let mut price = dec!(40000);
    let m = Interval::M1.duration_ms();
    for h in 0..HOURS {
        let drift = if h < 150 {
            dec!(1.004)
        } else if h < 230 {
            dec!(0.99)
        } else {
            dec!(1.003)
        };
        let wiggle = if h % 2 == 0 { dec!(1.006) } else { dec!(0.994) };
        let open = price;
        price = (price * drift * wiggle).round_dp(2);
        for k in 0..60 {
            let t = T0 + (h * 60 + k) * m;
            let p = if k == 0 { open } else { price };
            out.push(Candle {
                symbol: btc(),
                interval: Interval::M1,
                open_time_ms: t,
                close_time_ms: t + m - 1,
                open: p,
                high: p.max(price),
                low: p.min(price),
                close: price,
                volume: Decimal::ONE,
                quote_volume: price,
                trades: 1,
                closed: true,
            });
        }
    }
    out
}

fn run() -> BacktestReport {
    let req = BacktestRequest {
        run_id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".parse().unwrap(),
        kind: StrategyKind::TrendVol,
        symbol: btc(),
        interval: Interval::H1,
        params_json: r#"{"sma_period":20,"target_vol":"0.4","vol_lookback":10,"band":"0.1"}"#
            .into(),
        risk_limits: RiskLimits {
            max_order_quote: dec!(100000),
            max_position_quote: dec!(100000),
            max_daily_loss_quote: dec!(100000),
            max_drawdown_pct: dec!(100),
            max_open_orders: 2,
        },
        start_ms: T0,
        end_ms: T0 + HOURS * 3_600_000,
        initial_quote: dec!(10000),
        fees: FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(10),
        },
        slippage_bps: dec!(5),
        rules: default_rules(btc()),
        guards: Default::default(),
    };
    run_backtest(&req, &candles(), &mut |_| {}, &|| false).expect("run")
}

#[test]
fn trend_vol_backtest_rebalances_and_accounts_fees() {
    let rep = run();
    assert_eq!(rep.equity.len(), HOURS as usize);
    let buys = rep.fills.iter().filter(|f| f.side == Side::Buy).count();
    let sells = rep.fills.iter().filter(|f| f.side == Side::Sell).count();
    assert!(buys >= 2 && sells >= 2, "buys {buys} sells {sells}");
    // Market orders only: taker fills.
    assert!(rep
        .fills
        .iter()
        .all(|f| f.liquidity == makerbook_domain::Liquidity::Taker));
    // Buy fee in base, sell fee in quote (live Binance spot without BNB).
    for f in &rep.fills {
        match f.side {
            Side::Buy => {
                assert_eq!(f.fee_asset, "BTC");
                assert_eq!(f.fee, f.qty * dec!(10) / dec!(10000));
            }
            Side::Sell => {
                assert_eq!(f.fee_asset, "USDT");
                assert_eq!(f.fee, f.price * f.qty * dec!(10) / dec!(10000));
            }
        }
    }
    // The crash (h 150..230) takes the strategy out: some sell closes in that window.
    let crash = T0 + 150 * 3_600_000..T0 + 230 * 3_600_000;
    assert!(rep
        .fills
        .iter()
        .any(|f| f.side == Side::Sell && crash.contains(&f.ts_ms)));

    // Quote and position follow the fills exactly.
    let mut pos = Position::flat(
        "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".parse().unwrap(),
        btc(),
        T0,
    );
    let mut quote = dec!(10000);
    for f in &rep.fills {
        pos.apply_fill(f).unwrap();
        match f.side {
            Side::Buy => quote -= f.price * f.qty,
            Side::Sell => quote += f.price * f.qty - f.fee,
        }
    }
    assert!(quote >= Decimal::ZERO);
    let last = candles().last().unwrap().close;
    assert_eq!(rep.equity.last().unwrap().equity, quote + pos.qty * last);
    // Fees in quote: base fees valued at the fill price.
    let fees: Decimal = rep
        .fills
        .iter()
        .map(|f| {
            if f.side == Side::Buy {
                f.fee * f.price
            } else {
                f.fee
            }
        })
        .sum();
    assert_eq!(
        rep.metrics.fees_paid,
        fees.round_dp_with_strategy(8, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
    );
}

#[test]
fn trend_vol_backtest_is_byte_identical() {
    let a = serde_json::to_vec(&run()).unwrap();
    let b = serde_json::to_vec(&run()).unwrap();
    assert_eq!(a, b);
}
