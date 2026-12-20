//! A strategy that buys at market on every candle must always fill at the *next* 1m open.

use std::path::PathBuf;

use makerbook_backtest::{
    default_rules, read_month_zip, run_backtest_with_strategy, BacktestRequest,
};
use makerbook_domain::{
    Candle, Decimal, FeeSchedule, Interval, Liquidity, RiskLimits, Side, Signal, SignalSize,
    StrategyId, StrategyKind, Symbol, Urgency,
};
use makerbook_strategy::{Strategy, StrategyContext};
use rust_decimal_macros::dec;

const JAN_2024: i64 = 1_704_067_200_000;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").expect("valid")
}

struct BuyEveryCandle {
    id: StrategyId,
    symbol: Symbol,
}

impl Strategy for BuyEveryCandle {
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
        Interval::M1
    }
    fn warmup_candles(&self) -> usize {
        0
    }
    fn on_candle(&mut self, candle: &Candle, _ctx: &StrategyContext<'_>) -> Vec<Signal> {
        vec![Signal {
            strategy_id: self.id,
            symbol: self.symbol.clone(),
            side: Side::Buy,
            size: SignalSize::BaseQty(dec!(0.001)),
            limit_price: None,
            urgency: Urgency::Urgent,
            reason: "buy every candle".into(),
            ts_ms: candle.close_time_ms,
        }]
    }
}

#[test]
fn market_fills_use_next_open_only() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/BTCUSDT-1m-2024-01.zip");
    let candles = read_month_zip(&path, &btc()).expect("fixture");
    let id: StrategyId = "11111111-2222-4333-8444-555555555555"
        .parse()
        .expect("uuid");
    let slip = dec!(3);
    let req = BacktestRequest {
        run_id: id,
        kind: StrategyKind::Dca,
        symbol: btc(),
        interval: Interval::M1,
        params_json: "{}".into(),
        risk_limits: RiskLimits {
            max_order_quote: dec!(1000),
            max_position_quote: dec!(10000000),
            max_daily_loss_quote: dec!(1000000),
            max_drawdown_pct: dec!(100),
            max_open_orders: 5,
        },
        start_ms: JAN_2024,
        end_ms: JAN_2024 + 3 * 86_400_000,
        initial_quote: dec!(1000000),
        fees: FeeSchedule {
            maker_bps: dec!(7.5),
            taker_bps: dec!(10),
        },
        slippage_bps: slip,
        rules: default_rules(btc()),
        guards: Default::default(),
    };
    let mut strat = BuyEveryCandle { id, symbol: btc() };
    let rep = run_backtest_with_strategy(&req, &mut strat, &candles, &mut |_| {}, &|| false)
        .expect("run");

    assert_eq!(rep.rejected_signals, 0);
    assert_eq!(rep.fills.len(), candles.len() - 1);
    let rules = default_rules(btc());
    for (k, f) in rep.fills.iter().enumerate() {
        let next = &candles[k + 1];
        let expected = rules.round_price(
            next.open * (Decimal::ONE + slip / dec!(10000)),
            Side::Sell, // ceil
        );
        assert_eq!(f.price, expected, "fill {k}");
        assert_eq!(f.ts_ms, next.open_time_ms);
        assert!(f.ts_ms > candles[k].close_time_ms);
        assert_eq!(f.liquidity, Liquidity::Taker);
    }
}
