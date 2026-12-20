//! Exchange symbol filters beyond [`crate::SymbolRules`] (Binance exchangeInfo): trading
//! status, LOT_SIZE.maxQty, PRICE_FILTER min/max, MARKET_LOT_SIZE, NOTIONAL /
//! MIN_NOTIONAL (incl. market orders), PERCENT_PRICE_BY_SIDE and MAX_NUM_ORDERS.
//!
//! Binance enforces all of them server-side; checking them before sending turns an exchange
//! reject into a local one with a clear reason (and keeps the order rate down). A filter the
//! exchange does not send, or sends as zero ("disabled"), is `None` and not checked.

use crate::{Decimal, Price, Qty, Side};

/// The exchange's symbol status meaning "orders accepted".
pub const STATUS_TRADING: &str = "TRADING";

/// Symbol status and the filters [`crate::SymbolRules`] does not carry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SymbolFilters {
    /// Symbol status (`TRADING`, `HALT`, `BREAK`, ...). Empty = unknown (not checked).
    pub status: String,
    /// PRICE_FILTER.minPrice.
    pub min_price: Option<Price>,
    /// PRICE_FILTER.maxPrice.
    pub max_price: Option<Price>,
    /// LOT_SIZE.maxQty.
    pub max_qty: Option<Qty>,
    /// MARKET_LOT_SIZE.minQty.
    pub market_min_qty: Option<Qty>,
    /// MARKET_LOT_SIZE.maxQty.
    pub market_max_qty: Option<Qty>,
    /// MARKET_LOT_SIZE.stepSize.
    pub market_step_size: Option<Qty>,
    /// NOTIONAL.minNotional (or MIN_NOTIONAL.minNotional).
    pub min_notional: Option<Decimal>,
    /// NOTIONAL.applyMinToMarket (MIN_NOTIONAL.applyToMarket).
    pub apply_min_to_market: bool,
    /// NOTIONAL.maxNotional.
    pub max_notional: Option<Decimal>,
    /// NOTIONAL.applyMaxToMarket.
    pub apply_max_to_market: bool,
    /// PERCENT_PRICE_BY_SIDE.bidMultiplierUp.
    pub bid_multiplier_up: Option<Decimal>,
    /// PERCENT_PRICE_BY_SIDE.bidMultiplierDown.
    pub bid_multiplier_down: Option<Decimal>,
    /// PERCENT_PRICE_BY_SIDE.askMultiplierUp.
    pub ask_multiplier_up: Option<Decimal>,
    /// PERCENT_PRICE_BY_SIDE.askMultiplierDown.
    pub ask_multiplier_down: Option<Decimal>,
    /// MAX_NUM_ORDERS.maxNumOrders (open orders on the symbol).
    pub max_num_orders: Option<u32>,
}

/// One order as the filters see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterOrder {
    /// Order side.
    pub side: Side,
    /// Whether it is a MARKET order.
    pub market: bool,
    /// Limit price (None for market orders).
    pub price: Option<Price>,
    /// Quantity.
    pub qty: Qty,
    /// Current reference price (e.g. the touch on the order's side), used for market
    /// notional and the percent-price band (Binance uses its average price). None = those
    /// checks are skipped.
    pub reference: Option<Price>,
    /// Orders already open on the symbol.
    pub open_orders: usize,
}

fn grid_ok(value: Decimal, step: Decimal) -> bool {
    step <= Decimal::ZERO || value.checked_rem(step).is_some_and(|r| r.is_zero())
}

impl SymbolFilters {
    /// Whether new orders are accepted (unknown status counts as trading).
    pub fn is_trading(&self) -> bool {
        self.status.is_empty() || self.status == STATUS_TRADING
    }

    /// Why `o` would be rejected by the exchange, if it would.
    pub fn violation(&self, o: &FilterOrder) -> Option<String> {
        if !self.is_trading() {
            return Some(format!("symbol status {} (not TRADING)", self.status));
        }
        if let Some(max) = self.max_num_orders {
            if o.open_orders >= usize::try_from(max).unwrap_or(usize::MAX) {
                return Some(format!("{} open orders, max {max}", o.open_orders));
            }
        }
        if o.market {
            if self.market_min_qty.is_some_and(|m| o.qty < m) {
                return Some(format!("market qty {} below market min qty", o.qty));
            }
            if let Some(m) = self.market_max_qty.filter(|m| o.qty > *m) {
                return Some(format!("market qty {} above market max qty {m}", o.qty));
            }
            if let Some(step) = self.market_step_size {
                if !grid_ok(o.qty, step) {
                    return Some(format!("market qty {} not a multiple of {step}", o.qty));
                }
            }
            if let Some(n) = o.reference.and_then(|p| p.checked_mul(o.qty)) {
                if self.apply_min_to_market {
                    if let Some(min) = self.min_notional.filter(|m| n < *m) {
                        return Some(format!("market notional ~{n} below min notional {min}"));
                    }
                }
                if self.apply_max_to_market {
                    if let Some(max) = self.max_notional.filter(|m| n > *m) {
                        return Some(format!("market notional ~{n} above max notional {max}"));
                    }
                }
            }
            return None;
        }
        if let Some(m) = self.max_qty.filter(|m| o.qty > *m) {
            return Some(format!("qty {} above max qty {m}", o.qty));
        }
        let price = o.price?;
        if let Some(m) = self.min_price.filter(|m| price < *m) {
            return Some(format!("price {price} below min price {m}"));
        }
        if let Some(m) = self.max_price.filter(|m| price > *m) {
            return Some(format!("price {price} above max price {m}"));
        }
        if let Some(max) = self.max_notional {
            if price.checked_mul(o.qty).is_none_or(|n| n > max) {
                return Some(format!("notional above max notional {max}"));
            }
        }
        if let Some(r) = o.reference {
            let (up, down) = match o.side {
                Side::Buy => (self.bid_multiplier_up, self.bid_multiplier_down),
                Side::Sell => (self.ask_multiplier_up, self.ask_multiplier_down),
            };
            if let Some(hi) = up.and_then(|m| r.checked_mul(m)).filter(|hi| price > *hi) {
                return Some(format!("price {price} above percent-price band {hi}"));
            }
            if let Some(lo) = down.and_then(|m| r.checked_mul(m)).filter(|lo| price < *lo) {
                return Some(format!("price {price} below percent-price band {lo}"));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn filters() -> SymbolFilters {
        SymbolFilters {
            status: STATUS_TRADING.into(),
            min_price: Some(dec!(0.01)),
            max_price: Some(dec!(1000000)),
            max_qty: Some(dec!(9000)),
            market_min_qty: None,
            market_max_qty: Some(dec!(105)),
            market_step_size: None,
            min_notional: Some(dec!(5)),
            apply_min_to_market: true,
            max_notional: Some(dec!(9000000)),
            apply_max_to_market: false,
            bid_multiplier_up: Some(dec!(5)),
            bid_multiplier_down: Some(dec!(0.2)),
            ask_multiplier_up: Some(dec!(5)),
            ask_multiplier_down: Some(dec!(0.2)),
            max_num_orders: Some(200),
        }
    }

    fn limit(side: Side, price: Decimal, qty: Decimal) -> FilterOrder {
        FilterOrder {
            side,
            market: false,
            price: Some(price),
            qty,
            reference: Some(dec!(40000)),
            open_orders: 0,
        }
    }

    fn market(qty: Decimal, reference: Option<Decimal>) -> FilterOrder {
        FilterOrder {
            side: Side::Sell,
            market: true,
            price: None,
            qty,
            reference,
            open_orders: 0,
        }
    }

    #[test]
    fn accepts_normal_orders() {
        let f = filters();
        assert_eq!(
            f.violation(&limit(Side::Buy, dec!(40000), dec!(0.001))),
            None
        );
        assert_eq!(f.violation(&market(dec!(0.001), Some(dec!(40000)))), None);
        assert_eq!(f.violation(&market(dec!(0.001), None)), None);
        assert_eq!(
            SymbolFilters::default().violation(&market(dec!(1), None)),
            None
        );
    }

    #[test]
    fn rejects_each_filter() {
        let f = filters();
        let bad = [
            limit(Side::Buy, dec!(40000), dec!(100000)), // maxQty
            limit(Side::Buy, dec!(2000000), dec!(1)),    // maxPrice
            limit(Side::Buy, dec!(0.001), dec!(1)),      // minPrice
            limit(Side::Buy, dec!(250000), dec!(0.001)), // bid band up (5x)
            limit(Side::Sell, dec!(7000), dec!(0.001)),  // ask band down (0.2x)
            limit(Side::Buy, dec!(900000), dec!(10)),    // maxNotional
            market(dec!(200), Some(dec!(40000))),        // MARKET_LOT_SIZE.maxQty
            market(dec!(0.00001), Some(dec!(40000))),    // market min notional 0.4 < 5
        ];
        for o in bad {
            assert!(f.violation(&o).is_some(), "{o:?}");
        }
        let mut full = limit(Side::Buy, dec!(40000), dec!(0.001));
        full.open_orders = 200;
        assert!(f.violation(&full).unwrap().contains("open orders"));
        let mut step = f.clone();
        step.market_step_size = Some(dec!(0.001));
        assert!(step
            .violation(&market(dec!(0.0015), Some(dec!(40000))))
            .is_some());
        let mut max_mkt = f.clone();
        max_mkt.apply_max_to_market = true;
        max_mkt.max_notional = Some(dec!(100));
        assert!(max_mkt
            .violation(&market(dec!(1), Some(dec!(40000))))
            .is_some());
    }

    #[test]
    fn status_gates_orders() {
        let mut f = filters();
        for s in ["HALT", "BREAK", "END_OF_DAY"] {
            f.status = s.into();
            assert!(!f.is_trading());
            let v = f.violation(&limit(Side::Buy, dec!(40000), dec!(0.001)));
            assert!(v.unwrap().contains(s));
        }
        f.status = String::new();
        assert!(f.is_trading());
    }
}
