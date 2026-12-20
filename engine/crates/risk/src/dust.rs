//! Fee dust: a base-asset remainder too small to sell counts as flat.
//!
//! Live Binance charges the buy fee in the base asset (BTC) by default, so a bought qty
//! is reduced by an off-step amount. A close then sells what the step size allows and a
//! sub-step remainder stays. That remainder can never be sold on its own (it rounds to 0
//! or is below min_qty / min_notional), so strategies must see it as flat, or they stay
//! in "holding" forever.

use makerbook_domain::{Decimal, Position, Price, Qty, SymbolRules};

/// True when `qty` cannot be sold on its own at `price`: it rounds to 0 at the step
/// size, is below min_qty, or its notional is below min_notional. `price <= 0` (no mark
/// yet) skips the notional test. A zero or negative qty is flat.
pub fn is_effectively_flat(qty: Qty, price: Price, rules: &SymbolRules) -> bool {
    if qty <= Decimal::ZERO {
        return true;
    }
    let tradable = rules.round_qty(qty);
    if tradable.is_zero() || tradable < rules.min_qty {
        return true;
    }
    price > Decimal::ZERO
        && tradable
            .checked_mul(price)
            .is_some_and(|n| n < rules.min_notional)
}

/// The position as a strategy should see it: an untradable dust qty (see
/// [`is_effectively_flat`]) is shown as flat (qty 0, avg 0). Risk and accounting keep
/// using the real position.
pub fn strategy_view(position: &Position, rules: &SymbolRules, mark: Price) -> Position {
    let mut view = position.clone();
    if view.qty > Decimal::ZERO && is_effectively_flat(view.qty, mark, rules) {
        view.qty = Decimal::ZERO;
        view.avg_entry_price = Decimal::ZERO;
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{StrategyId, Symbol};
    use rust_decimal_macros::dec;

    fn rules() -> SymbolRules {
        SymbolRules::new(
            Symbol::parse("BTCUSDT").unwrap(),
            dec!(0.01),
            dec!(0.00001),
            dec!(0.00001),
            dec!(5),
        )
        .unwrap()
    }

    #[test]
    fn dust_is_flat() {
        let r = rules();
        assert!(is_effectively_flat(dec!(0), dec!(100000), &r));
        // BTC-fee remainder after a step-rounded close.
        assert!(is_effectively_flat(dec!(0.00000877), dec!(100000), &r));
        // On-step but below min_notional (0.00004 * 100000 = 4 < 5).
        assert!(is_effectively_flat(dec!(0.00004), dec!(100000), &r));
        // Sellable.
        assert!(!is_effectively_flat(dec!(0.00005), dec!(100000), &r));
        assert!(!is_effectively_flat(dec!(0.00122877), dec!(100000), &r));
        // No mark: qty tests only.
        assert!(!is_effectively_flat(dec!(0.00004), dec!(0), &r));
    }

    #[test]
    fn view_hides_dust_only() {
        let r = rules();
        let id: StrategyId = "00000000-0000-0000-0000-000000000001".parse().unwrap();
        let mut p = Position::flat(id, r.symbol.clone(), 0);
        p.qty = dec!(0.00000877);
        p.avg_entry_price = dec!(1000);
        p.realized_pnl = dec!(-1);
        let v = strategy_view(&p, &r, dec!(1000));
        assert!(v.is_flat());
        assert_eq!(v.avg_entry_price, dec!(0));
        assert_eq!(v.realized_pnl, dec!(-1));
        p.qty = dec!(0.01);
        assert_eq!(strategy_view(&p, &r, dec!(1000)), p);
    }
}
