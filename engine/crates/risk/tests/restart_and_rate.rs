//! Regression tests for review items 8 and 12 (docs/review/2026-12-20-verify-ops.md).
use makerbook_domain::{
    BookLevel, ClientOrderId, FeeSchedule, Mode, Position, RiskLimits, Side, Signal, SignalSize,
    StrategyId, Symbol, SymbolRules, TopOfBook, Urgency,
};
use makerbook_risk::{
    is_effectively_flat, strategy_view, KillSwitch, RejectCode, RiskInput, RiskManager,
};
use rust_decimal_macros::dec;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

fn sid() -> StrategyId {
    "00000000-0000-0000-0000-000000000001".parse().unwrap()
}

fn limits() -> RiskLimits {
    RiskLimits {
        max_order_quote: dec!(200),
        max_position_quote: dec!(400),
        max_daily_loss_quote: dec!(10),
        max_drawdown_pct: dec!(50),
        max_open_orders: 1,
    }
}

fn fees() -> FeeSchedule {
    FeeSchedule {
        maker_bps: dec!(10),
        taker_bps: dec!(10),
    }
}

fn rules() -> SymbolRules {
    SymbolRules::new(btc(), dec!(0.01), dec!(0.00001), dec!(0.00001), dec!(5)).unwrap()
}

fn tob() -> TopOfBook {
    TopOfBook {
        symbol: btc(),
        bid: BookLevel {
            price: dec!(100000),
            qty: dec!(1),
        },
        ask: BookLevel {
            price: dec!(100000.01),
            qty: dec!(1),
        },
        ts_ms: 0,
    }
}

fn sig(side: Side, size: SignalSize) -> Signal {
    Signal {
        strategy_id: sid(),
        symbol: btc(),
        side,
        size,
        limit_price: None,
        urgency: Urgency::Urgent,
        reason: "t".into(),
        ts_ms: 0,
    }
}

/// Item 8: a sub-step BTC fee remainder cannot be sold, so it must count as flat for the
/// strategy (the real position still holds it).
#[test]
fn fee_dust_is_flat_for_strategies() {
    let mut pos = Position::flat(sid(), btc(), 0);
    pos.qty = dec!(0.00000877);
    pos.avg_entry_price = dec!(100000);
    assert!(is_effectively_flat(pos.qty, dec!(100000), &rules()));
    assert!(strategy_view(&pos, &rules(), dec!(100000)).is_flat());
    // Risk still refuses to send the unsellable close.
    let mut rm = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(1000), 0).unwrap();
    let (r, t) = (rules(), tob());
    let s = sig(Side::Sell, SignalSize::ClosePosition);
    let input = RiskInput {
        signal: &s,
        position: &pos,
        quote_available: dec!(1000),
        open_orders: 0,
        top_of_book: Some(&t),
        mark_price: dec!(100000),
        rules: &r,
    };
    let e = rm
        .check(&input, ClientOrderId::new_random(), Mode::Live, 0)
        .unwrap_err();
    assert_eq!(e.code, RejectCode::BelowMinimum);
}

/// Item 12: back-to-back orders at the same time are capped.
#[test]
fn order_rate_is_capped() {
    let mut rm = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(1000), 0).unwrap();
    let (r, t) = (rules(), tob());
    let flat = Position::flat(sid(), btc(), 0);
    let mut held = flat.clone();
    held.qty = dec!(0.001);
    let mut ok = 0;
    for i in 0..1000 {
        let (s, p) = if i % 2 == 0 {
            (sig(Side::Buy, SignalSize::QuoteAmount(dec!(100))), &flat)
        } else {
            (sig(Side::Sell, SignalSize::ClosePosition), &held)
        };
        let input = RiskInput {
            signal: &s,
            position: p,
            quote_available: dec!(1000),
            open_orders: 0,
            top_of_book: Some(&t),
            mark_price: dec!(100000),
            rules: &r,
        };
        if rm
            .check(&input, ClientOrderId::new_random(), Mode::Live, 0)
            .is_ok()
        {
            ok += 1;
        }
    }
    assert_eq!(ok, makerbook_risk::DEFAULT_MAX_ORDERS_PER_MINUTE);
}

/// Item 12: a restart on the same UTC day keeps counting the day's loss.
#[test]
fn daily_loss_survives_restart() {
    let mut rm = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(1000), 0).unwrap();
    assert!(rm.on_mark(dec!(992), 1_000).is_none()); // lost 8 of 10
    let carry = rm.carry();
    let mut rm2 = RiskManager::new(limits(), fees(), KillSwitch::new(), dec!(992), 2_000).unwrap();
    rm2.restore(&carry, 2_000);
    let b = rm2.on_mark(dec!(984), 3_000); // 16 lost today
    assert!(b.is_some(), "daily loss 16 > 10 must trip after restart");
}
