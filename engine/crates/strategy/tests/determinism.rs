//! Same input twice → identical signals and identical serialized bytes.

use makerbook_domain::{
    Candle, Decimal, Interval, Position, Side, Signal, StrategyId, StrategyKind, Symbol,
};
use makerbook_strategy::{build_strategy, StrategyContext};

fn candles() -> Vec<Candle> {
    let symbol = Symbol::parse("BTCUSDT").unwrap();
    let d = Interval::H1.duration_ms();
    (0..2000i64)
        .map(|i| {
            // Triangle wave (period 120) plus a deterministic wiggle, in cents.
            let tri = (i % 120 - 60).abs() * 3_000;
            let wiggle = (i * 7919) % 2_001 - 1_000;
            let close = Decimal::new(3_000_000 + tri + wiggle, 2);
            Candle {
                symbol: symbol.clone(),
                interval: Interval::H1,
                open_time_ms: 1_700_000_000_000 - 1_700_000_000_000 % d + i * d,
                close_time_ms: 1_700_000_000_000 - 1_700_000_000_000 % d + i * d + d - 1,
                open: close,
                high: close + Decimal::new(500, 2),
                low: close - Decimal::new(500, 2),
                close,
                volume: Decimal::new(i % 17 + 1, 1),
                quote_volume: close,
                trades: 10,
                closed: true,
            }
        })
        .collect()
}

fn run(kind: StrategyKind, params: &str) -> Vec<Signal> {
    let id: StrategyId = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
    let symbol = Symbol::parse("BTCUSDT").unwrap();
    let mut s = build_strategy(id, kind, symbol.clone(), Interval::H1, params).unwrap();
    let mut pos = Position::flat(id, symbol.clone(), 0);
    let mut out = Vec::new();
    for c in candles() {
        let ctx = StrategyContext {
            position: &pos,
            quote_balance: Decimal::from(1_000_000),
            top_of_book: None,
            open_orders: 0,
        };
        let sigs = s.on_candle(&c, &ctx);
        for sig in &sigs {
            // Simulated instant fill for the position the next candle sees.
            match sig.side {
                Side::Buy => {
                    pos.qty += Decimal::new(1, 2);
                    pos.avg_entry_price = c.close;
                }
                Side::Sell => pos = Position::flat(id, symbol.clone(), c.close_time_ms),
            }
        }
        out.extend(sigs);
    }
    out
}

fn check(kind: StrategyKind, params: &str) {
    let a = run(kind, params);
    let b = run(kind, params);
    assert!(!a.is_empty(), "{kind}: expected some signals");
    assert_eq!(a, b);
    assert_eq!(
        serde_json::to_vec(&a).unwrap(),
        serde_json::to_vec(&b).unwrap()
    );
}

#[test]
fn dca_deterministic() {
    check(
        StrategyKind::Dca,
        r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}"#,
    );
}

#[test]
fn ema_cross_rsi_deterministic() {
    let params = r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#;
    check(StrategyKind::EmaCrossRsi, params);
    let sigs = run(StrategyKind::EmaCrossRsi, params);
    assert!(sigs.iter().any(|s| s.side == Side::Buy));
    assert!(sigs.iter().any(|s| s.side == Side::Sell));
}
