//! Same input twice → byte-identical serialized reports.

use std::path::PathBuf;

use makerbook_backtest::{default_rules, read_month_zip, run_backtest, BacktestRequest};
use makerbook_domain::{FeeSchedule, Interval, RiskLimits, StrategyKind, Symbol};
use rust_decimal_macros::dec;

const JAN_2024: i64 = 1_704_067_200_000;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").expect("valid")
}

fn report_bytes(kind: StrategyKind, interval: Interval, params: &str) -> Vec<u8> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/BTCUSDT-1m-2024-01.zip");
    let candles = read_month_zip(&path, &btc()).expect("fixture");
    let req = BacktestRequest {
        run_id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
            .parse()
            .expect("uuid"),
        kind,
        symbol: btc(),
        interval,
        params_json: params.into(),
        risk_limits: RiskLimits {
            max_order_quote: dec!(200),
            max_position_quote: dec!(2000),
            max_daily_loss_quote: dec!(300),
            max_drawdown_pct: dec!(30),
            max_open_orders: 2,
        },
        start_ms: JAN_2024,
        end_ms: JAN_2024 + 3 * 86_400_000,
        initial_quote: dec!(5000),
        fees: FeeSchedule {
            maker_bps: dec!(7.5),
            taker_bps: dec!(10),
        },
        slippage_bps: dec!(3),
        rules: default_rules(btc()),
        guards: Default::default(),
    };
    let report = run_backtest(&req, &candles, &mut |_| {}, &|| false).expect("run");
    serde_json::to_vec(&report).expect("json")
}

#[test]
fn dca_is_byte_identical() {
    let p = r#"{"quote_amount":"50","every_n_candles":3,"max_buys":null,"limit_offset_bps":"5"}"#;
    let a = report_bytes(StrategyKind::Dca, Interval::H1, p);
    let b = report_bytes(StrategyKind::Dca, Interval::H1, p);
    assert_eq!(a, b);
    assert!(a.len() > 1000);
}

#[test]
fn ema_cross_rsi_is_byte_identical() {
    let p = r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#;
    let a = report_bytes(StrategyKind::EmaCrossRsi, Interval::M15, p);
    let b = report_bytes(StrategyKind::EmaCrossRsi, Interval::M15, p);
    assert_eq!(a, b);
}
