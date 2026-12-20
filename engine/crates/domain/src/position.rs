//! Spot position accounting.

use std::collections::BTreeMap;

use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

use crate::{Decimal, DomainError, Fill, Price, Qty, Side, StrategyId, Symbol, TsMs};

/// Spot, long-only position of one strategy in one symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// Owning strategy.
    pub strategy_id: StrategyId,
    /// Symbol.
    pub symbol: Symbol,
    /// Base quantity held (>= 0).
    pub qty: Qty,
    /// Average entry price (0 when flat).
    pub avg_entry_price: Price,
    /// Realized P&L in the quote asset, net of quote-asset fees.
    pub realized_pnl: Decimal,
    /// Total fees paid, valued in the quote asset.
    pub fees_paid_quote: Decimal,
    /// Fees paid in a third asset (neither base nor quote, e.g. BNB) that were not converted
    /// to quote, by asset (approved 2026-12-20). Absent in JSON = empty.
    #[serde(default)]
    pub other_fees: BTreeMap<String, Decimal>,
    /// Time of the last applied fill.
    pub updated_ms: TsMs,
}

fn round18(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(18, RoundingStrategy::MidpointAwayFromZero)
}

fn overflow() -> DomainError {
    DomainError::InvalidValue("position arithmetic overflow".to_string())
}

impl Position {
    /// A flat position (all amounts zero).
    pub fn flat(strategy_id: StrategyId, symbol: Symbol, ts_ms: TsMs) -> Self {
        Position {
            strategy_id,
            symbol,
            qty: Decimal::ZERO,
            avg_entry_price: Decimal::ZERO,
            realized_pnl: Decimal::ZERO,
            fees_paid_quote: Decimal::ZERO,
            other_fees: BTreeMap::new(),
            updated_ms: ts_ms,
        }
    }

    /// True when qty is zero.
    pub fn is_flat(&self) -> bool {
        self.qty.is_zero()
    }

    /// Rules (all-or-nothing: on Err the position is unchanged; amended 2026-12-20):
    /// - fill.symbol != self.symbol → SymbolMismatch
    /// - buy:  cost = qty*avg + fq*fp; qty += fq − base_fee (below 0 → Oversell);
    ///   avg = cost / qty (a base-asset fee stays in the cost basis)
    /// - sell: fq > qty → Oversell; realized += (fp - avg) * fq; qty -= fq
    /// - fee in quote asset: realized -= fee; fees_paid_quote += fee
    /// - fee in base asset:  buy → see above; sell → qty -= fee (below 0 → Oversell),
    ///   realized -= fee * avg; both: fees_paid_quote += fee * fp
    /// - fee in any other asset: other_fees[asset] += fee (unconverted; see
    ///   [`Position::apply_fill_converted`] for a quote conversion)
    /// - qty == 0 → avg = 0; updated_ms = fill.ts_ms; round stored fields to 18 dp, half away
    ///   from zero
    pub fn apply_fill(&mut self, fill: &Fill) -> Result<(), DomainError> {
        self.apply_fill_converted(fill, None)
    }

    /// Like [`Position::apply_fill`], but a fee in a third asset is converted to quote at
    /// `fee_asset_price` (quote per 1 fee asset) when given: realized -= fee * price;
    /// fees_paid_quote += fee * price. Without a price it goes to `other_fees`.
    pub fn apply_fill_converted(
        &mut self,
        fill: &Fill,
        fee_asset_price: Option<Price>,
    ) -> Result<(), DomainError> {
        if fill.symbol != self.symbol {
            return Err(DomainError::SymbolMismatch {
                position: self.symbol.to_string(),
                fill: fill.symbol.to_string(),
            });
        }
        let (fp, fq) = (fill.price, fill.qty);
        let mut qty = self.qty;
        let mut avg = self.avg_entry_price;
        let mut realized = self.realized_pnl;
        let mut fees = self.fees_paid_quote;
        let mut other = self.other_fees.clone();
        let base_fee = if fill.fee_asset == self.symbol.base() {
            fill.fee
        } else {
            Decimal::ZERO
        };

        match fill.side {
            Side::Buy => {
                let gross = qty.checked_add(fq).ok_or_else(overflow)?;
                if base_fee > gross {
                    return Err(DomainError::Oversell {
                        held: gross,
                        sell: base_fee,
                    });
                }
                let cost = qty
                    .checked_mul(avg)
                    .and_then(|a| fq.checked_mul(fp).and_then(|b| a.checked_add(b)))
                    .ok_or_else(overflow)?;
                qty = gross - base_fee;
                if qty.is_zero() {
                    // The fee ate the whole position: its cost is lost.
                    realized = realized.checked_sub(cost).ok_or_else(overflow)?;
                } else {
                    avg = cost.checked_div(qty).ok_or_else(overflow)?;
                }
            }
            Side::Sell => {
                if fq > qty {
                    return Err(DomainError::Oversell {
                        held: qty,
                        sell: fq,
                    });
                }
                let pnl = fp
                    .checked_sub(avg)
                    .and_then(|d| d.checked_mul(fq))
                    .ok_or_else(overflow)?;
                realized = realized.checked_add(pnl).ok_or_else(overflow)?;
                qty -= fq;
                if base_fee > qty {
                    return Err(DomainError::Oversell {
                        held: qty,
                        sell: base_fee,
                    });
                }
                qty -= base_fee;
                let consumed = base_fee.checked_mul(avg).ok_or_else(overflow)?;
                realized = realized.checked_sub(consumed).ok_or_else(overflow)?;
            }
        }

        if fill.fee_asset == self.symbol.quote() {
            realized = realized.checked_sub(fill.fee).ok_or_else(overflow)?;
            fees = fees.checked_add(fill.fee).ok_or_else(overflow)?;
        } else if fill.fee_asset == self.symbol.base() {
            let fee_quote = fill.fee.checked_mul(fp).ok_or_else(overflow)?;
            fees = fees.checked_add(fee_quote).ok_or_else(overflow)?;
        } else if !fill.fee.is_zero() {
            match fee_asset_price {
                Some(p) => {
                    let fee_quote = fill.fee.checked_mul(p).ok_or_else(overflow)?;
                    realized = realized.checked_sub(fee_quote).ok_or_else(overflow)?;
                    fees = fees.checked_add(fee_quote).ok_or_else(overflow)?;
                }
                None => {
                    let e = other.entry(fill.fee_asset.clone()).or_insert(Decimal::ZERO);
                    *e = round18(e.checked_add(fill.fee).ok_or_else(overflow)?);
                }
            }
        }

        if qty.is_zero() {
            avg = Decimal::ZERO;
        }

        self.qty = round18(qty);
        self.avg_entry_price = round18(avg);
        self.realized_pnl = round18(realized);
        self.fees_paid_quote = round18(fees);
        self.other_fees = other;
        self.updated_ms = fill.ts_ms;
        Ok(())
    }

    /// (mark - avg_entry_price) * qty
    pub fn unrealized_pnl(&self, mark: Price) -> Decimal {
        (mark - self.avg_entry_price) * self.qty
    }

    /// qty * mark
    pub fn market_value(&self, mark: Price) -> Decimal {
        self.qty * mark
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientOrderId, Liquidity, Mode};
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    fn pos() -> Position {
        Position::flat(StrategyId(uuid::Uuid::nil()), btc(), 0)
    }

    fn fill(side: Side, price: Decimal, qty: Decimal, fee: Decimal, asset: &str) -> Fill {
        Fill {
            fill_id: "1".into(),
            client_order_id: ClientOrderId::parse("mb1").unwrap(),
            strategy_id: None,
            symbol: btc(),
            side,
            price,
            qty,
            fee,
            fee_asset: asset.into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Paper,
            ts_ms: 42,
        }
    }

    #[test]
    fn flat_position() {
        let p = pos();
        assert!(p.is_flat());
        assert_eq!(p.avg_entry_price, dec!(0));
        assert_eq!(p.updated_ms, 0);
    }

    #[test]
    fn buy_buy_weighted_average() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0), "USDT"))
            .unwrap();
        p.apply_fill(&fill(Side::Buy, dec!(200), dec!(3), dec!(0), "USDT"))
            .unwrap();
        assert_eq!(p.qty, dec!(4));
        assert_eq!(p.avg_entry_price, dec!(175));
        assert_eq!(p.updated_ms, 42);
        assert!(!p.is_flat());
        assert_eq!(p.unrealized_pnl(dec!(200)), dec!(100));
        assert_eq!(p.market_value(dec!(200)), dec!(800));
    }

    #[test]
    fn partial_and_full_sell() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(2), dec!(0), "USDT"))
            .unwrap();
        p.apply_fill(&fill(Side::Sell, dec!(150), dec!(0.5), dec!(0), "USDT"))
            .unwrap();
        assert_eq!(p.qty, dec!(1.5));
        assert_eq!(p.avg_entry_price, dec!(100));
        assert_eq!(p.realized_pnl, dec!(25));
        p.apply_fill(&fill(Side::Sell, dec!(90), dec!(1.5), dec!(0), "USDT"))
            .unwrap();
        assert_eq!(p.qty, dec!(0));
        assert_eq!(p.avg_entry_price, dec!(0));
        assert_eq!(p.realized_pnl, dec!(10));
        assert!(p.is_flat());
    }

    #[test]
    fn oversell_leaves_position_unchanged() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0), "USDT"))
            .unwrap();
        let before = p.clone();
        let err = p
            .apply_fill(&fill(Side::Sell, dec!(100), dec!(1.1), dec!(0), "USDT"))
            .unwrap_err();
        assert_eq!(
            err,
            DomainError::Oversell {
                held: dec!(1),
                sell: dec!(1.1)
            }
        );
        assert_eq!(p, before);
        // Base-asset fee that would take qty below zero.
        let err = p
            .apply_fill(&fill(Side::Sell, dec!(100), dec!(1), dec!(0.001), "BTC"))
            .unwrap_err();
        assert!(matches!(err, DomainError::Oversell { .. }));
        assert_eq!(p, before);
    }

    #[test]
    fn fees_by_asset() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0.1), "USDT"))
            .unwrap();
        assert_eq!(p.realized_pnl, dec!(-0.1));
        assert_eq!(p.fees_paid_quote, dec!(0.1));
        assert_eq!(p.qty, dec!(1));

        // Base fee: net qty 1.999, cost basis 200 stays → avg = 200 / 1.999.
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0.001), "BTC"))
            .unwrap();
        assert_eq!(p.qty, dec!(1.999));
        assert_eq!(p.fees_paid_quote, dec!(0.2));
        assert_eq!(p.realized_pnl, dec!(-0.1));
        assert_eq!(p.avg_entry_price, dec!(100.050025012506253127));

        // Third asset without a price: recorded, not converted.
        let before = p.clone();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(0), dec!(5), "BNB"))
            .unwrap();
        assert_eq!(p.qty, before.qty);
        assert_eq!(p.realized_pnl, before.realized_pnl);
        assert_eq!(p.fees_paid_quote, before.fees_paid_quote);
        assert_eq!(p.avg_entry_price, before.avg_entry_price);
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(0), dec!(0.5), "BNB"))
            .unwrap();
        assert_eq!(p.other_fees.get("BNB"), Some(&dec!(5.5)));

        // Third asset with a conversion price: realized and fees in quote.
        p.apply_fill_converted(
            &fill(Side::Buy, dec!(100), dec!(0), dec!(0.01), "BNB"),
            Some(dec!(600)),
        )
        .unwrap();
        assert_eq!(p.realized_pnl, dec!(-6.1));
        assert_eq!(p.fees_paid_quote, dec!(6.2));
        assert_eq!(p.other_fees.get("BNB"), Some(&dec!(5.5)));
    }

    #[test]
    fn base_fee_round_trip_realizes_the_fee() {
        // Buy 1 @ 100 with 0.001 BTC fee, sell everything @ 100 with a quote fee of 0.0999:
        // the whole loss is the two fees (0.1 + 0.0999).
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0.001), "BTC"))
            .unwrap();
        assert_eq!(p.qty, dec!(0.999));
        p.apply_fill(&fill(
            Side::Sell,
            dec!(100),
            dec!(0.999),
            dec!(0.0999),
            "USDT",
        ))
        .unwrap();
        assert!(p.is_flat());
        assert_eq!(p.avg_entry_price, dec!(0));
        assert_eq!(p.realized_pnl, dec!(-0.1999));
        assert_eq!(p.fees_paid_quote, dec!(0.1999));
    }

    #[test]
    fn base_fee_on_sell_uses_cost_basis() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(2), dec!(0), "USDT"))
            .unwrap();
        p.apply_fill(&fill(Side::Sell, dec!(150), dec!(1), dec!(0.01), "BTC"))
            .unwrap();
        assert_eq!(p.qty, dec!(0.99));
        assert_eq!(p.avg_entry_price, dec!(100));
        // +50 from the sale, −1 for the 0.01 BTC consumed at cost 100.
        assert_eq!(p.realized_pnl, dec!(49));
        assert_eq!(p.fees_paid_quote, dec!(1.5));
    }

    #[test]
    fn other_fees_default_in_json() {
        let j = serde_json::json!({
            "strategy_id": "00000000-0000-0000-0000-000000000000", "symbol": "BTCUSDT",
            "qty": "1", "avg_entry_price": "1", "realized_pnl": "0", "fees_paid_quote": "0",
            "updated_ms": 1
        });
        let p: Position = serde_json::from_value(j).unwrap();
        assert!(p.other_fees.is_empty());
    }

    #[test]
    fn symbol_mismatch() {
        let mut p = pos();
        let mut f = fill(Side::Buy, dec!(1), dec!(1), dec!(0), "USDT");
        f.symbol = Symbol::parse("ETHUSDT").unwrap();
        let before = p.clone();
        assert_eq!(
            p.apply_fill(&f),
            Err(DomainError::SymbolMismatch {
                position: "BTCUSDT".into(),
                fill: "ETHUSDT".into()
            })
        );
        assert_eq!(p, before);
    }

    #[test]
    fn rounds_to_18_dp_half_away_from_zero() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(1), dec!(1), dec!(0), "USDT"))
            .unwrap();
        p.apply_fill(&fill(Side::Buy, dec!(2), dec!(2), dec!(0), "USDT"))
            .unwrap();
        // 5 / 3 = 1.666… → 1.666666666666666667
        assert_eq!(p.avg_entry_price, dec!(1.666666666666666667));
        assert_eq!(p.avg_entry_price.scale(), 18);
        // A fee with 19 dp ending in 5 rounds away from zero.
        p.apply_fill(&fill(
            Side::Buy,
            dec!(1),
            dec!(0),
            dec!(0.0000000000000000005),
            "USDT",
        ))
        .unwrap();
        assert_eq!(p.fees_paid_quote, dec!(0.000000000000000001));
        assert_eq!(p.realized_pnl, dec!(-0.000000000000000001));
    }

    #[test]
    fn serde_round_trip() {
        let mut p = pos();
        p.apply_fill(&fill(Side::Buy, dec!(100), dec!(1), dec!(0.1), "USDT"))
            .unwrap();
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["qty"], "1");
        assert_eq!(serde_json::from_value::<Position>(j).unwrap(), p);
    }
}
