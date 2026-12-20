//! Exchange trading rules and fee schedules.

use serde::{Deserialize, Serialize};

use crate::{Decimal, DomainError, Liquidity, Price, Qty, Side, Symbol};

/// Exchange trading rules for one symbol (Binance PRICE_FILTER / LOT_SIZE / NOTIONAL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolRules {
    /// Symbol the rules apply to.
    pub symbol: Symbol,
    /// Price grid.
    pub tick_size: Price,
    /// Quantity grid.
    pub step_size: Qty,
    /// Minimum order quantity.
    pub min_qty: Qty,
    /// Minimum order notional (price * qty) in the quote asset.
    pub min_notional: Decimal,
}

/// Distance of `value` above the grid point at or below it, in [0, step).
/// None when `step` is not positive.
fn grid_remainder(value: Decimal, step: Decimal) -> Option<Decimal> {
    if step <= Decimal::ZERO {
        return None;
    }
    let r = value.checked_rem(step)?;
    Some(if r < Decimal::ZERO { r + step } else { r })
}

impl SymbolRules {
    /// tick_size and step_size > 0; min_qty, min_notional >= 0.
    pub fn new(
        symbol: Symbol,
        tick_size: Price,
        step_size: Qty,
        min_qty: Qty,
        min_notional: Decimal,
    ) -> Result<Self, DomainError> {
        if tick_size <= Decimal::ZERO {
            return Err(DomainError::InvalidValue(format!(
                "tick_size must be > 0, got {tick_size}"
            )));
        }
        if step_size <= Decimal::ZERO {
            return Err(DomainError::InvalidValue(format!(
                "step_size must be > 0, got {step_size}"
            )));
        }
        if min_qty < Decimal::ZERO {
            return Err(DomainError::InvalidValue(format!(
                "min_qty must be >= 0, got {min_qty}"
            )));
        }
        if min_notional < Decimal::ZERO {
            return Err(DomainError::InvalidValue(format!(
                "min_notional must be >= 0, got {min_notional}"
            )));
        }
        Ok(SymbolRules {
            symbol,
            tick_size,
            step_size,
            min_qty,
            min_notional,
        })
    }

    /// Buy → floor to tick; sell → ceil to tick.
    pub fn round_price(&self, price: Price, side: Side) -> Price {
        match grid_remainder(price, self.tick_size) {
            Some(r) if r.is_zero() => price,
            Some(r) => match side {
                Side::Buy => price - r,
                Side::Sell => price - r + self.tick_size,
            },
            None => price,
        }
    }

    /// Floor to step.
    pub fn round_qty(&self, qty: Qty) -> Qty {
        match grid_remainder(qty, self.step_size) {
            Some(r) => qty - r,
            None => qty,
        }
    }

    /// price > 0, qty > 0, both on grid, qty >= min_qty, price*qty >= min_notional → else RuleViolation.
    pub fn validate(&self, price: Price, qty: Qty) -> Result<(), DomainError> {
        let fail = |msg: String| Err(DomainError::RuleViolation(msg));
        if price <= Decimal::ZERO {
            return fail(format!("price {price} must be > 0"));
        }
        if qty <= Decimal::ZERO {
            return fail(format!("qty {qty} must be > 0"));
        }
        if !grid_remainder(price, self.tick_size).is_some_and(|r| r.is_zero()) {
            return fail(format!(
                "price {price} is not a multiple of tick size {}",
                self.tick_size
            ));
        }
        if !grid_remainder(qty, self.step_size).is_some_and(|r| r.is_zero()) {
            return fail(format!(
                "qty {qty} is not a multiple of step size {}",
                self.step_size
            ));
        }
        if qty < self.min_qty {
            return fail(format!("qty {qty} is below min qty {}", self.min_qty));
        }
        match price.checked_mul(qty) {
            Some(n) if n >= self.min_notional => Ok(()),
            Some(n) => fail(format!(
                "notional {n} is below min notional {}",
                self.min_notional
            )),
            None => fail("notional overflows".to_string()),
        }
    }
}

/// Maker and taker fees in basis points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeSchedule {
    /// Maker fee in bps.
    pub maker_bps: Decimal,
    /// Taker fee in bps.
    pub taker_bps: Decimal,
}

impl FeeSchedule {
    /// The bps rate for `liquidity`.
    pub fn bps(&self, liquidity: Liquidity) -> Decimal {
        match liquidity {
            Liquidity::Maker => self.maker_bps,
            Liquidity::Taker => self.taker_bps,
        }
    }

    /// notional * bps / 10_000, unrounded.
    pub fn fee(&self, notional: Decimal, liquidity: Liquidity) -> Decimal {
        notional * self.bps(liquidity) / Decimal::from(10_000)
    }

    /// Fee of one spot fill in the asset Binance charges by default (no BNB discount;
    /// approved 2026-12-20): buy → `fee(qty)` in the base asset (the asset received),
    /// sell → `fee(price * qty)` in the quote asset. Returns (fee, fee_asset), unrounded.
    pub fn spot_fee(
        &self,
        symbol: &Symbol,
        side: Side,
        price: Price,
        qty: Qty,
        liquidity: Liquidity,
    ) -> (Decimal, String) {
        match side {
            Side::Buy => (self.fee(qty, liquidity), symbol.base().to_string()),
            Side::Sell => (self.fee(price * qty, liquidity), symbol.quote().to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn spot_fee_asset_follows_side() {
        let f = FeeSchedule {
            maker_bps: dec!(7.5),
            taker_bps: dec!(10),
        };
        let s = Symbol::parse("BTCUSDT").unwrap();
        assert_eq!(
            f.spot_fee(&s, Side::Buy, dec!(100000), dec!(0.01), Liquidity::Taker),
            (dec!(0.00001), "BTC".to_string())
        );
        assert_eq!(
            f.spot_fee(&s, Side::Sell, dec!(100000), dec!(0.01), Liquidity::Maker),
            (dec!(0.75), "USDT".to_string())
        );
    }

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
    fn new_validates() {
        let s = Symbol::parse("BTCUSDT").unwrap();
        assert!(SymbolRules::new(s.clone(), dec!(0), dec!(1), dec!(0), dec!(0)).is_err());
        assert!(SymbolRules::new(s.clone(), dec!(1), dec!(0), dec!(0), dec!(0)).is_err());
        assert!(SymbolRules::new(s.clone(), dec!(1), dec!(1), dec!(-1), dec!(0)).is_err());
        assert!(SymbolRules::new(s.clone(), dec!(1), dec!(1), dec!(0), dec!(-1)).is_err());
        assert!(SymbolRules::new(s, dec!(1), dec!(1), dec!(0), dec!(0)).is_ok());
    }

    #[test]
    fn rounding() {
        let r = rules();
        assert_eq!(r.round_price(dec!(64250.567), Side::Buy), dec!(64250.56));
        assert_eq!(r.round_price(dec!(64250.561), Side::Sell), dec!(64250.57));
        assert_eq!(r.round_price(dec!(64250.56), Side::Buy), dec!(64250.56));
        assert_eq!(r.round_price(dec!(64250.56), Side::Sell), dec!(64250.56));
        assert_eq!(r.round_qty(dec!(0.123456789)), dec!(0.12345));
        assert_eq!(r.round_qty(dec!(0.12345)), dec!(0.12345));
        assert_eq!(r.round_qty(dec!(0.000009)), dec!(0));
    }

    #[test]
    fn validate() {
        let r = rules();
        assert!(r.validate(dec!(64250.56), dec!(0.001)).is_ok());
        let bad = [
            (dec!(64250.565), dec!(0.001)),    // off tick
            (dec!(64250.56), dec!(0.0010001)), // off step
            (dec!(64250.56), dec!(0.000001)),  // below min qty (and off step)
            (dec!(100), dec!(0.01)),           // notional 1 < 5
            (dec!(0), dec!(0.001)),            // zero price
            (dec!(64250.56), dec!(0)),         // zero qty
            (dec!(-1), dec!(0.001)),           // negative price
        ];
        for (p, q) in bad {
            assert!(
                matches!(r.validate(p, q), Err(DomainError::RuleViolation(_))),
                "{p} x {q}"
            );
        }
        let r2 = SymbolRules::new(
            Symbol::parse("BTCUSDT").unwrap(),
            dec!(0.01),
            dec!(0.001),
            dec!(0.01),
            dec!(0),
        )
        .unwrap();
        // On grid but below min_qty.
        assert!(matches!(
            r2.validate(dec!(100), dec!(0.005)),
            Err(DomainError::RuleViolation(_))
        ));
    }

    #[test]
    fn fees() {
        let f = FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(7.5),
        };
        assert_eq!(f.bps(Liquidity::Maker), dec!(10));
        assert_eq!(f.bps(Liquidity::Taker), dec!(7.5));
        assert_eq!(f.fee(dec!(1000), Liquidity::Maker), dec!(1));
        assert_eq!(f.fee(dec!(1000), Liquidity::Taker), dec!(0.75));
        let s = serde_json::to_string(&f).unwrap();
        assert_eq!(s, r#"{"maker_bps":"10","taker_bps":"7.5"}"#);
    }
}
